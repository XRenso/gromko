//! Окно, отдельный процесс. Показывает последний `Snapshot` и шлёт `Request`, звука не касается.
//!
//! Размер постоянный, прокрутки нет: на главной только то, что нужно каждый день, остальное на
//! своих страницах. Пояснения живут в строке внизу страницы и ничего не закрывают.

use crate::{
    dsp::{DenoiseModel, Effects},
    engine::DeviceInfo,
    profiles::{MAX_NAME, MY_VOICE},
    protocol::{self, Calibration, Request, Snapshot},
    settings::Settings,
    update::{self, Stage},
};
use eframe::egui::{self, Color32, FontFamily, FontId, RichText, Slider, ViewportCommand};
use std::{
    io,
    sync::{
        Arc,
        mpsc::{Receiver, TryRecvError, channel},
    },
    time::{Duration, Instant},
};

const RED: Color32 = Color32::from_rgb(240, 110, 100);
/// Единственное цветное пятно в окне: сам слизень и то, что связано с голосом.
const SLIME: Color32 = Color32::from_rgb(94, 156, 108);
const SICK: Color32 = Color32::from_rgb(176, 96, 88);
/// Выбранное и включённое.
const LIGHT: Color32 = Color32::from_rgb(232, 233, 237);
const TEXT: Color32 = Color32::from_rgb(232, 233, 237);
const MUTED: Color32 = Color32::from_rgb(163, 166, 177);
const BACK: Color32 = Color32::from_rgb(24, 25, 29);
const CARD: Color32 = Color32::from_rgb(36, 38, 44);
const CONTROL: Color32 = Color32::from_rgb(58, 61, 71);
const HOVER: Color32 = Color32::from_rgb(74, 78, 90);

const SIZE: [f32; 2] = [380.0, 540.0];
const MARGIN: i8 = 16;

const CABLE_SITE: &str = "https://vb-audio.com/Cable/";
const READ_ALOUD: &str = "Привет, меня слышно? Сейчас зайду, подождите пару секунд.";

/// Значки из системного шрифта Windows.
mod icon {
    pub use crate::icon::{EYES_AND_MOUTH as FACE, SLIME as SHAPE};
    pub const SETTINGS: &str = "\u{E713}";
    pub const BACK: &str = "\u{E72B}";
    pub const HEADPHONES: &str = "\u{E7F6}";
    pub const DELETE: &str = "\u{E74D}";
}

pub fn run() -> eframe::Result {
    const ICON: u32 = 64;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(SIZE)
            .with_resizable(false)
            .with_maximize_button(false)
            .with_icon(egui::IconData {
                rgba: crate::icon::draw(ICON, true),
                width: ICON,
                height: ICON,
            }),
        ..Default::default()
    };
    eframe::run_native(
        "Gromko",
        options,
        Box::new(|cc| Ok(Box::new(Window::new(&cc.egui_ctx)))),
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Home,
    Voice,
    Calibration,
    Settings,
    Versions,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Quality,
    Effects,
    Headset,
}

/// Профиль, имя которого правят прямо в списке на главной.
struct Renaming {
    index: usize,
    name: String,
    focused: bool,
}

struct Window {
    snapshots: Receiver<Snapshot>,
    state: Snapshot,
    /// Настройки, которые крутит пользователь. Чужие принимаем, только когда свои уже применены.
    settings: Settings,
    sent: Settings,
    seq: u64,
    asked: Instant,
    page: Page,
    tab: Tab,
    /// Имя профиля, пока его печатают.
    name: Option<String>,
    renaming: Option<Renaming>,
    /// Корзину нажали один раз, ждём подтверждения.
    deleting: bool,
    error: Option<String>,
}

impl Window {
    fn new(ctx: &egui::Context) -> Self {
        paint(ctx);
        let (tx, snapshots) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            protocol::receive(io::stdin().lock(), |s| {
                let sent = tx.send(s).is_ok();
                ctx.request_repaint();
                sent
            });
            drop(tx); // основной процесс завершился: окно увидит это и закроется
            ctx.request_repaint();
        });
        // Первый снимок уже в пути, без него рисовать нечего.
        let state = snapshots
            .recv_timeout(Duration::from_secs(3))
            .unwrap_or_default();
        Self::with(state, snapshots)
    }

    fn with(state: Snapshot, snapshots: Receiver<Snapshot>) -> Self {
        Self {
            snapshots,
            settings: state.settings.clone(),
            sent: state.settings.clone(),
            seq: state.seq,
            state,
            asked: Instant::now(),
            page: Page::Home,
            tab: Tab::Quality,
            name: None,
            renaming: None,
            deleting: false,
            error: None,
        }
    }

    fn ask(&mut self, request: Request) {
        self.asked = Instant::now();
        // Ошибка значит, что основной процесс закрылся: об этом скажет `receive`.
        let _ = protocol::send(&mut io::stdout().lock(), &request);
    }

    fn receive(&mut self, ctx: &egui::Context) {
        loop {
            match self.snapshots.try_recv() {
                Ok(snapshot) => {
                    if snapshot.focus {
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(ViewportCommand::Focus);
                    }
                    if snapshot.seq == self.seq && self.settings == self.sent {
                        self.settings = snapshot.settings.clone();
                        self.sent = snapshot.settings.clone();
                    }
                    self.state = snapshot;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                    break;
                }
            }
        }
    }

    /// Звук меняется прямо во время движения ползунка, а устройства только когда его отпустят:
    /// каждая такая правка перезапускает звук.
    fn send_changes(&mut self, dragging: bool) {
        let mut next = self.settings.clone();
        if dragging {
            next = Settings {
                dsp: next.dsp,
                ..self.sent.clone()
            };
        }
        if next != self.sent {
            self.seq += 1;
            self.sent = next.clone();
            self.ask(Request::Settings {
                seq: self.seq,
                settings: Box::new(next),
            });
        }
    }

    fn open(&mut self, page: Page) {
        self.page = page;
        self.name = None;
        self.renaming = None;
        self.deleting = false;
        self.error = None;
    }

    // ---- Главная ----

    fn home_ui(&mut self, ui: &mut egui::Ui) {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
            ui.set_height(28.0);
            if icon_button(ui, icon::SETTINGS, "Настройки").clicked() {
                self.open(Page::Settings);
            }
            let newer = self.state.updates.newer().map(|r| r.version.clone());
            if let Some(version) = newer {
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if ui.button(format!("Обновить до {version}")).clicked() {
                        self.ask(Request::Install(version));
                        self.open(Page::Versions);
                    }
                });
            }
        });
        self.mic_ui(ui);
        ui.add_space(6.0);
        card(ui, |ui| {
            let denoise = &mut self.settings.dsp.denoise.enabled;
            switch(ui, "Убирать шум", denoise);
        });
        card(ui, |ui| self.profiles_ui(ui));
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
            self.monitor_button(ui, ui.available_width());
        });
    }

    /// Слизень и есть кнопка микрофона. Рот открывается от голоса, без звука он спит.
    fn mic_ui(&mut self, ui: &mut egui::Ui) {
        let s = &self.state;
        let stats = s.stats.as_ref();
        let latency = stats.and_then(|s| s.latency_ms);
        let (title, color) = match (s.sound_on, stats, latency) {
            (false, ..) => ("Микрофон выключен", CONTROL),
            (_, Some(_), Some(_)) => ("Тебя слышно", SLIME),
            (_, Some(_), None) => ("Звук никуда не идёт", SICK),
            _ => ("Нет звука", SICK),
        };
        let level = loudness(stats.map_or(0.0, |s| s.peak_out));
        let on = s.sound_on;
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(140.0, 124.0), egui::Sense::click());
            let ctx = ui.ctx();
            let mouth = ctx.animate_value_with_time(response.id, level, 0.09);
            let awake = ctx.animate_bool_with_time(response.id.with("awake"), on, 0.2);
            let hover = if response.hovered() { 0.1 } else { 0.0 };
            let body = CONTROL.lerp_to_gamma(color, awake);
            let body = body.lerp_to_gamma(Color32::WHITE, hover);
            paint_slime(ui.painter(), rect.center(), body, awake, mouth);
            if response.has_focus() {
                let ring = egui::Stroke::new(1.5, TEXT);
                let around = egui::Rect::from_center_size(rect.center(), SLIME_SIZE);
                let painter = ui.painter();
                painter.rect_stroke(around.expand(5.0), 28.0, ring, egui::StrokeKind::Outside);
            }
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::Switch, true, on, "Микрофон")
            });
            let clicked = response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked();
            ui.label(RichText::new(title).size(18.0));
            let details = match latency {
                Some(ms) => format!("Задержка {ms:.0} мс"),
                None if on => String::new(),
                None => "Нажми, чтобы включить".to_owned(),
            };
            ui.colored_label(MUTED, details);
            if clicked {
                self.ask(Request::ToggleSound);
            }
            self.problems_ui(ui);
        });
    }

    fn problems_ui(&mut self, ui: &mut egui::Ui) {
        for error in [&self.state.error, &self.error].into_iter().flatten() {
            ui.add(egui::Label::new(RichText::new(error).color(RED)).truncate())
                .on_hover_text(error);
        }
        if self.state.auto_output.is_some() || self.settings.output.is_some() {
            return;
        }
        // Виден только один конец кабеля: значит, второй выключили в Windows.
        let (text, button) = if self.virtual_mic().is_some() {
            ("Включи «CABLE Input» в Windows", "Открыть настройки звука")
        } else {
            ("Нужен бесплатный VB-CABLE", "Скачать")
        };
        ui.colored_label(RED, text);
        if ui.button(button).clicked() {
            let opened = if button == "Скачать" {
                start("explorer", CABLE_SITE)
            } else {
                start("control", "mmsys.cpl,,0")
            };
            self.error = opened.err().map(|e| format!("не открылось: {e}"));
        }
    }

    /// Как виртуальный микрофон называется в других программах.
    fn virtual_mic(&self) -> Option<&str> {
        let mic = self
            .state
            .inputs
            .iter()
            .find(|d| d.name.contains("VB-Audio"))?;
        Some(mic.name.split(" (").next().unwrap_or(&mic.name))
    }

    fn profiles_ui(&mut self, ui: &mut egui::Ui) {
        let chosen = self.settings.profile().is_some();
        row(ui, "Голос", |ui| {
            if chosen && ui.button("Настроить").clicked() {
                self.open(Page::Voice);
            }
            if !self.settings.profiles.is_empty() {
                let hint = RichText::new("правый клик: меню").size(13.0);
                ui.label(hint.color(MUTED));
            }
        });
        let has_output = self.state.auto_output.is_some() || self.settings.output.is_some();
        let s = &mut self.settings;
        // Пока звук никуда не идёт, настраивать голос рано.
        let offer = has_output && s.profiles.iter().all(|p| p.name != MY_VOICE);
        // Внизу остаются кнопка «Слышать себя», отступы и, если нужна, автонастройка.
        let below = if offer { 104.0 } else { 60.0 };
        let list =
            egui::ScrollArea::vertical().max_height((ui.available_height() - below).max(30.0));
        list.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                if chip(ui, "Обычный", !chosen).clicked() {
                    s.select_profile(None);
                }
                let mut action = None;
                for (i, p) in s.profiles.iter().enumerate() {
                    if let Some(renaming) = &mut self.renaming
                        && renaming.index == i
                    {
                        if rename_ui(ui, renaming) {
                            action = Some((i, Action::Rename));
                        }
                        continue;
                    }
                    let chip = chip(ui, &p.name, p.name == s.profile);
                    if chip.clicked() {
                        action = Some((i, Action::Select));
                    }
                    chip.context_menu(|ui| {
                        if let Some(chosen) = profile_menu(ui) {
                            action = Some((i, chosen));
                        }
                    });
                }
                match action {
                    None => {}
                    Some((i, Action::Select)) => s.select_profile(Some(i)),
                    Some((i, Action::Tune)) => {
                        s.select_profile(Some(i));
                        self.page = Page::Voice;
                    }
                    Some((i, Action::StartRename)) => {
                        self.renaming = Some(Renaming {
                            index: i,
                            name: s.profiles[i].name.clone(),
                            focused: false,
                        });
                    }
                    Some((i, Action::Rename)) => {
                        if let Some(renaming) = self.renaming.take() {
                            s.rename_profile(i, &renaming.name);
                        }
                    }
                    Some((i, Action::Copy)) => s.copy_profile(i),
                    Some((i, Action::Remove)) => s.remove_profile(i),
                }
                if chip(ui, "+", false).clicked() {
                    s.add_profile();
                    self.page = Page::Voice;
                    self.name = Some(s.profile.clone());
                }
            });
        });
        if offer && wide_button(ui, "Подстроить под мой голос", CONTROL).clicked()
        {
            self.open(Page::Calibration);
        }
    }

    fn monitor_button(&mut self, ui: &mut egui::Ui, width: f32) {
        let on = self.state.monitor;
        let text = if on {
            "Слышу себя"
        } else {
            "Слышать себя"
        };
        let mut job = egui::text::LayoutJob::default();
        for (text, family) in [
            (icon::HEADPHONES, icons()),
            ("   ", FontFamily::Proportional),
            (text, FontFamily::Proportional),
        ] {
            let format = egui::TextFormat {
                font_id: FontId::new(15.0, family),
                color: if on { BACK } else { TEXT },
                valign: egui::Align::Center,
                ..Default::default()
            };
            job.append(text, 0.0, format);
        }
        let button = egui::Button::new(job)
            .fill(if on { LIGHT } else { CONTROL })
            .corner_radius(10)
            .min_size(egui::vec2(width, 40.0));
        let button = ui.add_enabled(self.state.sound_on, button);
        explain(
            ui,
            &button,
            "Твой голос с эффектами в наушниках. С колонками микрофон засвистит.",
        );
        if button.clicked() {
            self.ask(Request::Monitor(!on));
        }
    }

    // ---- Голос ----

    fn voice_ui(&mut self, ui: &mut egui::Ui) {
        if self.settings.profile().is_none() {
            self.open(Page::Home); // профиль сменили из трея
            return;
        }
        ui.horizontal(|ui| {
            if icon_button(ui, icon::BACK, "Назад").clicked() {
                self.finish_name();
                self.open(Page::Home);
            }
            self.name_ui(ui);
        });
        ui.add_space(4.0);
        let tabs = [
            (Tab::Quality, "Качество"),
            (Tab::Effects, "Эффекты"),
            (Tab::Headset, "Старый микрофон"),
        ];
        segments(ui, &mut self.tab, &tabs);
        ui.add_space(4.0);
        let effects = &mut self.settings.dsp.effects;
        match self.tab {
            Tab::Quality => {
                quality_ui(ui, effects);
                ui.add_space(6.0);
                let auto = wide_button(ui, "Подобрать автоматически", CONTROL);
                explain(
                    ui,
                    &auto,
                    "Скажешь одну фразу, и программа сама настроит профиль «Мой голос».",
                );
                if auto.clicked() {
                    self.open(Page::Calibration);
                }
            }
            Tab::Effects => fun_ui(ui, effects),
            Tab::Headset => headset_ui(ui, effects),
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
            let size = egui::vec2(ui.available_width(), 40.0);
            let line = egui::Layout::left_to_right(egui::Align::Center);
            ui.allocate_ui_with_layout(size, line, |ui| {
                self.monitor_button(ui, ui.available_width() - 108.0);
                let reset = egui::Button::new("Сбросить")
                    .corner_radius(10)
                    .min_size(egui::vec2(100.0, 40.0));
                let reset = ui.add(reset);
                explain(ui, &reset, "Вернуть профиль к начальному виду.");
                if reset.clicked() {
                    self.settings.reset_profile();
                }
            });
            hint_ui(ui, "Наведи на настройку, и здесь появится пояснение.");
        });
    }

    fn finish_name(&mut self) {
        if let Some(name) = self.name.take()
            && let Some(i) = self.settings.profile_index()
        {
            self.settings.rename_profile(i, &name);
        }
    }

    /// Имя правится прямо в заголовке, рядом корзина.
    fn name_ui(&mut self, ui: &mut egui::Ui) {
        let mut name = self
            .name
            .clone()
            .unwrap_or_else(|| self.settings.profile.clone());
        let trash = if self.deleting { 92.0 } else { 40.0 };
        let edit = egui::TextEdit::singleline(&mut name)
            .font(FontId::proportional(17.0))
            .char_limit(MAX_NAME)
            .desired_width(ui.available_width() - trash);
        let edit = ui.add(edit);
        explain(ui, &edit, "Имя профиля. Нажми, чтобы изменить.");
        if edit.changed() {
            self.name = Some(name);
        }
        if edit.lost_focus() {
            self.finish_name();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if self.deleting {
                let sure = ui.button(RichText::new("Удалить?").color(RED));
                if sure.clicked() {
                    self.name = None;
                    if let Some(i) = self.settings.profile_index() {
                        self.settings.remove_profile(i);
                    }
                    self.open(Page::Home);
                } else if sure.clicked_elsewhere() {
                    self.deleting = false;
                }
            } else if icon_button(ui, icon::DELETE, "Удалить профиль").clicked() {
                self.deleting = true;
            }
        });
    }

    // ---- Автонастройка ----

    fn calibration_ui(&mut self, ui: &mut egui::Ui) {
        if header(ui, "Мой голос") {
            self.ask(Request::Calibrate(false));
            self.open(Page::Home);
            return;
        }
        ui.add_space(12.0);
        let big = |text: &str| RichText::new(text).size(22.0);
        let phrase = |ui: &mut egui::Ui| {
            ui.label(big("Скажи вслух"));
            ui.add_space(4.0);
            card(ui, |ui| {
                ui.label(RichText::new(READ_ALOUD).size(20.0));
            });
            ui.add_space(8.0);
        };
        match self.state.calibration.clone() {
            None => {
                phrase(ui);
                if !self.state.sound_on {
                    ui.colored_label(RED, "Микрофон выключен.");
                    if wide_button(ui, "Включить микрофон", CONTROL).clicked() {
                        self.ask(Request::ToggleSound);
                    }
                } else if wide_button(ui, "Начать", LIGHT).clicked() {
                    self.ask(Request::Calibrate(true));
                }
            }
            // Полоска стоит на месте кнопки, страница не прыгает.
            Some(Calibration::Speak(done)) => {
                phrase(ui);
                ui.add_space(12.0);
                bar(ui, done, SLIME);
                ui.colored_label(MUTED, "Слушаю…");
            }
            Some(Calibration::Done(notes)) => {
                ui.label(big("Готово"));
                ui.add_space(4.0);
                card(ui, |ui| {
                    for note in notes {
                        ui.label(format!("• {note}"));
                    }
                });
                ui.add_space(8.0);
                ui.colored_label(MUTED, "Сравни, включив «Слышать себя»:");
                let s = &mut self.settings;
                let mine = s.profiles.iter().position(|p| p.name == MY_VOICE);
                let mut on = s.profile == MY_VOICE;
                let was = on;
                segments(ui, &mut on, &[(false, "Было"), (true, "Стало")]);
                if on != was {
                    s.select_profile(mine.filter(|_| on));
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                    if wide_button(ui, "Хорошо", LIGHT).clicked() {
                        self.settings.select_profile(mine);
                        self.ask(Request::Calibrate(false));
                        self.open(Page::Home);
                    }
                    self.monitor_button(ui, ui.available_width());
                });
            }
            Some(Calibration::Failed(reason)) => {
                ui.label(big("Не получилось"));
                ui.colored_label(MUTED, reason);
                ui.add_space(12.0);
                if wide_button(ui, "Ещё раз", LIGHT).clicked() {
                    self.ask(Request::Calibrate(true));
                }
            }
        }
    }

    // ---- Настройки ----

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        if header(ui, "Настройки") {
            self.open(Page::Home);
            return;
        }
        ui.add_space(4.0);
        let virtual_mic = self.virtual_mic().map(str::to_owned);
        let (s, own) = (&self.state, &mut self.settings);
        let mut autostart = s.autostart;
        let mut changed = false;
        card(ui, |ui| {
            picker(
                ui,
                "Микрофон",
                "Твой настоящий микрофон.",
                &mut own.input,
                &s.inputs,
                s.auto_input.as_deref(),
            );
            picker(
                ui,
                "Наушники",
                "Куда играет «Слышать себя».",
                &mut own.monitor,
                &s.outputs,
                s.auto_monitor.as_deref(),
            );
            picker(
                ui,
                "Выход",
                "Виртуальный кабель, из которого звук забирают другие программы.",
                &mut own.output,
                &s.outputs,
                s.auto_output.as_deref(),
            );
            if let Some(name) = virtual_mic {
                ui.colored_label(
                    MUTED,
                    format!("В Discord и играх выбери микрофон «{name}»."),
                );
            }
        });
        card(ui, |ui| {
            let model = &mut own.dsp.denoise.model;
            let line = ui.horizontal(|ui| {
                ui.label("Шумодав");
                ui.add_space(70.0);
                let models = [
                    (DenoiseModel::Strong, "Сильный"),
                    (DenoiseModel::Light, "Лёгкий"),
                ];
                segments(ui, model, &models);
            });
            explain(
                ui,
                &line.response,
                "Сильный глушит клавиатуру и мышь. Лёгкий бережёт процессор и на 20 мс быстрее.",
            );
            let level = switch(ui, "Ровная громкость", &mut own.dsp.level.enabled);
            explain(
                ui,
                &level,
                "Сама делает тихий микрофон громче. Лучше не выключать.",
            );
            let start = switch(ui, "Запускать с Windows", &mut autostart);
            explain(ui, &start, "Сразу в трей и со звуком.");
            knob(
                ui,
                "Против щелчков",
                "Если в игре слышны щелчки, прибавь. Меньше: ниже задержка.",
                Slider::new(&mut own.buffer_ms, 3.0..=40.0)
                    .step_by(1.0)
                    .suffix(" мс"),
            );
            changed = start.clicked();
        });
        if changed {
            self.ask(Request::Autostart(autostart));
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
            ui.horizontal(|ui| {
                if ui.button(format!("Версия {}", update::CURRENT)).clicked() {
                    self.ask(Request::CheckUpdates);
                    self.open(Page::Versions);
                }
                if let Some(s) = &self.state.stats {
                    let load = s.load * 100.0;
                    let text = format!("{load:.0}% одного ядра · сбоев {}", s.glitches);
                    ui.colored_label(MUTED, text);
                }
            });
            ui.horizontal(|ui| {
                if ui.button("Найти устройства").clicked() {
                    self.ask(Request::RescanDevices);
                }
                if self.settings.missing_standard().next().is_some()
                    && ui.button("Вернуть профили").clicked()
                {
                    self.settings.restore_standard();
                }
            });
            hint_ui(
                ui,
                "Крестик прячет окно в трей, микрофон продолжает работать.",
            );
        });
    }

    fn versions_ui(&mut self, ui: &mut egui::Ui) {
        if header(ui, "Версии") {
            self.open(Page::Settings);
            return;
        }
        ui.add_space(4.0);
        let updates = self.state.updates.clone();
        let mut install = None;
        // Полоска занимает место подсказки, список не прыгает.
        match &updates.stage {
            Stage::Loading(part) => {
                ui.colored_label(MUTED, format!("Загружаю… {:.0}%", part * 100.0));
                bar(ui, *part, SLIME);
            }
            Stage::Ready => _ = ui.colored_label(MUTED, "Перезапускаю…"),
            Stage::Failed(reason) => _ = ui.colored_label(RED, reason),
            Stage::Checking if updates.releases.is_empty() => {
                ui.colored_label(MUTED, "Ищу версии…");
            }
            Stage::Idle if updates.releases.is_empty() => {
                ui.colored_label(MUTED, "На GitHub пока нет версий.");
            }
            _ => {
                let text = "Программа перезапустится, звук прервётся на пару секунд. \
                            Настройки и профили останутся.";
                ui.colored_label(MUTED, text);
            }
        }
        ui.add_space(6.0);
        if updates.releases.is_empty() {
            if !updates.busy() && ui.button("Проверить ещё раз").clicked() {
                self.ask(Request::CheckUpdates);
            }
            return;
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            for release in &updates.releases {
                card(ui, |ui| {
                    row(ui, &release.version, |ui| {
                        if release.version == update::CURRENT {
                            ui.colored_label(MUTED, "Стоит сейчас");
                        } else {
                            let newer = release.is_newer();
                            let (text, fill) = match newer {
                                true => ("Обновить", LIGHT),
                                false => ("Вернуть", CONTROL),
                            };
                            let button = ui.add_enabled(!updates.busy(), filled(text, fill));
                            if button.clicked() {
                                install = Some(release.version.clone());
                            }
                        }
                        ui.colored_label(MUTED, human_date(&release.date));
                    });
                });
            }
        });
        if let Some(version) = install {
            self.ask(Request::Install(version));
        }
    }
}

impl eframe::App for Window {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.receive(ctx);
        self.settings.keep_profile();
        self.send_changes(ctx.input(|i| i.pointer.any_down()));

        // Без звука окно спит. Не в фокусе (идёт игра) обновляемся раз в секунду.
        if self.state.sound_on {
            let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
            let pause = Duration::from_millis(if focused { 66 } else { 1000 });
            if self.asked.elapsed() >= pause {
                self.ask(Request::Poll);
            }
            ctx.request_repaint_after(pause);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let panel = egui::Frame::new().fill(BACK).inner_margin(MARGIN);
        egui::CentralPanel::default()
            .frame(panel)
            .show(ui, |ui| match self.page {
                Page::Home => self.home_ui(ui),
                Page::Voice => self.voice_ui(ui),
                Page::Calibration => self.calibration_ui(ui),
                Page::Settings => self.settings_ui(ui),
                Page::Versions => self.versions_ui(ui),
            });
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.finish_name();
        self.settings.keep_profile();
        self.send_changes(false);
    }
}

fn quality_ui(ui: &mut egui::Ui, e: &mut Effects) {
    let v = &mut e.voice;
    knob(
        ui,
        "Бас",
        "Вправо: голос ниже и солиднее. Влево: меньше гула и бубнения.",
        around_zero(&mut v.bass_db),
    );
    knob(
        ui,
        "Чёткость",
        "Вправо: слова разборчивее. Влево: мягче и глуше.",
        around_zero(&mut v.clarity_db),
    );
    knob(
        ui,
        "Плотность",
        "Тихие слова громче, крики тише. Много: голос как у диктора на радио.",
        percent(&mut v.density),
    );
    knob(
        ui,
        "Мягкие «с», «ш»",
        "Убирает свист, если шипящие режут ухо.",
        percent(&mut v.soften),
    );
    knob(
        ui,
        "Громкость",
        "Насколько громко тебя слышат. Слишком громкое сглаживается, а не хрипит.",
        around_zero(&mut v.volume_db),
    );
}

fn fun_ui(ui: &mut egui::Ui, e: &mut Effects) {
    let v = &mut e.voice;
    knob(
        ui,
        "Высота голоса",
        "Вправо: писклявый, как от гелия. Влево: низкий, как у монстра.",
        around_zero(&mut v.pitch),
    );
    knob(
        ui,
        "Робот",
        "Металлический голос на одной ноте.",
        percent(&mut v.robot),
    );
    knob(
        ui,
        "Эхо",
        "Слова повторяются, как в горах.",
        percent(&mut v.echo),
    );
    knob(
        ui,
        "Комната",
        "Немного: обычная комната. Много: пустой зал или пещера.",
        percent(&mut v.room),
    );
}

fn headset_ui(ui: &mut egui::Ui, e: &mut Effects) {
    let h = &mut e.headset;
    let on = switch(ui, "Звук дешёвой гарнитуры", &mut h.enabled);
    explain(
        ui,
        &on,
        "Как в скайпе 2010-х: хрип, шипение и звук из коробки.",
    );
    if !h.enabled {
        return;
    }
    knob(
        ui,
        "Всё плохо",
        "Главная ручка: разом усиливает или ослабляет всё остальное.",
        percent(&mut h.badness),
    );
    knob(
        ui,
        "Хрип",
        "Будто орёшь в микрофон вплотную.",
        Slider::new(&mut h.drive_db, 0.0..=40.0).step_by(1.0),
    );
    knob(
        ui,
        "Коробка",
        "Гнусавость, как из пластикового корпуса.",
        Slider::new(&mut h.nasal_db, 0.0..=18.0).step_by(1.0),
    );
    knob(
        ui,
        "Шипение",
        "Постоянное «ш-ш-ш» на фоне.",
        percent(&mut h.hiss),
    );
    knob(
        ui,
        "Гул",
        "Низкое гудение на фоне, как от плохого провода.",
        percent(&mut h.hum),
    );
    knob(
        ui,
        "Связь",
        "Влево: цифровой скрежет, как при плохом интернете.",
        Slider::new(&mut h.lofi_rate_hz, 4000.0..=48_000.0)
            .logarithmic(true)
            .custom_formatter(|v, _| format!("{:.0}к", v / 1000.0)),
    );
}

/// Что сделать с профилем в списке.
enum Action {
    Select,
    Tune,
    StartRename,
    Rename,
    Copy,
    Remove,
}

/// Меню по правой кнопке. Удаление спрятано на шаг глубже, чтобы не нажать случайно.
fn profile_menu(ui: &mut egui::Ui) -> Option<Action> {
    let mut chosen = None;
    for (text, action) in [
        ("Настроить", Action::Tune),
        ("Переименовать", Action::StartRename),
        ("Сделать копию", Action::Copy),
    ] {
        if ui.button(text).clicked() {
            chosen = Some(action);
        }
    }
    ui.menu_button("Удалить", |ui| {
        let sure = ui.button(RichText::new("Точно удалить").color(RED));
        if sure.clicked() {
            chosen = Some(Action::Remove);
        }
    });
    chosen
}

/// Имя правится прямо в списке. `true`: ввод закончен. Esc оставляет прежнее имя.
fn rename_ui(ui: &mut egui::Ui, renaming: &mut Renaming) -> bool {
    let edit = egui::TextEdit::singleline(&mut renaming.name)
        .background_color(BACK)
        .char_limit(MAX_NAME)
        .desired_width(150.0);
    let edit = ui.add(edit);
    if !renaming.focused {
        edit.request_focus();
        renaming.focused = true;
        return false;
    }
    let done = edit.lost_focus();
    if done && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        renaming.name.clear(); // пустое имя не принимается
    }
    done
}

fn icons() -> FontFamily {
    FontFamily::Name("icons".into())
}

/// Цвета, шрифты и отступы всего окна.
fn paint(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut fonts = egui::FontDefinitions::default();
    let usual = fonts.families[&FontFamily::Proportional].clone();
    fonts.families.insert(icons(), usual);
    for (name, file, family) in [
        // Родной шрифт Windows: в стандартном egui нет стрелок, и он шире.
        ("segoe", "segoeui.ttf", FontFamily::Proportional),
        ("symbols", "segmdl2.ttf", icons()),
    ] {
        if let Ok(font) = std::fs::read(format!(r"C:\Windows\Fonts\{file}")) {
            let font = Arc::new(egui::FontData::from_owned(font));
            fonts.font_data.insert(name.into(), font);
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, name.into());
        }
    }
    ctx.set_fonts(fonts);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.interact_size.y = 28.0;
        for font in style.text_styles.values_mut() {
            font.size = font.size.max(14.5);
        }
        let v = &mut style.visuals;
        v.override_text_color = Some(TEXT);
        v.panel_fill = BACK;
        v.window_fill = CARD;
        v.extreme_bg_color = CARD;
        v.selection.bg_fill = Color32::from_rgb(112, 116, 129);
        v.slider_trailing_fill = true;
        let w = &mut v.widgets;
        for state in [
            &mut w.noninteractive,
            &mut w.inactive,
            &mut w.hovered,
            &mut w.active,
            &mut w.open,
        ] {
            state.corner_radius = 8.into();
            state.expansion = 0.0;
        }
        (w.inactive.weak_bg_fill, w.inactive.bg_fill) = (CONTROL, CONTROL);
        (w.hovered.weak_bg_fill, w.hovered.bg_fill) = (HOVER, HOVER);
    });
}

/// Пояснение к тому, что под мышью или выбрано с клавиатуры. Покажет его `hint_ui`.
fn explain(ui: &egui::Ui, response: &egui::Response, tip: &'static str) {
    if ui.rect_contains_pointer(response.rect) || response.has_focus() {
        ui.data_mut(|d| d.insert_temp(egui::Id::unique("hint"), tip));
    }
}

/// Строка пояснений. Место под неё есть всегда, поэтому страница не прыгает.
fn hint_ui(ui: &mut egui::Ui, idle: &str) {
    let tip = ui.data_mut(|d| d.remove_temp::<&'static str>(egui::Id::unique("hint")));
    let size = egui::vec2(ui.available_width(), 46.0);
    ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Center), |ui| {
        ui.set_min_size(size);
        let color = if tip.is_some() { TEXT } else { MUTED };
        ui.label(RichText::new(tip.unwrap_or(idle)).size(14.0).color(color));
    });
}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(CARD)
        .corner_radius(12)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

/// Заголовок страницы. `true`: нажали «назад».
fn header(ui: &mut egui::Ui, title: &str) -> bool {
    ui.horizontal(|ui| {
        let back = icon_button(ui, icon::BACK, "Назад").clicked();
        ui.label(RichText::new(title).size(17.0));
        back
    })
    .inner
}

fn icon_button(ui: &mut egui::Ui, icon: &str, name: &str) -> egui::Response {
    let text = RichText::new(icon).font(FontId::new(16.0, icons()));
    let button = egui::Button::new(text)
        .frame_when_inactive(false)
        .min_size(egui::vec2(32.0, 28.0));
    let response = ui.add(button);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    response
}

const SLIME_SIZE: egui::Vec2 = egui::vec2(105.0, 96.0);

/// Тот же слизень, что на иконке. `awake`: 0 спит, 1 бодр. `mouth`: насколько открыт рот, 0..1.
fn paint_slime(painter: &egui::Painter, center: egui::Pos2, body: Color32, awake: f32, mouth: f32) {
    let [left, top, w, h, r] = icon::SHAPE;
    let scale = SLIME_SIZE.x / w;
    let origin = center - egui::vec2(left + w / 2.0, top + h / 2.0) * scale;
    let draw = |[x, y, w, h, r]: [f32; 5], color| {
        let rect =
            egui::Rect::from_min_size(origin + egui::vec2(x, y) * scale, egui::vec2(w, h) * scale);
        painter.rect_filled(rect, r.min(h / 2.0) * scale, color);
    };
    draw([left, top, w, h, r], body);
    // Глаза и рот сжимаются к своей середине: закрыты они просто чёрточки.
    let squeeze = |[x, y, w, h, r]: [f32; 5], height: f32, width: f32| {
        [
            x + (w - width) / 2.0,
            y + (h - height) / 2.0,
            width,
            height,
            r,
        ]
    };
    let [eye1, eye2, lips] = icon::FACE;
    for eye in [eye1, eye2] {
        draw(squeeze(eye, egui::lerp(3.0..=eye[3], awake), eye[2]), BACK);
    }
    let height = egui::lerp(3.0..=15.0, awake * mouth);
    let width = egui::lerp(14.0..=lips[2], awake);
    draw(squeeze(lips, height, width), BACK);
}

/// `2026-12-23` → `23.12.2026`.
fn human_date(date: &str) -> String {
    date.split('-').rev().collect::<Vec<_>>().join(".")
}

/// На светлом фоне текст тёмный.
fn ink(fill: Color32) -> Color32 {
    if fill == LIGHT { BACK } else { TEXT }
}

fn filled(text: &str, fill: Color32) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).color(ink(fill))).fill(fill)
}

fn wide_button(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    let button = filled(text, color)
        .corner_radius(10)
        .min_size(egui::vec2(ui.available_width(), 36.0));
    ui.add_sized([ui.available_width(), 36.0], button)
}

fn chip(ui: &mut egui::Ui, text: &str, chosen: bool) -> egui::Response {
    let button = filled(text, if chosen { LIGHT } else { CONTROL })
        .corner_radius(14)
        .min_size(egui::vec2(28.0, 28.0));
    let response = ui.add(button);
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, chosen, text));
    response
}

/// Переключатель на всю ширину: выбран ровно один вариант.
fn segments<T: Copy + PartialEq>(ui: &mut egui::Ui, value: &mut T, all: &[(T, &str)]) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        // Делим место по длине подписей, иначе длинная не влезет.
        let letters: usize = all.iter().map(|(_, text)| text.chars().count() + 4).sum();
        let free = ui.available_width() - 4.0 * (all.len() - 1) as f32;
        for (item, text) in all {
            let part = (text.chars().count() + 4) as f32 / letters as f32;
            let chosen = value == item;
            let button = filled(text, if chosen { LIGHT } else { CARD })
                .min_size(egui::vec2(free * part, 30.0));
            let response = ui.add(button);
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::RadioButton, true, chosen, *text)
            });
            if response.clicked() {
                *value = *item;
            }
        }
    });
}

/// Подпись слева, управление справа. Внутри `add` порядок справа налево.
fn row<R>(ui: &mut egui::Ui, text: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.label(text);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add)
            .inner
    })
    .inner
}

/// Строка с переключателем. Нажимать можно на всю строку.
fn switch(ui: &mut egui::Ui, text: &str, on: &mut bool) -> egui::Response {
    let size = egui::vec2(ui.available_width(), 28.0);
    let (rect, mut response) = ui.allocate_exact_size(size, egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, true, *on, text));
    let slide = ui.ctx().animate_bool_responsive(response.id, *on);
    let track = egui::Rect::from_min_size(
        egui::pos2(rect.right() - 38.0, rect.center().y - 10.5),
        egui::vec2(38.0, 21.0),
    );
    let painter = ui.painter();
    painter.rect_filled(track, 10.5, CONTROL.lerp_to_gamma(LIGHT, slide));
    let x = egui::lerp(track.left() + 10.5..=track.right() - 10.5, slide);
    painter.circle_filled(
        egui::pos2(x, track.center().y),
        7.5,
        MUTED.lerp_to_gamma(BACK, slide),
    );
    if response.has_focus() {
        let ring = egui::Stroke::new(1.5, TEXT);
        painter.rect_stroke(track.expand(2.0), 12.5, ring, egui::StrokeKind::Outside);
    }
    painter.text(
        rect.left_center(),
        egui::Align2::LEFT_CENTER,
        text,
        egui::TextStyle::Body.resolve(ui.style()),
        TEXT,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Настройка в одну строку: подпись, ползунок, значение.
fn knob(ui: &mut egui::Ui, text: &str, tip: &'static str, slider: Slider) {
    let line = ui.horizontal(|ui| {
        ui.set_min_height(36.0);
        let left = egui::Layout::left_to_right(egui::Align::Center);
        ui.allocate_ui_with_layout(egui::vec2(118.0, 28.0), left, |ui| {
            ui.set_min_width(118.0);
            ui.add(egui::Label::new(text).selectable(false));
        });
        ui.spacing_mut().slider_width = ui.available_width() - 66.0;
        let slider = ui.add(slider);
        explain(ui, &slider, tip);
    });
    explain(ui, &line.response, tip);
}

fn percent(value: &mut f32) -> Slider<'_> {
    Slider::new(value, 0.0..=1.0)
        .step_by(0.01)
        .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
        .custom_parser(|s| Some(s.trim().trim_end_matches('%').trim().parse::<f64>().ok()? / 100.0))
}

/// Больше или меньше обычного: ноль посередине.
fn around_zero(value: &mut f32) -> Slider<'_> {
    Slider::new(value, -12.0..=12.0)
        .step_by(0.5)
        .trailing_fill(false)
        .custom_formatter(|v, _| {
            if v == 0.0 {
                "0".into()
            } else {
                format!("{v:+.1}")
            }
        })
}

/// Пик в долю шкалы: от -60 до 0 дБ.
fn loudness(peak: f32) -> f32 {
    (20.0 * peak.max(1e-6).log10() / 60.0 + 1.0).clamp(0.0, 1.0)
}

fn bar(ui: &mut egui::Ui, part: f32, color: Color32) {
    let size = egui::vec2(ui.available_width(), 6.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().rect_filled(rect, 3.0, CONTROL);
    let filled = rect.with_max_x(rect.left() + rect.width() * part.clamp(0.0, 1.0));
    ui.painter().rect_filled(filled, 3.0, color);
}

/// «Микрофон (4- USB Microphone)» → «USB Microphone».
fn short_name(name: &str) -> &str {
    let inner = name
        .split_once('(')
        .and_then(|(_, rest)| rest.strip_suffix(')'))
        .unwrap_or(name);
    // Windows нумерует одинаковые устройства: «4- ».
    match inner.split_once("- ") {
        Some((n, rest)) if n.chars().all(|c| c.is_ascii_digit()) => rest,
        _ => inner,
    }
}

fn picker(
    ui: &mut egui::Ui,
    label: &str,
    tip: &'static str,
    selected: &mut Option<String>,
    devices: &[DeviceInfo],
    auto: Option<&str>,
) {
    let current = match selected {
        None => auto.map_or("Не найдено", short_name),
        Some(id) => devices
            .iter()
            .find(|d| d.id == *id)
            .map_or("Отключено", |d| short_name(&d.name)),
    };
    let line = ui.horizontal(|ui| {
        ui.label(label);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            egui::ComboBox::from_id_salt(label)
                .width(214.0)
                .truncate()
                .selected_text(current)
                .show_ui(ui, |ui| {
                    ui.selectable_value(selected, None, "Выбрать автоматически");
                    for d in devices {
                        ui.selectable_value(selected, Some(d.id.clone()), &d.name);
                    }
                });
        });
    });
    explain(ui, &line.response, tip);
}

fn start(program: &str, argument: &str) -> io::Result<()> {
    std::process::Command::new(program)
        .arg(argument)
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hovering_a_setting_explains_it() {
        let ctx = egui::Context::default();
        paint(&ctx);
        let mut seen = String::new();
        for i in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SIZE.into())),
                events: (i == 0)
                    .then(|| egui::Event::PointerMoved(egui::pos2(20.0, 20.0)))
                    .into_iter()
                    .collect(),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                knob(ui, "Бас", "Голос ниже", around_zero(&mut 0.0));
                hint_ui(ui, "Наведи");
            });
            output.textures_delta.clear();
            seen = format!("{:?}", output.shapes);
        }
        assert!(seen.contains("Бас"), "нет подписи");
        assert!(seen.contains("Голос ниже"), "нет пояснения");
        assert!(!seen.contains("Наведи"));
    }

    /// Главная страница, в которую тест тычет мышью и печатает.
    struct Hands {
        ctx: egui::Context,
        window: Window,
        shapes: Vec<egui::epaint::ClippedShape>,
        time: f64,
    }

    impl Hands {
        fn new() -> Self {
            let ctx = egui::Context::default();
            paint(&ctx);
            let window = Window::with(Snapshot::default(), channel().1);
            let mut hands = Self {
                ctx,
                window,
                shapes: vec![],
                time: 0.0,
            };
            hands.act(vec![]);
            hands
        }

        fn act(&mut self, events: Vec<egui::Event>) {
            // Меню проявляется не сразу, поэтому после событий даём ещё несколько кадров.
            let quiet = std::iter::repeat_n(vec![], 8);
            for events in events.into_iter().map(|e| vec![e]).chain(quiet) {
                self.time += 0.05;
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SIZE.into())),
                    time: Some(self.time),
                    events,
                    ..Default::default()
                };
                let mut output = self.ctx.run_ui(input, |ui| match self.window.page {
                    Page::Versions => self.window.versions_ui(ui),
                    _ => self.window.home_ui(ui),
                });
                output.textures_delta.clear();
                self.shapes = output.shapes;
            }
        }

        fn find(&self, text: &str) -> Option<egui::Pos2> {
            self.shapes.iter().rev().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == text => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
        }

        fn click(&mut self, text: &str, button: egui::PointerButton) {
            let pos = self
                .find(text)
                .unwrap_or_else(|| panic!("не видно «{text}»"));
            let press = |pressed| egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Default::default(),
            };
            self.act(vec![
                egui::Event::PointerMoved(pos),
                press(true),
                press(false),
            ]);
        }

        fn key(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
            self.act(vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }]);
        }

        fn names(&self) -> Vec<&str> {
            let profiles = &self.window.settings.profiles;
            profiles.iter().map(|p| p.name.as_str()).collect()
        }
    }

    #[test]
    fn right_click_manages_profiles() {
        use egui::{Key, Modifiers, PointerButton::*};
        let mut hands = Hands::new();

        hands.click("Скайп 2011", Secondary);
        hands.click("Переименовать", Primary);
        hands.key(Key::A, Modifiers::COMMAND);
        hands.act(vec![egui::Event::Text("Дед".into())]);
        hands.key(Key::Enter, Modifiers::NONE);
        assert_eq!(hands.names(), ["Дед", "Школьник в CS 1.6", "Рация"]);
        assert_eq!(hands.window.settings.profile, "", "голос не переключился");

        hands.click("Дед", Secondary);
        hands.click("Переименовать", Primary);
        hands.act(vec![egui::Event::Text("!".into())]);
        hands.key(Key::Escape, Modifiers::NONE);
        assert_eq!(hands.names()[0], "Дед", "Esc отменяет");

        hands.click("Рация", Secondary);
        hands.click("Удалить", Primary);
        assert_eq!(hands.names().len(), 3, "сначала спрашивает");
        hands.click("Точно удалить", Primary);
        assert_eq!(hands.names(), ["Дед", "Школьник в CS 1.6"]);

        hands.click("Дед", Secondary);
        hands.click("Сделать копию", Primary);
        assert_eq!(hands.names(), ["Дед", "Дед 2", "Школьник в CS 1.6"]);
        assert_eq!(hands.window.settings.profile, "Дед 2");
        assert!(hands.find("Сделать копию").is_none(), "меню закрылось");

        hands.click("Дед", Secondary);
        hands.click("Настроить", Primary);
        assert!(hands.window.page == Page::Voice);
        assert_eq!(hands.window.settings.profile, "Дед");
    }

    #[test]
    fn update_and_rollback_are_one_click_away() {
        use crate::update::Release;
        let mut hands = Hands::new();
        assert!(hands.find("Обновить до 99.0.0").is_none());
        hands.window.state.updates.releases = ["99.0.0", update::CURRENT, "0.0.1"]
            .map(Release::sample)
            .into();
        hands.act(vec![]);
        hands.click("Обновить до 99.0.0", egui::PointerButton::Primary);
        assert!(hands.window.page == Page::Versions);
        hands.act(vec![]);
        for text in ["Обновить", "Стоит сейчас", "Вернуть", "23.12.2026"]
        {
            assert!(hands.find(text).is_some(), "нет «{text}»");
        }
    }

    #[test]
    fn device_names_are_short() {
        for (full, short) in [
            ("Микрофон (4- USB Microphone)", "USB Microphone"),
            ("Динамики (Realtek(R) Audio)", "Realtek(R) Audio"),
            ("Наушники (Bluetooth Headset)", "Bluetooth Headset"),
            ("Просто имя", "Просто имя"),
        ] {
            assert_eq!(short_name(full), short);
        }
    }
}
