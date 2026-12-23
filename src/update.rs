//! Program versions on GitHub: list, download, install, restart.
//!
//! A running file cannot be overwritten, but it can be renamed. So the previous version stays
//! nearby as `gromko-old.exe`, and the new one takes its name.

use crate::{
    lang::tr,
    platform::{self, net},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, MutexGuard, OnceLock},
    time::{Duration, Instant},
};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// With this flag the new version waits for the old one to exit: `--after <process id>`.
pub const AFTER_FLAG: &str = "--after";

const LIST: &str = "https://api.github.com/repos/XRenso/gromko/releases?per_page=30";
const DOWNLOADS: &str = "https://github.com/XRenso/gromko/releases/download/";
const FILE: &str = platform::RELEASE_FILE;
/// How often to check without being asked.
const PAUSE: Duration = Duration::from_secs(3600);
const MAX_SIZE: u64 = 300 << 20;

/// A version that can be installed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    /// Release day: 2026-12-23.
    pub date: String,
    url: String,
    size: u64,
    sha256: String,
}

impl Release {
    #[cfg(test)]
    pub fn sample(version: &str) -> Self {
        Self {
            version: version.to_owned(),
            date: "2026-12-23".to_owned(),
            url: String::new(),
            size: 0,
            sha256: String::new(),
        }
    }

    pub fn is_newer(&self) -> bool {
        number(&self.version) > number(CURRENT)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Stage {
    #[default]
    Idle,
    Checking,
    /// How much is downloaded, 0..1.
    Loading(f32),
    /// The file is replaced, only the restart is left.
    Ready,
    Failed(String),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Updates {
    /// Newest first.
    pub releases: Vec<Release>,
    pub stage: Stage,
}

impl Updates {
    pub fn newer(&self) -> Option<&Release> {
        self.releases.first().filter(|r| r.is_newer())
    }

    pub fn busy(&self) -> bool {
        matches!(
            self.stage,
            Stage::Checking | Stage::Loading(_) | Stage::Ready
        )
    }
}

/// Checks and downloads in its own thread: neither the sound nor the window waits for the network.
#[derive(Default)]
pub struct Updater {
    shared: Arc<Mutex<Updates>>,
    seen: Updates,
    checked: Option<Instant>,
}

impl Updater {
    pub fn state(&self) -> Updates {
        lock(&self.shared).clone()
    }

    /// Has anything changed since the last call?
    pub fn news(&mut self) -> bool {
        let now = self.state();
        let changed = now != self.seen;
        self.seen = now;
        changed
    }

    /// Gets the version list. Without `now`, at most once an hour.
    pub fn check(&mut self, now: bool) {
        if !now && self.checked.is_some_and(|t| t.elapsed() < PAUSE) {
            return;
        }
        if self.begin(Stage::Checking) {
            self.checked = Some(Instant::now());
            self.work(|shared| {
                let releases = parse(&net::get(LIST, MAX_SIZE, |_| {})?)?;
                let mut state = lock(shared);
                state.releases = releases;
                state.stage = Stage::Idle;
                Ok(())
            });
        }
    }

    pub fn install(&mut self, version: &str) {
        let release = self
            .state()
            .releases
            .into_iter()
            .find(|r| r.version == version);
        let Some(release) = release else { return };
        if self.begin(Stage::Loading(0.0)) {
            self.work(move |shared| {
                let bytes = download(&release, |part| lock(shared).stage = Stage::Loading(part))?;
                replace(&exe()?, &bytes)?;
                lock(shared).stage = Stage::Ready;
                Ok(())
            });
        }
    }

    fn begin(&self, stage: Stage) -> bool {
        let mut state = lock(&self.shared);
        let free = !state.busy();
        if free {
            state.stage = stage;
        }
        free
    }

    fn work(&self, job: impl FnOnce(&Mutex<Updates>) -> Result<()> + Send + 'static) {
        let shared = self.shared.clone();
        std::thread::spawn(move || {
            if let Err(e) = job(&shared) {
                lock(&shared).stage = Stage::Failed(format!("{e:#}"));
            }
        });
    }

    /// Starts the installed version. After success this copy must exit at once.
    pub fn restart(&self, flags: &[&str]) -> bool {
        let start = || -> Result<()> {
            let exe = exe()?;
            let started = Command::new(&exe)
                .args(flags)
                .args([AFTER_FLAG, &std::process::id().to_string()])
                .spawn();
            if let Err(e) = started {
                fs::copy(sibling(&exe, "old"), &exe)
                    .context(tr!("the previous version was not restored"))?;
                return Err(e).context(tr!(
                    "the version did not start, the previous one is still here"
                ));
            }
            Ok(())
        };
        match start() {
            Ok(()) => true,
            Err(e) => {
                lock(&self.shared).stage = Stage::Failed(format!("{e:#}"));
                false
            }
        }
    }
}

/// Waits for the previous version to exit, or the new one would take itself for a second copy.
pub fn wait_for(pid: u32) {
    platform::wait_for(pid);
}

fn lock(shared: &Mutex<Updates>) -> MutexGuard<'_, Updates> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

/// `v1.2.3` or `1.2.3`.
fn number(version: &str) -> Option<[u32; 3]> {
    let version = version.strip_prefix('v').unwrap_or(version);
    let parts: Option<Vec<u32>> = version.split('.').map(|p| p.parse().ok()).collect();
    parts?.try_into().ok()
}

/// Takes from the GitHub answer only what can be installed and checked.
fn parse(json: &[u8]) -> Result<Vec<Release>> {
    #[derive(Deserialize)]
    struct Entry {
        tag_name: String,
        draft: bool,
        prerelease: bool,
        published_at: Option<String>,
        assets: Vec<Asset>,
    }
    #[derive(Deserialize)]
    struct Asset {
        name: String,
        size: u64,
        digest: Option<String>,
        browser_download_url: String,
    }

    let entries: Vec<Entry> =
        serde_json::from_slice(json).context(tr!("cannot read the answer from GitHub"))?;
    let mut releases: Vec<Release> = entries
        .into_iter()
        .filter(|e| !e.draft && !e.prerelease && number(&e.tag_name).is_some())
        .filter_map(|e| {
            let file = e.assets.into_iter().find(|a| a.name == FILE)?;
            let sha256 = file.digest?.strip_prefix("sha256:")?.to_lowercase();
            (file.browser_download_url.starts_with(DOWNLOADS) && file.size <= MAX_SIZE).then(|| {
                Release {
                    version: e.tag_name.trim_start_matches('v').to_owned(),
                    date: e
                        .published_at
                        .unwrap_or_default()
                        .chars()
                        .take(10)
                        .collect(),
                    url: file.browser_download_url,
                    size: file.size,
                    sha256,
                }
            })
        })
        .collect();
    releases.sort_by_key(|r| std::cmp::Reverse(number(&r.version)));
    Ok(releases)
}

fn download(release: &Release, mut progress: impl FnMut(f32)) -> Result<Vec<u8>> {
    let size = release.size.max(1);
    let bytes = net::get(&release.url, release.size, |got| {
        progress((got as f32 / size as f32).min(1.0));
    })?;
    ensure!(
        bytes.len() as u64 == release.size && net::sha256(&bytes)? == release.sha256,
        tr!("the file was damaged on the way, try again")
    );
    Ok(bytes)
}

/// The file of the program. On Linux the system reports a new name after an update renames the file,
/// so the first answer stays.
pub fn exe() -> Result<PathBuf> {
    static EXE: OnceLock<PathBuf> = OnceLock::new();
    if EXE.get().is_none() {
        let _ = EXE.set(std::env::current_exe()?);
    }
    Ok(EXE.get().cloned().unwrap_or_default())
}

/// `gromko.exe` → `gromko-old.exe`. Uses the real name: the file may have been renamed.
fn sibling(exe: &Path, suffix: &str) -> PathBuf {
    let name = exe.file_name().unwrap_or_default().to_string_lossy();
    exe.with_file_name(match name.strip_suffix(".exe") {
        Some(name) => format!("{name}-{suffix}.exe"),
        None => format!("{name}-{suffix}"),
    })
}

/// Puts the new file in place of the program. If it fails, the previous one stays.
fn replace(exe: &Path, bytes: &[u8]) -> Result<()> {
    let (new, old) = (sibling(exe, "new"), sibling(exe, "old"));
    let place = || {
        tr!(
            "cannot write to the folder {}",
            new.parent().unwrap_or(exe).display()
        )
    };
    fs::write(&new, bytes).with_context(place)?;
    platform::make_executable(&new).with_context(place)?;
    if old.exists() {
        fs::remove_file(&old).with_context(|| tr!("the file {} is in use", old.display()))?;
    }
    fs::rename(exe, &old).with_context(place)?;
    if let Err(e) = fs::rename(&new, exe) {
        fs::rename(&old, exe)?;
        return Err(e).with_context(place);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(tag: &str, extra: &str) -> String {
        format!(
            r#"{{"tag_name":"{tag}","draft":false,"prerelease":false,"published_at":"2026-12-23T10:00:00Z",
            "assets":[{{"name":"{FILE}","size":3,"digest":"sha256:AB","browser_download_url":"{DOWNLOADS}{tag}/gromko.exe"}}]{extra}}}"#
        )
    }

    #[test]
    fn only_installable_releases_are_listed_newest_first() {
        let foreign = entry("v5.0.0", "").replace("XRenso", "someone");
        let unchecked = entry("v6.0.0", "").replace("\"sha256:AB\"", "null");
        let beta = entry("v7.0.0", "").replace("\"prerelease\":false", "\"prerelease\":true");
        let list = [
            entry("v0.9.0", ""),
            entry("v0.10.0", r#","body":"новая""#),
            entry("nightly", ""),
            foreign,
            unchecked,
            beta,
        ];
        let releases = parse(format!("[{}]", list.join(",")).as_bytes()).unwrap();
        let versions: Vec<_> = releases.iter().map(|r| r.version.as_str()).collect();
        assert_eq!(versions, ["0.10.0", "0.9.0"]);
        assert_eq!(
            (&*releases[0].date, &*releases[0].sha256),
            ("2026-12-23", "ab")
        );
        assert!(parse(b"{}").is_err());
    }

    #[test]
    fn program_knows_its_own_version() {
        assert!(number(CURRENT).is_some());
        assert!(number("1.2").is_none() && number("1.2.x").is_none());
    }

    #[test]
    fn previous_version_stays_nearby() {
        let dir = std::env::temp_dir().join(format!("gromko-update-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for name in ["мой gromko.exe", "gromko-linux-x86_64"] {
            let exe = dir.join(name);
            fs::write(&exe, "1").unwrap();
            for next in ["2", "3"] {
                replace(&exe, next.as_bytes()).unwrap();
            }
            let read = |p: &Path| fs::read_to_string(p).unwrap();
            assert_eq!(
                (read(&exe), read(&sibling(&exe, "old"))),
                ("3".into(), "2".into())
            );
            assert!(!sibling(&exe, "new").exists());
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}
