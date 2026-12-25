//! Program state: settings, sound, calibration. Lives in the main process, knows nothing about the window.

use crate::{
    autostart, calibrate,
    capture::Capture,
    dsp::DspParams,
    engine::{DeviceInfo, Devices, Engine, EngineConfig},
    icon::Look,
    lang::{self, tr},
    log,
    protocol::{Calibration, Request, Snapshot},
    settings::Settings,
    update::{Stage, Updater},
};
use std::time::{Duration, Instant};

/// How often to retry after the sound stops.
const RETRY: Duration = Duration::from_secs(2);
/// How often to check if the chosen output is back, while the sound goes to the cable.
const RETURN: Duration = Duration::from_secs(10);
/// Right after Windows starts, the real microphone may show up late. Wait this long for it.
const SETTLE: Duration = Duration::from_secs(90);
/// Do not write the file on every slider move.
const SAVE_DELAY: Duration = Duration::from_millis(700);
/// Tell the person about lost sound after this time: a short break fixes itself.
const PATIENCE: Duration = Duration::from_secs(5);
/// How often glitches may go to the log. The times help to find what causes them.
const GLITCH_NOTE: Duration = Duration::from_secs(60);

/// Calibration progress.
enum Step {
    Speak(Capture),
    Over(Calibration),
}

pub struct App {
    settings: Settings,
    /// When to save the changed settings.
    save_at: Option<Instant>,
    /// The settings file could not be read. Keep it before we write our own.
    unreadable: bool,
    /// Number of the last edit from the window.
    seq: u64,
    /// Parameters that the audio thread already has.
    sent: DspParams,
    devices: Devices,
    engine: Option<Engine>,
    /// The user wants sound. If it stops, we try again.
    sound_on: bool,
    last_try: Option<Instant>,
    /// When working sound stopped by itself, if the person does not know it yet.
    lost: Option<Instant>,
    /// The glitches that are already in the log, and when we looked.
    noted: (Option<Instant>, u32, u32),
    /// The microphone we listen to now.
    input: Option<String>,
    /// The output we play to now. Not the chosen one if that is not connected.
    used_output: Option<String>,
    born: Instant,
    autostart: bool,
    monitor: bool,
    calibration: Option<Step>,
    updater: Updater,
    error: Option<String>,
}

impl App {
    pub fn new(start: bool) -> Self {
        lang::set(None); // an error in the settings must already be in the right language
        let mut error = None;
        let settings = Settings::load().unwrap_or_else(|e| {
            let text = format!("{e:#}");
            log::write(&text);
            error = Some(text);
            Settings::default()
        });
        lang::set(settings.language);
        let mut app = Self {
            sent: settings.dsp,
            settings,
            save_at: None,
            unreadable: error.is_some(),
            seq: 0,
            devices: Devices::default(),
            engine: None,
            sound_on: false,
            last_try: None,
            lost: None,
            noted: (None, 0, 0),
            input: None,
            used_output: None,
            born: Instant::now(),
            autostart: autostart::enabled(),
            monitor: false,
            calibration: None,
            updater: Updater::default(),
            error,
        };
        app.rescan();
        if start {
            app.toggle_sound();
        }
        app
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn sound_on(&self) -> bool {
        self.sound_on
    }

    /// How the slime in the tray looks.
    pub fn look(&self) -> Look {
        match &self.engine {
            _ if !self.sound_on => Look::Asleep,
            Some(e) if !e.has_output() => Look::Sick,
            Some(e) if e.stats().mic_silent => Look::Silent,
            Some(_) => Look::Awake,
            None => Look::Sick,
        }
    }

    /// What to read when the mouse points at the slime in the tray.
    pub fn tip(&self) -> String {
        let what = match self.look() {
            Look::Awake | Look::Asleep => return "Gromko".to_owned(),
            Look::Silent => tr!("The microphone is silent"),
            Look::Sick if self.engine.is_some() => tr!("The sound goes nowhere"),
            Look::Sick => self.error.as_deref().unwrap_or(tr!("No sound")),
        };
        // Windows has room for 127 characters.
        format!("Gromko: {what}").chars().take(120).collect()
    }

    /// Shows the error in the window and writes it to the log.
    pub fn report(&mut self, error: String) {
        log::write(&error);
        self.error = Some(error);
    }

    pub fn edit(&mut self, change: impl FnOnce(&mut Settings)) {
        let old = self.settings.clone();
        change(&mut self.settings);
        lang::set(self.settings.language);
        if self.settings == old {
            return;
        }
        self.save_at = Some(Instant::now() + SAVE_DELAY);
        let setup = |s: &Settings| {
            (
                s.input.clone(),
                s.output.clone(),
                s.buffer_ms,
                s.dsp.denoise.model,
            )
        };
        if self.sound_on && setup(&old) != setup(&self.settings) {
            self.start();
        } else if self.monitor && old.monitor != self.settings.monitor {
            self.set_monitor(true);
        }
    }

    /// The window opened: a good time to look for a new version.
    pub fn window_opened(&mut self) {
        self.updater.check(false);
    }

    /// Time to show the window how the update goes.
    pub fn update_news(&mut self) -> bool {
        self.updater.news()
    }

    /// Moves to the version that is already installed. `true`: this copy must exit.
    pub fn restart_if_updated(&mut self) -> bool {
        if self.updater.state().stage != Stage::Ready {
            return false;
        }
        self.save();
        // Another version may not understand these settings and may write its own.
        Settings::backup();
        let flags: &[&str] = if self.sound_on { &["--start"] } else { &[] };
        self.updater.restart(flags)
    }

    pub fn toggle_sound(&mut self) {
        self.sound_on = !self.sound_on;
        if self.sound_on {
            self.start();
        } else {
            self.stop();
            self.error = None;
            self.monitor = false;
        }
    }

    /// The window closed: without it nothing can turn "Hear myself" off.
    pub fn window_closed(&mut self) {
        self.set_monitor(false);
        self.calibration = None;
    }

    fn set_monitor(&mut self, on: bool) {
        let output = self.output();
        let device = self.settings.monitor.clone();
        let device = device.or(self.devices.auto_monitor().map(|d| d.id.clone()));
        let was = std::mem::replace(&mut self.monitor, false);
        let Some(engine) = &mut self.engine else {
            return;
        };
        if !on {
            if was {
                let _ = engine.set_monitor(None, 0.0);
            }
            return;
        }
        let result = match device {
            None => Err(anyhow::anyhow!(tr!("no headphones found"))),
            // The other people would hear the voice twice.
            Some(id) if Some(&id) == output.as_ref() => Err(anyhow::anyhow!(tr!(
                "choose other headphones in the settings"
            ))),
            Some(id) => engine.set_monitor(Some(&id), self.settings.buffer_ms),
        };
        match result {
            Ok(()) => self.monitor = true,
            Err(e) => self.report(tr!("Cannot play your voice: {}", format!("{e:#}"))),
        }
    }

    fn capture(&mut self) -> Option<Capture> {
        let (tx, capture) = Capture::new();
        self.engine.as_mut()?.capture(tx).then_some(capture)
    }

    /// Finishes the calibration when there is enough speech.
    fn calibrate(&mut self) {
        let Some(Step::Speak(capture)) = &mut self.calibration else {
            return;
        };
        if !capture.poll() {
            return;
        }
        let Some(Step::Speak(capture)) = self.calibration.take() else {
            return;
        };
        self.calibration = Some(Step::Over(match calibrate::tune(&capture.take()) {
            Ok(tuned) => {
                self.edit(|s| s.set_my_voice(tuned.voice));
                Calibration::Done(tuned.notes)
            }
            Err(e) => Calibration::Failed(format!("{e:#}")),
        }));
    }

    pub fn handle(&mut self, request: Request) {
        match request {
            Request::Poll => {}
            Request::Settings { seq, settings } => {
                self.seq = seq;
                self.edit(|s| *s = *settings);
            }
            Request::ToggleSound => self.toggle_sound(),
            Request::RescanDevices => self.rescan(),
            Request::Autostart(on) => {
                if let Err(e) = autostart::set(on) {
                    self.report(format!("{e:#}"));
                }
                self.autostart = autostart::enabled();
            }
            Request::Monitor(on) => self.set_monitor(on),
            Request::CheckUpdates => self.updater.check(true),
            Request::Install(version) => self.updater.install(&version),
            Request::Calibrate(false) => self.calibration = None,
            Request::Calibrate(true) => {
                // Your own voice in the headphones is confusing and gets into the microphone.
                self.set_monitor(false);
                self.calibration = self.capture().map(Step::Speak);
            }
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            seq: self.seq,
            focus: false,
            settings: self.settings.clone(),
            inputs: self.devices.inputs.clone(),
            outputs: self.devices.outputs.clone(),
            auto_input: self.devices.auto_input().map(|d| d.name.clone()),
            auto_output: self.devices.auto_output().map(|d| d.name.clone()),
            auto_monitor: self.devices.auto_monitor().map(|d| d.name.clone()),
            cable_is_default: self.devices.cable_is_default(),
            sound_on: self.sound_on,
            autostart: self.autostart,
            stats: self.engine.as_ref().map(Engine::stats),
            monitor: self.monitor,
            calibration: self.calibration.as_ref().map(|step| match step {
                Step::Speak(c) => Calibration::Speak(c.progress()),
                Step::Over(result) => result.clone(),
            }),
            updates: self.updater.state(),
            error: self.error.clone(),
        }
    }

    /// Everything that happens by itself. Called at least once a second.
    pub fn tick(&mut self) {
        if let Some(reason) = self.engine.as_ref().and_then(Engine::failure) {
            self.stop();
            self.report(tr!("The sound stopped: {}", reason));
            self.last_try = Some(Instant::now());
            self.lost = Some(Instant::now());
        }
        self.note_glitches();
        if self.sound_on
            && self.engine.is_none()
            && self.last_try.is_none_or(|t| t.elapsed() > RETRY)
        {
            self.rescan();
            self.start();
        }
        self.look_for_devices();
        if let Some(engine) = &mut self.engine
            && self.sent != self.settings.dsp
            && engine.set_params(self.settings.dsp)
        {
            self.sent = self.settings.dsp;
        }
        if let Some(reason) = self.engine.as_ref().and_then(Engine::monitor_failure) {
            self.set_monitor(false);
            self.report(tr!("The headphones disconnected: {}", reason));
        }
        self.calibrate();
        if self.save_at.is_some_and(|t| Instant::now() >= t) {
            self.save();
        }
    }

    /// Time to tell that nobody hears the person: the window is usually closed.
    /// `true` once for every loss. A late microphone right after login is not a loss.
    pub fn sound_lost(&mut self) -> bool {
        if self.engine.is_some() || !self.sound_on {
            self.lost = None;
        }
        self.lost.take_if(|t| t.elapsed() >= PATIENCE).is_some()
    }

    fn note_glitches(&mut self) {
        let Some(engine) = &self.engine else { return };
        let (when, glitches, mic_gaps) = self.noted;
        if when.is_some_and(|t| t.elapsed() < GLITCH_NOTE) {
            return;
        }
        let (s, worst) = (engine.stats(), engine.take_worst());
        if s.glitches > glitches {
            log::write(&format!(
                "Glitches: {} more, {} of them lost by the microphone, latency {:.0} ms, longest frame {:.0} ms, longest pause {:.0} ms, of the output {:.0} ms{}",
                s.glitches - glitches,
                s.mic_gaps.saturating_sub(mic_gaps),
                s.latency_ms.unwrap_or_default(),
                worst.frame_ms,
                worst.pause_ms,
                worst.output_pause_ms,
                if s.mic_silent {
                    ", the microphone is silent"
                } else {
                    ""
                }
            ));
        }
        self.noted = (Some(Instant::now()), s.glitches, s.mic_gaps);
    }

    /// There was no cable, or we took the wrong device: check if the right one is here now.
    fn look_for_devices(&mut self) {
        let Some(engine) = &self.engine else { return };
        let no_output = !engine.has_output();
        let settling = self.settings.input.is_none() && self.born.elapsed() < SETTLE;
        let chosen = self.settings.output.clone();
        let replaced = chosen.is_some() && chosen != self.used_output;
        let pause = if no_output || settling { RETRY } else { RETURN };
        if self.calibration.is_none()
            && (no_output || settling || replaced)
            && self.last_try.is_none_or(|t| t.elapsed() > pause)
        {
            self.last_try = Some(Instant::now());
            self.rescan();
            let better = settling
                && self
                    .devices
                    .auto_input()
                    .is_some_and(|d| Some(&d.id) != self.input.as_ref());
            let back = self
                .devices
                .output_is_back(chosen.as_deref(), self.used_output.as_deref());
            if better || back || (no_output && self.output().is_some()) {
                self.start();
            }
        }
    }

    /// Saves the settings if there is anything to save.
    pub fn save(&mut self) {
        if self.save_at.take().is_none() {
            return;
        }
        let kept = match self.unreadable {
            true => Settings::set_aside(),
            false => Ok(()),
        };
        self.unreadable &= kept.is_err();
        if let Err(e) = kept.and_then(|()| self.settings.save()) {
            self.report(format!("{e:#}"));
            self.save_at = Some(Instant::now() + RETRY);
        }
    }

    fn rescan(&mut self) {
        match Devices::scan() {
            Ok(devices) => self.devices = devices,
            Err(e) => self.report(tr!("Cannot read the device list: {}", format!("{e:#}"))),
        }
    }

    /// Where the sound goes: the id of the device.
    fn output(&self) -> Option<String> {
        let chosen = self.settings.output.as_deref();
        self.devices.output(chosen).map(|d| d.id.clone())
    }

    pub fn stop(&mut self) {
        if let Some(engine) = self.engine.take() {
            let s = engine.stats();
            log::write(&format!(
                "Sound off: {} glitches, {} of them lost by the microphone, {:.0}% of a core, latency {:.0} ms",
                s.glitches,
                s.mic_gaps,
                s.load * 100.0,
                s.latency_ms.unwrap_or_default()
            ));
        }
    }

    fn start(&mut self) {
        self.last_try = Some(Instant::now());
        self.stop(); // release the devices first
        let s = &self.settings;
        let input = s
            .input
            .clone()
            .or(self.devices.auto_input().map(|d| d.id.clone()));
        let output = self.output();
        self.input.clone_from(&input);
        self.used_output.clone_from(&output);
        let result = input
            .ok_or_else(|| anyhow::anyhow!(tr!("no microphone found")))
            .and_then(|input| {
                Engine::start(&EngineConfig {
                    input,
                    output,
                    buffer_ms: s.buffer_ms,
                    dsp: s.dsp,
                })
            });
        match result {
            Ok(engine) => {
                self.engine = Some(engine);
                self.noted = (None, 0, 0);
                self.sent = self.settings.dsp;
                let name = |devices: &[DeviceInfo], id: &Option<String>| {
                    let device = devices.iter().find(|d| Some(&d.id) == id.as_ref());
                    device.map_or("nothing".to_owned(), |d| d.name.clone())
                };
                log::write(&format!(
                    "Sound on: from {} to {}, {:?} denoiser, {} ms reserve",
                    name(&self.devices.inputs, &self.input),
                    name(&self.devices.outputs, &self.used_output),
                    self.settings.dsp.denoise.model,
                    self.settings.buffer_ms
                ));
                self.error = None;
                if self.monitor {
                    self.set_monitor(true);
                }
            }
            Err(e) => self.report(format!("{e:#}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lost_sound_is_told_once_and_not_at_once() {
        let mut app = App::new(false);
        app.sound_on = true;
        assert!(!app.sound_lost(), "a late microphone after login");

        app.lost = Some(Instant::now());
        assert!(!app.sound_lost(), "it may come back in a moment");
        app.lost = Instant::now().checked_sub(PATIENCE);
        assert!(app.sound_lost());
        assert!(!app.sound_lost(), "only once");

        app.lost = Instant::now().checked_sub(PATIENCE);
        app.sound_on = false;
        assert!(!app.sound_lost(), "the person turned it off");
    }

    #[test]
    fn slime_in_the_tray_shows_trouble() {
        let mut app = App::new(false);
        app.sound_on = false;
        assert_eq!((app.look(), app.tip()), (Look::Asleep, "Gromko".into()));
        app.sound_on = true;
        app.error = Some("the microphone disconnected".into());
        assert_eq!(app.look(), Look::Sick);
        assert!(app.tip().contains("the microphone disconnected"));
        app.error = Some("ж".repeat(500));
        assert!(app.tip().encode_utf16().count() < 128);
    }

    #[test]
    fn window_edits_are_acknowledged_and_saved_later() {
        let mut app = App::new(false);
        let mut settings = app.settings.clone();
        settings.dsp.denoise.strength = 0.123;
        app.handle(Request::Settings {
            seq: 5,
            settings: Box::new(settings.clone()),
        });
        let s = app.snapshot();
        assert_eq!((s.seq, s.settings), (5, settings.clone()));
        assert!(app.save_at.is_some());

        app.save_at = None;
        app.handle(Request::Settings {
            seq: 6,
            settings: Box::new(settings),
        });
        assert!(app.save_at.is_none(), "nothing to save without changes");
    }
}
