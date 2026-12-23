//! What happened to the program: `gromko.log` next to it. It helps to find out what broke on another
//! computer. The file stays on this computer, and there is no voice in it.
//!
//! Do not write from the audio thread: this waits for the disk.

use crate::settings::app_dir;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};
use windows_sys::{
    Wdk::System::SystemServices::RtlGetVersion,
    Win32::System::SystemInformation::{GetLocalTime, OSVERSIONINFOW},
};

/// A longer file becomes `gromko-old.log`, and a new one starts.
const LIMIT: u64 = 1 << 20;

static LAST: Mutex<String> = Mutex::new(String::new());

pub fn path() -> PathBuf {
    app_dir().join("gromko.log")
}

/// A repeated line is written once: the program retries every two seconds.
pub fn write(text: &str) {
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if *last != text {
        append(&path(), text);
        text.clone_into(&mut last);
    }
}

/// The release has no console, so without this a crash leaves no trace.
pub fn catch_crashes(process: &'static str) {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        append(&path(), &format!("CRASH in the {process}: {info}"));
        usual(info);
    }));
}

/// If the folder is closed for writing, the program works without a log.
fn append(path: &Path, text: &str) {
    if fs::metadata(path).is_ok_and(|m| m.len() > LIMIT) {
        let _ = fs::rename(path, path.with_file_name("gromko-old.log"));
    }
    if let Ok(mut file) = OpenOptions::new().append(true).create(true).open(path) {
        // In one piece: the window writes here too.
        let _ = file.write_all(format!("{} {}\n", now(), text.trim_end()).as_bytes());
    }
}

fn now() -> String {
    let mut t = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut t) };
    format!(
        "{}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

pub fn system() -> String {
    let mut v: OSVERSIONINFOW = unsafe { std::mem::zeroed() };
    v.dwOSVersionInfoSize = size_of::<OSVERSIONINFOW>() as u32;
    unsafe { RtlGetVersion(&mut v) };
    format!(
        "Windows {}.{}.{}",
        v.dwMajorVersion, v.dwMinorVersion, v.dwBuildNumber
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_log_starts_again() {
        let dir = std::env::temp_dir().join(format!("gromko-log-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("gromko.log");
        append(&path, "первая");
        append(&path, "second");
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(text.starts_with("20") && text.contains(" первая\n"));

        fs::write(&path, vec![b'x'; LIMIT as usize + 1]).unwrap();
        append(&path, "third");
        assert!(fs::read_to_string(&path).unwrap().ends_with(" third\n"));
        assert!(fs::metadata(&path).unwrap().len() < 100);
        assert!(dir.join("gromko-old.log").exists());
        fs::remove_dir_all(&dir).unwrap();

        append(&dir.join("no such folder").join("gromko.log"), "no panic");
        assert!(system().starts_with("Windows 1"));
    }
}
