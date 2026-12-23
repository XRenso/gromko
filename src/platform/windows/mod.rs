//! Windows.

pub mod autostart;
pub mod cable;
mod fast_output;
pub mod net;
mod tray;

pub use fast_output::FastOutput;
pub use tray::Tray;

use crate::engine::{DeviceInfo, Devices};
use anyhow::Result;
use cpal::{
    BufferSize, Device,
    traits::{DeviceTrait, HostTrait},
};
use std::{path::Path, path::PathBuf, time::Duration};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, WAIT_OBJECT_0},
    Globalization::GetUserDefaultUILanguage,
    System::Threading::{
        CreateEventW, GetCurrentThreadId, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, SetEvent,
        WaitForSingleObject,
    },
    UI::WindowsAndMessaging::{
        ASFW_ANY, AllowSetForegroundWindow, DispatchMessageW, MSG, MsgWaitForMultipleObjects,
        PM_REMOVE, PeekMessageW, PostThreadMessageW, QS_ALLINPUT, TranslateMessage, WM_NULL,
    },
};

/// The file of this system in a GitHub release.
pub const RELEASE_FILE: &str = "gromko.exe";
/// The sound portion we ask the microphone for.
pub const PORTION: BufferSize = BufferSize::Default;

/// The native Windows fonts: the standard egui font has no arrows and is wider.
pub const FONT: Option<&str> = Some(r"C:\Windows\Fonts\segoeui.ttf");
pub const ICON_FONT: Option<&str> = Some(r"C:\Windows\Fonts\segmdl2.ttf");

/// Icons from the Windows system font.
pub mod icon {
    pub const SETTINGS: &str = "\u{E713}";
    pub const BACK: &str = "\u{E72B}";
    pub const HEADPHONES: &str = "\u{E7F6}";
    pub const DELETE: &str = "\u{E74D}";
}

/// The settings are next to the program.
pub fn settings_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from))
        .unwrap_or_default()
}

pub fn make_executable(_: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Does the person use Windows in Russian?
pub fn speaks_russian() -> bool {
    const RUSSIAN: u16 = 0x19;
    // The low 10 bits are the language, the rest is the country.
    let id = unsafe { GetUserDefaultUILanguage() };
    id & 0x3ff == RUSSIAN
}

pub fn scan() -> Result<Devices> {
    let host = cpal::default_host();
    let id = |d: Device| Some(d.id().ok()?.to_string());
    Ok(Devices {
        inputs: host.input_devices()?.filter_map(|d| info(&d)).collect(),
        outputs: host.output_devices()?.filter_map(|d| info(&d)).collect(),
        default_input: host.default_input_device().and_then(id),
        default_output: host.default_output_device().and_then(id),
        own_mic: None,
    })
}

fn info(device: &Device) -> Option<DeviceInfo> {
    let desc = device.description().ok()?;
    // The full name ("Microphone (USB Mic)") is in `extended`, if there is one.
    let name = desc
        .extended()
        .find(|line| line.contains(desc.name()))
        .unwrap_or(desc.name())
        .to_owned();
    Some(DeviceInfo {
        id: device.id().ok()?.to_string(),
        name,
    })
}

/// Waits for another process to exit.
pub fn wait_for(pid: u32) {
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !process.is_null() {
            WaitForSingleObject(process, 15_000);
            CloseHandle(process);
        }
    }
}

/// Wakes the thread that made it from `sleep`.
#[derive(Clone)]
pub struct Waker(u32);

impl Waker {
    pub fn new() -> Self {
        Self(unsafe { GetCurrentThreadId() })
    }

    pub fn wake(&self) {
        unsafe { PostThreadMessageW(self.0, WM_NULL, 0, 0) };
    }
}

/// Sleeps until `wake` or a system message, but not longer than `time`.
pub fn sleep(time: Duration) {
    unsafe {
        let ms = time.as_millis() as u32;
        MsgWaitForMultipleObjects(0, std::ptr::null(), 0, ms, QS_ALLINPUT);
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Lets our window process come to the front.
pub fn allow_focus() {
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
}

/// A second copy would fight the first one for the microphone, so it only asks the first one to
/// show its window. `false`: we are the second copy and must exit.
pub fn claim_single_instance(show: impl Fn() -> bool + Send + 'static) -> Result<bool> {
    let name: Vec<u16> = "Local\\gromko-open\0".encode_utf16().collect();
    let (signal, exists) = unsafe {
        let signal = CreateEventW(std::ptr::null(), 0, 0, name.as_ptr());
        (signal, GetLastError() == ERROR_ALREADY_EXISTS)
    };
    if signal.is_null() {
        return Err(std::io::Error::last_os_error().into());
    }
    if exists {
        allow_focus();
        unsafe { SetEvent(signal) };
        return Ok(false);
    }
    let signal = signal as usize; // a pointer cannot move into a thread, a number can
    std::thread::spawn(move || {
        while unsafe { WaitForSingleObject(signal as _, INFINITE) } == WAIT_OBJECT_0 && show() {}
    });
    Ok(true)
}
