//! The language of the program. The code holds English text inside `tr!`, the Russian text is in
//! `lang/ru.txt`. Without a translation the English text is shown.

use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fmt::Display,
    sync::{
        LazyLock,
        atomic::{AtomicBool, Ordering},
    },
};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Lang {
    #[serde(rename = "en")]
    English,
    #[serde(rename = "ru")]
    Russian,
}

static RUSSIAN: AtomicBool = AtomicBool::new(false);

static TABLE: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| {
    include_str!("../lang/ru.txt")
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split_once(" = "))
        .collect()
});

/// Translates a text. Values take the places of `{}`: `tr!("Version {}", number)`.
macro_rules! tr {
    ($text:literal) => {
        $crate::lang::translate($text)
    };
    ($text:literal, $($value:expr),+ $(,)?) => {
        $crate::lang::fill($crate::lang::translate($text), &[$(&$value),+])
    };
}
pub(crate) use tr;

/// `None`: the language of Windows.
pub fn set(lang: Option<Lang>) {
    let lang = lang.unwrap_or_else(system);
    RUSSIAN.store(lang == Lang::Russian, Ordering::Relaxed);
}

pub fn current() -> Lang {
    match RUSSIAN.load(Ordering::Relaxed) {
        true => Lang::Russian,
        false => Lang::English,
    }
}

fn system() -> Lang {
    const RUSSIAN: u16 = 0x19;
    // The low 10 bits are the language, the rest is the country. Tests must not depend on Windows.
    let id = unsafe { GetUserDefaultUILanguage() };
    match !cfg!(test) && id & 0x3ff == RUSSIAN {
        true => Lang::Russian,
        false => Lang::English,
    }
}

pub fn translate(english: &str) -> &str {
    match current() {
        Lang::Russian => TABLE.get(english).copied().unwrap_or(english),
        Lang::English => english,
    }
}

/// Is `text` this English text or its translation?
pub fn same(english: &str, text: &str) -> bool {
    text == english || TABLE.get(english) == Some(&text)
}

pub fn fill(text: &str, values: &[&dyn Display]) -> String {
    let mut parts = text.split("{}");
    let mut full = parts.next().unwrap_or_default().to_owned();
    for (part, value) in parts.zip(values) {
        full += &value.to_string();
        full += part;
    }
    full
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_take_their_places() {
        assert_eq!(fill("{}% of {}", &[&5, &"all"]), "5% of all");
        assert_eq!(tr!("Version {}", "1.0"), "Version 1.0");
        assert!(same("Voice", "Голос") && same("Voice", "Voice") && !same("Voice", "Бас"));
    }

    /// Finds typos and translations of text that is no longer in the code.
    #[test]
    fn every_translation_is_used() {
        let src = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
        let code: String = std::fs::read_dir(src)
            .unwrap()
            .filter_map(|file| std::fs::read_to_string(file.unwrap().path()).ok())
            .collect();
        for (english, russian) in TABLE.iter() {
            let quoted = format!("\"{}\"", english.replace('"', "\\\""));
            assert!(code.contains(&quoted), "not in the code: {english}");
            let holes = |text: &str| text.matches("{}").count();
            assert_eq!(holes(english), holes(russian), "values: {english}");
        }
    }
}
