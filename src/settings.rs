//! The settings are in `gromko.toml` next to the program.

use crate::lang::{Lang, tr};
use crate::{
    dsp::DspParams,
    profiles::{self, Profile},
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// `None`: the language of Windows.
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

pub fn app_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from))
        .unwrap_or_default()
}

impl Settings {
    fn path() -> PathBuf {
        app_dir().join("gromko.toml")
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
        self.save_to(&Self::path())
    }

    /// First a new file nearby, then it takes the place of the old one: even if the power goes out,
    /// one of them is whole.
    fn save_to(&self, path: &Path) -> Result<()> {
        let text = toml::to_string_pretty(self)?;
        let new = path.with_extension("toml.new");
        fs::File::create(&new)
            .and_then(|mut file| {
                file.write_all(text.as_bytes())?;
                file.sync_all()
            })
            .and_then(|()| fs::rename(&new, path))
            .with_context(|| tr!("cannot write {}", path.display()))
    }

    /// Keeps the file that we could not read as `gromko-broken.toml`: there may be profiles in it.
    pub fn set_aside() -> Result<()> {
        Self::set_aside_at(&Self::path())
    }

    fn set_aside_at(path: &Path) -> Result<()> {
        match fs::rename(path, path.with_file_name("gromko-broken.toml")) {
            Err(e) if e.kind() != ErrorKind::NotFound => {
                Err(e).with_context(|| tr!("cannot write {}", path.display()))
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_file_is_kept_and_saving_replaces_the_whole_file() {
        let dir = std::env::temp_dir().join(format!("gromko-settings-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("gromko.toml");
        let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap();

        Settings::set_aside_at(&path).unwrap(); // there is no file yet
        fs::write(&path, "[[profiles]]\nname = \"Mine").unwrap();
        assert!(Settings::parse(&read("gromko.toml")).is_err());
        Settings::set_aside_at(&path).unwrap();
        let mut settings = Settings::default();
        for buffer_ms in [5.0, 6.0] {
            settings.buffer_ms = buffer_ms;
            settings.save_to(&path).unwrap();
            assert_eq!(Settings::parse(&read("gromko.toml")).unwrap(), settings);
        }
        assert!(read("gromko-broken.toml").contains("Mine"));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2, "no temporary files");
        fs::remove_dir_all(&dir).unwrap();
    }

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
