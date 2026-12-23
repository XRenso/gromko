//! The tray icon. Some desktops have no tray: then the program exits together with its window.

use crate::{
    app::App,
    icon,
    lang::{self, Lang, tr},
    profiles,
    tray::{Event, Events, Item},
};
use anyhow::Result;
use ksni::{
    Icon, MenuItem, OfflineReason, ToolTip,
    blocking::{Handle, TrayMethods},
    menu::{CheckmarkItem, StandardItem, SubMenu},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering::Relaxed},
};

/// What the tray shows now.
#[derive(Clone, Default, PartialEq)]
struct Look {
    active: bool,
    /// Items with a check mark: text and state.
    checks: Vec<(Item, String, bool)>,
    voices: Vec<(Item, String, bool)>,
}

struct Slime {
    look: Look,
    events: Events,
    visible: Arc<AtomicBool>,
}

pub struct Tray {
    pub language: Lang,
    look: Look,
    /// `None`: this desktop has no tray at all.
    icon: Option<Handle<Slime>>,
    visible: Arc<AtomicBool>,
}

impl Tray {
    pub fn new(events: Events) -> Result<Self> {
        let visible = Arc::new(AtomicBool::new(true));
        let slime = Slime {
            look: Look::default(),
            events,
            visible: visible.clone(),
        };
        // With autostart we may be here earlier than the panel: it finds us later.
        let icon = slime.assume_sni_available(true).spawn().ok();
        Ok(Self {
            language: lang::current(),
            look: Look::default(),
            icon,
            visible,
        })
    }

    pub fn visible(&self) -> bool {
        self.icon.is_some() && self.visible.load(Relaxed)
    }

    pub fn sync(&mut self, app: &App) {
        let look = look(app);
        if self.look == look {
            return;
        }
        self.look = look.clone();
        if let Some(icon) = &self.icon {
            icon.update(|slime| slime.look = look);
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        if let Some(icon) = &self.icon {
            icon.shutdown().wait();
        }
    }
}

fn look(app: &App) -> Look {
    let plain = (
        Item::Plain,
        tr!("Normal").to_owned(),
        Item::Plain.checked(app),
    );
    let profiles = app.settings().profiles.iter().enumerate().map(|(i, p)| {
        let item = Item::Profile(i);
        // A single _ underlines a letter in a menu.
        let name = profiles::shown(&p.name).replace('_', "__");
        (item, name, item.checked(app))
    });
    Look {
        active: app.running(),
        checks: Item::CHECKS
            .map(|(item, text)| (item, lang::translate(text).to_owned(), item.checked(app)))
            .into(),
        voices: std::iter::once(plain).chain(profiles).collect(),
    }
}

fn button(item: Item, text: &str) -> MenuItem<Slime> {
    StandardItem {
        label: text.to_owned(),
        activate: Box::new(move |slime: &mut Slime| _ = slime.events.send(Event::Menu(item))),
        ..Default::default()
    }
    .into()
}

fn checks(items: &[(Item, String, bool)]) -> impl Iterator<Item = MenuItem<Slime>> {
    items.iter().cloned().map(|(item, label, checked)| {
        CheckmarkItem {
            label,
            checked,
            activate: Box::new(move |slime: &mut Slime| _ = slime.events.send(Event::Menu(item))),
            ..Default::default()
        }
        .into()
    })
}

impl ksni::Tray for Slime {
    fn id(&self) -> String {
        "gromko".to_owned()
    }

    fn title(&self) -> String {
        "Gromko".to_owned()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: "Gromko".to_owned(),
            ..Default::default()
        }
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        [22, 32, 64]
            .map(|size| {
                let mut data = icon::draw(size, self.look.active);
                // From RGBA to ARGB.
                data.as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .for_each(|p| p.rotate_right(1));
                Icon {
                    width: size as i32,
                    height: size as i32,
                    data,
                }
            })
            .into()
    }

    fn activate(&mut self, _: i32, _: i32) {
        self.events.send(Event::Menu(Item::Open));
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut menu = vec![button(Item::Open, tr!("Open")), MenuItem::Separator];
        menu.extend(checks(&self.look.checks));
        menu.push(
            SubMenu {
                label: tr!("Voice").to_owned(),
                submenu: checks(&self.look.voices).collect(),
                ..Default::default()
            }
            .into(),
        );
        menu.extend([MenuItem::Separator, button(Item::Quit, tr!("Quit"))]);
        menu
    }

    fn watcher_online(&self) {
        self.visible.store(true, Relaxed);
    }

    fn watcher_offline(&self, _: OfflineReason) -> bool {
        self.visible.store(false, Relaxed);
        true // keep waiting for the panel
    }
}
