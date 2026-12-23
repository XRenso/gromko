//! Выход с коротким периодом Windows. cpal умеет только обычные 10 мс и держит буфер полным,
//! это ~40 мс задержки. VB-CABLE разрешает период от 2,7 мс, но просить его надо напрямую.

use anyhow::{Context, Result, anyhow, ensure};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
        Media::{
            Audio::{
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK, IAudioClient3, IAudioClock, IAudioRenderClient,
                IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
            },
            KernelStreaming::WAVE_FORMAT_EXTENSIBLE,
            Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT},
        },
        System::{
            Com::{
                CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
            },
            Threading::{AvSetMmThreadCharacteristicsW, CreateEventW, WaitForSingleObject},
        },
    },
    core::{HSTRING, w},
};

/// Какой период просим, в секундах. Устройство может дать только больше.
const PERIOD: f32 = 0.0027;

/// Заполняет порцию звука. Второй аргумент: через сколько мс она прозвучит.
pub type Fill = Box<dyn FnMut(&mut [f32], f32) + Send>;
pub type Failed = Box<dyn FnOnce(String) + Send>;

/// Работает, пока существует.
pub struct FastOutput {
    start: Option<Sender<(Fill, Failed)>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FastOutput {
    /// Ошибка значит, что устройство так не умеет: тогда нужен обычный выход.
    pub fn open(id: &str, sample_rate: u32, channels: usize) -> Result<Self> {
        let id = id.strip_prefix("wasapi:").unwrap_or(id).to_owned();
        let stop = Arc::new(AtomicBool::new(false));
        let (start, started) = channel();
        let (report, ready) = channel();
        let flag = stop.clone();
        // Объекты Windows живут и умирают в одном потоке.
        let thread = std::thread::spawn(move || match Client::open(&id, sample_rate, channels) {
            Ok(client) => {
                let _ = report.send(Ok(()));
                client.serve(&started, &flag);
            }
            Err(e) => _ = report.send(Err(e)),
        });
        ready.recv().context("поток выхода не запустился")??;
        Ok(Self {
            start: Some(start),
            stop,
            thread: Some(thread),
        })
    }

    pub fn play(&self, fill: Fill, failed: Failed) {
        if let Some(start) = &self.start {
            let _ = start.send((fill, failed));
        }
    }
}

impl Drop for FastOutput {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        self.start = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Client {
    client: IAudioClient3,
    render: IAudioRenderClient,
    clock: IAudioClock,
    event: HANDLE,
    channels: usize,
    sample_rate: u32,
    size: u32,
    /// Задержка самой Windows после буфера.
    system_ms: f32,
}

impl Client {
    fn open(id: &str, sample_rate: u32, channels: usize) -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let client: IAudioClient3 = devices
                .GetDevice(&HSTRING::from(id))?
                .Activate(CLSCTX_ALL, None)?;
            let format = client.GetMixFormat()?;
            let opened = Self::init(client, format, sample_rate, channels);
            CoTaskMemFree(Some(format.cast()));
            opened
        }
    }

    unsafe fn init(
        client: IAudioClient3,
        format: *const WAVEFORMATEX,
        sample_rate: u32,
        channels: usize,
    ) -> Result<Self> {
        unsafe {
            let f = *format;
            ensure!(
                is_float(format)
                    && f.nSamplesPerSec == sample_rate
                    && usize::from(f.nChannels) == channels,
                "неподходящий формат выхода"
            );
            let (mut normal, mut step, mut min, mut max) = (0, 0, 0, 0);
            client.GetSharedModeEnginePeriod(format, &mut normal, &mut step, &mut min, &mut max)?;
            let wanted = (PERIOD * sample_rate as f32) as u32;
            let period = wanted.next_multiple_of(step.max(1)).max(min);
            ensure!(period < normal, "короткий период не поддерживается");
            client.InitializeSharedAudioStream(
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                period,
                format,
                None,
            )?;
            let event = CreateEventW(None, false, false, None)?;
            let mut ready = Self {
                render: client.GetService()?,
                clock: client.GetService()?,
                size: client.GetBufferSize()?,
                system_ms: client.GetStreamLatency()? as f32 / 10_000.0,
                client,
                event,
                channels,
                sample_rate,
            };
            ready.client.SetEventHandle(event)?;
            // Больше двух периодов в буфере держать незачем.
            ready.size = ready.size.min(period * 2);
            Ok(ready)
        }
    }

    fn serve(self, started: &Receiver<(Fill, Failed)>, stop: &AtomicBool) {
        let Ok((mut fill, failed)) = started.recv() else {
            return; // передумали
        };
        unsafe {
            // Не вышло: звук идёт дальше, просто с обычным приоритетом.
            let _ = AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut 0);
        }
        if let Err(e) = self.run(&mut fill, stop) {
            failed(format!("{e:#}"));
        }
    }

    fn run(&self, fill: &mut Fill, stop: &AtomicBool) -> Result<()> {
        unsafe {
            let frequency = self.clock.GetFrequency()? as f64;
            let mut written = 0u64;
            self.client.Start()?;
            while !stop.load(Relaxed) {
                if WaitForSingleObject(self.event, 1000) != WAIT_OBJECT_0 {
                    return Err(anyhow!("выход не отвечает"));
                }
                let free = self.size.saturating_sub(self.client.GetCurrentPadding()?);
                if free == 0 {
                    continue;
                }
                let mut position = 0;
                self.clock.GetPosition(&mut position, None)?;
                let ahead =
                    written as f64 / f64::from(self.sample_rate) - position as f64 / frequency;
                let data = self.render.GetBuffer(free)?;
                let data = std::slice::from_raw_parts_mut(
                    data.cast::<f32>(),
                    free as usize * self.channels,
                );
                fill(data, ahead.max(0.0) as f32 * 1000.0 + self.system_ms);
                self.render.ReleaseBuffer(free, 0)?;
                written += u64::from(free);
            }
            self.client.Stop()?;
        }
        Ok(())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.event);
        }
    }
}

unsafe fn is_float(format: *const WAVEFORMATEX) -> bool {
    unsafe {
        let tag = u32::from((*format).wFormatTag);
        if tag == WAVE_FORMAT_EXTENSIBLE {
            let sub = (*format.cast::<WAVEFORMATEXTENSIBLE>()).SubFormat;
            return sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
        }
        tag == WAVE_FORMAT_IEEE_FLOAT && (*format).wBitsPerSample == 32
    }
}
