//! Voice profiles: named sets of effects. Standard ones are no different from your own: you can
//! change, rename and delete them. Edits go into the selected profile at once.

use crate::{
    dsp::{Effects, HeadsetParams, VoiceParams},
    lang::{self, tr},
    settings::Settings,
};
use serde::{Deserialize, Serialize};

pub const MAX_NAME: usize = 20;
/// Calibration puts its result here.
pub const MY_VOICE: &str = "My voice";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    #[serde(default)]
    pub effects: Effects,
}

/// The name to show. Standard names are stored in English and shown in the current language.
pub fn shown(name: &str) -> &str {
    match standard_name(name) {
        Some(name) => lang::translate(name),
        None => name,
    }
}

/// "Walkie-talkie" in any language → "Walkie-talkie".
fn standard_name(name: &str) -> Option<&'static str> {
    let names = STANDARD.iter().map(|(name, _)| *name);
    names
        .chain([MY_VOICE])
        .find(|english| lang::same(english, name))
}

/// What the program ships with. A new standard profile is one more line here and one in `lang/ru.txt`.
const STANDARD: [(&str, HeadsetParams); 3] = [
    ("Skype 2011", HeadsetParams::SKYPE_2011),
    ("CS 1.6 kid", HeadsetParams::CS_16),
    ("Walkie-talkie", HeadsetParams::RADIO),
];

pub fn standard() -> Vec<Profile> {
    STANDARD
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
    /// The selected profile. `None`: plain voice without effects.
    pub fn profile(&self) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.name == self.profile)
    }

    /// `None`: plain voice.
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

    /// Writes the knobs into the selected profile.
    pub fn keep_profile(&mut self) {
        let effects = self.dsp.effects;
        if let Some(p) = self.profiles.iter_mut().find(|p| p.name == self.profile) {
            p.effects = effects;
        }
    }

    /// A new profile: a copy of the selected one or a blank sheet.
    pub fn add_profile(&mut self) {
        let effects = self.profile().map(|p| p.effects).unwrap_or_default();
        let name = self.free_name(tr!("New profile"), None);
        self.profiles.push(Profile { name, effects });
        self.select_profile(Some(self.profiles.len() - 1));
    }

    /// The copy stands next to the original and is selected at once.
    pub fn copy_profile(&mut self, index: usize) {
        let Some(original) = self.profiles.get(index) else {
            return;
        };
        let effects = original.effects;
        let name = self.free_name(shown(&original.name), None);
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

    /// If the selected profile is removed, the plain voice plays.
    pub fn remove_profile(&mut self, index: usize) {
        if index < self.profiles.len() && self.profiles.remove(index).name == self.profile {
            self.select_profile(None);
        }
    }

    /// Position of the selected profile in the list.
    pub fn profile_index(&self) -> Option<usize> {
        self.profiles.iter().position(|p| p.name == self.profile)
    }

    /// Returns a standard profile to its factory state and clears any other.
    pub fn reset_profile(&mut self) {
        let factory = standard().into_iter().find(|p| p.name == self.profile);
        self.dsp.effects = factory.map(|p| p.effects).unwrap_or_default();
        self.keep_profile();
    }

    /// The result of calibration. Leaves the fun effects alone if somebody added them.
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

    /// Settings from older versions hold the standard names in Russian.
    pub fn use_standard_names(&mut self) {
        for i in 0..self.profiles.len() {
            let Some(name) = standard_name(&self.profiles[i].name) else {
                continue;
            };
            let old = self.profiles[i].name.clone();
            if old != name && self.profiles.iter().all(|p| p.name != name) {
                self.rename_profile(i, name);
            }
        }
    }

    pub fn missing_standard(&self) -> impl Iterator<Item = Profile> {
        standard()
            .into_iter()
            .filter(|s| self.profiles.iter().all(|p| p.name != s.name))
    }

    /// Brings back deleted standard profiles and leaves the others alone.
    pub fn restore_standard(&mut self) {
        let missing: Vec<_> = self.missing_standard().collect();
        self.profiles.extend(missing);
    }

    /// Names never repeat: we find profiles by name.
    fn free_name(&self, wanted: &str, own: Option<usize>) -> String {
        let wanted: String = wanted.trim().chars().take(MAX_NAME).collect();
        let wanted = standard_name(&wanted).map_or(wanted, str::to_owned);
        let taken = |name: &str| {
            let mut others = self.profiles.iter().enumerate();
            others.any(|(i, p)| Some(i) != own && p.name == name)
        };
        if !taken(&wanted) {
            return wanted;
        }
        (2..)
            .map(|n| format!("{} {n}", shown(&wanted)))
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
        assert_eq!(s.profile, "New profile 2");
        let last = s.profiles.len() - 1;
        s.rename_profile(last, "  Mine ");
        s.rename_profile(last, "Mine");
        assert_eq!(s.profile, "Mine", "its own name is not taken");
        s.rename_profile(last, "Walkie-talkie");
        assert_eq!(s.profile, "Walkie-talkie 2");
        s.rename_profile(last, "  ");
        assert_eq!(s.profile, "Walkie-talkie 2");
    }

    #[test]
    fn russian_standard_names_are_the_same_profiles() {
        let mut s = Settings::default();
        s.profiles[2].name = "Рация".into();
        s.profile = "Рация".into();
        s.use_standard_names();
        assert_eq!(s.profiles, standard());
        assert_eq!(s.profile, "Walkie-talkie");
        s.rename_profile(0, "Рация");
        assert_eq!(s.profiles[0].name, "Walkie-talkie 2");
    }

    #[test]
    fn other_profiles_change_without_being_selected() {
        let mut s = Settings::default();
        s.select_profile(Some(0));
        let chosen = s.profile.clone();
        s.rename_profile(1, "Other");
        assert_eq!(
            (&s.profile, s.profiles[1].name.as_str()),
            (&chosen, "Other")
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
