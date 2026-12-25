//! Output with a short Windows period. cpal can only do the normal 10 ms and keeps the buffer full,
//! which is ~40 ms of latency. VB-CABLE allows a period from 2.7 ms, but we must ask for it directly.

use crate::lang::tr;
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
                AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_DEVICE_INVALIDATED,
                AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, IAudioClient3,
                IAudioClock, IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator,
                WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0,
            },
            KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE},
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

/// The period we ask for, in seconds. The device may only give a longer one.
const PERIOD: f32 = 0.0027;
/// The period when the output is only ours, in seconds. There are two such buffers.
const OWN_PERIOD: f32 = 0.005;
/// 24-bit sound without padding: the only precise format of VB-CABLE in this mode.
const BYTES: usize = 3;

/// Fills a portion of sound. The second argument: in how many ms it will play.
pub type Fill = Box<dyn FnMut(&mut [f32], f32) + Send>;
pub type Failed = Box<dyn FnOnce(String) + Send>;

/// Works while it exists.
pub struct FastOutput {
    start: Option<Sender<(Fill, Failed)>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FastOutput {
    /// An error means that the device cannot do this: use the normal output then.
    /// `own`: try to take the device only for us. Other programs cannot play to it then, and
    /// programs that record the sound of the computer do not hear us.
    pub fn open(id: &str, sample_rate: u32, channels: usize, own: bool) -> Result<Self> {
        let id = id.strip_prefix("wasapi:").unwrap_or(id).to_owned();
        let stop = Arc::new(AtomicBool::new(false));
        let (start, started) = channel();
        let (report, ready) = channel();
        let flag = stop.clone();
        // Windows objects live and die in one thread.
        let thread =
            std::thread::spawn(
                move || match Client::open(&id, sample_rate, channels, own) {
                    Ok(client) => {
                        let _ = report.send(Ok(()));
                        client.serve(&started, &flag);
                    }
                    Err(e) => _ = report.send(Err(e)),
                },
            );
        ready.recv().context("the output thread did not start")??;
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
    /// The latency of Windows itself after the buffer.
    system_ms: f32,
    /// Nobody else can play to this device. Windows wants a whole buffer every time then.
    own: bool,
}

impl Client {
    fn open(id: &str, sample_rate: u32, channels: usize, own: bool) -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = devices.GetDevice(&HSTRING::from(id))?;
            // The device is busy, or the person forbade this mode in Windows: share it then.
            if own
                && let Ok(client) = device.Activate(CLSCTX_ALL, None)
                && let Ok(ready) = Self::init_own(client, sample_rate, channels)
            {
                return Ok(ready);
            }
            let client: IAudioClient3 = device.Activate(CLSCTX_ALL, None)?;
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
                "unsupported output format"
            );
            let (mut normal, mut step, mut min, mut max) = (0, 0, 0, 0);
            client.GetSharedModeEnginePeriod(format, &mut normal, &mut step, &mut min, &mut max)?;
            let wanted = (PERIOD * sample_rate as f32) as u32;
            let period = wanted.next_multiple_of(step.max(1)).max(min);
            ensure!(period < normal, "short period is not supported");
            client.InitializeSharedAudioStream(
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                period,
                format,
                None,
            )?;
            let mut ready = Self::ready(client, sample_rate, channels, false)?;
            // There is no point in keeping more than two periods in the buffer.
            ready.size = ready.size.min(period * 2);
            Ok(ready)
        }
    }

    unsafe fn init_own(client: IAudioClient3, sample_rate: u32, channels: usize) -> Result<Self> {
        unsafe {
            let frame = channels * BYTES;
            let format = WAVEFORMATEXTENSIBLE {
                Format: WAVEFORMATEX {
                    wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
                    nChannels: channels as u16,
                    nSamplesPerSec: sample_rate,
                    nAvgBytesPerSec: sample_rate * frame as u32,
                    nBlockAlign: frame as u16,
                    wBitsPerSample: 8 * BYTES as u16,
                    cbSize: (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16,
                },
                Samples: WAVEFORMATEXTENSIBLE_0 {
                    wValidBitsPerSample: 8 * BYTES as u16,
                },
                dwChannelMask: (1 << channels) - 1,
                SubFormat: KSDATAFORMAT_SUBTYPE_PCM,
            };
            let mut min = 0;
            client.GetDevicePeriod(None, Some(&mut min))?;
            // Windows counts time here in steps of 100 ns.
            let period = min.max((OWN_PERIOD * 1e7) as i64);
            client.Initialize(
                AUDCLNT_SHAREMODE_EXCLUSIVE,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                period,
                period,
                (&raw const format).cast(),
                None,
            )?;
            Self::ready(client, sample_rate, channels, true)
        }
    }

    unsafe fn ready(
        client: IAudioClient3,
        sample_rate: u32,
        channels: usize,
        own: bool,
    ) -> Result<Self> {
        unsafe {
            let ready = Self {
                render: client.GetService()?,
                clock: client.GetService()?,
                size: client.GetBufferSize()?,
                system_ms: client.GetStreamLatency()? as f32 / 10_000.0,
                event: CreateEventW(None, false, false, None)?,
                client,
                channels,
                sample_rate,
                own,
            };
            ready.client.SetEventHandle(ready.event)?;
            Ok(ready)
        }
    }

    fn serve(self, started: &Receiver<(Fill, Failed)>, stop: &AtomicBool) {
        let Ok((mut fill, failed)) = started.recv() else {
            return; // no longer needed
        };
        unsafe {
            // It failed: the sound goes on, only with normal priority.
            let _ = AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut 0);
        }
        if let Err(e) = self.run(&mut fill, stop) {
            let code = e.downcast_ref::<windows::core::Error>().map(|e| e.code());
            failed(match code {
                Some(AUDCLNT_E_DEVICE_INVALIDATED) => tr!("the output disconnected").to_owned(),
                _ => format!("{e:#}"),
            });
        }
    }

    fn run(&self, fill: &mut Fill, stop: &AtomicBool) -> Result<()> {
        unsafe {
            let frequency = self.clock.GetFrequency()? as f64;
            let mut written = 0u64;
            let mut sound = vec![0.0; self.size as usize * self.channels];
            if self.own {
                // The first buffer must be there before the start.
                self.render.GetBuffer(self.size)?;
                self.render
                    .ReleaseBuffer(self.size, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
                written += u64::from(self.size);
            }
            self.client.Start()?;
            while !stop.load(Relaxed) {
                if WaitForSingleObject(self.event, 1000) != WAIT_OBJECT_0 {
                    return Err(anyhow!(tr!("the output does not respond")));
                }
                let free = match self.own {
                    true => self.size,
                    false => self.size.saturating_sub(self.client.GetCurrentPadding()?),
                };
                if free == 0 {
                    continue;
                }
                let mut position = 0;
                self.clock.GetPosition(&mut position, None)?;
                let ahead =
                    written as f64 / f64::from(self.sample_rate) - position as f64 / frequency;
                let sound = &mut sound[..free as usize * self.channels];
                fill(sound, ahead.max(0.0) as f32 * 1000.0 + self.system_ms);
                let data = self.render.GetBuffer(free)?;
                if self.own {
                    let data = std::slice::from_raw_parts_mut(data, sound.len() * BYTES);
                    for (bytes, x) in data.as_chunks_mut().0.iter_mut().zip(sound) {
                        *bytes = to_24_bits(*x);
                    }
                } else {
                    data.cast::<f32>()
                        .copy_from_nonoverlapping(sound.as_ptr(), sound.len());
                }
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

fn to_24_bits(x: f32) -> [u8; BYTES] {
    const MAX: f32 = 8_388_607.0;
    let [a, b, c, _] = ((x * MAX).round().clamp(-MAX, MAX) as i32).to_le_bytes();
    [a, b, c]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_24_bits() {
        let back = |x| {
            let [a, b, c] = to_24_bits(x);
            i32::from_le_bytes([0, a, b, c]) >> 8
        };
        assert_eq!(back(0.0), 0);
        assert_eq!(back(1.0), 8_388_607);
        assert_eq!(back(-1.0), -8_388_607);
        assert_eq!(back(2.0), 8_388_607, "loud sound must not wrap around");
        assert_eq!(back(-0.5), -4_194_304);
        assert_eq!(back(f32::NAN), 0);
    }
}
