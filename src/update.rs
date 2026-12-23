//! Версии программы на GitHub: список, загрузка, установка и перезапуск.
//!
//! Работающий файл перезаписать нельзя, но можно переименовать. Поэтому прежняя версия остаётся
//! рядом как `gromko-old.exe`, а новая занимает её имя.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use windows::{
    Foundation::Uri,
    Security::Cryptography::{
        Core::{HashAlgorithmNames, HashAlgorithmProvider},
        CryptographicBuffer,
    },
    Storage::Streams::DataReader,
    Web::Http::{
        Filters::{HttpBaseProtocolFilter, HttpCacheReadBehavior, HttpCacheWriteBehavior},
        HttpClient, HttpCompletionOption,
    },
};
use windows_sys::Win32::{
    Foundation::CloseHandle,
    System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// С этим ключом новая версия ждёт, пока закроется прежняя: `--after <номер процесса>`.
pub const AFTER_FLAG: &str = "--after";

const LIST: &str = "https://api.github.com/repos/XRenso/gromko/releases?per_page=30";
const DOWNLOADS: &str = "https://github.com/XRenso/gromko/releases/download/";
const FILE: &str = "gromko.exe";
/// Как часто проверять самим, без просьбы.
const PAUSE: Duration = Duration::from_secs(3600);
const MAX_SIZE: u64 = 300 << 20;

/// Версия, которую можно поставить.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    /// День выпуска: 2026-12-23.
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
    /// Сколько загружено, 0..1.
    Loading(f32),
    /// Файл заменён, осталось перезапуститься.
    Ready,
    Failed(String),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Updates {
    /// Новые сверху.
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

/// Проверяет и загружает в отдельном потоке: звук и окно не ждут сеть.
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

    /// Изменилось ли что-то с прошлого вызова.
    pub fn news(&mut self) -> bool {
        let now = self.state();
        let changed = now != self.seen;
        self.seen = now;
        changed
    }

    /// Узнаёт список версий. Без `now` не чаще раза в час.
    pub fn check(&mut self, now: bool) {
        if !now && self.checked.is_some_and(|t| t.elapsed() < PAUSE) {
            return;
        }
        if self.begin(Stage::Checking) {
            self.checked = Some(Instant::now());
            self.work(|shared| {
                let releases = parse(&get(LIST, MAX_SIZE, |_| {})?)?;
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
                replace(&std::env::current_exe()?, &bytes)?;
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

    /// Запускает поставленную версию. После успеха эта копия должна сразу завершиться.
    pub fn restart(&self, flags: &[&str]) -> bool {
        let start = || -> Result<()> {
            let exe = std::env::current_exe()?;
            let started = Command::new(&exe)
                .args(flags)
                .args([AFTER_FLAG, &std::process::id().to_string()])
                .spawn();
            if let Err(e) = started {
                fs::copy(sibling(&exe, "old"), &exe).context("прежняя версия не вернулась")?;
                return Err(e).context("версия не запустилась, осталась прежняя");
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

/// Ждёт, пока закроется прежняя версия, иначе новая примет её за свою вторую копию.
pub fn wait_for(pid: u32) {
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !process.is_null() {
            WaitForSingleObject(process, 15_000);
            CloseHandle(process);
        }
    }
}

fn lock(shared: &Mutex<Updates>) -> MutexGuard<'_, Updates> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

/// `v1.2.3` или `1.2.3`.
fn number(version: &str) -> Option<[u32; 3]> {
    let version = version.strip_prefix('v').unwrap_or(version);
    let parts: Option<Vec<u32>> = version.split('.').map(|p| p.parse().ok()).collect();
    parts?.try_into().ok()
}

/// Берёт из ответа GitHub только то, что можно поставить и проверить.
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

    let entries: Vec<Entry> = serde_json::from_slice(json).context("непонятный ответ GitHub")?;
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
    let bytes = get(&release.url, release.size, |got| {
        progress((got as f32 / size as f32).min(1.0));
    })?;
    ensure!(
        bytes.len() as u64 == release.size && sha256(&bytes)? == release.sha256,
        "файл повреждён при загрузке, попробуй ещё раз"
    );
    Ok(bytes)
}

/// Сеть Windows сама берёт прокси и сертификаты из настроек системы.
fn get(url: &str, limit: u64, mut progress: impl FnMut(u64)) -> Result<Vec<u8>> {
    let read = || -> windows::core::Result<_> {
        let filter = HttpBaseProtocolFilter::new()?;
        filter.SetAllowUI(false)?;
        let cache = filter.CacheControl()?;
        cache.SetReadBehavior(HttpCacheReadBehavior::NoCache)?;
        cache.SetWriteBehavior(HttpCacheWriteBehavior::NoCache)?;
        let client = HttpClient::Create(&filter)?;
        let agent = client.DefaultRequestHeaders()?.UserAgent()?;
        agent.TryParseAdd(&"Gromko".into())?;
        client
            .GetWithOptionAsync(
                &Uri::CreateUri(&url.into())?,
                HttpCompletionOption::ResponseHeadersRead,
            )?
            .join()
    };
    let response = read().context("нет связи с GitHub")?;
    if !response.IsSuccessStatusCode()? {
        bail!("GitHub ответил ошибкой {}", response.StatusCode()?.0);
    }
    let stream = response.Content()?.ReadAsInputStreamAsync()?.join()?;
    let reader = DataReader::CreateDataReader(&stream)?;
    let mut bytes = vec![];
    loop {
        let count = reader
            .LoadAsync(1 << 18)?
            .join()
            .context("связь прервалась")?;
        if count == 0 {
            return Ok(bytes);
        }
        let start = bytes.len();
        bytes.resize(start + count as usize, 0);
        reader.ReadBytes(&mut bytes[start..])?;
        ensure!(
            bytes.len() as u64 <= limit,
            "файл больше, чем обещал GitHub"
        );
        progress(bytes.len() as u64);
    }
}

fn sha256(bytes: &[u8]) -> Result<String> {
    let provider = HashAlgorithmProvider::OpenAlgorithm(&HashAlgorithmNames::Sha256()?)?;
    let hash = provider.HashData(&CryptographicBuffer::CreateFromByteArray(bytes)?)?;
    Ok(CryptographicBuffer::EncodeToHexString(&hash)?.to_string())
}

/// `gromko.exe` → `gromko-old.exe`. Имя берём настоящее: файл могли переименовать.
fn sibling(exe: &Path, suffix: &str) -> PathBuf {
    let name = exe.file_stem().unwrap_or_default().to_string_lossy();
    exe.with_file_name(format!("{name}-{suffix}.exe"))
}

/// Ставит новый файл на место программы. При неудаче прежний остаётся на месте.
fn replace(exe: &Path, bytes: &[u8]) -> Result<()> {
    let (new, old) = (sibling(exe, "new"), sibling(exe, "old"));
    let place = || {
        format!(
            "нельзя записать в папку {}",
            new.parent().unwrap_or(exe).display()
        )
    };
    fs::write(&new, bytes).with_context(place)?;
    if old.exists() {
        fs::remove_file(&old).with_context(|| format!("занят файл {}", old.display()))?;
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
            "assets":[{{"name":"gromko.exe","size":3,"digest":"sha256:AB","browser_download_url":"{DOWNLOADS}{tag}/gromko.exe"}}]{extra}}}"#
        )
    }

    #[test]
    fn only_installable_releases_are_listed_newest_first() {
        let foreign = entry("v5.0.0", "").replace("XRenso", "someone");
        let unchecked = entry("v6.0.0", "").replace("\"sha256:AB\"", "null");
        let beta = entry("v7.0.0", "").replace("\"prerelease\":false", "\"prerelease\":true");
        let list = [
            entry("v0.9.0", ""),
            entry("v0.10.0", r#","body":"новое""#),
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
    fn hash_is_sha256() {
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(sha256(b"abc").unwrap(), expected);
    }

    #[test]
    fn previous_version_stays_nearby() {
        let dir = std::env::temp_dir().join(format!("gromko-update-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("мой gromko.exe");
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
        fs::remove_dir_all(&dir).unwrap();
    }
}
