//! Основной процесс: иконка в трее, звук и запуск окна по просьбе.
//!
//! Окно живёт отдельным процессом. Драйвер видеокарты не отдаёт память после закрытия окна,
//! и только с завершением процесса она освобождается целиком.

use crate::{
    app::App,
    autostart, icon,
    protocol::{self, Request, Snapshot},
};
use anyhow::{Context, Result};
use std::{
    io::BufReader,
    process::{Child, ChildStdin, Command, Stdio},
    sync::Arc,
    sync::mpsc::{Receiver, Sender, channel},
};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu},
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, WAIT_OBJECT_0},
    System::Threading::{
        CreateEventW, GetCurrentThreadId, INFINITE, SetEvent, WaitForSingleObject,
    },
    UI::WindowsAndMessaging::{
        ASFW_ANY, AllowSetForegroundWindow, DispatchMessageW, MSG, MsgWaitForMultipleObjects,
        PM_REMOVE, PeekMessageW, PostThreadMessageW, QS_ALLINPUT, TranslateMessage, WM_NULL,
    },
};

/// С этим ключом программа запускает саму себя как окно.
pub const WINDOW_FLAG: &str = "--window";

/// Запускает программу. `hidden`: сразу в трей, без окна.
pub fn run(start: bool, hidden: bool) -> Result<()> {
    let (events, inbox) = Events::new();
    if !claim_single_instance(events.clone())? {
        return Ok(());
    }
    let moved = autostart::migrate();
    let mut app = App::new(start);
    if let Err(e) = moved {
        app.report(format!("{e:#}"));
    }
    let mut tray = Tray::new(events.clone())?;
    let mut window = Window {
        process: None,
        events: events.clone(),
    };
    if !hidden {
        events.send(Event::Menu(Item::Open));
    }

    loop {
        while let Ok(event) = inbox.try_recv() {
            match event {
                Event::Menu(Item::Quit) => {
                    app.save();
                    return Ok(()); // окно закроется само: его stdin оборвётся
                }
                Event::Menu(Item::Open) => {
                    app.window_opened();
                    if let Err(e) = window.open(&app) {
                        app.report(format!("окно не открылось: {e:#}"));
                    }
                }
                Event::Menu(item) => item.apply(&mut app),
                Event::Window(request) => app.handle(request),
                Event::WindowClosed(pid) => {
                    if window.closed(pid) {
                        app.window_closed();
                    }
                    continue;
                }
            }
            app.tick();
            window.update(&app);
        }
        app.tick();
        if app.restart_if_updated() {
            return Ok(());
        }
        if app.update_news() {
            window.update(&app);
        }
        tray.sync(&app);
        wait_for_messages();
    }
}

enum Event {
    Menu(Item),
    Window(Request),
    WindowClosed(u32),
}

/// Очередь событий, которая заодно будит основной поток.
#[derive(Clone)]
struct Events {
    queue: Sender<Event>,
    thread: u32,
}

impl Events {
    fn new() -> (Self, Receiver<Event>) {
        let (queue, inbox) = channel();
        (
            Self {
                queue,
                thread: unsafe { GetCurrentThreadId() },
            },
            inbox,
        )
    }

    /// `false`, если программа уже завершается.
    fn send(&self, event: Event) -> bool {
        let sent = self.queue.send(event).is_ok();
        unsafe { PostThreadMessageW(self.thread, WM_NULL, 0, 0) };
        sent
    }
}

/// Спит до события, но не дольше секунды: надо замечать, что микрофон отвалился.
fn wait_for_messages() {
    unsafe {
        MsgWaitForMultipleObjects(0, std::ptr::null(), 0, 1000, QS_ALLINPUT);
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

struct Window {
    process: Option<(Child, ChildStdin)>,
    events: Events,
}

impl Window {
    /// Открывает окно или поднимает уже открытое.
    fn open(&mut self, app: &App) -> Result<()> {
        unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        let hello = Snapshot {
            focus: true,
            ..app.snapshot()
        };
        if self.send(&hello) {
            return Ok(());
        }
        let mut child = Command::new(std::env::current_exe()?)
            .arg(WINDOW_FLAG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let stdin = child.stdin.take().context("нет stdin")?;
        let stdout = child.stdout.take().context("нет stdout")?;
        let (pid, events) = (child.id(), self.events.clone());
        std::thread::spawn(move || {
            protocol::receive(BufReader::new(stdout), |r| events.send(Event::Window(r)));
            events.send(Event::WindowClosed(pid));
        });
        self.process = Some((child, stdin));
        self.send(&hello);
        Ok(())
    }

    fn update(&mut self, app: &App) {
        if self.process.is_some() {
            self.send(&app.snapshot());
        }
    }

    /// `false`, если окна нет.
    fn send(&mut self, snapshot: &Snapshot) -> bool {
        let Some((_, stdin)) = &mut self.process else {
            return false;
        };
        let sent = protocol::send(stdin, snapshot).is_ok();
        if !sent {
            self.process = None;
        }
        sent
    }

    fn closed(&mut self, pid: u32) -> bool {
        // Пока приходило сообщение, могло открыться уже новое окно.
        let old = self.process.take_if(|(child, _)| child.id() == pid);
        old.is_some() || self.process.is_none()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Item {
    Open,
    Quit,
    Sound,
    Denoise,
    /// Обычный голос, без профиля.
    Plain,
    Profile(usize),
}

impl Item {
    const CHECKS: [(Self, &'static str); 2] =
        [(Self::Sound, "Микрофон"), (Self::Denoise, "Убирать шум")];

    fn id(self) -> String {
        format!("{self:?}")
    }

    fn parse(id: &str) -> Option<Self> {
        let number = id
            .strip_prefix("Profile(")
            .and_then(|rest| rest.strip_suffix(')'));
        if let Some(number) = number {
            return number.parse().ok().map(Self::Profile);
        }
        [Self::Open, Self::Quit, Self::Plain]
            .into_iter()
            .chain(Self::CHECKS.map(|(item, _)| item))
            .find(|item| item.id() == id)
    }

    fn apply(self, app: &mut App) {
        match self {
            Self::Open | Self::Quit => {} // это дело основного цикла
            Self::Sound => app.toggle_sound(),
            Self::Denoise => app.edit(|s| s.dsp.denoise.enabled ^= true),
            Self::Plain => app.edit(|s| s.select_profile(None)),
            Self::Profile(i) => app.edit(|s| s.select_profile(Some(i))),
        }
    }

    fn checked(self, app: &App) -> bool {
        let settings = app.settings();
        let dsp = &settings.dsp;
        match self {
            Self::Open | Self::Quit => false,
            Self::Sound => app.sound_on(),
            Self::Denoise => dsp.denoise.enabled,
            Self::Plain => !dsp.effects_on,
            Self::Profile(i) => settings
                .profiles
                .get(i)
                .is_some_and(|p| p.name == settings.profile),
        }
    }
}

struct Tray {
    icon: TrayIcon,
    active: bool,
    checks: Vec<(Item, CheckMenuItem)>,
    /// Список профилей меняется на ходу, поэтому живёт отдельно.
    menu: Submenu,
    profiles: Vec<(String, CheckMenuItem)>,
}

impl Tray {
    fn new(events: Events) -> Result<Self> {
        let button = |item: Item, text| MenuItem::with_id(item.id(), text, true, None);

        let menu = Menu::new();
        let mut checks = vec![];
        menu.append(&button(Item::Open, "Открыть"))?;
        menu.append(&PredefinedMenuItem::separator())?;
        for (item, text) in Item::CHECKS {
            checks.push((item, check_item(item, text)));
            menu.append(&checks[checks.len() - 1].1)?;
        }
        let profiles = Submenu::new("Голос", true);
        checks.push((Item::Plain, check_item(Item::Plain, "Обычный")));
        profiles.append(&checks[checks.len() - 1].1)?;
        menu.append(&profiles)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&button(Item::Quit, "Выход"))?;

        let menu_events = events.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
            if let Some(item) = Item::parse(&e.id().0) {
                menu_events.send(Event::Menu(item));
            }
        })));
        TrayIconEvent::set_event_handler(Some(move |e| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                events.send(Event::Menu(Item::Open));
            }
        }));

        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("Gromko")
            .with_icon(tray_image(false)?)
            .build()?;
        Ok(Self {
            icon,
            active: false,
            checks,
            menu: profiles,
            profiles: vec![],
        })
    }

    /// Пересобирает подменю, если профили добавили, удалили или переименовали.
    fn sync_profiles(&mut self, app: &App) {
        let profiles = &app.settings().profiles;
        if self
            .profiles
            .iter()
            .map(|(name, _)| name)
            .eq(profiles.iter().map(|p| &p.name))
        {
            return;
        }
        for (_, item) in self.profiles.drain(..) {
            let _ = self.menu.remove(&item);
        }
        for (i, p) in profiles.iter().enumerate() {
            // Одиночный & в меню Windows подчёркивает букву.
            let item = check_item(Item::Profile(i), &p.name.replace('&', "&&"));
            let _ = self.menu.append(&item);
            self.profiles.push((p.name.clone(), item));
        }
    }

    /// Галочки и цвет иконки под текущее состояние.
    fn sync(&mut self, app: &App) {
        self.sync_profiles(app);
        for (i, (_, check)) in self.profiles.iter().enumerate() {
            check.set_checked(Item::Profile(i).checked(app));
        }
        for (item, check) in &self.checks {
            let checked = item.checked(app);
            if check.is_checked() != checked {
                check.set_checked(checked);
            }
        }
        if self.active != app.running()
            && let Ok(image) = tray_image(app.running())
        {
            self.active = app.running();
            let _ = self.icon.set_icon(Some(image));
        }
    }
}

fn check_item(item: Item, text: &str) -> CheckMenuItem {
    CheckMenuItem::with_id(item.id(), text, true, false, None)
}

/// Вторая копия дралась бы с первой за микрофон, поэтому она лишь просит первую показать окно.
/// `false`: мы вторая копия, пора выходить.
fn claim_single_instance(events: Events) -> Result<bool> {
    let name: Vec<u16> = "Local\\gromko-open\0".encode_utf16().collect();
    let (signal, exists) = unsafe {
        let signal = CreateEventW(std::ptr::null(), 0, 0, name.as_ptr());
        (signal, GetLastError() == ERROR_ALREADY_EXISTS)
    };
    if signal.is_null() {
        return Err(std::io::Error::last_os_error().into());
    }
    if exists {
        unsafe {
            AllowSetForegroundWindow(ASFW_ANY);
            SetEvent(signal);
        }
        return Ok(false);
    }
    let signal = signal as usize; // указатель нельзя передать в поток, число можно
    std::thread::spawn(move || {
        while unsafe { WaitForSingleObject(signal as _, INFINITE) } == WAIT_OBJECT_0
            && events.send(Event::Menu(Item::Open))
        {}
    });
    Ok(true)
}

fn tray_image(active: bool) -> Result<Icon> {
    const SIZE: u32 = 32;
    Ok(Icon::from_rgba(icon::draw(SIZE, active), SIZE, SIZE)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_ids_are_understood() {
        let fixed = [Item::Open, Item::Quit, Item::Sound, Item::Denoise];
        for item in fixed.into_iter().chain([Item::Plain, Item::Profile(12)]) {
            assert_eq!(Item::parse(&item.id()), Some(item));
        }
        assert_eq!(Item::parse("Profile(x)"), None);
    }

    #[test]
    fn menu_items_change_settings_and_checks() {
        let mut app = App::new(false);
        for item in [Item::Denoise, Item::Denoise] {
            let before = item.checked(&app);
            item.apply(&mut app);
            assert_ne!(item.checked(&app), before);
        }
        Item::Profile(2).apply(&mut app);
        assert!(Item::Profile(2).checked(&app));
        assert!(!Item::Profile(0).checked(&app) && !Item::Plain.checked(&app));
        Item::Profile(999).apply(&mut app);
        assert!(Item::Plain.checked(&app), "устаревший пункт меню");
        assert!(!Item::Sound.checked(&app));
    }
}
