//! The tray icon and its menu.

use crate::{
    app::App,
    icon,
    lang::{self, Lang, tr},
    profiles,
    tray::{Event, Events, Item},
};
use anyhow::Result;
use std::sync::Arc;
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu},
};

pub struct Tray {
    pub language: Lang,
    icon: TrayIcon,
    active: bool,
    checks: Vec<(Item, CheckMenuItem)>,
    /// The profile list changes at run time, so it lives separately.
    menu: Submenu,
    profiles: Vec<(String, CheckMenuItem)>,
}

impl Tray {
    pub fn new(events: Events) -> Result<Self> {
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

    /// Windows always has a place for the icon.
    pub fn visible(&self) -> bool {
        true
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
    pub fn sync(&mut self, app: &App) {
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

fn tray_image(active: bool) -> Result<Icon> {
    const SIZE: u32 = 32;
    Ok(Icon::from_rgba(icon::draw(SIZE, active), SIZE, SIZE)?)
}
