//! Installs VB-CABLE: downloads it from the author's site and starts its own installer.
//!
//! The installer stays visible on purpose: VB-CABLE is donationware, and people must see whose it is.

use crate::{lang::tr, log, net};
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path, process::Command};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::Threading::{INFINITE, WaitForSingleObject},
        UI::{
            Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

pub const SITE: &str = "https://vb-audio.com/Cable/";
const PACK: &str = "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack45.zip";
/// The installer gets administrator rights, so we start only the exact file that we know.
const SHA256: &str = "b950e39f01af1d04ea623c8f6d8eb9b6ea5c477c637295fabf20631c85116bfb";
const SIZE: u64 = 1_318_877;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Stage {
    #[default]
    Idle,
    /// How much is downloaded, 0..1.
    Loading(f32),
    /// The installer is open, the person presses its button.
    Installing,
    Done,
    Failed(String),
}

/// Returns when the installer closes. `show` gets every new stage.
pub fn install(show: impl Fn(Stage)) {
    show(Stage::Loading(0.0));
    show(match download_and_run(&show) {
        Ok(()) => Stage::Done,
        Err(e) => {
            let text = format!("{e:#}");
            log::write(&format!("VB-CABLE: {text}"));
            Stage::Failed(text)
        }
    });
}

fn download_and_run(show: &impl Fn(Stage)) -> Result<()> {
    let changed = || tr!("VB-CABLE on the site has changed, install it from there");
    let pack = net::get(PACK, SIZE, |got| {
        show(Stage::Loading(got as f32 / SIZE as f32));
    })?;
    ensure!(net::sha256(&pack)? == SHA256, changed());
    show(Stage::Installing);
    let dir = std::env::temp_dir().join(format!("gromko-cable-{}", std::process::id()));
    let result = unpack(&pack, &dir)
        .context(tr!("cannot unpack VB-CABLE"))
        .and_then(|()| {
            run_as_admin(&dir.join("VBCABLE_Setup_x64.exe"))
                .context(tr!("the installer did not start"))
        });
    let _ = fs::remove_dir_all(&dir);
    result
}

/// Windows 10 and later have `tar`, and it can read zip.
fn unpack(pack: &[u8], dir: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    fs::create_dir_all(dir)?;
    let zip = dir.join("pack.zip");
    fs::write(&zip, pack)?;
    let system = std::env::var("SystemRoot")?;
    let status = Command::new(Path::new(&system).join("System32").join("tar.exe"))
        .arg("-xf")
        .arg(&zip)
        .arg("-C")
        .arg(dir)
        .creation_flags(CREATE_NO_WINDOW)
        .status()?;
    ensure!(status.success(), "tar: {status}");
    Ok(())
}

/// Windows asks the person for permission.
fn run_as_admin(exe: &Path) -> Result<()> {
    let file = HSTRING::from(exe);
    let dir = HSTRING::from(exe.parent().unwrap_or(exe));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpDirectory: PCWSTR(dir.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        ShellExecuteExW(&mut info)?;
        if info.hProcess != HANDLE::default() {
            WaitForSingleObject(info.hProcess, INFINITE);
            CloseHandle(info.hProcess)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Downloads the real file: `cargo test -- --ignored`. If it fails, VB-Audio has a new pack:
    /// check its signature and update the three constants.
    #[test]
    #[ignore = "needs the network"]
    fn known_pack_is_still_on_the_site() {
        let pack = net::get(PACK, SIZE, |_| {}).unwrap();
        assert_eq!(
            (pack.len() as u64, &*net::sha256(&pack).unwrap()),
            (SIZE, SHA256)
        );
        let dir = std::env::temp_dir().join("gromko-cable-test");
        unpack(&pack, &dir).unwrap();
        assert!(dir.join("VBCABLE_Setup_x64.exe").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
