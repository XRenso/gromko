//! Start with Windows: a line in the user's registry, no administrator rights needed.

use crate::lang::tr;
use anyhow::{Context, Result};
use std::{path::Path, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
    System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW,
        RegGetValueW, RegSetKeyValueW,
    },
};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Task Manager remembers here that the user turned autostart off.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const NAME: &str = "Gromko";
/// The old name of the program.
const OLD_NAME: &str = "mic-fx";

pub fn enabled() -> bool {
    exists(RUN, NAME) && !blocked(NAME)
}

pub fn set(on: bool) -> Result<()> {
    if on {
        let exe = std::env::current_exe()?;
        write(RUN, NAME, &command(&exe.to_string_lossy()))?;
        delete(APPROVED, NAME)
    } else {
        delete(RUN, NAME)
    }
    .context(tr!("cannot change autostart"))
}

/// Moves autostart from the old name of the program and from the old place of the file.
pub fn migrate() -> Result<()> {
    follow(RUN, &std::env::current_exe()?.to_string_lossy())?;
    if !exists(RUN, OLD_NAME) {
        return Ok(());
    }
    if !blocked(OLD_NAME) {
        set(true)?;
    }
    delete(RUN, OLD_NAME)?;
    delete(APPROVED, OLD_NAME)
}

/// The person moved the program: Windows would look for it in the old place. If there is still a
/// file there, this is only another copy, and autostart stays with the first one.
fn follow(key: &str, exe: &str) -> Result<()> {
    let lost = read(key, NAME).is_some_and(|line| !Path::new(target(&line)).exists());
    if lost {
        write(key, NAME, &command(exe))?;
    }
    Ok(())
}

/// The file that this autostart line starts.
fn target(line: &str) -> &str {
    match line.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or(rest),
        None => line.split(" --").next().unwrap_or(line),
    }
}

/// With sound at once and without a window.
fn command(exe: &str) -> String {
    format!("\"{exe}\" --start --tray")
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn check(code: u32) -> Result<()> {
    if code != ERROR_SUCCESS {
        return Err(std::io::Error::from_raw_os_error(code as i32).into());
    }
    Ok(())
}

fn exists(key: &str, name: &str) -> bool {
    read(key, name).is_some()
}

fn read(key: &str, name: &str) -> Option<String> {
    let (key, name) = (wide(key), wide(name));
    let get = |data: *mut u16, size: &mut u32| unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            data.cast(),
            size,
        ) == ERROR_SUCCESS
    };
    let mut size = 0; // in bytes, together with the zero at the end
    if !get(null_mut(), &mut size) {
        return None;
    }
    let mut data = vec![0u16; size as usize / 2 + 1];
    size = data.len() as u32 * 2;
    if !get(data.as_mut_ptr(), &mut size) {
        return None;
    }
    let text = data.split(|&c| c == 0).next()?;
    Some(String::from_utf16_lossy(text))
}

/// An odd first byte means "off".
fn blocked(name: &str) -> bool {
    let (key, name) = (wide(APPROVED), wide(name));
    let mut data = [0u8; 64];
    let mut size = data.len() as u32;
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_BINARY,
            null_mut(),
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    code == ERROR_SUCCESS && data[0] % 2 == 1
}

fn write(key: &str, name: &str, value: &str) -> Result<()> {
    let (key, name, value) = (wide(key), wide(name), wide(value));
    check(unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            REG_SZ,
            value.as_ptr().cast(),
            (value.len() * 2) as u32,
        )
    })
}

fn delete(key: &str, name: &str) -> Result<()> {
    let (key, name) = (wide(key), wide(name));
    match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        code => check(code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_survives_spaces_in_path() {
        assert_eq!(
            command(r"C:\My Apps\gromko.exe"),
            r#""C:\My Apps\gromko.exe" --start --tray"#
        );
    }

    #[test]
    fn autostart_follows_a_moved_program() {
        const KEY: &str = r"Software\gromko-test-moved";
        let here = std::env::current_exe().unwrap();
        let here = here.to_str().unwrap();
        let line = || read(KEY, NAME);

        follow(KEY, here).unwrap();
        assert_eq!(line(), None, "it was off and stays off");
        write(KEY, NAME, &command(r"C:\no such\папка\gromko.exe")).unwrap();
        follow(KEY, here).unwrap();
        assert_eq!(line(), Some(command(here)));
        follow(KEY, r"D:\another copy\gromko.exe").unwrap();
        assert_eq!(line(), Some(command(here)), "the first copy is still there");

        let key = wide(KEY);
        unsafe {
            windows_sys::Win32::System::Registry::RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr())
        };
    }

    /// Uses its own key and does not touch the real autostart.
    #[test]
    fn registry_round_trip() {
        const KEY: &str = r"Software\gromko-test";
        let name = "value";
        write(KEY, name, "x").unwrap();
        assert_eq!(read(KEY, name).unwrap(), "x");
        delete(KEY, name).unwrap();
        assert!(!exists(KEY, name));
        delete(KEY, name).unwrap();
        let key = wide(KEY);
        unsafe {
            windows_sys::Win32::System::Registry::RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr())
        };
    }
}
