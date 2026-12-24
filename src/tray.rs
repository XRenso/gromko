//! Main process: tray icon, sound, and opening the window on request.
//!
//! The window is a separate process. The graphics driver does not return memory after a window
//! closes. Only when the process ends is all of it released.

use crate::{
    app::App,
    autostart, icon,
    lang::{self, Lang, tr},
    log, profiles,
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
use windows::Win32::UI::Shell::{
    NIF_INFO, NIIF_WARNING, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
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

/// With this flag the program starts itself as the window.
pub const WINDOW_FLAG: &str = "--window";

/// Runs the program. `hidden`: straight to the tray, without a window.
pub fn run(start: bool, hidden: bool) -> Result<()> {
    let (events, inbox) = Events::new();
    if !claim_single_instance(events.clone())? {
        return Ok(());
    }
    log::write(&format!(
        "Gromko {} started, {}",
        crate::update::CURRENT,
        log::system()
    ));
    let moved = autostart::repair();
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
                    app.stop();
                    log::write("Quit");
                    return Ok(()); // the window closes itself when its stdin ends
                }
                Event::Menu(Item::Open) => {
                    app.window_opened();
                    if let Err(e) = window.open(&app) {
                        app.report(tr!("The window did not open: {}", format!("{e:#}")));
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
        if tray.language != lang::current() {
            tray = Tray::new(events.clone())?;
        }
        tray.sync(&app);
        if let Some(text) = app.sound_lost() {
            tray.notify(tr!("People cannot hear you"), &text);
        }
        wait_for_messages();
    }
}

enum Event {
    Menu(Item),
    Window(Request),
    WindowClosed(u32),
}

/// An event queue that also wakes the main thread.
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

    /// `false` if the program is already exiting.
    fn send(&self, event: Event) -> bool {
        let sent = self.queue.send(event).is_ok();
        unsafe { PostThreadMessageW(self.thread, WM_NULL, 0, 0) };
        sent
    }
}

/// Sleeps until an event, but not longer than a second: we must notice a lost microphone.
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
    /// Opens the window or brings the open one to the front.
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
        let stdin = child.stdin.take().context("no stdin")?;
        let stdout = child.stdout.take().context("no stdout")?;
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

    /// `false` if there is no window.
    fn send(&mut self, snapshot: &Snapshot) -> bool {
        let Some((_, stdin)) = &mut self.process else {
            return false;
        };
        let sent = protocol::send(stdin, snapshot).is_ok();
        if !sent && let Some((child, _)) = self.process.take() {
            note_exit(child);
        }
        sent
    }

    fn closed(&mut self, pid: u32) -> bool {
        // While this message was on its way, a new window may have opened.
        let old = self.process.take_if(|(child, _)| child.id() == pid);
        let closed = old.is_some() || self.process.is_none();
        if let Some((child, _)) = old {
            note_exit(child);
        }
        closed
    }
}

/// A failure inside the graphics driver ends the window without a message, only with a code.
fn note_exit(mut child: Child) {
    std::thread::spawn(move || {
        if let Ok(status) = child.wait()
            && !status.success()
        {
            log::write(&format!("The window closed with an error: {status}"));
        }
    });
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Item {
    Open,
    Quit,
    Sound,
    Denoise,
    /// Plain voice, no profile.
    Plain,
    Profile(usize),
}

impl Item {
    const CHECKS: [(Self, &'static str); 2] =
        [(Self::Sound, "Microphone"), (Self::Denoise, "Remove noise")];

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
            Self::Open | Self::Quit => {} // the main loop does these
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
    language: Lang,
    icon: TrayIcon,
    active: bool,
    checks: Vec<(Item, CheckMenuItem)>,
    /// The profile list changes at run time, so it lives separately.
    menu: Submenu,
    profiles: Vec<(String, CheckMenuItem)>,
}

impl Tray {
    fn new(events: Events) -> Result<Self> {
        let button = |item: Item, text| MenuItem::with_id(item.id(), text, true, None);

        let menu = Menu::new();
        let mut checks = vec![];
        menu.append(&button(Item::Open, tr!("Open")))?;
        menu.append(&PredefinedMenuItem::separator())?;
        for (item, text) in Item::CHECKS {
            checks.push((item, check_item(item, lang::translate(text))));
            menu.append(&checks[checks.len() - 1].1)?;
        }
        let profiles = Submenu::new(tr!("Voice"), true);
        checks.push((Item::Plain, check_item(Item::Plain, tr!("Normal"))));
        profiles.append(&checks[checks.len() - 1].1)?;
        menu.append(&profiles)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&button(Item::Quit, tr!("Quit")))?;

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
            language: lang::current(),
            icon,
            active: false,
            checks,
            menu: profiles,
            profiles: vec![],
        })
    }

    /// Rebuilds the submenu if profiles were added, removed or renamed.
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
            // A single & underlines a letter in a Windows menu.
            let item = check_item(
                Item::Profile(i),
                &profiles::shown(&p.name).replace('&', "&&"),
            );
            let _ = self.menu.append(&item);
            self.profiles.push((p.name.clone(), item));
        }
    }

    /// Check marks and icon colour for the current state.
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

impl Tray {
    /// A Windows notification from our icon. During a full screen game Windows itself keeps it silent.
    fn notify(&self, title: &str, text: &str) -> bool {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: windows::Win32::Foundation::HWND(self.icon.window_handle()),
            uFlags: NIF_INFO,
            dwInfoFlags: NIIF_WARNING,
            ..Default::default()
        };
        copy_text(&mut data.szInfoTitle, title);
        copy_text(&mut data.szInfo, text);
        // The library hides the number of the icon. The window has only one icon, the numbers start
        // from 1, and a wrong number does nothing.
        (1..100).any(|id| {
            data.uID = id;
            unsafe { Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() }
        })
    }
}

/// Cuts a long text and always leaves a zero at the end.
fn copy_text(to: &mut [u16], text: &str) {
    let room = to.len() - 1;
    for (to, from) in to[..room].iter_mut().zip(text.encode_utf16()) {
        *to = from;
    }
}

fn check_item(item: Item, text: &str) -> CheckMenuItem {
    CheckMenuItem::with_id(item.id(), text, true, false, None)
}

/// A second copy would fight the first one for the microphone, so it only asks the first one to
/// show its window. `false`: we are the second copy and must exit.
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
    let signal = signal as usize; // a pointer cannot move into a thread, a number can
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

    /// Shows a real icon and a real notification: `cargo test notification -- --ignored`.
    #[test]
    #[ignore]
    fn notification_is_shown() {
        let tray = Tray::new(Events::new().0).unwrap();
        assert!(tray.notify("Gromko", &"test ".repeat(100)));
        wait_for_messages();
        std::thread::sleep(std::time::Duration::from_secs(3));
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
        assert!(Item::Plain.checked(&app), "stale menu item");
        assert!(!Item::Sound.checked(&app));
    }
}
