//! Our own microphone `Gromko` in PipeWire: no driver and no cable.
//!
//! It appears with the first sound and stays until the program exits, silent while the sound is
//! off. If it came and went, other programs would jump to the real, noisy microphone.

use crate::{dsp::SAMPLE_RATE, engine::OWN_MIC, lang::tr};
use anyhow::{Context, Result, anyhow, ensure};
use pipewire::{
    channel::{Receiver, Sender, channel},
    context::ContextRc,
    core::PW_ID_CORE,
    main_loop::MainLoopRc,
    properties::properties,
    spa::{
        param::{
            ParamType,
            audio::{AudioFormat, AudioInfoRaw},
        },
        pod::{Object, Pod, Value, serialize::PodSerializer},
        utils::{Direction, SpaTypes},
    },
    stream::{StreamFlags, StreamRc, StreamState},
};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
        mpsc,
    },
    time::Duration,
};

/// The name of our microphone inside PipeWire.
pub const NODE: &str = "gromko";
/// The sound portion we ask for: 256 samples are 5 ms.
pub const PORTION: u32 = 256;

/// Fills a portion of sound. The second argument: in how many ms it will play.
pub type Fill = Box<dyn FnMut(&mut [f32], f32) + Send>;
pub type Failed = Box<dyn FnOnce(String) + Send>;

struct Source {
    id: u64,
    fill: Fill,
    failed: Failed,
}

enum Message {
    Play(Source),
    Silence(u64),
}

/// The microphone thread, if it runs.
static MIC: Mutex<Option<Sender<Message>>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(0);

/// Works while it exists.
pub struct FastOutput(u64);

impl FastOutput {
    /// An error means that this is not our microphone: use the normal output then.
    pub fn open(id: &str, sample_rate: u32, channels: usize) -> Result<Self> {
        ensure!(
            id == OWN_MIC && sample_rate == SAMPLE_RATE && channels == 1,
            "not our microphone"
        );
        let mut mic = MIC.lock().unwrap_or_else(|e| e.into_inner());
        if mic.is_none() {
            let (to_mic, messages) = channel();
            let (report, ready) = mpsc::channel();
            std::thread::Builder::new()
                .name("gromko-mic".to_owned())
                .spawn(move || run(messages, &report))?;
            ready
                .recv_timeout(Duration::from_secs(5))
                .context(tr!("PipeWire does not answer"))??;
            *mic = Some(to_mic);
        }
        Ok(Self(NEXT.fetch_add(1, Relaxed)))
    }

    pub fn play(&self, fill: Fill, failed: Failed) {
        send(Message::Play(Source {
            id: self.0,
            fill,
            failed,
        }));
    }
}

impl Drop for FastOutput {
    fn drop(&mut self) {
        send(Message::Silence(self.0));
    }
}

fn send(message: Message) {
    let mic = MIC.lock().unwrap_or_else(|e| e.into_inner());
    let lost = match &*mic {
        Some(mic) => mic.send(message).err(),
        None => Some(message),
    };
    drop(mic);
    if let Some(Message::Play(source)) = lost {
        (source.failed)(tr!("the output does not respond").to_owned());
    }
}

fn run(messages: Receiver<Message>, report: &mpsc::Sender<Result<()>>) {
    let source = Rc::new(RefCell::new(None));
    let result = serve(messages, &source, report);
    // PipeWire closed. The next `open` makes the microphone again.
    *MIC.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let reason = match result {
        Ok(()) => tr!("the output does not respond").to_owned(),
        Err(e) => {
            let text = format!("{e:#}");
            let _ = report.send(Err(e));
            text
        }
    };
    if let Some(Source { failed, .. }) = source.take() {
        failed(reason);
    }
}

/// Returns when PipeWire closes. All callbacks run in this thread.
fn serve(
    messages: Receiver<Message>,
    source: &Rc<RefCell<Option<Source>>>,
    report: &mpsc::Sender<Result<()>>,
) -> Result<()> {
    pipewire::init();
    let main_loop = MainLoopRc::new(None)?;
    let context = ContextRc::new(&main_loop, None)?;
    let core = context.connect_rc(None)?;
    let _errors = {
        let main_loop = main_loop.clone();
        core.add_listener_local()
            .error(move |id, _, _, _| {
                if id == PW_ID_CORE {
                    main_loop.quit();
                }
            })
            .register()
    };

    let stream = StreamRc::new(
        core.clone(),
        "Gromko",
        properties! {
            "media.type" => "Audio",
            "media.class" => "Audio/Source",
            "media.role" => "Communication",
            "node.name" => NODE,
            "node.description" => "Gromko",
            "node.virtual" => "true",
            "node.latency" => format!("{PORTION}/{SAMPLE_RATE}"),
            "device.icon-name" => "audio-input-microphone",
            // The real microphone must stay the default one until the person chooses.
            "priority.session" => "100",
            "priority.driver" => "100",
        },
    )?;
    let _sound = {
        let (source, main_loop) = (source.clone(), main_loop.clone());
        let mut hurried = false;
        stream
            .add_local_listener_with_user_data(())
            .state_changed(move |_, (), _, state| {
                if let StreamState::Error(_) | StreamState::Unconnected = state {
                    main_loop.quit();
                }
            })
            .process(move |stream, ()| {
                if !std::mem::replace(&mut hurried, true) {
                    // It failed: the sound goes on, only with normal priority.
                    let _ = audio_thread_priority::promote_current_thread_to_real_time(
                        PORTION,
                        SAMPLE_RATE,
                    );
                }
                let Some(mut buffer) = stream.dequeue_buffer() else {
                    return;
                };
                let asked = buffer.requested() as usize;
                let Some(data) = buffer.datas_mut().first_mut() else {
                    return;
                };
                let Some(bytes) = data.data() else { return };
                // PipeWire aligns its buffers, so nothing is left before and after the samples.
                let (_, samples, _) = unsafe { bytes.align_to_mut::<f32>() };
                let count = match asked {
                    0 => samples.len(),
                    asked => asked.min(samples.len()),
                };
                let samples = &mut samples[..count];
                match &mut *source.borrow_mut() {
                    Some(source) => {
                        (source.fill)(samples, count as f32 * 1000.0 / SAMPLE_RATE as f32);
                    }
                    None => samples.fill(0.0),
                }
                let chunk = data.chunk_mut();
                *chunk.offset_mut() = 0;
                *chunk.stride_mut() = 4;
                *chunk.size_mut() = (count * 4) as u32;
            })
            .register()?
    };
    let _messages = {
        let source = source.clone();
        messages.attach(main_loop.loop_(), move |message| {
            let mut source = source.borrow_mut();
            match message {
                Message::Play(new) => *source = Some(new),
                Message::Silence(id) => _ = source.take_if(|s| s.id == id),
            }
        })
    };

    let mut format = AudioInfoRaw::new();
    format.set_format(AudioFormat::F32LE);
    format.set_rate(SAMPLE_RATE);
    format.set_channels(1);
    let mut position = format.position();
    position[0] = pipewire::spa::sys::SPA_AUDIO_CHANNEL_MONO;
    format.set_position(position);
    let format = Value::Object(Object {
        type_: SpaTypes::ObjectParamFormat.as_raw(),
        id: ParamType::EnumFormat.as_raw(),
        properties: format.into(),
    });
    let bytes = PodSerializer::serialize(std::io::Cursor::new(vec![]), &format)
        .map_err(|e| anyhow!("{e:?}"))?
        .0
        .into_inner();
    let format = Pod::from_bytes(&bytes).context("bad sound format")?;
    stream.connect(
        Direction::Output,
        None,
        StreamFlags::MAP_BUFFERS,
        &mut [format],
    )?;
    let _ = report.send(Ok(()));
    main_loop.run();
    Ok(())
}
