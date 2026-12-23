//! The settings are in `gromko.toml`: next to the program on Windows, in `~/.config/gromko` on Linux.

use crate::lang::{Lang, tr};
use crate::{
    dsp::DspParams,
    platform,
    profiles::{self, Profile},
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{fs, io::ErrorKind, path::PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// `None`: the language of the system.
    pub language: Option<Lang>,
    /// Device ids. `None`: choose automatically.
    pub input: Option<String>,
    pub output: Option<String>,
    /// Headphones for "Hear myself".
    pub monitor: Option<String>,
    /// Sound reserve in case the system is late.
    pub buffer_ms: f32,
    pub dsp: DspParams,
    /// Name of the selected profile. Empty: plain voice.
    pub profile: String,
    pub profiles: Vec<Profile>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: None,
            input: None,
            output: None,
            monitor: None,
            buffer_ms: 8.0,
            dsp: DspParams::default(),
            profile: String::new(),
            profiles: profiles::standard(),
        }
    }
}

impl Settings {
    fn path() -> PathBuf {
        platform::settings_dir().join("gromko.toml")
    }

    pub fn load() -> Result<Self> {
        let mut path = Self::path();
        // Settings left from the old name of the program.
        let old = path.with_file_name("mic-fx.toml");
        if !path.exists() && old.exists() {
            path = old;
        }
        match fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text).with_context(|| tr!("mistake in {}", path.display())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| tr!("cannot read {}", path.display())),
        }
    }

    /// A copy nearby, `gromko-backup.toml`.
    pub fn backup() {
        let path = Self::path();
        let _ = fs::copy(&path, path.with_file_name("gromko-backup.toml"));
    }

    fn parse(text: &str) -> Result<Self, toml::de::Error> {
        let mut settings: Self = toml::from_str(text)?;
        settings.use_standard_names();
        // The file may be from an older version or edited by hand: make the choice, profile and knobs agree.
        let chosen = settings
            .profiles
            .iter()
            .position(|p| p.name == settings.profile);
        settings.select_profile(chosen.filter(|_| settings.dsp.effects_on));
        Ok(settings)
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir); // a problem shows up on the next line
        }
        fs::write(&path, toml::to_string_pretty(self)?)
            .with_context(|| tr!("cannot write {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_round_trip_and_missing_fields() {
        let mut s = Settings {
            output: Some("wasapi:x".into()),
            ..Default::default()
        };
        s.dsp.effects.headset.drive_db = 12.0;
        for profiles in [s.profiles.clone(), vec![]] {
            s.profiles = profiles;
            let text = toml::to_string_pretty(&s).unwrap();
            assert_eq!(toml::from_str::<Settings>(&text).unwrap(), s);
        }

        let old = Settings::parse("[dsp.denoise]\nstrength = 0.5").unwrap();
        assert_eq!(old.dsp.denoise.strength, 0.5);
        assert!(old.dsp.denoise.enabled);
        assert_eq!(old.profiles, profiles::standard());
        assert!(old.profile().is_none() && !old.dsp.effects_on);

        let lost = Settings::parse("profile = \"no such\"\n[dsp]\neffects_on = true").unwrap();
        assert!(!lost.dsp.effects_on && lost.profile.is_empty());
    }
}
