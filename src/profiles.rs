//! Профили голоса: именованные наборы эффектов. Стандартные ничем не отличаются от своих:
//! их можно менять, переименовывать и удалять. Правки сразу попадают в выбранный профиль.

use crate::{
    dsp::{Effects, HeadsetParams, VoiceParams},
    settings::Settings,
};
use serde::{Deserialize, Serialize};

pub const MAX_NAME: usize = 20;
/// Сюда складывает результат автонастройка.
pub const MY_VOICE: &str = "Мой голос";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    #[serde(default)]
    pub effects: Effects,
}

/// С чем программа поставляется. Новый стандартный профиль: ещё одна строка здесь.
pub fn standard() -> Vec<Profile> {
    [
        ("Скайп 2011", HeadsetParams::SKYPE_2011),
        ("Школьник в CS 1.6", HeadsetParams::CS_16),
        ("Рация", HeadsetParams::RADIO),
    ]
    .map(|(name, headset)| Profile {
        name: name.into(),
        effects: Effects {
            voice: VoiceParams::default(),
            headset,
        },
    })
    .into()
}

impl Settings {
    /// Выбранный профиль. `None`: обычный голос без эффектов.
    pub fn profile(&self) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.name == self.profile)
    }

    /// `None`: обычный голос.
    pub fn select_profile(&mut self, index: Option<usize>) {
        match index.and_then(|i| self.profiles.get(i)) {
            Some(p) => {
                self.dsp.effects = p.effects;
                self.dsp.effects_on = true;
                self.profile = p.name.clone();
            }
            None => {
                self.dsp.effects_on = false;
                self.profile.clear();
            }
        }
    }

    /// Записывает ручки в выбранный профиль.
    pub fn keep_profile(&mut self) {
        let effects = self.dsp.effects;
        if let Some(p) = self.profiles.iter_mut().find(|p| p.name == self.profile) {
            p.effects = effects;
        }
    }

    /// Новый профиль: копия выбранного или чистый лист.
    pub fn add_profile(&mut self) {
        let effects = self.profile().map(|p| p.effects).unwrap_or_default();
        let name = self.free_name("Новый профиль", None);
        self.profiles.push(Profile { name, effects });
        self.select_profile(Some(self.profiles.len() - 1));
    }

    /// Копия встаёт рядом с оригиналом и сразу выбирается.
    pub fn copy_profile(&mut self, index: usize) {
        let Some(original) = self.profiles.get(index) else {
            return;
        };
        let effects = original.effects;
        let name = self.free_name(&original.name, None);
        self.profiles.insert(index + 1, Profile { name, effects });
        self.select_profile(Some(index + 1));
    }

    pub fn rename_profile(&mut self, index: usize, name: &str) {
        if name.trim().is_empty() || index >= self.profiles.len() {
            return;
        }
        let name = self.free_name(name, Some(index));
        let old = std::mem::replace(&mut self.profiles[index].name, name.clone());
        if self.profile == old {
            self.profile = name;
        }
    }

    /// Если удалить выбранный профиль, дальше звучит обычный голос.
    pub fn remove_profile(&mut self, index: usize) {
        if index < self.profiles.len() && self.profiles.remove(index).name == self.profile {
            self.select_profile(None);
        }
    }

    /// Место выбранного профиля в списке.
    pub fn profile_index(&self) -> Option<usize> {
        self.profiles.iter().position(|p| p.name == self.profile)
    }

    /// Стандартный профиль возвращает к заводскому виду, свой обнуляет.
    pub fn reset_profile(&mut self) {
        let factory = standard().into_iter().find(|p| p.name == self.profile);
        self.dsp.effects = factory.map(|p| p.effects).unwrap_or_default();
        self.keep_profile();
    }

    /// Результат автонастройки. Весёлые эффекты, если их туда добавили, не трогаем.
    pub fn set_my_voice(&mut self, tuned: VoiceParams) {
        let found = self.profiles.iter().position(|p| p.name == MY_VOICE);
        let index = found.unwrap_or_else(|| {
            self.profiles.insert(
                0,
                Profile {
                    name: MY_VOICE.into(),
                    effects: Effects::default(),
                },
            );
            0
        });
        let voice = &mut self.profiles[index].effects.voice;
        *voice = VoiceParams {
            pitch: voice.pitch,
            robot: voice.robot,
            echo: voice.echo,
            room: voice.room,
            ..tuned
        };
        self.select_profile(Some(index));
    }

    pub fn missing_standard(&self) -> impl Iterator<Item = Profile> {
        standard()
            .into_iter()
            .filter(|s| self.profiles.iter().all(|p| p.name != s.name))
    }

    /// Возвращает удалённые стандартные, остальные не трогает.
    pub fn restore_standard(&mut self) {
        let missing: Vec<_> = self.missing_standard().collect();
        self.profiles.extend(missing);
    }

    /// Имена не повторяются: по ним профиль и находим.
    fn free_name(&self, wanted: &str, own: Option<usize>) -> String {
        let wanted: String = wanted.trim().chars().take(MAX_NAME).collect();
        let taken = |name: &str| {
            let mut others = self.profiles.iter().enumerate();
            others.any(|(i, p)| Some(i) != own && p.name == name)
        };
        if !taken(&wanted) {
            return wanted;
        }
        (2..)
            .map(|n| format!("{wanted} {n}"))
            .find(|name| !taken(name))
            .unwrap_or(wanted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_stay_in_their_profile() {
        let mut s = Settings::default();
        s.select_profile(Some(0));
        s.dsp.effects.voice.pitch = 3.0;
        s.keep_profile();
        s.select_profile(Some(1));
        assert_eq!(s.dsp.effects.voice.pitch, 0.0);
        s.select_profile(None);
        assert!(!s.dsp.effects_on && s.profile().is_none());
        s.select_profile(Some(0));
        assert!(s.dsp.effects_on);
        assert_eq!(s.dsp.effects.voice.pitch, 3.0);
        s.reset_profile();
        assert_eq!(s.profiles, standard());
    }

    #[test]
    fn names_never_repeat() {
        let mut s = Settings::default();
        s.add_profile();
        s.add_profile();
        assert_eq!(s.profile, "Новый профиль 2");
        let last = s.profiles.len() - 1;
        s.rename_profile(last, "  Мой ");
        s.rename_profile(last, "Мой");
        assert_eq!(s.profile, "Мой", "своё имя не занято");
        s.rename_profile(last, "Рация");
        assert_eq!(s.profile, "Рация 2");
        s.rename_profile(last, "  ");
        assert_eq!(s.profile, "Рация 2");
    }

    #[test]
    fn other_profiles_change_without_being_selected() {
        let mut s = Settings::default();
        s.select_profile(Some(0));
        let chosen = s.profile.clone();
        s.rename_profile(1, "Другой");
        assert_eq!(
            (&s.profile, s.profiles[1].name.as_str()),
            (&chosen, "Другой")
        );
        s.remove_profile(1);
        assert_eq!(s.profile, chosen);
        assert!(s.dsp.effects_on);
        s.copy_profile(0);
        assert_eq!(s.profile, format!("{chosen} 2"));
        assert_eq!(s.profiles[0].effects, s.profiles[1].effects);
    }

    #[test]
    fn everything_can_be_deleted_and_restored() {
        let mut s = Settings::default();
        while !s.profiles.is_empty() {
            s.select_profile(Some(0));
            s.remove_profile(0);
            assert!(!s.dsp.effects_on);
        }
        s.remove_profile(0);
        s.restore_standard();
        assert_eq!(s.profiles, standard());
    }

    #[test]
    fn calibration_updates_the_same_profile() {
        let mut s = Settings::default();
        let tuned = |bass_db| VoiceParams {
            bass_db,
            ..Default::default()
        };
        s.set_my_voice(tuned(2.0));
        s.dsp.effects.voice.echo = 0.5;
        s.keep_profile();
        s.set_my_voice(tuned(4.0));
        assert_eq!(s.profiles.len(), standard().len() + 1);
        let voice = s.dsp.effects.voice;
        assert_eq!((voice.bass_db, voice.echo), (4.0, 0.5));
    }
}
