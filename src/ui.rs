//! The window, a separate process. Shows the last `Snapshot`, sends `Request`, never touches the sound.
//!
//! The size is fixed and there is no scrolling: the main page has only what people need every day,
//! the rest has its own pages. Hints live in a line at the bottom and cover nothing.

#[cfg(windows)]
use crate::platform::cable;
use crate::{
    dsp::{DenoiseModel, Effects},
    engine::DeviceInfo,
    lang::{self, Lang, tr},
    platform,
    profiles::{self, MAX_NAME, MY_VOICE},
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
/// The only colour in the window: the slime itself and everything about the voice.
const SLIME: Color32 = Color32::from_rgb(94, 156, 108);
const SICK: Color32 = Color32::from_rgb(176, 96, 88);
/// Selected and switched on.
const LIGHT: Color32 = Color32::from_rgb(232, 233, 237);
const TEXT: Color32 = Color32::from_rgb(232, 233, 237);
const MUTED: Color32 = Color32::from_rgb(163, 166, 177);
const BACK: Color32 = Color32::from_rgb(24, 25, 29);
const CARD: Color32 = Color32::from_rgb(36, 38, 44);
const CONTROL: Color32 = Color32::from_rgb(58, 61, 71);
const HOVER: Color32 = Color32::from_rgb(74, 78, 90);

const SIZE: [f32; 2] = [380.0, 540.0];
const MARGIN: i8 = 16;

mod icon {
    pub use crate::icon::{EYES_AND_MOUTH as FACE, SLIME as SHAPE};
    pub use crate::platform::icon::*;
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

/// A profile whose name is edited right in the list on the main page.
struct Renaming {
    index: usize,
    name: String,
    focused: bool,
}

struct Window {
    snapshots: Receiver<Snapshot>,
    state: Snapshot,
    /// The settings the user changes. We take others only when our own are already applied.
    settings: Settings,
    sent: Settings,
    seq: u64,
    asked: Instant,
    page: Page,
    tab: Tab,
    /// The profile name while it is being typed.
    name: Option<String>,
    renaming: Option<Renaming>,
    /// The trash was pressed once, waiting for confirmation.
    deleting: bool,
    #[cfg(windows)]
    cable: Arc<std::sync::Mutex<cable::Stage>>,
    /// When the hint about the default output last asked for the device list.
    #[cfg(windows)]
    rescanned: Option<Instant>,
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
            drop(tx); // the main process ended: the window sees this and closes
            ctx.request_repaint();
        });
        // The first snapshot is on its way, without it there is nothing to draw.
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
            #[cfg(windows)]
            cable: Arc::default(),
            #[cfg(windows)]
            rescanned: None,
            error: None,
        }
    }

    fn ask(&mut self, request: Request) {
        self.asked = Instant::now();
        // An error means that the main process closed: `receive` reports that.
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

    /// The sound changes while the slider moves, but devices only when it is released:
    /// each such edit restarts the sound.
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

    // ---- Main page ----

    fn home_ui(&mut self, ui: &mut egui::Ui) {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
            ui.set_height(28.0);
            if icon_button(ui, icon::SETTINGS, tr!("Settings")).clicked() {
                self.open(Page::Settings);
            }
            let newer = self.state.updates.newer().map(|r| r.version.clone());
            if let Some(version) = newer {
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if ui.button(tr!("Update to {}", version)).clicked() {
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
            switch(ui, tr!("Remove noise"), denoise);
        });
        card(ui, |ui| self.profiles_ui(ui));
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
            self.monitor_button(ui, ui.available_width());
        });
    }

    /// The slime is the microphone button. Its mouth opens with the voice, it sleeps without sound.
    fn mic_ui(&mut self, ui: &mut egui::Ui) {
        let s = &self.state;
        let stats = s.stats.as_ref();
        let latency = stats.and_then(|s| s.latency_ms);
        let (title, color) = match (s.sound_on, stats, latency) {
            (false, ..) => (tr!("Microphone is off"), CONTROL),
            (_, Some(_), Some(_)) => (tr!("People can hear you"), SLIME),
            (_, Some(_), None) => (tr!("The sound goes nowhere"), SICK),
            _ => (tr!("No sound"), SICK),
        };
        let level = loudness(stats.map_or(0.0, |s| s.peak_out));
        let on = s.sound_on;
        let no_output = !self.has_output();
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
                egui::WidgetInfo::selected(egui::Role::Switch, true, on, tr!("Microphone"))
            });
            let clicked = response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked();
            ui.label(RichText::new(title).size(18.0));
            let details = match latency {
                Some(ms) => tr!("Latency {} ms", format!("{ms:.0}")),
                // Without a cable the button below matters more than this hint.
                None if on || no_output => String::new(),
                None => tr!("Click to turn on").to_owned(),
            };
            if !details.is_empty() {
                ui.colored_label(MUTED, details);
            }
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
        #[cfg(windows)]
        self.cable_ui(ui);
    }

    #[cfg(windows)]
    fn cable_ui(&mut self, ui: &mut egui::Ui) {
        let found = self.has_output();
        let stage = self.cable.lock().map(|s| s.clone()).unwrap_or_default();
        match stage {
            // Only one end of the cable is there: the other one is turned off in Windows.
            cable::Stage::Idle if !found && self.virtual_mic().is_some() => {
                ui.colored_label(RED, tr!("Turn on \"CABLE Input\" in Windows"));
                self.sound_settings_button(ui);
            }
            cable::Stage::Idle if !found => {
                let why = "Other programs get your voice through the free VB-CABLE by VB-Audio.";
                ui.colored_label(MUTED, lang::translate(why));
                if ui.add(filled(tr!("Install VB-CABLE"), LIGHT)).clicked() {
                    self.install_cable(ui.ctx());
                }
            }
            cable::Stage::Idle => {}
            cable::Stage::Loading(part) => {
                let percent = format!("{:.0}", part * 100.0);
                ui.colored_label(MUTED, tr!("Downloading VB-CABLE… {}%", percent));
            }
            cable::Stage::Installing => {
                let what =
                    "Allow the installer to start, then press \"Install Driver\" in its window.";
                ui.colored_label(MUTED, lang::translate(what));
            }
            cable::Stage::Done if !found => {
                let what =
                    "VB-CABLE is installed. If the cable does not appear, restart the computer.";
                ui.colored_label(MUTED, lang::translate(what));
            }
            // The installer can make the cable the default output of the computer.
            cable::Stage::Done if self.state.cable_is_default => {
                let what = "The computer now plays into the cable. Choose your headphones as the output again.";
                ui.colored_label(MUTED, lang::translate(what));
                self.sound_settings_button(ui);
                self.rescan_later(ui.ctx());
            }
            cable::Stage::Done => {}
            cable::Stage::Failed(reason) => {
                ui.colored_label(RED, reason);
                if ui.button(tr!("Try again")).clicked() {
                    self.install_cable(ui.ctx());
                }
                if ui.button(tr!("Open the site")).clicked() {
                    self.launch("explorer", cable::SITE);
                }
            }
        }
    }

    #[cfg(windows)]
    fn sound_settings_button(&mut self, ui: &mut egui::Ui) {
        if ui.button(tr!("Open sound settings")).clicked() {
            self.launch("control", "mmsys.cpl,,0");
        }
    }

    #[cfg(windows)]
    fn launch(&mut self, program: &str, argument: &str) {
        let opened = start(program, argument);
        self.error = opened.err().map(|e| tr!("cannot open: {}", e));
    }

    /// The hint must go away by itself when the person fixes the output.
    #[cfg(windows)]
    fn rescan_later(&mut self, ctx: &egui::Context) {
        const PAUSE: Duration = Duration::from_secs(2);
        if self.rescanned.is_none_or(|t| t.elapsed() >= PAUSE) {
            self.rescanned = Some(Instant::now());
            self.ask(Request::RescanDevices);
        }
        ctx.request_repaint_after(PAUSE);
    }

    #[cfg(windows)]
    fn install_cable(&mut self, ctx: &egui::Context) {
        // The old choice is not connected, or there would be no button. From now on it is the new cable.
        self.settings.output = None;
        let (stage, ctx) = (self.cable.clone(), ctx.clone());
        std::thread::spawn(move || {
            cable::install(|now| {
                if let Ok(mut stage) = stage.lock() {
                    *stage = now;
                }
                ctx.request_repaint();
            });
            let _ = protocol::send(&mut io::stdout().lock(), &Request::RescanDevices);
        });
    }

    /// Is there a cable, or is the chosen output connected?
    fn has_output(&self) -> bool {
        let chosen = self.settings.output.as_ref();
        self.state.auto_output.is_some() || self.state.outputs.iter().any(|d| Some(&d.id) == chosen)
    }

    /// What other programs call the virtual microphone.
    fn virtual_mic(&self) -> Option<&str> {
        if self.state.own_mic {
            return Some("Gromko");
        }
        let mic = self
            .state
            .inputs
            .iter()
            .find(|d| d.name.contains("VB-Audio"))?;
        Some(mic.name.split(" (").next().unwrap_or(&mic.name))
    }

    fn profiles_ui(&mut self, ui: &mut egui::Ui) {
        let chosen = self.settings.profile().is_some();
        row(ui, tr!("Voice"), |ui| {
            if chosen && ui.button(tr!("Tune")).clicked() {
                self.open(Page::Voice);
            }
            if !self.settings.profiles.is_empty() {
                let hint = RichText::new(tr!("right click: menu")).size(13.0);
                ui.label(hint.color(MUTED));
            }
        });
        let has_output = self.has_output();
        let s = &mut self.settings;
        // While the sound goes nowhere, it is too early to tune the voice.
        let offer = has_output && s.profiles.iter().all(|p| p.name != MY_VOICE);
        // Below stay the "Hear myself" button, the gaps and, if needed, calibration.
        let below = if offer { 104.0 } else { 70.0 };
        let list =
            egui::ScrollArea::vertical().max_height((ui.available_height() - below).max(30.0));
        list.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                if chip(ui, tr!("Normal"), !chosen).clicked() {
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
                    let chip = chip(ui, profiles::shown(&p.name), p.name == s.profile);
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
                            name: profiles::shown(&s.profiles[i].name).to_owned(),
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
                    self.name = Some(profiles::shown(&s.profile).to_owned());
                }
            });
        });
        if offer && wide_button(ui, tr!("Tune for my voice"), CONTROL).clicked() {
            self.open(Page::Calibration);
        }
    }

    fn monitor_button(&mut self, ui: &mut egui::Ui, width: f32) {
        let on = self.state.monitor;
        let text = if on {
            tr!("Hearing myself")
        } else {
            tr!("Hear myself")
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
            tr!(
                "Your voice with effects in your headphones. With speakers the microphone will howl."
            ),
        );
        if button.clicked() {
            self.ask(Request::Monitor(!on));
        }
    }

    // ---- Voice ----

    fn voice_ui(&mut self, ui: &mut egui::Ui) {
        if self.settings.profile().is_none() {
            self.open(Page::Home); // the profile was changed from the tray
            return;
        }
        ui.horizontal(|ui| {
            if icon_button(ui, icon::BACK, tr!("Back")).clicked() {
                self.finish_name();
                self.open(Page::Home);
            }
            self.name_ui(ui);
        });
        ui.add_space(4.0);
        let tabs = [
            (Tab::Quality, tr!("Quality")),
            (Tab::Effects, tr!("Effects")),
            (Tab::Headset, tr!("Old microphone")),
        ];
        segments(ui, &mut self.tab, &tabs);
        ui.add_space(4.0);
        let effects = &mut self.settings.dsp.effects;
        match self.tab {
            Tab::Quality => {
                quality_ui(ui, effects);
                ui.add_space(6.0);
                let auto = wide_button(ui, tr!("Tune automatically"), CONTROL);
                explain(
                    ui,
                    &auto,
                    tr!("You say one phrase, and the program sets up the \"My voice\" profile."),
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
                let reset = egui::Button::new(tr!("Reset"))
                    .corner_radius(10)
                    .min_size(egui::vec2(100.0, 40.0));
                let reset = ui.add(reset);
                explain(ui, &reset, tr!("Return the profile to its first state."));
                if reset.clicked() {
                    self.settings.reset_profile();
                }
            });
            hint_ui(ui, tr!("Point at a setting to see what it does."));
        });
    }

    fn finish_name(&mut self) {
        if let Some(name) = self.name.take()
            && let Some(i) = self.settings.profile_index()
        {
            self.settings.rename_profile(i, &name);
        }
    }

    /// The name is edited right in the header, with the trash next to it.
    fn name_ui(&mut self, ui: &mut egui::Ui) {
        let mut name = self
            .name
            .clone()
            .unwrap_or_else(|| profiles::shown(&self.settings.profile).to_owned());
        let trash = if self.deleting { 92.0 } else { 40.0 };
        let edit = egui::TextEdit::singleline(&mut name)
            .font(FontId::proportional(17.0))
            .char_limit(MAX_NAME)
            .desired_width(ui.available_width() - trash);
        let edit = ui.add(edit);
        explain(ui, &edit, tr!("Profile name. Click to change it."));
        if edit.changed() {
            self.name = Some(name);
        }
        if edit.lost_focus() {
            self.finish_name();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if self.deleting {
                let sure = ui.button(RichText::new(tr!("Delete?")).color(RED));
                if sure.clicked() {
                    self.name = None;
                    if let Some(i) = self.settings.profile_index() {
                        self.settings.remove_profile(i);
                    }
                    self.open(Page::Home);
                } else if sure.clicked_elsewhere() {
                    self.deleting = false;
                }
            } else if icon_button(ui, icon::DELETE, tr!("Delete the profile")).clicked() {
                self.deleting = true;
            }
        });
    }

    // ---- Calibration ----

    fn calibration_ui(&mut self, ui: &mut egui::Ui) {
        if header(ui, tr!("My voice")) {
            self.ask(Request::Calibrate(false));
            self.open(Page::Home);
            return;
        }
        ui.add_space(12.0);
        let big = |text: &str| RichText::new(text).size(22.0);
        let phrase =
            |ui: &mut egui::Ui| {
                ui.label(big(tr!("Say it out loud")));
                ui.add_space(4.0);
                card(ui, |ui| {
                    ui.label(RichText::new(tr!(
                    "Hi, can you hear me? I am joining now, please wait a couple of seconds."
                )).size(20.0));
                });
                ui.add_space(8.0);
            };
        match self.state.calibration.clone() {
            None => {
                phrase(ui);
                if !self.state.sound_on {
                    ui.colored_label(RED, tr!("The microphone is off."));
                    if wide_button(ui, tr!("Turn the microphone on"), CONTROL).clicked() {
                        self.ask(Request::ToggleSound);
                    }
                } else if wide_button(ui, tr!("Start"), LIGHT).clicked() {
                    self.ask(Request::Calibrate(true));
                }
            }
            // The bar takes the place of the button, so the page does not jump.
            Some(Calibration::Speak(done)) => {
                phrase(ui);
                ui.add_space(12.0);
                bar(ui, done, SLIME);
                ui.colored_label(MUTED, tr!("Listening…"));
            }
            Some(Calibration::Done(notes)) => {
                ui.label(big(tr!("Done")));
                ui.add_space(4.0);
                card(ui, |ui| {
                    for note in notes {
                        ui.label(format!("• {note}"));
                    }
                });
                ui.add_space(8.0);
                ui.colored_label(MUTED, tr!("Turn on \"Hear myself\" and compare:"));
                let s = &mut self.settings;
                let mine = s.profiles.iter().position(|p| p.name == MY_VOICE);
                let mut on = s.profile == MY_VOICE;
                let was = on;
                segments(ui, &mut on, &[(false, tr!("Before")), (true, tr!("After"))]);
                if on != was {
                    s.select_profile(mine.filter(|_| on));
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                    if wide_button(ui, tr!("Good"), LIGHT).clicked() {
                        self.settings.select_profile(mine);
                        self.ask(Request::Calibrate(false));
                        self.open(Page::Home);
                    }
                    self.monitor_button(ui, ui.available_width());
                });
            }
            Some(Calibration::Failed(reason)) => {
                ui.label(big(tr!("It did not work")));
                ui.colored_label(MUTED, reason);
                ui.add_space(12.0);
                if wide_button(ui, tr!("Try again"), LIGHT).clicked() {
                    self.ask(Request::Calibrate(true));
                }
            }
        }
    }

    // ---- Settings ----

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        if header(ui, tr!("Settings")) {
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
                tr!("Microphone"),
                tr!("Your real microphone."),
                &mut own.input,
                &s.inputs,
                s.auto_input.as_deref(),
            );
            picker(
                ui,
                tr!("Headphones"),
                tr!("Where \"Hear myself\" plays."),
                &mut own.monitor,
                &s.outputs,
                s.auto_monitor.as_deref(),
            );
            if !s.own_mic {
                // The chosen output is gone: the sound goes to the cable, so show the cable.
                let gone = |id: &String| s.outputs.iter().all(|d| d.id != *id);
                let shown = own.output.clone();
                let shown = shown.filter(|id| s.auto_output.is_none() || !gone(id));
                let mut output = shown.clone();
                picker(
                    ui,
                    tr!("Output"),
                    tr!("The virtual cable that other programs take the sound from."),
                    &mut output,
                    &s.outputs,
                    s.auto_output.as_deref(),
                );
                if output != shown {
                    own.output = output;
                }
            }
            if let Some(name) = virtual_mic {
                ui.colored_label(
                    MUTED,
                    tr!("In Discord and games choose the microphone \"{}\".", name),
                );
            }
        });
        card(ui, |ui| {
            let model = &mut own.dsp.denoise.model;
            let line = ui.horizontal(|ui| {
                ui.label(tr!("Denoiser"));
                ui.add_space(70.0);
                let models = [
                    (DenoiseModel::Strong, tr!("Strong")),
                    (DenoiseModel::Light, tr!("Light")),
                ];
                segments(ui, model, &models);
            });
            explain(
                ui,
                &line.response,
                tr!(
                    "Strong removes the keyboard and the mouse. Light saves the processor and is 20 ms faster."
                ),
            );
            let level = switch(ui, tr!("Steady volume"), &mut own.dsp.level.enabled);
            explain(
                ui,
                &level,
                tr!("Makes a quiet microphone louder by itself. Better leave it on."),
            );
            let start = match cfg!(windows) {
                true => tr!("Start with Windows"),
                false => tr!("Start with the computer"),
            };
            let start = switch(ui, start, &mut autostart);
            explain(ui, &start, tr!("Straight to the tray and with sound."));
            knob(
                ui,
                tr!("Click guard"),
                tr!("If you hear clicks in a game, add more. Less means lower latency."),
                Slider::new(&mut own.buffer_ms, 3.0..=40.0)
                    .step_by(1.0)
                    .custom_formatter(|v, _| tr!("{} ms", format!("{v:.0}"))),
            );
            changed = start.clicked();
        });
        if changed {
            self.ask(Request::Autostart(autostart));
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
            ui.horizontal(|ui| {
                if ui.button(tr!("Version {}", update::CURRENT)).clicked() {
                    self.ask(Request::CheckUpdates);
                    self.open(Page::Versions);
                }
                // Its own name in its own language: people look for what they can read.
                let (name, other) = match lang::current() {
                    Lang::Russian => ("English", Lang::English),
                    Lang::English => ("Русский", Lang::Russian),
                };
                if ui.button(name).clicked() {
                    self.settings.language = Some(other);
                }
                if let Some(s) = &self.state.stats {
                    let load = s.load * 100.0;
                    let text = tr!("{}% core · {} glitches", format!("{load:.0}"), s.glitches);
                    ui.colored_label(MUTED, text);
                }
            });
            ui.horizontal(|ui| {
                if ui.button(tr!("Find devices")).clicked() {
                    self.ask(Request::RescanDevices);
                }
                if self.settings.missing_standard().next().is_some()
                    && ui.button(tr!("Restore profiles")).clicked()
                {
                    self.settings.restore_standard();
                }
            });
            hint_ui(
                ui,
                tr!("Closing the window hides it in the tray, the microphone keeps working."),
            );
        });
    }

    fn versions_ui(&mut self, ui: &mut egui::Ui) {
        if header(ui, tr!("Versions")) {
            self.open(Page::Settings);
            return;
        }
        ui.add_space(4.0);
        let updates = self.state.updates.clone();
        let mut install = None;
        // The bar takes the place of the hint, so the list does not jump.
        match &updates.stage {
            Stage::Loading(part) => {
                ui.colored_label(
                    MUTED,
                    tr!("Downloading… {}%", format!("{:.0}", part * 100.0)),
                );
                bar(ui, *part, SLIME);
            }
            Stage::Ready => _ = ui.colored_label(MUTED, tr!("Restarting…")),
            Stage::Failed(reason) => _ = ui.colored_label(RED, reason),
            Stage::Checking if updates.releases.is_empty() => {
                ui.colored_label(MUTED, tr!("Looking for versions…"));
            }
            Stage::Idle if updates.releases.is_empty() => {
                ui.colored_label(MUTED, tr!("There are no versions on GitHub yet."));
            }
            _ => {
                let text = tr!(
                    "The program will restart and the sound will stop for a few seconds. Your settings and profiles will stay."
                );
                ui.colored_label(MUTED, text);
            }
        }
        ui.add_space(6.0);
        if updates.releases.is_empty() {
            if !updates.busy() && ui.button(tr!("Check again")).clicked() {
                self.ask(Request::CheckUpdates);
            }
            return;
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            for release in &updates.releases {
                card(ui, |ui| {
                    row(ui, &release.version, |ui| {
                        if release.version == update::CURRENT {
                            ui.colored_label(MUTED, tr!("Installed"));
                        } else {
                            let newer = release.is_newer();
                            let (text, fill) = match newer {
                                true => (tr!("Update"), LIGHT),
                                false => (tr!("Go back"), CONTROL),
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
        lang::set(self.settings.language);
        self.settings.keep_profile();
        self.send_changes(ctx.input(|i| i.pointer.any_down()));

        // Without sound the window sleeps. Without focus (a game is running) it updates once a second.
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
        tr!("Bass"),
        tr!("Right: a lower, fuller voice. Left: less boom and mumbling."),
        around_zero(&mut v.bass_db),
    );
    knob(
        ui,
        tr!("Clarity"),
        tr!("Right: words are easier to understand. Left: softer and duller."),
        around_zero(&mut v.clarity_db),
    );
    knob(
        ui,
        tr!("Density"),
        tr!("Quiet words get louder, shouts get quieter. A lot: like a radio host."),
        percent(&mut v.density),
    );
    knob(
        ui,
        tr!("Soft \"s\" and \"sh\""),
        tr!("Removes the whistle if hissing sounds hurt your ears."),
        percent(&mut v.soften),
    );
    knob(
        ui,
        tr!("Volume"),
        tr!("How loud you are for other people. Too loud gets smoothed, not distorted."),
        around_zero(&mut v.volume_db),
    );
}

fn fun_ui(ui: &mut egui::Ui, e: &mut Effects) {
    let v = &mut e.voice;
    knob(
        ui,
        tr!("Voice pitch"),
        tr!("Right: squeaky, like helium. Left: low, like a monster."),
        around_zero(&mut v.pitch),
    );
    knob(
        ui,
        tr!("Robot"),
        tr!("A metallic voice on one note."),
        percent(&mut v.robot),
    );
    knob(
        ui,
        tr!("Echo"),
        tr!("Words repeat, like in the mountains."),
        percent(&mut v.echo),
    );
    knob(
        ui,
        tr!("Room"),
        tr!("A little: a normal room. A lot: an empty hall or a cave."),
        percent(&mut v.room),
    );
}

fn headset_ui(ui: &mut egui::Ui, e: &mut Effects) {
    let h = &mut e.headset;
    let on = switch(ui, tr!("Cheap headset sound"), &mut h.enabled);
    explain(
        ui,
        &on,
        tr!("Like Skype in the 2010s: rasp, hiss and sound from a box."),
    );
    if !h.enabled {
        return;
    }
    knob(
        ui,
        tr!("How bad"),
        tr!("The main knob: makes everything below stronger or weaker at once."),
        percent(&mut h.badness),
    );
    knob(
        ui,
        tr!("Rasp"),
        tr!("As if you shout right into the microphone."),
        Slider::new(&mut h.drive_db, 0.0..=40.0).step_by(1.0),
    );
    knob(
        ui,
        tr!("Box"),
        tr!("A nasal sound, like from a plastic case."),
        Slider::new(&mut h.nasal_db, 0.0..=18.0).step_by(1.0),
    );
    knob(
        ui,
        tr!("Hiss"),
        tr!("A constant \"shhh\" in the background."),
        percent(&mut h.hiss),
    );
    knob(
        ui,
        tr!("Hum"),
        tr!("A low hum in the background, like from a bad wire."),
        percent(&mut h.hum),
    );
    knob(
        ui,
        tr!("Connection"),
        tr!("Left: digital grinding, like on bad internet."),
        Slider::new(&mut h.lofi_rate_hz, 4000.0..=48_000.0)
            .logarithmic(true)
            .custom_formatter(|v, _| tr!("{}k", format!("{:.0}", v / 1000.0))),
    );
}

/// What to do with a profile in the list.
enum Action {
    Select,
    Tune,
    StartRename,
    Rename,
    Copy,
    Remove,
}

/// The right click menu. Delete is one step deeper, so that nobody hits it by accident.
fn profile_menu(ui: &mut egui::Ui) -> Option<Action> {
    let mut chosen = None;
    for (text, action) in [
        (tr!("Tune"), Action::Tune),
        (tr!("Rename"), Action::StartRename),
        (tr!("Make a copy"), Action::Copy),
    ] {
        if ui.button(text).clicked() {
            chosen = Some(action);
        }
    }
    ui.menu_button(tr!("Delete"), |ui| {
        let sure = ui.button(RichText::new(tr!("Yes, delete")).color(RED));
        if sure.clicked() {
            chosen = Some(Action::Remove);
        }
    });
    chosen
}

/// Edits the name right in the list. `true`: typing is over. Esc keeps the old name.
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
        renaming.name.clear(); // an empty name is not accepted
    }
    done
}

fn icons() -> FontFamily {
    FontFamily::Name("icons".into())
}

/// Colours, fonts and spacing of the whole window.
fn paint(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut fonts = egui::FontDefinitions::default();
    let usual = fonts.families[&FontFamily::Proportional].clone();
    fonts.families.insert(icons(), usual);
    for (name, file, family) in [
        ("text", platform::FONT, FontFamily::Proportional),
        ("symbols", platform::ICON_FONT, icons()),
    ] {
        if let Some(font) = file.and_then(|file| std::fs::read(file).ok()) {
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

/// A hint for what is under the mouse or selected with the keyboard. `hint_ui` shows it.
fn explain(ui: &egui::Ui, response: &egui::Response, tip: &'static str) {
    if ui.rect_contains_pointer(response.rect) || response.has_focus() {
        ui.data_mut(|d| d.insert_temp(egui::Id::unique("hint"), tip));
    }
}

/// The hint line. It always has its place, so the page does not jump.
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

/// Page header. `true`: "back" was pressed.
fn header(ui: &mut egui::Ui, title: &str) -> bool {
    ui.horizontal(|ui| {
        let back = icon_button(ui, icon::BACK, tr!("Back")).clicked();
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

/// The same slime as on the icon. `awake`: 0 sleeps, 1 is awake. `mouth`: how open it is, 0..1.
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
    // The eyes and the mouth shrink to their middle: when closed, they are just lines.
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

/// Dark text on a light background.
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

/// A switch across the whole width: exactly one option is selected.
fn segments<T: Copy + PartialEq>(ui: &mut egui::Ui, value: &mut T, all: &[(T, &str)]) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        // Share the space by label length, or a long label does not fit.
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

/// Label on the left, controls on the right. Inside `add` the order is right to left.
fn row<R>(ui: &mut egui::Ui, text: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.label(text);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add)
            .inner
    })
    .inner
}

/// A row with a switch. A click anywhere in the row works.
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

/// A setting in one row: label, slider, value.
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

/// More or less than normal: zero is in the middle.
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

/// A peak as a part of the scale: from -60 to 0 dB.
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

/// "Microphone (4- USB Microphone)" → "USB Microphone".
fn short_name(name: &str) -> &str {
    let inner = name
        .split_once('(')
        .and_then(|(_, rest)| rest.strip_suffix(')'))
        .unwrap_or(name);
    // Windows numbers identical devices: "4- ".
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
        None => auto.map_or(tr!("Not found"), short_name),
        Some(id) => devices
            .iter()
            .find(|d| d.id == *id)
            .map_or(tr!("Disconnected"), |d| short_name(&d.name)),
    };
    let line = ui.horizontal(|ui| {
        ui.label(label);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            egui::ComboBox::from_id_salt(label)
                .width(214.0)
                .truncate()
                .selected_text(current)
                .show_ui(ui, |ui| {
                    ui.selectable_value(selected, None, tr!("Choose automatically"));
                    for d in devices {
                        ui.selectable_value(selected, Some(d.id.clone()), &d.name);
                    }
                });
        });
    });
    explain(ui, &line.response, tip);
}

#[cfg(windows)]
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
                knob(ui, "Bass", "Lower voice", around_zero(&mut 0.0));
                hint_ui(ui, "Point");
            });
            output.textures_delta.clear();
            seen = format!("{:?}", output.shapes);
        }
        assert!(seen.contains("Bass"), "no label");
        assert!(seen.contains("Lower voice"), "no hint");
        assert!(!seen.contains("Point"));
    }

    /// A page that the test clicks and types into.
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
            // A menu does not appear at once, so after the events we run a few more frames.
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
                    Page::Settings => self.window.settings_ui(ui),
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
                .unwrap_or_else(|| panic!("not on the page: {text}"));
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

        hands.click("Skype 2011", Secondary);
        hands.click("Rename", Primary);
        hands.key(Key::A, Modifiers::COMMAND);
        hands.act(vec![egui::Event::Text("Grandpa".into())]);
        hands.key(Key::Enter, Modifiers::NONE);
        assert_eq!(hands.names(), ["Grandpa", "CS 1.6 kid", "Walkie-talkie"]);
        assert_eq!(
            hands.window.settings.profile, "",
            "the voice did not switch"
        );

        hands.click("Grandpa", Secondary);
        hands.click("Rename", Primary);
        hands.act(vec![egui::Event::Text("!".into())]);
        hands.key(Key::Escape, Modifiers::NONE);
        assert_eq!(hands.names()[0], "Grandpa", "Esc cancels");

        hands.click("Walkie-talkie", Secondary);
        hands.click("Delete", Primary);
        assert_eq!(hands.names().len(), 3, "asks first");
        hands.click("Yes, delete", Primary);
        assert_eq!(hands.names(), ["Grandpa", "CS 1.6 kid"]);

        hands.click("Grandpa", Secondary);
        hands.click("Make a copy", Primary);
        assert_eq!(hands.names(), ["Grandpa", "Grandpa 2", "CS 1.6 kid"]);
        assert_eq!(hands.window.settings.profile, "Grandpa 2");
        assert!(hands.find("Make a copy").is_none(), "the menu closed");

        hands.click("Grandpa", Secondary);
        hands.click("Tune", Primary);
        assert!(hands.window.page == Page::Voice);
        assert_eq!(hands.window.settings.profile, "Grandpa");
    }

    #[test]
    fn update_and_rollback_are_one_click_away() {
        use crate::update::Release;
        let mut hands = Hands::new();
        assert!(hands.find("Update to 99.0.0").is_none());
        hands.window.state.updates.releases = ["99.0.0", update::CURRENT, "0.0.1"]
            .map(Release::sample)
            .into();
        hands.act(vec![]);
        hands.click("Update to 99.0.0", egui::PointerButton::Primary);
        assert!(hands.window.page == Page::Versions);
        hands.act(vec![]);
        for text in ["Update", "Installed", "Go back", "23.12.2026"] {
            assert!(hands.find(text).is_some(), "not on the page: {text}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn removed_cable_can_be_installed_again() {
        let mut hands = Hands::new();
        hands.window.settings.output = Some("removed".into());
        hands.act(vec![]);
        assert!(hands.find("Install VB-CABLE").is_some());
        hands.window.state.outputs = vec![crate::engine::DeviceInfo {
            id: "removed".into(),
            name: "Back again".into(),
        }];
        hands.act(vec![]);
        assert!(hands.find("Install VB-CABLE").is_none());
    }

    /// A missing letter or icon shows up as an empty box.
    #[test]
    fn every_character_has_a_picture() {
        let hands = Hands::new();
        let absent = |text: &str, family: FontFamily| -> String {
            let font = FontId::new(15.0, family);
            let missing = |c: &char| !hands.ctx.fonts_mut(|f| f.has_glyph(&font, *c));
            text.chars().filter(missing).collect()
        };
        for icon in [icon::SETTINGS, icon::BACK, icon::HEADPHONES, icon::DELETE] {
            assert_eq!(absent(icon, icons()), "");
        }
        let texts = include_str!("../lang/ru.txt").replace(['\r', '\n'], "");
        assert_eq!(absent(&texts, FontFamily::Proportional), "");
    }

    #[cfg(windows)]
    #[test]
    fn hint_after_the_cable_goes_away() {
        let hint =
            "The computer now plays into the cable. Choose your headphones as the output again.";
        let mut hands = Hands::new();
        hands.window.state.auto_output = Some("CABLE Input (VB-Audio Virtual Cable)".into());
        hands.window.state.cable_is_default = true;
        hands.act(vec![]);
        assert!(hands.find(hint).is_none(), "only after the installation");
        *hands.window.cable.lock().unwrap() = cable::Stage::Done;
        hands.act(vec![]);
        assert!(hands.find(hint).is_some());
        hands.window.state.cable_is_default = false;
        hands.act(vec![]);
        assert!(hands.find(hint).is_none());
    }

    #[test]
    fn new_cable_replaces_the_old_output() {
        let mut hands = Hands::new();
        hands.window.page = Page::Settings;
        hands.window.settings.output = Some("removed".into());
        hands.act(vec![]);
        assert!(hands.find("Disconnected").is_some());
        hands.window.state.auto_output = Some("CABLE Input (VB-Audio Virtual Cable)".into());
        hands.act(vec![]);
        assert!(hands.find("Disconnected").is_none());
        assert!(hands.find("VB-Audio Virtual Cable").is_some());
    }

    #[test]
    fn device_names_are_short() {
        for (full, short) in [
            ("Микрофон (4- USB Microphone)", "USB Microphone"),
            ("Динамики (Realtek(R) Audio)", "Realtek(R) Audio"),
            ("Наушники (Bluetooth Headset)", "Bluetooth Headset"),
            ("Just a name", "Just a name"),
        ] {
            assert_eq!(short_name(full), short);
        }
    }
}
