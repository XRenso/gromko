//! Microphone → processing → output. The window talks to the audio thread only through a command
//! queue and atomic counters, so a frozen interface does not break the sound.

use crate::{
    capture::Pair,
    dsp::{Chain, DspParams, FRAME, Resampler, SAMPLE_RATE},
    fast_output::FastOutput,
    lang::tr,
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

/// Software devices: neither a microphone nor a person hears the sound in them.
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
    // On Windows the full name ("Microphone (USB Mic)") is in `extended`, if there is one.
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

    /// The default microphone. Skips virtual ones from other programs, so noise is not removed twice.
    pub fn auto_input(&self) -> Option<&DeviceInfo> {
        let default = self
            .inputs
            .iter()
            .find(|d| Some(&d.id) == self.default_input.as_ref());
        default
            .filter(|d| !is_virtual(d))
            .or_else(|| self.inputs.iter().find(|d| !is_virtual(d)))
            // A cable end instead of a microphone would loop the sound back into itself.
            .or(default.filter(|d| !d.name.contains("VB-Audio")))
    }

    /// Headphones for "Hear myself". The cable installer likes to make itself the default output.
    pub fn auto_monitor(&self) -> Option<&DeviceInfo> {
        let real = || self.outputs.iter().filter(|d| !is_virtual(d));
        real()
            .find(|d| Some(&d.id) == self.default_output.as_ref())
            .or_else(|| real().next())
    }

    /// Only VB-CABLE: sending the microphone to speakers by default would make it howl.
    pub fn auto_output(&self) -> Option<&DeviceInfo> {
        // The start of the name depends on the Windows language: "CABLE Input" or "Speakers".
        self.outputs
            .iter()
            .find(|d| d.name.contains("VB-Audio Virtual Cable") && !d.name.contains("16 Ch"))
    }

    /// Everything the computer plays goes into the cable, and the person hears nothing.
    pub fn cable_is_default(&self) -> bool {
        self.auto_output()
            .is_some_and(|d| Some(&d.id) == self.default_output.as_ref())
    }

    /// The chosen output, or the cable if the chosen one is gone: a reinstalled cable gets a new id.
    pub fn output(&self, chosen: Option<&str>) -> Option<&DeviceInfo> {
        self.outputs
            .iter()
            .find(|d| Some(&*d.id) == chosen)
            .or_else(|| self.auto_output())
    }

    /// The sound goes to `used` instead of the chosen output, and the chosen one is here now.
    pub fn output_is_back(&self, chosen: Option<&str>, used: Option<&str>) -> bool {
        chosen != used && self.outputs.iter().any(|d| Some(&*d.id) == chosen)
    }
}

pub struct EngineConfig {
    pub input: String,
    /// `None`: process the sound but play it nowhere.
    pub output: Option<String>,
    pub buffer_ms: f32,
    pub dsp: DspParams,
}

enum Command {
    Params(DspParams),
    Capture(Producer<Pair>),
    Monitor(Option<Producer<f32>>),
}

/// An f32 in an atomic wrapper.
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
    /// A peak that falls smoothly.
    fn peak(&self, v: f32) {
        self.set(v.max(self.get() * 0.9));
    }
    /// The largest value since the last `take`.
    /// For positive numbers the bits have the same order as the numbers.
    fn worst(&self, v: f32) {
        self.0.fetch_max(v.max(0.0).to_bits(), Relaxed);
    }
    fn take(&self) -> f32 {
        f32::from_bits(self.0.swap(0, Relaxed))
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
    /// How many of them are sound that the microphone lost before we got it.
    mic_gaps: AtomicU32,
    slowest_ms: Gauge,
    pause_ms: Gauge,
    output_pause_ms: Gauge,
    /// How many frames in a row have no sound at all.
    silent: AtomicU32,
    failure: Mutex<Option<String>>,
}

impl Shared {
    fn fail(&self, reason: String) {
        if let Ok(mut f) = self.failure.lock() {
            f.get_or_insert(reason);
        }
    }

    /// Devices warm up during the first second, nobody hears these glitches.
    fn glitch(&self, count: u32) -> bool {
        let heard = self.started.get_or_init(Instant::now).elapsed() > Duration::from_secs(1);
        if heard {
            self.glitches.fetch_add(count, Relaxed);
        }
        heard
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Stats {
    pub peak_in: f32,
    pub peak_out: f32,
    /// Part of one core, 0..1.
    pub load: f32,
    /// Estimate from the microphone to the output. `None` if there is no output.
    pub latency_ms: Option<f32>,
    /// Its parts: microphone, processing, queue, output.
    pub latency_parts: [f32; 4],
    pub glitches: u32,
    /// The part of `glitches` that no reserve can fix: the microphone itself lost sound.
    #[serde(default)]
    pub mic_gaps: u32,
    /// Not even noise comes from the microphone: most likely it is muted.
    #[serde(default)]
    pub mic_silent: bool,
}

/// The worst moments since the last look. They show who was late when the sound breaks.
pub struct Worst {
    /// The longest processing of one frame. A frame is 10 ms of sound.
    pub frame_ms: f32,
    /// The longest pause between two portions from the microphone, normally about 10 ms.
    pub pause_ms: f32,
    /// The same for the output, normally 3-10 ms.
    pub output_pause_ms: f32,
}

/// Works while it exists: `drop` stops the sound.
pub struct Engine {
    _input: cpal::Stream,
    output: Option<Output>,
    commands: Producer<Command>,
    shared: Arc<Shared>,
    /// Headphones for "Hear myself" and their own counters.
    monitor: Option<(Output, Arc<Shared>)>,
    /// Old headphone queues: we free the memory here, not in the audio thread.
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
                    .context(tr!("cannot open the output"))?;
                (Some(stream), Some(sink))
            }
            None => (None, None),
        };
        let chain = Chain::new(&config.dsp).context(tr!("cannot load the denoiser"))?;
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
        let microphone =
            find(&config.input).context(tr!("the chosen microphone is not connected"))?;
        let input =
            open_input(&microphone, worker, &shared).context(tr!("cannot open the microphone"))?;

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

    /// `false` if the queue is busy: try again later.
    pub fn set_params(&mut self, params: DspParams) -> bool {
        self.commands.push(Command::Params(params)).is_ok()
    }

    pub fn capture(&mut self, target: Producer<Pair>) -> bool {
        self.commands.push(Command::Capture(target)).is_ok()
    }

    /// Copies the processed voice to the headphones. `None` turns it off.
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
        sent.map_err(|_| anyhow!(tr!("the sound is busy, try again")))
    }

    pub fn monitor_failure(&self) -> Option<String> {
        let (_, shared) = self.monitor.as_ref()?;
        shared.failure.lock().ok()?.clone()
    }

    pub fn has_output(&self) -> bool {
        self.output.is_some()
    }

    /// Why the sound stopped (for example, somebody unplugged the microphone).
    pub fn failure(&self) -> Option<String> {
        self.shared.failure.lock().ok()?.clone()
    }

    pub fn take_worst(&self) -> Worst {
        Worst {
            frame_ms: self.shared.slowest_ms.take(),
            pause_ms: self.shared.pause_ms.take(),
            output_pause_ms: self.shared.output_pause_ms.take(),
        }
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
            mic_gaps: s.mic_gaps.load(Relaxed),
            mic_silent: s.silent.load(Relaxed) >= SILENT_FRAMES,
        }
    }
}

fn find(id: &str) -> Result<Device> {
    let id = id
        .parse()
        .map_err(|e| anyhow!(tr!("bad device id: {}", e)))?;
    cpal::default_host()
        .device_by_id(&id)
        .context(tr!("device not found"))
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Microphone,
    Output,
}

fn on_error(side: Side, shared: &Arc<Shared>) -> impl FnMut(cpal::Error) + Send + 'static {
    let shared = shared.clone();
    move |e| match e.kind() {
        ErrorKind::Xrun => {
            if shared.glitch(1) && side == Side::Microphone {
                shared.mic_gaps.fetch_add(1, Relaxed);
            }
        }
        // Windows only gives a number here, and people do not understand it.
        ErrorKind::DeviceNotAvailable => shared.fail(
            match side {
                Side::Microphone => tr!("the microphone disconnected"),
                Side::Output => tr!("the output disconnected"),
            }
            .to_owned(),
        ),
        // The sound goes on, only with normal priority.
        ErrorKind::RealtimeDenied => {}
        _ => shared.fail(e.to_string()),
    }
}

/// -100 dB. A working microphone always has some noise, even in a quiet room.
const SILENCE: f32 = 1e-5;
/// 5 seconds: some microphones cut out short pauses by themselves.
const SILENT_FRAMES: u32 = 500;

/// Lives in the microphone thread: collects frames, processes them, passes them on.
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
            // A full queue means the output is stuck. It counts the glitch itself when it wakes up.
            let _ = sink.push_partial_slice(&self.frame);
        }

        let peak = |f: &[f32]| f.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        let loudest = peak(&before);
        self.shared.peak_in.peak(loudest);
        // Only this thread writes the counter.
        let silent = match loudest < SILENCE {
            true => self.shared.silent.load(Relaxed).saturating_add(1),
            false => 0,
        };
        self.shared.silent.store(silent, Relaxed);
        self.shared.peak_out.peak(peak(&self.frame));
        let spent = started.elapsed();
        self.shared.slowest_ms.worst(ms(spent));
        self.shared
            .load
            .smooth(spent.as_secs_f32() * SAMPLE_RATE as f32 / FRAME as f32);
    }
}

fn open_input(device: &Device, mut worker: Worker, shared: &Arc<Shared>) -> Result<cpal::Stream> {
    let supported = device.default_input_config()?;
    let mut config = supported.config();
    // By default Windows keeps only about 20 ms, and sound is lost if this thread wakes up late.
    // A portion still comes every 10 ms, so 100 ms of room adds no latency.
    config.buffer_size = BufferSize::Fixed(config.sample_rate / 10);
    let channels = usize::from(config.channels);
    let step = config.sample_rate as f32 / SAMPLE_RATE as f32;
    let mut resampler = Resampler::default();
    let mut last: Option<Instant> = None;
    Ok(device.build_input_stream(
        config,
        move |data: &[f32], info: &cpal::InputCallbackInfo| {
            let now = Instant::now();
            if let Some(last) = last.replace(now) {
                worker.shared.pause_ms.worst(ms(now - last));
            }
            let t = info.timestamp();
            worker
                .shared
                .input_ms
                .smooth(ms(t.callback.saturating_duration_since(t.capture)));
            // How much sound already waited while a whole frame was collected.
            worker
                .shared
                .frame_ms
                .smooth(worker.filled as f32 / SAMPLE_RATE as f32 * 1000.0);
            for samples in data.chunks_exact(channels) {
                let mono = samples.iter().sum::<f32>() / channels as f32;
                resampler.push(mono, step, |x| worker.push(x));
            }
        },
        on_error(Side::Microphone, shared),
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

/// Spreads the sound from the queue over the output channels.
struct Feed {
    player: Player,
    channels: usize,
    shared: Arc<Shared>,
    mic_gaps: u32,
    last: Option<Instant>,
}

impl Feed {
    fn fill(&mut self, data: &mut [f32], output_ms: f32) {
        let (player, shared) = (&mut self.player, &self.shared);
        let now = Instant::now();
        if let Some(last) = self.last.replace(now) {
            shared.output_pause_ms.worst(ms(now - last));
        }
        shared.output_ms.smooth(output_ms);
        let gaps = shared.mic_gaps.load(Relaxed);
        if gaps != self.mic_gaps {
            self.mic_gaps = gaps;
            player.microphone_lost_sound();
        }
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
        mic_gaps: 0,
        last: None,
    };
    let id = device.id()?.to_string();
    // Discord adds everything that programs play to a screen share, even what goes to the cable, and
    // friends hear the voice twice. Real speakers and headphones must stay open for other programs.
    let own = info(device).is_some_and(|d| d.name.contains("VB-Audio"));
    if let Ok(fast) = FastOutput::open(&id, config.sample_rate, channels, own) {
        return Ok((Output::Fast(fast, Some(feed)), tx));
    }
    let stream = device.build_output_stream(
        config,
        move |data: &mut [f32], info: &cpal::OutputCallbackInfo| {
            let t = info.timestamp();
            feed.fill(data, ms(t.playback.saturating_duration_since(t.callback)));
        },
        on_error(Side::Output, shared),
        None,
    )?;
    Ok((Output::Normal(stream), tx))
}

fn ms(d: Duration) -> f32 {
    d.as_secs_f32() * 1000.0
}

/// How much the reserve grows after each glitch, and its limit.
const GROW: f32 = 0.002 * SAMPLE_RATE as f32;
const MAX_RESERVE: f32 = 0.025 * SAMPLE_RATE as f32;

/// The extra reserve shrinks if it was not needed for this long. The time doubles, up to the limit,
/// when the queue runs dry again after that: rare delays need the reserve too.
const CALM: f32 = 60.0 * SAMPLE_RATE as f32;
const MAX_CALM: f32 = 16.0 * CALM;
/// The queue runs dry within this time after the microphone lost sound: a reserve cannot help here.
const GAP_ECHO: f32 = SAMPLE_RATE as f32;

/// Extra reserve for normal outputs that take 10 ms portions.
const SLIP: f32 = 0.007 * SAMPLE_RATE as f32;

/// Plays sound from the queue and keeps the queue length near the target. The microphone and the
/// output clocks differ a little: without correction the queue would run dry or grow in an hour.
struct Player {
    queue: Consumer<f32>,
    resampler: Resampler,
    base_step: f32,
    step: f32,
    /// What the person chose. `reserve` never falls below it.
    base: f32,
    reserve: f32,
    target: f32,
    average: f32,
    playing: bool,
    /// The queue ran dry, and the reserve has not reacted yet.
    dry: bool,
    /// Time since the microphone lost sound, in samples.
    since_gap: f32,
    /// The shortest queue after a portion, for the last `watched` samples of `calm`.
    low: f32,
    watched: f32,
    calm: f32,
    shrunk: bool,
    glitches: u32,
}

impl Player {
    fn new(queue: Consumer<f32>, buffer_ms: f32, base_step: f32) -> Self {
        let base = buffer_ms.max(0.0) / 1000.0 * SAMPLE_RATE as f32;
        Self {
            queue,
            resampler: Resampler::default(),
            base_step,
            step: base_step,
            base,
            reserve: base,
            target: 0.0,
            average: 0.0,
            playing: false,
            dry: false,
            since_gap: f32::INFINITY,
            low: f32::INFINITY,
            watched: 0.0,
            calm: CALM,
            shrunk: false,
            glitches: 0,
        }
    }

    fn microphone_lost_sound(&mut self) {
        self.since_gap = 0.0;
    }

    /// The queue ran dry: keep a larger reserve, if a reserve can help.
    fn grow(&mut self) {
        self.forget();
        if self.since_gap <= GAP_ECHO {
            return;
        }
        self.reserve = (self.reserve + GROW).min(self.reserve.max(MAX_RESERVE));
        if std::mem::take(&mut self.shrunk) {
            self.calm = (self.calm * 2.0).min(MAX_CALM);
        }
    }

    /// Gives back half of the extra reserve that nobody used. `left`: the queue after a portion.
    fn shrink(&mut self, left: f32, need: f32) {
        self.low = self.low.min(left);
        self.watched += need;
        if self.watched < self.calm {
            return;
        }
        let extra = (self.low - GROW).min(self.reserve - self.base);
        if extra > 0.0 {
            // The last bit goes at once, or it would take forever.
            self.reserve -= if extra > GROW { extra / 2.0 } else { extra };
            self.shrunk = true;
        }
        self.forget();
    }

    fn forget(&mut self) {
        self.low = f32::INFINITY;
        self.watched = 0.0;
    }

    /// Called before each portion of `frames` output samples.
    fn begin(&mut self, frames: usize) {
        let need = frames as f32 * self.base_step;
        let fill = self.queue.slots() as f32;
        self.since_gap += need;
        // Wait for new sound: only then we know if the microphone lost something before it.
        if self.dry && fill > 0.0 {
            self.dry = false;
            self.grow();
        }
        // Sound arrives in frames and leaves in portions of `need`. Aim for the average length at
        // which exactly the reserve is left before a new frame arrives.
        // If a portion is almost as long as a frame, then with different clocks a frame is late by
        // a whole portion every few seconds, and we need extra reserve.
        let slip = if need > 0.8 * FRAME as f32 { SLIP } else { 0.0 };
        self.target = need.max((need + FRAME as f32) / 2.0) + self.reserve + slip;
        let full = need.max(FRAME as f32) + self.reserve + slip;

        if !self.playing {
            if fill < full {
                return;
            }
            self.playing = true;
            self.skip(fill - full);
            self.average = self.target;
        } else if fill > self.target * 2.0 + 4.0 * FRAME as f32 {
            // The output hung for long: one click is better than a permanent delay.
            self.skip(fill - full);
            self.average = self.target;
            self.glitches += 1;
        } else {
            self.shrink(fill - need, need);
        }
        // About one second, whatever the portion size.
        let blend = 0.01 * need / FRAME as f32;
        self.average += (self.queue.slots() as f32 - self.average) * blend;
        // Up to 0.5% of speed: nobody hears it, and it covers any clock difference.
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
            self.dry = true;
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
            assert_eq!(devices.output(Some("Наушники")).unwrap().name, "Наушники");
            assert_eq!(devices.output(Some("old cable")).unwrap().name, name);
            assert!(devices.cable_is_default());
            let back = |chosen, used| devices.output_is_back(chosen, used);
            assert!(back(Some("Наушники"), Some(name)));
            assert!(!back(Some("Наушники"), Some("Наушники")));
            assert!(!back(Some("old cable"), Some(name)) && !back(None, Some(name)));
        }
        // The microphone is not here yet: the cable must not replace it.
        let devices = Devices {
            inputs: list(&[cable]),
            outputs: vec![],
            default_input: Some(cable.into()),
            default_output: None,
        };
        assert_eq!(devices.auto_input(), None);
        assert_eq!(devices.output(Some("old cable")), None);
        assert!(!devices.cable_is_default());
    }

    /// Returns (glitches, average queue length in ms) for `minutes` minutes.
    /// `portion`: how many samples the output takes at once.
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
                        assert_eq!(glitches, 0, "clocks {error}, {rate} Hz by {portion}");
                        // Half a frame and half a portion plus the reserve, with room for the correction.
                        let slip = if portion > 400 { 7.0 } else { 0.0 };
                        let ideal =
                            slip + 8.0 + (480.0 + portion as f32 * 48_000.0 / rate as f32) / 96.0;
                        assert!((queue_ms - ideal).abs() < 5.0, "queue {queue_ms:.1} ms");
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
            // At step 100 the microphone is silent for 200 ms, at step 200 the output hangs for 300 ms.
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
            "the reserve grows after a glitch"
        );
        assert!(player.playing);
        assert!(player.average / 48.0 < 35.0);
    }

    /// Plays `seconds` of sound in portions of 128 samples. `late` gets the number of the frame
    /// and says how many frames the microphone thread is late, and if they are lost.
    fn play(
        player: &mut Player,
        tx: &mut Producer<f32>,
        seconds: usize,
        late: impl Fn(usize) -> Late,
    ) {
        let (mut waiting, mut hold, mut due) = (0, 0, 0);
        for i in 0..seconds * 100 {
            match late(i) {
                Late::No => {}
                Late::By(frames) => hold = frames,
                Late::Lost(frames) => {
                    // The next portion comes with a mark from Windows.
                    due += frames * FRAME;
                    player.microphone_lost_sound();
                }
            }
            waiting += 1;
            if hold > 0 {
                hold -= 1;
            } else {
                for _ in 0..std::mem::take(&mut waiting) {
                    let _ = tx.push_partial_slice(&[0.1; FRAME]);
                }
            }
            due += FRAME;
            while due >= 128 {
                due -= 128;
                player.begin(128);
                (0..128).for_each(|_| _ = player.next());
            }
        }
    }

    enum Late {
        No,
        By(usize),
        Lost(usize),
    }

    fn extra_ms(player: &Player) -> f32 {
        (player.reserve - player.base) / 48.0
    }

    #[test]
    fn unused_reserve_goes_away() {
        let (mut tx, rx) = RingBuffer::new(SAMPLE_RATE as usize);
        let mut player = Player::new(rx, 3.0, 1.0);
        play(&mut player, &mut tx, 30, |i| match i % 100 {
            50 => Late::By(2),
            _ => Late::No,
        });
        let (before, glitches) = (extra_ms(&player), player.glitches);
        assert!(before > 10.0, "delays need a reserve, now {before} ms");
        play(&mut player, &mut tx, 900, |_| Late::No);
        assert!(extra_ms(&player) < 0.1, "left {} ms", extra_ms(&player));
        assert_eq!(player.glitches, glitches, "shrinking must not be heard");
        assert!(player.average / 48.0 < 12.0, "{}", player.average / 48.0);
    }

    #[test]
    fn needed_reserve_stays() {
        let (mut tx, rx) = RingBuffer::new(SAMPLE_RATE as usize);
        let mut player = Player::new(rx, 3.0, 1.0);
        // A delay once in five minutes: the reserve must learn to wait for the next one.
        let rare = |i: usize| match i % 30_000 {
            50 => Late::By(1),
            _ => Late::No,
        };
        play(&mut player, &mut tx, 3 * 3600, rare);
        let glitches = player.glitches;
        play(&mut player, &mut tx, 3 * 3600, rare);
        assert!(
            player.glitches - glitches <= 4,
            "{}",
            player.glitches - glitches
        );
    }

    #[test]
    fn sound_lost_by_microphone_does_not_grow_reserve() {
        let (mut tx, rx) = RingBuffer::new(SAMPLE_RATE as usize);
        let mut player = Player::new(rx, 3.0, 1.0);
        play(&mut player, &mut tx, 60, |i| match i % 300 {
            299 => Late::Lost(3),
            _ => Late::No,
        });
        assert!(player.glitches >= 19);
        assert_eq!(extra_ms(&player), 0.0);
    }
}
