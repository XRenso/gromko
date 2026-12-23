//! Микрофон → обработка → выход. Окно общается с аудиопотоком только через очередь команд
//! и атомарные счётчики, поэтому подвисший интерфейс не рвёт звук.

use crate::{
    capture::Pair,
    dsp::{Chain, DspParams, FRAME, Resampler, SAMPLE_RATE},
    fast_output::FastOutput,
};
use anyhow::{Context, Result, anyhow};
use cpal::{
    BufferSize, Device, ErrorKind, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use rtrb::{Consumer, Producer, RingBuffer};
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
}

#[derive(Default)]
pub struct Devices {
    pub inputs: Vec<DeviceInfo>,
    pub outputs: Vec<DeviceInfo>,
    default_input: Option<String>,
    default_output: Option<String>,
}

/// Программные устройства: звук в них не слышит ни микрофон, ни человек.
fn is_virtual(device: &DeviceInfo) -> bool {
    [
        "NVIDIA Broadcast",
        "VB-Audio",
        "Voicemeeter",
        "Steam Streaming",
        "Virtual",
    ]
    .iter()
    .any(|v| device.name.contains(v))
}

fn info(device: &Device) -> Option<DeviceInfo> {
    let desc = device.description().ok()?;
    // У Windows полное имя («Микрофон (USB Mic)») лежит в extended, если оно есть.
    let name = desc
        .extended()
        .find(|line| line.contains(desc.name()))
        .unwrap_or(desc.name())
        .to_owned();
    Some(DeviceInfo {
        id: device.id().ok()?.to_string(),
        name,
    })
}

impl Devices {
    pub fn scan() -> Result<Self> {
        let host = cpal::default_host();
        Ok(Self {
            inputs: host.input_devices()?.filter_map(|d| info(&d)).collect(),
            outputs: host.output_devices()?.filter_map(|d| info(&d)).collect(),
            default_input: host
                .default_input_device()
                .and_then(|d| Some(d.id().ok()?.to_string())),
            default_output: host
                .default_output_device()
                .and_then(|d| Some(d.id().ok()?.to_string())),
        })
    }

    /// Микрофон по умолчанию. Чужие виртуальные пропускаем, чтобы не давить шум дважды.
    pub fn auto_input(&self) -> Option<&DeviceInfo> {
        let default = self
            .inputs
            .iter()
            .find(|d| Some(&d.id) == self.default_input.as_ref());
        default
            .filter(|d| !is_virtual(d))
            .or_else(|| self.inputs.iter().find(|d| !is_virtual(d)))
            // Конец кабеля вместо микрофона замкнул бы звук сам на себя.
            .or(default.filter(|d| !d.name.contains("VB-Audio")))
    }

    /// Наушники для «Слышать себя». Установщик кабеля любит делать себя выходом по умолчанию.
    pub fn auto_monitor(&self) -> Option<&DeviceInfo> {
        let real = || self.outputs.iter().filter(|d| !is_virtual(d));
        real()
            .find(|d| Some(&d.id) == self.default_output.as_ref())
            .or_else(|| real().next())
    }

    /// Только VB-CABLE: автоматически выводить микрофон в колонки нельзя, засвистит.
    pub fn auto_output(&self) -> Option<&DeviceInfo> {
        // Начало имени зависит от языка Windows: «CABLE Input» или «Динамики».
        self.outputs
            .iter()
            .find(|d| d.name.contains("VB-Audio Virtual Cable") && !d.name.contains("16 Ch"))
    }
}

pub struct EngineConfig {
    pub input: String,
    /// `None`: обрабатывать, но никуда не выводить (хватает для записи «до/после»).
    pub output: Option<String>,
    pub buffer_ms: f32,
    pub dsp: DspParams,
}

enum Command {
    Params(DspParams),
    Capture(Producer<Pair>),
    Monitor(Option<Producer<f32>>),
}

/// f32 в атомарной обёртке.
#[derive(Default)]
struct Gauge(AtomicU32);

impl Gauge {
    fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }
    fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Relaxed);
    }
    fn smooth(&self, v: f32) {
        self.set(self.get() + (v - self.get()) * 0.05);
    }
    /// Пик, который плавно опадает.
    fn peak(&self, v: f32) {
        self.set(v.max(self.get() * 0.9));
    }
}

#[derive(Default)]
struct Shared {
    started: std::sync::OnceLock<Instant>,
    peak_in: Gauge,
    peak_out: Gauge,
    load: Gauge,
    input_ms: Gauge,
    frame_ms: Gauge,
    dsp_ms: Gauge,
    queue_ms: Gauge,
    output_ms: Gauge,
    glitches: AtomicU32,
    failure: Mutex<Option<String>>,
}

impl Shared {
    fn fail(&self, reason: String) {
        if let Ok(mut f) = self.failure.lock() {
            f.get_or_insert(reason);
        }
    }

    /// Первую секунду устройства разгоняются, эти сбои никто не услышит.
    fn glitch(&self, count: u32) {
        if self.started.get_or_init(Instant::now).elapsed() > Duration::from_secs(1) {
            self.glitches.fetch_add(count, Relaxed);
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Stats {
    pub peak_in: f32,
    pub peak_out: f32,
    /// Доля одного ядра, 0..1.
    pub load: f32,
    /// Оценка от микрофона до выхода. `None`, если выхода нет.
    pub latency_ms: Option<f32>,
    /// Её части: микрофон, обработка, очередь, выход.
    pub latency_parts: [f32; 4],
    pub glitches: u32,
}

/// Работает, пока существует: `drop` останавливает звук.
pub struct Engine {
    _input: cpal::Stream,
    output: Option<Output>,
    commands: Producer<Command>,
    shared: Arc<Shared>,
    /// Наушники для «Слышать себя» и их собственные счётчики.
    monitor: Option<(Output, Arc<Shared>)>,
    /// Старые очереди наушников: память освобождаем здесь, а не в аудиопотоке.
    used: Consumer<Producer<f32>>,
}

impl Engine {
    pub fn start(config: &EngineConfig) -> Result<Self> {
        let shared = Arc::new(Shared::default());
        let (commands, commands_rx) = RingBuffer::new(64);
        let (used_tx, used) = RingBuffer::new(8);

        let (mut output, sink) = match &config.output {
            Some(id) => {
                let (stream, sink) = open_output(&find(id)?, config.buffer_ms, &shared)
                    .context("не открывается выход")?;
                (Some(stream), Some(sink))
            }
            None => (None, None),
        };
        let chain = Chain::new(&config.dsp).context("не загрузился шумодав")?;
        let worker = Worker {
            chain,
            commands: commands_rx,
            sink,
            capture: None,
            monitor: None,
            used: used_tx,
            frame: [0.0; FRAME],
            filled: 0,
            shared: shared.clone(),
        };
        let input = open_input(&find(&config.input)?, worker, &shared)
            .context("не открывается микрофон")?;

        if let Some(output) = &mut output {
            output.play(&shared)?;
        }
        input.play()?;
        Ok(Self {
            _input: input,
            output,
            commands,
            shared,
            monitor: None,
            used,
        })
    }

    /// `false`, если очередь занята: тогда надо повторить позже.
    pub fn set_params(&mut self, params: DspParams) -> bool {
        self.commands.push(Command::Params(params)).is_ok()
    }

    pub fn capture(&mut self, target: Producer<Pair>) -> bool {
        self.commands.push(Command::Capture(target)).is_ok()
    }

    /// Дублирует обработанный голос в наушники. `None` выключает.
    pub fn set_monitor(&mut self, device: Option<&str>, buffer_ms: f32) -> Result<()> {
        while self.used.pop().is_ok() {}
        self.monitor = None;
        let sink = match device {
            Some(id) => {
                let shared = Arc::new(Shared::default());
                let (mut output, sink) = open_output(&find(id)?, buffer_ms, &shared)?;
                output.play(&shared)?;
                self.monitor = Some((output, shared));
                Some(sink)
            }
            None => None,
        };
        let sent = self.commands.push(Command::Monitor(sink));
        sent.map_err(|_| anyhow!("звук занят, попробуй ещё раз"))
    }

    pub fn monitor_failure(&self) -> Option<String> {
        let (_, shared) = self.monitor.as_ref()?;
        shared.failure.lock().ok()?.clone()
    }

    pub fn has_output(&self) -> bool {
        self.output.is_some()
    }

    /// Причина, по которой звук прервался (например, выдернули микрофон).
    pub fn failure(&self) -> Option<String> {
        self.shared.failure.lock().ok()?.clone()
    }

    pub fn stats(&self) -> Stats {
        let s = &self.shared;
        let parts = [
            s.input_ms.get(),
            s.frame_ms.get() + s.dsp_ms.get(),
            s.queue_ms.get(),
            s.output_ms.get(),
        ];
        Stats {
            peak_in: s.peak_in.get(),
            peak_out: s.peak_out.get(),
            load: s.load.get(),
            latency_ms: self.has_output().then_some(parts.iter().sum()),
            latency_parts: parts,
            glitches: s.glitches.load(Relaxed),
        }
    }
}

fn find(id: &str) -> Result<Device> {
    let id = id
        .parse()
        .map_err(|e| anyhow!("неверный идентификатор устройства: {e}"))?;
    cpal::default_host()
        .device_by_id(&id)
        .context("устройство не найдено")
}

fn on_error(shared: &Arc<Shared>) -> impl FnMut(cpal::Error) + Send + 'static {
    let shared = shared.clone();
    move |e| match e.kind() {
        ErrorKind::Xrun => {
            shared.glitch(1);
        }
        // Звук идёт дальше, просто с обычным приоритетом.
        ErrorKind::RealtimeDenied => {}
        _ => shared.fail(e.to_string()),
    }
}

/// Живёт в потоке микрофона: собирает кадры, обрабатывает, раздаёт дальше.
struct Worker {
    chain: Chain,
    commands: Consumer<Command>,
    sink: Option<Producer<f32>>,
    capture: Option<Producer<Pair>>,
    monitor: Option<Producer<f32>>,
    used: Producer<Producer<f32>>,
    frame: [f32; FRAME],
    filled: usize,
    shared: Arc<Shared>,
}

impl Worker {
    fn push(&mut self, x: f32) {
        self.frame[self.filled] = x;
        self.filled += 1;
        if self.filled == FRAME {
            self.filled = 0;
            self.process_frame();
        }
    }

    fn process_frame(&mut self) {
        let started = Instant::now();
        while let Ok(command) = self.commands.pop() {
            match command {
                Command::Params(p) => self.chain.set_params(&p),
                Command::Capture(target) => self.capture = Some(target),
                Command::Monitor(target) => {
                    if let Some(old) = std::mem::replace(&mut self.monitor, target) {
                        let _ = self.used.push(old);
                    }
                }
            }
        }

        self.shared
            .dsp_ms
            .set(self.chain.delay() as f32 / SAMPLE_RATE as f32 * 1000.0);
        let before = self.frame;
        self.chain.process(&mut self.frame);

        if let Some(rec) = &mut self.capture {
            let full = before
                .iter()
                .zip(self.chain.clean())
                .any(|(&b, &a)| rec.push([b, a]).is_err());
            if full || rec.is_abandoned() {
                self.capture = None;
            }
        }
        for sink in [&mut self.sink, &mut self.monitor].into_iter().flatten() {
            // Полная очередь значит, что выход встал. Он сам отметит сбой, когда очнётся.
            let _ = sink.push_partial_slice(&self.frame);
        }

        let peak = |f: &[f32]| f.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        self.shared.peak_in.peak(peak(&before));
        self.shared.peak_out.peak(peak(&self.frame));
        self.shared
            .load
            .smooth(started.elapsed().as_secs_f32() * SAMPLE_RATE as f32 / FRAME as f32);
    }
}

fn open_input(device: &Device, mut worker: Worker, shared: &Arc<Shared>) -> Result<cpal::Stream> {
    let supported = device.default_input_config()?;
    let config = StreamConfig {
        buffer_size: BufferSize::Default,
        ..supported.config()
    };
    let channels = usize::from(config.channels);
    let step = config.sample_rate as f32 / SAMPLE_RATE as f32;
    let mut resampler = Resampler::default();
    Ok(device.build_input_stream(
        config,
        move |data: &[f32], info: &cpal::InputCallbackInfo| {
            let t = info.timestamp();
            worker
                .shared
                .input_ms
                .smooth(ms(t.callback.saturating_duration_since(t.capture)));
            // Сколько звука уже ждало, пока наберётся целый кадр.
            worker
                .shared
                .frame_ms
                .smooth(worker.filled as f32 / SAMPLE_RATE as f32 * 1000.0);
            for samples in data.chunks_exact(channels) {
                let mono = samples.iter().sum::<f32>() / channels as f32;
                resampler.push(mono, step, |x| worker.push(x));
            }
        },
        on_error(shared),
        None,
    )?)
}

enum Output {
    Fast(FastOutput, Option<Feed>),
    Normal(cpal::Stream),
}

impl Output {
    fn play(&mut self, shared: &Arc<Shared>) -> Result<()> {
        match self {
            Self::Normal(stream) => stream.play()?,
            Self::Fast(stream, feed) => {
                if let Some(mut feed) = feed.take() {
                    let shared = shared.clone();
                    stream.play(
                        Box::new(move |data, ms| feed.fill(data, ms)),
                        Box::new(move |error| shared.fail(error)),
                    );
                }
            }
        }
        Ok(())
    }
}

/// Раскладывает звук из очереди по каналам выхода.
struct Feed {
    player: Player,
    channels: usize,
    shared: Arc<Shared>,
}

impl Feed {
    fn fill(&mut self, data: &mut [f32], output_ms: f32) {
        let (player, shared) = (&mut self.player, &self.shared);
        shared.output_ms.smooth(output_ms);
        player.begin(data.len() / self.channels);
        shared
            .queue_ms
            .set(player.average / SAMPLE_RATE as f32 * 1000.0);
        for samples in data.chunks_exact_mut(self.channels) {
            samples.fill(player.next());
        }
        shared.glitch(std::mem::take(&mut player.glitches));
    }
}

fn open_output(
    device: &Device,
    buffer_ms: f32,
    shared: &Arc<Shared>,
) -> Result<(Output, Producer<f32>)> {
    let supported = device.default_output_config()?;
    let config = StreamConfig {
        buffer_size: BufferSize::Default,
        ..supported.config()
    };
    let channels = usize::from(config.channels);
    let step = SAMPLE_RATE as f32 / config.sample_rate as f32;
    let (tx, rx) = RingBuffer::new(SAMPLE_RATE as usize);
    let mut feed = Feed {
        player: Player::new(rx, buffer_ms, step),
        channels,
        shared: shared.clone(),
    };
    let id = device.id()?.to_string();
    if let Ok(fast) = FastOutput::open(&id, config.sample_rate, channels) {
        return Ok((Output::Fast(fast, Some(feed)), tx));
    }
    let stream = device.build_output_stream(
        config,
        move |data: &mut [f32], info: &cpal::OutputCallbackInfo| {
            let t = info.timestamp();
            feed.fill(data, ms(t.playback.saturating_duration_since(t.callback)));
        },
        on_error(shared),
        None,
    )?;
    Ok((Output::Normal(stream), tx))
}

fn ms(d: Duration) -> f32 {
    d.as_secs_f32() * 1000.0
}

/// На сколько растёт запас после каждого сбоя и до какого предела.
const GROW: f32 = 0.002 * SAMPLE_RATE as f32;
const MAX_RESERVE: f32 = 0.025 * SAMPLE_RATE as f32;

/// Добавка к запасу для обычных выходов с порциями по 10 мс.
const SLIP: f32 = 0.007 * SAMPLE_RATE as f32;

/// Выдаёт звук из очереди и держит её длину около цели. Часы микрофона и выхода идут
/// чуть по-разному, без подстройки очередь за час игры опустела бы или разрослась.
struct Player {
    queue: Consumer<f32>,
    resampler: Resampler,
    base_step: f32,
    step: f32,
    reserve: f32,
    target: f32,
    average: f32,
    playing: bool,
    glitches: u32,
}

impl Player {
    fn new(queue: Consumer<f32>, buffer_ms: f32, base_step: f32) -> Self {
        Self {
            queue,
            resampler: Resampler::default(),
            base_step,
            step: base_step,
            reserve: buffer_ms.max(0.0) / 1000.0 * SAMPLE_RATE as f32,
            target: 0.0,
            average: 0.0,
            playing: false,
            glitches: 0,
        }
    }

    /// Вызывается перед каждой порцией из `frames` отсчётов выхода.
    fn begin(&mut self, frames: usize) {
        let need = frames as f32 * self.base_step;
        // Звук приходит кадрами, а забирают его порциями `need`. Целимся в среднюю длину, при
        // которой перед приходом нового кадра остаётся ровно запас.
        // Если порция сама почти с кадр, то при расхождении часов кадр раз в несколько секунд
        // опаздывает на целую порцию, и нужен добавочный запас.
        let slip = if need > 0.8 * FRAME as f32 { SLIP } else { 0.0 };
        self.target = need.max((need + FRAME as f32) / 2.0) + self.reserve + slip;
        let full = need.max(FRAME as f32) + self.reserve + slip;
        let fill = self.queue.slots() as f32;

        if !self.playing {
            if fill < full {
                return;
            }
            self.playing = true;
            self.skip(fill - full);
            self.average = self.target;
        } else if fill > self.target * 2.0 + 4.0 * FRAME as f32 {
            // Выход надолго завис: лучше один щелчок, чем задержка навсегда.
            self.skip(fill - full);
            self.average = self.target;
            self.glitches += 1;
        }
        // Около секунды, какими бы порциями ни забирали.
        let blend = 0.01 * need / FRAME as f32;
        self.average += (self.queue.slots() as f32 - self.average) * blend;
        // До 0,5% скорости: на слух незаметно, а разницу часов перекрывает с запасом.
        let error = (self.average - self.target) / self.target;
        self.step = self.base_step * (1.0 + (error * 0.02).clamp(-0.005, 0.005));
    }

    fn skip(&mut self, samples: f32) {
        if let Ok(chunk) = self.queue.read_chunk(samples as usize) {
            chunk.commit_all();
        }
    }

    fn next(&mut self) -> f32 {
        if !self.playing {
            return 0.0;
        }
        let (queue, mut empty) = (&mut self.queue, false);
        let y = self.resampler.pull(self.step, || {
            queue.pop().unwrap_or_else(|_| {
                empty = true;
                0.0
            })
        });
        if empty {
            self.playing = false;
            // Запаса не хватило: пусть до перезапуска звука он будет больше.
            self.reserve = (self.reserve + GROW).min(self.reserve.max(MAX_RESERVE));
            self.glitches += 1;
        }
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_real_microphone_and_cable() {
        let list = |names: &[&str]| -> Vec<DeviceInfo> {
            let info = |n: &&str| DeviceInfo {
                id: n.to_string(),
                name: n.to_string(),
            };
            names.iter().map(info).collect()
        };
        let cable = "CABLE Output (VB-Audio Virtual Cable)";
        for name in [
            "Динамики (VB-Audio Virtual Cable)",
            "CABLE Input (VB-Audio Virtual Cable)",
        ] {
            let devices = Devices {
                inputs: list(&[cable, "Микрофон (NVIDIA Broadcast)", "Микрофон (USB Mic)"]),
                outputs: list(&["Наушники", "CABLE In 16 Ch (VB-Audio Virtual Cable)", name]),
                default_input: Some(cable.into()),
                default_output: Some(name.into()),
            };
            assert_eq!(devices.auto_input().unwrap().name, "Микрофон (USB Mic)");
            assert_eq!(devices.auto_monitor().unwrap().name, "Наушники");
            assert_eq!(devices.auto_output().unwrap().name, name);
        }
        // Микрофон ещё не появился: кабель вместо него брать нельзя.
        let devices = Devices {
            inputs: list(&[cable]),
            outputs: vec![],
            default_input: Some(cable.into()),
            default_output: None,
        };
        assert_eq!(devices.auto_input(), None);
    }

    /// Возвращает (сбои, средняя длина очереди в мс) за `minutes` минут.
    /// `portion`: сколько отсчётов выход забирает за раз.
    fn simulate(clock_error: f64, out_rate: f64, portion: usize, minutes: usize) -> (u32, f32) {
        let (mut tx, rx) = RingBuffer::new(SAMPLE_RATE as usize);
        let mut player = Player::new(rx, 8.0, SAMPLE_RATE as f32 / out_rate as f32);
        let frames_per_call = portion as f64 / out_rate * 100.0;
        let mut due = 0.0;
        for _ in 0..(minutes as f64 * 6000.0 / frames_per_call) as usize {
            due += (1.0 + clock_error) * frames_per_call;
            while due >= 1.0 {
                due -= 1.0;
                let _ = tx.push_partial_slice(&[0.1; FRAME]);
            }
            player.begin(portion);
            for _ in 0..portion {
                player.next();
            }
        }
        (player.glitches, player.average / 48.0)
    }

    #[test]
    fn clock_drift_never_breaks_sound_or_grows_latency() {
        std::thread::scope(|scope| {
            for error in [-0.0005, 0.0, 0.0005] {
                for (rate, portion) in [(48_000.0, 480), (44_100.0, 441), (48_000.0, 128)] {
                    scope.spawn(move || {
                        let (glitches, queue_ms) = simulate(error, rate, portion, 60);
                        assert_eq!(glitches, 0, "часы {error}, {rate} Гц по {portion}");
                        // Половина кадра и порции плюс запас, с допуском на подстройку.
                        let slip = if portion > 400 { 7.0 } else { 0.0 };
                        let ideal =
                            slip + 8.0 + (480.0 + portion as f32 * 48_000.0 / rate as f32) / 96.0;
                        assert!((queue_ms - ideal).abs() < 5.0, "очередь {queue_ms:.1} мс");
                    });
                }
            }
        });
    }

    #[test]
    fn recovers_after_stall() {
        let (mut tx, rx) = RingBuffer::new(SAMPLE_RATE as usize);
        let mut player = Player::new(rx, 15.0, 1.0);
        for i in 0..400 {
            // На 100-м шаге микрофон молчит 200 мс, на 200-м выход зависает на 300 мс.
            if !(100..120).contains(&i) {
                let _ = tx.push_partial_slice(&[0.1; FRAME]);
            }
            if !(200..230).contains(&i) {
                player.begin(FRAME);
                (0..FRAME).for_each(|_| _ = player.next());
            }
        }
        assert_eq!(player.glitches, 2);
        assert!(
            player.reserve > 0.015 * SAMPLE_RATE as f32,
            "после сбоя запас растёт"
        );
        assert!(player.playing);
        assert!(player.average / 48.0 < 35.0);
    }
}
