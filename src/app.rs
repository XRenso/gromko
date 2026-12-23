//! Состояние программы: настройки, звук, запись. Живёт в основном процессе, про окно не знает.

use crate::{
    autostart, calibrate,
    capture::Capture,
    dsp::DspParams,
    engine::{Devices, Engine, EngineConfig},
    protocol::{Calibration, Request, Snapshot},
    settings::Settings,
    update::{Stage, Updater},
};
use std::time::{Duration, Instant};

/// Как часто пробовать снова, если звук прервался.
const RETRY: Duration = Duration::from_secs(2);
/// Сразу после входа в Windows микрофон может появиться не первым: столько ждём настоящий.
const SETTLE: Duration = Duration::from_secs(90);
/// Не пишем файл на каждое движение ползунка.
const SAVE_DELAY: Duration = Duration::from_millis(700);

/// Ход автонастройки.
enum Step {
    Speak(Capture),
    Over(Calibration),
}

pub struct App {
    settings: Settings,
    /// Когда сохранить изменённые настройки.
    save_at: Option<Instant>,
    /// Номер последней правки от окна.
    seq: u64,
    /// Параметры, которые уже получил аудиопоток.
    sent: DspParams,
    devices: Devices,
    engine: Option<Engine>,
    /// Пользователь хочет, чтобы звук шёл. Если он прервался, пробуем снова.
    sound_on: bool,
    last_try: Option<Instant>,
    /// Микрофон, который сейчас слушаем.
    input: Option<String>,
    born: Instant,
    autostart: bool,
    monitor: bool,
    calibration: Option<Step>,
    updater: Updater,
    error: Option<String>,
}

impl App {
    pub fn new(start: bool) -> Self {
        let mut error = None;
        let settings = Settings::load().unwrap_or_else(|e| {
            error = Some(format!("{e:#}"));
            Settings::default()
        });
        let mut app = Self {
            sent: settings.dsp,
            settings,
            save_at: None,
            seq: 0,
            devices: Devices::default(),
            engine: None,
            sound_on: false,
            last_try: None,
            input: None,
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

    /// Звук действительно идёт.
    pub fn running(&self) -> bool {
        self.engine.is_some()
    }

    pub fn report(&mut self, error: String) {
        self.error = Some(error);
    }

    pub fn edit(&mut self, change: impl FnOnce(&mut Settings)) {
        let old = self.settings.clone();
        change(&mut self.settings);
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

    /// Окно открыли: заодно узнаём, нет ли новой версии.
    pub fn window_opened(&mut self) {
        self.updater.check(false);
    }

    /// Пора показать окну, как идёт обновление.
    pub fn update_news(&mut self) -> bool {
        self.updater.news()
    }

    /// Переходит на версию, которую уже поставили. `true`: эта копия должна завершиться.
    pub fn restart_if_updated(&mut self) -> bool {
        if self.updater.state().stage != Stage::Ready {
            return false;
        }
        self.save();
        // Другая версия может не понять эти настройки и записать свои.
        Settings::backup();
        let flags: &[&str] = if self.sound_on { &["--start"] } else { &[] };
        self.updater.restart(flags)
    }

    pub fn toggle_sound(&mut self) {
        self.sound_on = !self.sound_on;
        if self.sound_on {
            self.start();
        } else {
            self.engine = None;
            self.error = None;
            self.monitor = false;
        }
    }

    /// Окно закрыли: без него «Слышать себя» нечем выключить.
    pub fn window_closed(&mut self) {
        self.set_monitor(false);
        self.calibration = None;
    }

    fn set_monitor(&mut self, on: bool) {
        let output = self.settings.output.clone();
        let output = output.or(self.devices.auto_output().map(|d| d.id.clone()));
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
            None => Err(anyhow::anyhow!("наушники не найдены")),
            // Собеседники услышали бы голос дважды.
            Some(id) if Some(&id) == output.as_ref() => {
                Err(anyhow::anyhow!("выбери в настройках другие наушники"))
            }
            Some(id) => engine.set_monitor(Some(&id), self.settings.buffer_ms),
        };
        match result {
            Ok(()) => self.monitor = true,
            Err(e) => self.error = Some(format!("себя не послушать: {e:#}")),
        }
    }

    fn capture(&mut self) -> Option<Capture> {
        let (tx, capture) = Capture::new();
        self.engine.as_mut()?.capture(tx).then_some(capture)
    }

    /// Заканчивает автонастройку, когда речи набралось достаточно.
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
                    self.error = Some(format!("{e:#}"));
                }
                self.autostart = autostart::enabled();
            }
            Request::Monitor(on) => self.set_monitor(on),
            Request::CheckUpdates => self.updater.check(true),
            Request::Install(version) => self.updater.install(&version),
            Request::Calibrate(false) => self.calibration = None,
            Request::Calibrate(true) => {
                // Свой голос в наушниках сбивает и попадает в микрофон.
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

    /// Всё, что происходит само, без нажатий. Вызывается хотя бы раз в секунду.
    pub fn tick(&mut self) {
        if let Some(reason) = self.engine.as_ref().and_then(Engine::failure) {
            self.engine = None;
            self.error = Some(format!("звук прервался: {reason}"));
            self.last_try = Some(Instant::now());
        }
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
            self.error = Some(format!("наушники отключились: {reason}"));
        }
        self.calibrate();
        if self.save_at.is_some_and(|t| Instant::now() >= t) {
            self.save();
        }
    }

    /// Кабеля не было или взяли не тот микрофон: проверяем, не появилось ли нужное.
    fn look_for_devices(&mut self) {
        let Some(engine) = &self.engine else { return };
        let no_output = !engine.has_output() && self.settings.output.is_none();
        let settling = self.settings.input.is_none() && self.born.elapsed() < SETTLE;
        if self.calibration.is_none()
            && (no_output || settling)
            && self.last_try.is_none_or(|t| t.elapsed() > RETRY)
        {
            self.last_try = Some(Instant::now());
            self.rescan();
            let better = settling
                && self
                    .devices
                    .auto_input()
                    .is_some_and(|d| Some(&d.id) != self.input.as_ref());
            if better || (no_output && self.devices.auto_output().is_some()) {
                self.start();
            }
        }
    }

    /// Сохраняет настройки, если есть что сохранять.
    pub fn save(&mut self) {
        if self.save_at.take().is_some()
            && let Err(e) = self.settings.save()
        {
            self.error = Some(format!("{e:#}"));
        }
    }

    fn rescan(&mut self) {
        match Devices::scan() {
            Ok(devices) => self.devices = devices,
            Err(e) => self.error = Some(format!("не читается список устройств: {e:#}")),
        }
    }

    fn start(&mut self) {
        self.last_try = Some(Instant::now());
        self.engine = None; // сначала отпускаем устройства
        let s = &self.settings;
        let input = s
            .input
            .clone()
            .or(self.devices.auto_input().map(|d| d.id.clone()));
        let output = s
            .output
            .clone()
            .or(self.devices.auto_output().map(|d| d.id.clone()));
        self.input.clone_from(&input);
        let result = input
            .ok_or_else(|| anyhow::anyhow!("микрофон не найден"))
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
                self.sent = self.settings.dsp;
                self.error = None;
                if self.monitor {
                    self.set_monitor(true);
                }
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(app.save_at.is_none(), "без изменений сохранять нечего");
    }
}
