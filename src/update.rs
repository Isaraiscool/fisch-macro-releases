// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Updates: asks the public releases page at app start and every hour after whether a newer version is out,
//! downloads its installer in the background, checks it against the hash GitHub gives, and keeps it.
//!
//! An update is installed only when the player presses Update now, or when the app is opened again, before the
//! window opens. Either way a kept installer that is newer than the running version and still matches its saved
//! hash is started silently and the app exits at once (the installer opens the app again).
//!
//! Nothing is sent but a plain request for the latest release: no machine ID, no licence, no settings.
//! An installer whose hash does not match is never started.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};

/// The public repository that holds only the installers. The source stays private.
pub const RELEASES_REPO: &str = "Isaraiscool/lurebound-fisch-macro";
const USER_AGENT: &str = "fisch-macro";
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
/// How long after one check the next is made, until an update is ready.
const CHECK_EVERY: Duration = Duration::from_secs(60 * 60);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
/// An installer bigger than this is not a real one.
const MAX_INSTALLER_BYTES: u64 = 200 * 1024 * 1024;
/// The installer's file name starts with this and ends with ".exe".
const INSTALLER_PREFIX: &str = "fisch-macro-setup";
/// The folder inside the app's data folder that holds the kept installer.
const UPDATE_FOLDER: &str = "update";
/// The small file next to the kept installer: its version on the first line, its SHA-256 on the second.
const SIDECAR_NAME: &str = "pending.txt";

/// A version newer than the running one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub installer: Option<Installer>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installer {
    pub url: String,
    /// The SHA-256 GitHub gives for the file, in lower-case hex.
    pub sha256: Option<String>,
}

/// What the app shows about updates.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Status {
    #[default]
    Checking,
    UpToDate,
    /// The check could not be made; nothing is shown in the main window.
    Unknown(String),
    /// A newer version is out but has no installer that can be checked, so it is not downloaded.
    Available(String),
    /// The newer version's installer is being fetched in the background.
    Downloading(String),
    /// The installer is downloaded and verified; it installs on Update now, or the next time the app is opened.
    Ready(String),
    /// The background download failed.
    Failed(String),
}

/// The update check and download, run on their own thread. The window reads `status` each frame.
#[derive(Clone)]
pub struct Updater {
    status: Arc<Mutex<Status>>,
}

impl Updater {
    /// An updater that never checks, for tests that draw the About tab.
    #[cfg(test)]
    pub fn idle() -> Self {
        Self { status: Arc::default() }
    }

    /// Starts the hourly check for a version newer than `current`, and the download when there is one.
    pub fn start(current: &'static str, repaint: Arc<dyn Fn() + Send + Sync>) -> Self {
        let updater = Self { status: Arc::default() };
        let status = Arc::clone(&updater.status);
        thread::spawn(move || {
            loop {
                // A kept update waits for its install; looking again could replace the file under it.
                let ready = status.lock().is_ok_and(|status| matches!(*status, Status::Ready(_)));
                if !ready {
                    run_check(current, &crate::settings::default_dir(), &status, &*repaint);
                }
                thread::sleep(CHECK_EVERY);
            }
        });
        updater
    }

    /// Starts the kept installer now. True means the caller must close the app at once; the installer opens it
    /// again. When the installer cannot be used, the status says so and the next check fetches it again.
    pub fn install_now(&self, dir: &Path, current: &str) -> bool {
        let started = apply_pending(dir, current);
        if !started {
            set(&self.status, Status::Failed("the installer could not be started; it is downloaded again within an hour".into()));
        }
        started
    }

    pub fn status(&self) -> Status {
        self.status.lock().map(|status| status.clone()).unwrap_or_default()
    }
}

/// The check and the background download, one status change at a time.
fn run_check(current: &str, dir: &Path, status: &Mutex<Status>, repaint: &dyn Fn()) {
    let release = match latest() {
        Ok(Some(release)) if is_newer(&release.version, current) => release,
        Ok(_) => {
            log::info!("Update: none found, this version is the latest");
            set(status, Status::UpToDate);
            repaint();
            return;
        }
        Err(why) => {
            log::info!("Update: the check failed ({why})");
            set(status, Status::Unknown(why));
            repaint();
            return;
        }
    };
    log::info!("Update: version {} found", release.version);
    let Some(installer) = release.installer.clone().filter(|installer| installer.sha256.is_some()) else {
        log::info!("Update: version {} has no installer with a hash, so it is not downloaded", release.version);
        set(status, Status::Available(release.version));
        repaint();
        return;
    };
    set(status, Status::Downloading(release.version.clone()));
    repaint();
    match keep_installer(dir, &release.version, &installer) {
        Ok(()) => {
            log::info!("Update: version {} downloaded and verified, it installs the next time the app opens", release.version);
            set(status, Status::Ready(release.version));
        }
        Err(why) => {
            log::warn!("Update: {why}");
            set(status, Status::Failed(why));
        }
    }
    repaint();
}

fn set(status: &Mutex<Status>, value: Status) {
    if let Ok(mut status) = status.lock() {
        *status = value;
    }
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::new_with_config(ureq::Agent::config_builder().timeout_global(Some(timeout)).user_agent(USER_AGENT).build())
}

/// The latest published release, or None when there is none yet.
fn latest() -> Result<Option<Release>, String> {
    let url = format!("https://api.github.com/repos/{RELEASES_REPO}/releases/latest");
    match agent(CHECK_TIMEOUT).get(&url).header("Accept", "application/vnd.github+json").call() {
        Ok(mut response) => {
            let text = response.body_mut().read_to_string().map_err(|e| e.to_string())?;
            let body: Value = serde_json::from_str(&text).map_err(|e| format!("bad JSON ({e})"))?;
            Ok(parse_release(&body))
        }
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// Reads GitHub's release JSON. A draft or a pre-release is not offered.
pub fn parse_release(body: &Value) -> Option<Release> {
    if body["draft"].as_bool() == Some(true) || body["prerelease"].as_bool() == Some(true) {
        return None;
    }
    let version = body["tag_name"].as_str()?.trim().trim_start_matches(['v', 'V']).to_string();
    // A suffix ("1.2.4-rc1") is not a finished version, and the staged file would not be taken for one either.
    parse_version(&version).filter(|_| !version.contains(['-', '+']))?;
    let installer = body["assets"].as_array().into_iter().flatten().find_map(|asset| {
        let name = asset["name"].as_str()?;
        let lower = name.to_ascii_lowercase();
        if !lower.starts_with(INSTALLER_PREFIX) || !lower.ends_with(".exe") {
            return None;
        }
        let url = asset["browser_download_url"].as_str().filter(|url| url.starts_with("https://github.com/"))?;
        let sha256 = asset["digest"].as_str().and_then(|digest| digest.strip_prefix("sha256:")).map(str::to_ascii_lowercase);
        let sha256 = sha256.filter(|hex| hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()));
        Some(Installer { url: url.to_string(), sha256 })
    });
    Some(Release { version, installer })
}

/// "1.2.3" as numbers. Anything after a "-" or "+" is left out.
fn parse_version(text: &str) -> Option<[u64; 3]> {
    let core = text.split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|part| part.parse::<u64>().ok());
    let version = [parts.next()??, parts.next().unwrap_or(Some(0))?, parts.next().unwrap_or(Some(0))?];
    parts.next().is_none().then_some(version)
}

/// Whether `remote` is a later version than `current`.
pub fn is_newer(remote: &str, current: &str) -> bool {
    matches!((parse_version(remote), parse_version(current)), (Some(remote), Some(current)) if remote > current)
}

/// Downloads the installer and checks its hash. Returns the bytes only when they match.
fn download(installer: &Installer) -> Result<Vec<u8>, String> {
    let expected = installer.sha256.as_deref().ok_or("the installer has no hash to check")?;
    let mut response = agent(DOWNLOAD_TIMEOUT).get(&installer.url).call().map_err(|e| format!("the download failed: {e}"))?;
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_INSTALLER_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("the download failed: {e}"))?;
    if bytes.len() as u64 > MAX_INSTALLER_BYTES {
        return Err("the download is too big to be the installer".into());
    }
    if hex(&Sha256::digest(&bytes)) != expected {
        return Err("the downloaded installer does not match its hash, so it was kept out".into());
    }
    Ok(bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The version and hash saved next to the kept installer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sidecar {
    pub version: String,
    pub sha256: String,
}

impl Sidecar {
    /// Two lines: the version, then the SHA-256.
    fn to_text(&self) -> String {
        format!("{}\n{}\n", self.version, self.sha256)
    }

    /// Reads the two lines back. A version that is not plain digits and dots, or a hash that is not 64 hex
    /// digits, gives None, so the version can safely be part of a file name.
    fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines().map(str::trim);
        let version = lines.next()?.to_string();
        let sha256 = lines.next()?.to_ascii_lowercase();
        let version_ok = !version.is_empty() && version.bytes().all(|b| b.is_ascii_digit() || b == b'.') && parse_version(&version).is_some();
        let hash_ok = sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit());
        (version_ok && hash_ok).then_some(Self { version, sha256 })
    }
}

fn update_dir(dir: &Path) -> PathBuf {
    dir.join(UPDATE_FOLDER)
}

fn installer_path(update: &Path, version: &str) -> PathBuf {
    update.join(format!("{INSTALLER_PREFIX}-{version}.exe"))
}

/// Downloads and verifies the installer, then keeps it with its sidecar in the update folder. An installer of
/// this version that is already kept and still matches is left as it is.
fn keep_installer(dir: &Path, version: &str, installer: &Installer) -> Result<(), String> {
    let expected = installer.sha256.clone().ok_or("the installer has no hash to check")?;
    let update = update_dir(dir);
    let sidecar = Sidecar { version: version.to_string(), sha256: expected };
    if kept_matches(&update, &sidecar) {
        return Ok(());
    }
    let bytes = download(installer)?;
    save_pending(&update, &sidecar, &bytes)
}

/// Whether the update folder already holds exactly this installer, with a matching hash on disk.
fn kept_matches(update: &Path, sidecar: &Sidecar) -> bool {
    let saved = std::fs::read_to_string(update.join(SIDECAR_NAME)).ok().and_then(|text| Sidecar::parse(&text));
    saved.as_ref() == Some(sidecar) && file_hash(&installer_path(update, &sidecar.version)).as_deref() == Some(sidecar.sha256.as_str())
}

/// Writes the installer, then the sidecar last, so a sidecar always belongs to a complete installer.
fn save_pending(update: &Path, sidecar: &Sidecar, bytes: &[u8]) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("the installer could not be saved: {e}");
    clear(update);
    std::fs::create_dir_all(update).map_err(fail)?;
    let path = installer_path(update, &sidecar.version);
    let part = path.with_extension("part");
    std::fs::write(&part, bytes).map_err(fail)?;
    std::fs::rename(&part, &path).map_err(fail)?;
    std::fs::write(update.join(SIDECAR_NAME), sidecar.to_text()).map_err(fail)
}

/// The SHA-256 of a file in lower-case hex, or None when it cannot be read or is too big.
fn file_hash(path: &Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_INSTALLER_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_INSTALLER_BYTES).then(|| hex(&Sha256::digest(&bytes)))
}

/// Deletes the update folder and everything in it.
fn clear(update: &Path) {
    if update.exists()
        && let Err(e) = std::fs::remove_dir_all(update)
    {
        log::warn!("Update: the update folder could not be cleared ({e})");
    }
}

/// What to do with a kept installer at start.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Decision {
    Install,
    /// Delete the kept files and carry on; the text says why.
    Discard(&'static str),
}

/// Starts a kept installer only when it is newer than the running version and its hash still matches.
fn decide(current: &str, sidecar: &Sidecar, actual_sha256: Option<&str>) -> Decision {
    if !is_newer(&sidecar.version, current) {
        return Decision::Discard("the kept version is not newer than this one (already updated)");
    }
    match actual_sha256 {
        Some(actual) if actual == sidecar.sha256 => Decision::Install,
        Some(_) => Decision::Discard("the kept installer no longer matches its saved hash"),
        None => Decision::Discard("the kept installer could not be read"),
    }
}

/// Run at start, before the window opens, and on Update now. If a verified, newer installer is kept, starts it silently and
/// returns true: the caller exits at once, and the installer opens the app again. Otherwise stale files are
/// deleted and false is returned.
pub fn apply_pending(dir: &Path, current: &str) -> bool {
    let update = update_dir(dir);
    if !update.exists() {
        return false;
    }
    let Some(sidecar) = std::fs::read_to_string(update.join(SIDECAR_NAME)).ok().and_then(|text| Sidecar::parse(&text)) else {
        log::info!("Update: skipped, the kept update has no valid sidecar; deleted");
        clear(&update);
        return false;
    };
    let path = installer_path(&update, &sidecar.version);
    match decide(current, &sidecar, file_hash(&path).as_deref()) {
        Decision::Install => {
            log::info!("Update: installing {} on open", sidecar.version);
            match std::process::Command::new(&path).args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"]).spawn() {
                Ok(_) => true,
                Err(e) => {
                    log::warn!("Update: the installer could not start ({e}); deleted");
                    clear(&update);
                    false
                }
            }
        }
        Decision::Discard(why) => {
            log::info!("Update: skipped, {why}; deleted");
            clear(&update);
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release_json() -> Value {
        json!({
            "tag_name": "v0.3.0",
            "draft": false,
            "prerelease": false,
            "html_url": "https://github.com/Isaraiscool/lurebound-fisch-macro/releases/tag/v0.3.0",
            "assets": [
                { "name": "notes.txt", "browser_download_url": "https://github.com/x/notes.txt" },
                {
                    "name": "fisch-macro-setup-0.3.0.exe",
                    "browser_download_url": "https://github.com/Isaraiscool/lurebound-fisch-macro/releases/download/v0.3.0/fisch-macro-setup-0.3.0.exe",
                    "digest": "sha256:ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef0123456789"
                }
            ]
        })
    }

    #[test]
    fn a_release_gives_its_version_and_its_checked_installer() {
        let release = parse_release(&release_json()).expect("a release");
        assert_eq!(release.version, "0.3.0");
        let installer = release.installer.expect("an installer");
        assert_eq!(installer.sha256.as_deref(), Some("abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789"));
    }

    #[test]
    fn drafts_pre_releases_and_foreign_links_are_not_offered() {
        let mut draft = release_json();
        draft["draft"] = json!(true);
        assert_eq!(parse_release(&draft), None);
        let mut pre = release_json();
        pre["prerelease"] = json!(true);
        assert_eq!(parse_release(&pre), None);
        let mut suffix = release_json();
        suffix["tag_name"] = json!("v9.9.9-rc1");
        assert_eq!(parse_release(&suffix), None);
        let mut foreign = release_json();
        foreign["assets"][1]["browser_download_url"] = json!("https://evil.example/fisch-macro-setup.exe");
        assert_eq!(parse_release(&foreign).and_then(|release| release.installer), None);
        let mut no_hash = release_json();
        no_hash["assets"][1]["digest"] = json!("sha256:short");
        assert_eq!(parse_release(&no_hash).and_then(|release| release.installer).and_then(|installer| installer.sha256), None);
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(is_newer("0.3.0", "0.2.0"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
        assert!(!is_newer("garbage", "0.2.0"));
        assert!(is_newer("0.2.1-beta", "0.2.0"));
    }

    #[test]
    fn the_hash_is_lower_case_hex() {
        assert_eq!(hex(&[0xAB, 0x01]), "ab01");
        assert_eq!(hex(&Sha256::digest(b"")), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    }

    fn sidecar(version: &str, sha: &str) -> Sidecar {
        Sidecar { version: version.into(), sha256: sha.into() }
    }

    #[test]
    fn a_newer_installer_with_its_hash_is_installed() {
        assert_eq!(decide("0.3.13", &sidecar("0.3.14", "aa"), Some("aa")), Decision::Install);
    }

    #[test]
    fn an_older_or_equal_installer_is_discarded() {
        assert!(matches!(decide("0.3.14", &sidecar("0.3.14", "aa"), Some("aa")), Decision::Discard(_)));
        assert!(matches!(decide("0.4.0", &sidecar("0.3.14", "aa"), Some("aa")), Decision::Discard(_)));
    }

    #[test]
    fn a_hash_mismatch_or_unreadable_file_is_discarded() {
        assert!(matches!(decide("0.3.13", &sidecar("0.3.14", "aa"), Some("bb")), Decision::Discard(_)));
        assert!(matches!(decide("0.3.13", &sidecar("0.3.14", "aa"), None), Decision::Discard(_)));
    }

    #[test]
    fn the_sidecar_round_trips_and_rejects_bad_text() {
        let good = sidecar("0.3.14", &"ab".repeat(32));
        assert_eq!(Sidecar::parse(&good.to_text()), Some(good));
        assert_eq!(Sidecar::parse("0.3.14\nshort\n"), None);
        assert_eq!(Sidecar::parse(&format!("..\\evil\n{}\n", "ab".repeat(32))), None);
        assert_eq!(Sidecar::parse(""), None);
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fisch-update-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp folder");
        dir
    }

    #[test]
    fn a_kept_installer_is_found_again_and_cleanup_removes_it() {
        let dir = temp_dir("keep");
        let update = update_dir(&dir);
        let bytes = b"installer bytes";
        let kept = sidecar("0.3.14", &hex(&Sha256::digest(bytes)));
        save_pending(&update, &kept, bytes).expect("saved");
        assert!(kept_matches(&update, &kept));
        assert!(!kept_matches(&update, &sidecar("0.3.15", &kept.sha256)));
        clear(&update);
        assert!(!update.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn start_deletes_a_stale_or_tampered_update_and_does_not_install() {
        let dir = temp_dir("stale");
        let update = update_dir(&dir);
        let bytes = b"installer bytes";
        let kept = sidecar("0.3.14", &hex(&Sha256::digest(bytes)));
        // Already updated: the running version is not older.
        save_pending(&update, &kept, bytes).expect("saved");
        assert!(!apply_pending(&dir, "0.3.14"));
        assert!(!update.exists());
        // Tampered: the file no longer matches the sidecar.
        save_pending(&update, &kept, bytes).expect("saved");
        std::fs::write(installer_path(&update, "0.3.14"), b"changed").expect("written");
        assert!(!apply_pending(&dir, "0.3.13"));
        assert!(!update.exists());
        // Nothing kept at all.
        assert!(!apply_pending(&dir, "0.3.13"));
        // Update now with nothing usable keeps the app open and says so.
        let updater = Updater::idle();
        set(&updater.status, Status::Ready("0.3.14".into()));
        assert!(!updater.install_now(&dir, "0.3.13"));
        assert!(matches!(updater.status(), Status::Failed(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
