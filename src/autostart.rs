//! Запуск вместе с Windows: строка в реестре пользователя, прав администратора не нужно.

use anyhow::{Context, Result};
use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
    System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW,
        RegGetValueW, RegSetKeyValueW,
    },
};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Здесь Диспетчер задач помнит, что автозапуск выключили в нём.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const NAME: &str = "Gromko";
/// Так программа называлась раньше.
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
    .context("не меняется автозапуск")
}

/// Переносит автозапуск со старого имени на новое, если он был включён.
pub fn migrate() -> Result<()> {
    if !exists(RUN, OLD_NAME) {
        return Ok(());
    }
    if !blocked(OLD_NAME) {
        set(true)?;
    }
    delete(RUN, OLD_NAME)?;
    delete(APPROVED, OLD_NAME)
}

/// Сразу со звуком и без окна.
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
    let (key, name) = (wide(key), wide(name));
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            null_mut(),
        )
    };
    code == ERROR_SUCCESS
}

/// Нечётный первый байт значит «выключено».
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

    /// В своём ключе, настоящий автозапуск не трогаем.
    #[test]
    fn registry_round_trip() {
        const KEY: &str = r"Software\gromko-test";
        let name = "value";
        write(KEY, name, "x").unwrap();
        assert!(exists(KEY, name));
        delete(KEY, name).unwrap();
        assert!(!exists(KEY, name));
        delete(KEY, name).unwrap();
        let key = wide(KEY);
        unsafe {
            windows_sys::Win32::System::Registry::RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr())
        };
    }
}
