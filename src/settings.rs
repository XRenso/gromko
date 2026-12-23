//! Настройки лежат рядом с программой в `gromko.toml`.

use crate::{
    dsp::DspParams,
    profiles::{self, Profile},
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{fs, io::ErrorKind, path::PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Идентификаторы устройств. `None`: выбрать автоматически.
    pub input: Option<String>,
    pub output: Option<String>,
    /// Наушники для «Слышать себя».
    pub monitor: Option<String>,
    /// Запас звука на случай задержек системы.
    pub buffer_ms: f32,
    pub dsp: DspParams,
    /// Имя выбранного профиля. Пусто: обычный голос.
    pub profile: String,
    pub profiles: Vec<Profile>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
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
        // Настройки, оставшиеся от старого имени программы.
        let old = path.with_file_name("mic-fx.toml");
        if !path.exists() && old.exists() {
            path = old;
        }
        match fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text).with_context(|| format!("ошибка в {}", path.display())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("не читается {}", path.display())),
        }
    }

    /// Копия рядом, `gromko-backup.toml`.
    pub fn backup() {
        let path = Self::path();
        let _ = fs::copy(&path, path.with_file_name("gromko-backup.toml"));
    }

    fn parse(text: &str) -> Result<Self, toml::de::Error> {
        let mut settings: Self = toml::from_str(text)?;
        // Файл от прошлой версии или правленный руками: выбор, профиль и ручки должны сойтись.
        let chosen = settings
            .profiles
            .iter()
            .position(|p| p.name == settings.profile);
        settings.select_profile(chosen.filter(|_| settings.dsp.effects_on));
        Ok(settings)
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::path();
        fs::write(&path, toml::to_string_pretty(self)?)
            .with_context(|| format!("не записывается {}", path.display()))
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

        let lost = Settings::parse("profile = \"нет такого\"\n[dsp]\neffects_on = true").unwrap();
        assert!(!lost.dsp.effects_on && lost.profile.is_empty());
    }
}
