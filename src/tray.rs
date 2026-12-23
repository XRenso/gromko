//! Main process: tray icon, sound, and opening the window on request.
//!
//! The window is a separate process. The graphics driver does not return memory after a window
//! closes. Only when the process ends is all of it released.

use crate::{
    app::App,
    lang::{self, tr},
    platform::{self, Tray, Waker, autostart},
    protocol::{self, Request, Snapshot},
    update,
};
use anyhow::{Context, Result};
use std::{
    io::BufReader,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{Receiver, Sender, channel},
    time::Duration,
};

/// With this flag the program starts itself as the window.
pub const WINDOW_FLAG: &str = "--window";

/// Runs the program. `hidden`: straight to the tray, without a window.
pub fn run(start: bool, hidden: bool) -> Result<()> {
    let (events, inbox) = Events::new();
    // An update renames the file of the running program: remember the right name now.
    update::exe()?;
    let first = events.clone();
    if !platform::claim_single_instance(move || first.send(Event::Menu(Item::Open)))? {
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
                        if !tray.visible() {
                            app.save();
                            return Ok(()); // nothing is left on the screen to open or quit us with
                        }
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
        // We must notice a lost microphone, so never sleep longer than a second.
        platform::sleep(Duration::from_secs(1));
    }
}

pub enum Event {
    Menu(Item),
    Window(Request),
    WindowClosed(u32),
}

/// An event queue that also wakes the main thread.
#[derive(Clone)]
pub struct Events {
    queue: Sender<Event>,
    waker: Waker,
}

impl Events {
    fn new() -> (Self, Receiver<Event>) {
        let (queue, inbox) = channel();
        (
            Self {
                queue,
                waker: Waker::new(),
            },
            inbox,
        )
    }

    /// `false` if the program is already exiting.
    pub fn send(&self, event: Event) -> bool {
        let sent = self.queue.send(event).is_ok();
        self.waker.wake();
        sent
    }
}

struct Window {
    process: Option<(Child, ChildStdin)>,
    events: Events,
}

impl Window {
    /// Opens the window or brings the open one to the front.
    fn open(&mut self, app: &App) -> Result<()> {
        platform::allow_focus();
        let hello = Snapshot {
            focus: true,
            ..app.snapshot()
        };
        if self.send(&hello) {
            return Ok(());
        }
        let mut child = Command::new(update::exe()?)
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
        if !sent {
            self.process = None;
        }
        sent
    }

    fn closed(&mut self, pid: u32) -> bool {
        // While this message was on its way, a new window may have opened.
        let old = self.process.take_if(|(child, _)| child.id() == pid);
        if let Some((mut child, stdin)) = old {
            drop(stdin);
            let _ = child.wait(); // on Linux a process stays in the list until somebody asks about it
            return true;
        }
        self.process.is_none()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item {
    Open,
    Quit,
    Sound,
    Denoise,
    /// Plain voice, no profile.
    Plain,
    Profile(usize),
}

impl Item {
    pub const CHECKS: [(Self, &'static str); 2] =
        [(Self::Sound, "Microphone"), (Self::Denoise, "Remove noise")];

    pub fn id(self) -> String {
        format!("{self:?}")
    }

    pub fn parse(id: &str) -> Option<Self> {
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

    pub fn checked(self, app: &App) -> bool {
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
        assert!(Item::Plain.checked(&app), "stale menu item");
        assert!(!Item::Sound.checked(&app));
    }
}
