//! Linux with PipeWire.

pub mod autostart;
mod devices;
mod mic;
pub mod net;
mod tray;

pub use devices::scan;
pub use mic::FastOutput;
pub use tray::Tray;

use anyhow::{Context, Result};
use cpal::BufferSize;
use std::{
    fs,
    io::ErrorKind,
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    thread::Thread,
    time::{Duration, Instant},
};

/// The file of this system in a GitHub release.
pub const RELEASE_FILE: &str = "gromko-linux-x86_64";
/// The sound portion we ask the microphone for. The usual one is four times longer.
pub const PORTION: BufferSize = BufferSize::Fixed(mic::PORTION);

/// The fonts inside the program.
pub const FONT: Option<&str> = None;
pub const ICON_FONT: Option<&str> = None;

pub mod icon {
    pub const SETTINGS: &str = "⚙";
    pub const BACK: &str = "⬅";
    pub const HEADPHONES: &str = "🎧";
    pub const DELETE: &str = "🗑";
}

/// An absolute path from a variable, as the desktop rules want.
fn dir_from(variable: &str) -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os(variable)?);
    dir.is_absolute().then_some(dir)
}

fn config_home() -> PathBuf {
    dir_from("XDG_CONFIG_HOME")
        .or_else(|| Some(dir_from("HOME")?.join(".config")))
        .unwrap_or_default()
}

pub fn settings_dir() -> PathBuf {
    config_home().join("gromko")
}

pub fn make_executable(file: &Path) -> std::io::Result<()> {
    fs::set_permissions(file, fs::Permissions::from_mode(0o755))
}

/// Does the person use the system in Russian?
pub fn speaks_russian() -> bool {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty())
        .is_some_and(|value| value.starts_with("ru"))
}

/// Waits for another process to exit.
pub fn wait_for(pid: u32) {
    let (process, started) = (format!("/proc/{pid}"), Instant::now());
    while Path::new(&process).exists() && started.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Wakes the thread that made it from `sleep`.
#[derive(Clone)]
pub struct Waker(Thread);

impl Waker {
    pub fn new() -> Self {
        Self(std::thread::current())
    }

    pub fn wake(&self) {
        self.0.unpark();
    }
}

/// Sleeps until `wake`, but not longer than `time`.
pub fn sleep(time: Duration) {
    std::thread::park_timeout(time);
}

/// Here the window comes to the front without a permission.
pub fn allow_focus() {}

/// A second copy would fight the first one for the microphone, so it only asks the first one to
/// show its window. `false`: we are the second copy and must exit.
pub fn claim_single_instance(show: impl Fn() -> bool + Send + 'static) -> Result<bool> {
    // This folder belongs to one person and is empty after a restart.
    let dir = dir_from("XDG_RUNTIME_DIR").unwrap_or_else(settings_dir);
    fs::create_dir_all(&dir)?;
    claim(&dir.join("gromko.sock"), show)
}

/// Whoever listens to the socket is the first copy. A connection means "show the window".
fn claim(socket: &Path, show: impl Fn() -> bool + Send + 'static) -> Result<bool> {
    if UnixStream::connect(socket).is_ok() {
        return Ok(false);
    }
    // Nobody listens: the file is left from a copy that did not close normally.
    if let Err(e) = fs::remove_file(socket)
        && e.kind() != ErrorKind::NotFound
    {
        return Err(e).with_context(|| socket.display().to_string());
    }
    let listener = UnixListener::bind(socket).with_context(|| socket.display().to_string())?;
    std::thread::spawn(move || while listener.accept().is_ok() && show() {});
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn second_copy_wakes_the_first_one() {
        let dir = std::env::temp_dir().join(format!("gromko-socket-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("gromko.sock");
        // A copy that crashed leaves its socket.
        drop(UnixListener::bind(&socket).unwrap());
        let (tx, shown) = channel();
        assert!(claim(&socket, move || tx.send(()).is_ok()).unwrap());
        assert!(!claim(&socket, || true).unwrap());
        shown.recv_timeout(Duration::from_secs(5)).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }
}
