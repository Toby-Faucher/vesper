//! Updates from GitHub releases, signed with the release key.
//!
//! 1. Check. A release build fetches `vesper-desktop.json` and its signature `vesper-desktop.json.minisig` from the
//!    latest release, at start and every 6 hours (sooner after a failure, see [`Schedule`]). The request carries no
//!    version, id or cookie. The manifest is read only when its minisign (Ed25519) signature matches one of [`KEYS`],
//!    the public keys built into the app. TLS alone is never trusted.
//! 2. Download. A newer version is downloaded in the background into the cache folder. Its size, SHA-256 and its own
//!    signature must all match the signed manifest before it is kept.
//! 3. Install. "Restart to update" checks the kept file again, unpacks it beside the app and swaps the app file: the
//!    running one becomes `<name>.old`, the new one takes its name. From an AppImage the AppImage file is replaced.
//! 4. Watch. The old build starts again as a watcher (`--update-watch`) and starts the new one. The new one says it
//!    is fine after 5 s with its window open. If it crashes or says nothing for 90 s, the watcher puts the old file
//!    back, remembers the version as bad (never offered again) and starts the old build.
//!
//! A copy that cannot replace itself (a distro or Flatpak package, a system folder, a folder it cannot write, a build
//! made with `VESPER_UPDATES=notify`) only says that a new version is out. Debug builds never check.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde::Deserialize;
use sha2::{Digest, Sha256};

/// The release key's public half (minisign). Its secret half is the `DESKTOP_MINISIGN_KEY` Actions secret, used by
/// `.github/workflows/desktop-package.yml`.
pub const KEY: &str = include_str!("../package/minisign.pub");
/// The backup key's public half. Its secret half is kept offline (`docs/release-keys.md`) and signs releases only if
/// the release key is lost.
pub const BACKUP_KEY: &str = include_str!("../package/minisign-backup.pub");
/// Every key the app takes an update from: a signature by any one of them is enough.
pub const KEYS: &[&str] = &[KEY, BACKUP_KEY];
/// Where the newest release's files are. GitHub redirects to the newest release that is not a draft or pre-release.
pub const RELEASES: &str = "https://github.com/Toby-Faucher/vesper/releases/latest/download/";
pub const MANIFEST: &str = "vesper-desktop.json";
/// A signature's file is the signed file's name with this added.
pub const SIG: &str = ".minisig";
/// How often a running app asks again.
pub const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// The first retry after a failed check. Each next one waits twice as long, up to [`EVERY`].
pub const RETRY: Duration = Duration::from_secs(15 * 60);
/// The new app gets this argument: it waits for the old one to quit instead of handing over to it.
pub const UPDATED_ARG: &str = "--updated";
/// `--updated-ok=<file>`: the new app makes this file once it runs, which tells the watcher it started.
pub const OK_ARG: &str = "--updated-ok=";
/// `--update-watch <app file> <version> <update folder>`: the old build, started as the watcher.
pub const WATCH_ARG: &str = "--update-watch";
/// How long a new build has to say it runs.
pub const START_LIMIT: Duration = Duration::from_secs(90);
/// How long the new build runs with its window open before it says it is fine.
pub const HEALTHY_AFTER: Duration = Duration::from_secs(5);
/// No build is larger (they are about 30 MB).
const MAX_BYTES: u64 = 500 * 1024 * 1024;
const MAX_SMALL: u64 = 64 * 1024;
/// The file in the update folder that lists versions that did not start.
const BAD: &str = "bad-versions";

/// Where updates come from, and the keys one of which must have signed them. Only tests use anything but [`Source::release`].
#[derive(Debug, Clone)]
pub struct Source {
    pub base: String,
    pub keys: Vec<String>,
    pub https_only: bool,
}

impl Source {
    pub fn release() -> Self {
        Source {
            base: RELEASES.into(),
            keys: KEYS.iter().map(|k| k.to_string()).collect(),
            https_only: true,
        }
    }

    fn allowed(&self, url: &str) -> bool {
        url.starts_with("https://") || (!self.https_only && url.starts_with("http://"))
    }
}

/// `vesper-desktop.json`, written and signed by the release workflow.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Manifest {
    pub version: String,
    /// The release page.
    #[serde(default)]
    pub notes: String,
    pub assets: Vec<Build>,
}

/// One download in the manifest.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Build {
    /// `windows-x64`, `windows-x64-setup`, `linux-x64` or `linux-x64-appimage`.
    pub platform: String,
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
    /// The file's own minisign signature, as `minisign -S` writes it.
    pub signature: String,
}

/// Why an update was not taken. Said in the log only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bad {
    Network,
    TooLarge,
    Signature,
    Manifest,
    Size,
    Hash,
    Disk(String),
}

impl std::fmt::Display for Bad {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Bad::Network => f.write_str("the download failed"),
            Bad::TooLarge => f.write_str("the download is too large"),
            Bad::Signature => f.write_str("the signature does not match a release key"),
            Bad::Manifest => f.write_str("the manifest could not be read"),
            Bad::Size => f.write_str("the download has the wrong size"),
            Bad::Hash => f.write_str("the download does not match its SHA-256"),
            Bad::Disk(e) => write!(f, "the file could not be saved: {e}"),
        }
    }
}

/// Checks `sig` (a `.minisig` file's text) over `data`: it must match one of `keys` (each a `.pub` file's text, or its
/// key line). A key that can not be read matches nothing.
pub fn verify<K: AsRef<str>>(keys: &[K], data: &[u8], sig: &str) -> Result<(), Bad> {
    use minisign_verify::{PublicKey, Signature};
    let sig = Signature::decode(sig.trim()).map_err(|_| Bad::Signature)?;
    let matches = |key: &str| {
        let key = key.trim();
        PublicKey::decode(key)
            .or_else(|_| PublicKey::from_base64(key))
            // Legacy (not prehashed) signatures are refused: the workflow's minisign always prehashes.
            .is_ok_and(|pk| pk.verify(data, &sig, false).is_ok())
    };
    if keys.iter().any(|k| matches(k.as_ref())) {
        Ok(())
    } else {
        Err(Bad::Signature)
    }
}

/// The manifest, once its signature matched.
pub fn read_manifest<K: AsRef<str>>(keys: &[K], json: &[u8], sig: &str) -> Result<Manifest, Bad> {
    verify(keys, json, sig)?;
    serde_json::from_slice(json).map_err(|_| Bad::Manifest)
}

/// A downloaded build against its manifest entry: the size, the SHA-256 and its own signature.
pub fn check_build<K: AsRef<str>>(keys: &[K], build: &Build, bytes: &[u8]) -> Result<(), Bad> {
    if bytes.len() as u64 != build.size {
        return Err(Bad::Size);
    }
    if !sha256_hex(bytes).eq_ignore_ascii_case(&build.sha256) {
        return Err(Bad::Hash);
    }
    verify(keys, bytes, &build.signature)
}

/// `v2.3.0` or `2.3.0` as numbers. A pre-release (`2.3.0-rc.1`) or anything else is `None`: it is never offered.
pub fn version(s: &str) -> Option<(u64, u64, u64)> {
    let mut n = s.strip_prefix('v').unwrap_or(s).split('.');
    let mut next = || n.next()?.parse::<u64>().ok();
    let v = (next()?, next()?, next()?);
    n.next().is_none().then_some(v)
}

/// The manifest's name for this system's build. `appimage`: running from an AppImage. `None`: no build is made for
/// this system.
pub fn platform(appimage: bool) -> Option<&'static str> {
    if cfg!(all(windows, target_arch = "x86_64")) {
        Some("windows-x64")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(if appimage {
            "linux-x64-appimage"
        } else {
            "linux-x64"
        })
    } else {
        None
    }
}

/// A newer release. `build` is the download for this system, or `None` when this copy only says it is out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub version: String,
    /// The release page (https), or empty.
    pub notes: String,
    pub build: Option<Build>,
}

/// The offer in a signed manifest: newer than `current`, not a version that failed to start here, and with this
/// system's build when `replace` (else, or without one, an offer to update by hand).
pub fn offer(
    m: Manifest,
    src: &Source,
    current: &str,
    platform: Option<&str>,
    replace: bool,
    bad: &[String],
) -> Option<Offer> {
    let v = version(&m.version)?;
    if v <= version(current)? || bad.iter().any(|b| version(b) == Some(v)) {
        return None;
    }
    let build = m.assets.into_iter().find(|b| {
        replace
            && Some(b.platform.as_str()) == platform
            && src.allowed(&b.url)
            && plain_name(&b.name)
            && b.sha256.len() == 64
            && b.sha256.bytes().all(|c| c.is_ascii_hexdigit())
    });
    Some(Offer {
        version: format!("{}.{}.{}", v.0, v.1, v.2),
        notes: Some(m.notes)
            .filter(|n| n.starts_with("https://"))
            .unwrap_or_default(),
        build,
    })
}

/// A file name the download can be saved under: no folders, no dot files.
fn plain_name(n: &str) -> bool {
    !n.is_empty()
        && !n.starts_with('.')
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Lowercase hex, two digits a byte.
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        // Writing to a String cannot fail.
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// The file an update replaces: the AppImage when running from one, else this exe.
pub fn target() -> Option<PathBuf> {
    match std::env::var_os("APPIMAGE") {
        Some(a) if cfg!(target_os = "linux") => Some(a.into()),
        _ => std::env::current_exe().ok(),
    }
}

/// Whether this copy may replace its own file. `env` reads a variable (tests pass their own).
pub fn can_replace(target: Option<&Path>, env: impl Fn(&str) -> Option<OsString>) -> bool {
    // A packager builds with VESPER_UPDATES=notify: their package manager updates the app.
    if option_env!("VESPER_UPDATES").is_some_and(|v| v != "replace") {
        return false;
    }
    if env("FLATPAK_ID").is_some() || env("SNAP").is_some() {
        return false;
    }
    let Some(t) = target else { return false };
    if cfg!(unix)
        && ["/usr", "/opt", "/nix", "/gnu", "/snap", "/app"]
            .iter()
            .any(|p| t.starts_with(p))
    {
        return false;
    }
    t.parent().is_some_and(writable)
}

/// A file can be made in `dir` (and is removed again).
fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".vesper-write-{}", std::process::id()));
    let ok = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// The update folder: downloads wait here, and the list of versions that did not start.
pub fn dir() -> PathBuf {
    crate::files::cache_dir("update")
}

/// Versions that did not start on this computer.
pub fn bad_versions(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join(BAD))
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

fn record_bad(dir: &Path, version: &str) {
    let mut all = bad_versions(dir);
    all.push(version.into());
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(dir.join(BAD), all.join("\n") + "\n");
}

/// When to check again: at start, every [`EVERY`] after an answer, and after a failure [`RETRY`], doubling up to
/// [`EVERY`]. Kept in the model; the view ticks it once a minute.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Schedule {
    pub busy: bool,
    pub fails: u32,
    /// `None`: due now.
    pub next: Option<Instant>,
}

impl Schedule {
    /// True when a check should start now. It is then busy until [`Schedule::done`].
    pub fn due(&mut self, now: Instant) -> bool {
        if self.busy || self.next.is_some_and(|n| now < n) {
            return false;
        }
        self.busy = true;
        true
    }

    /// A check (and the download it led to) ended at `now`.
    pub fn done(&mut self, ok: bool, now: Instant) {
        self.busy = false;
        self.fails = if ok { 0 } else { self.fails.saturating_add(1) };
        self.next = Some(now + retry_in(self.fails));
    }
}

/// The wait after `fails` failures in a row (none: [`EVERY`]).
pub fn retry_in(fails: u32) -> Duration {
    if fails == 0 {
        return EVERY;
    }
    RETRY.saturating_mul(1 << (fails - 1).min(10)).min(EVERY)
}

fn client(src: &Source) -> reqwest::Client {
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .https_only(src.https_only)
        // No version or id: GitHub learns only that some Vesper asked.
        .user_agent("vesper-desktop")
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(15 * 60))
        .build()
        .expect("the HTTP client builds")
}

/// `url`'s body, at most `max` bytes. `None` for a 404.
async fn get(http: &reqwest::Client, url: &str, max: u64) -> Result<Option<Vec<u8>>, Bad> {
    let mut res = http.get(url).send().await.map_err(|_| Bad::Network)?;
    if res.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !res.status().is_success() {
        return Err(Bad::Network);
    }
    if res.content_length().is_some_and(|n| n > max) {
        return Err(Bad::TooLarge);
    }
    let mut out = Vec::new();
    while let Some(c) = res.chunk().await.map_err(|_| Bad::Network)? {
        out.extend_from_slice(&c);
        if out.len() as u64 > max {
            return Err(Bad::TooLarge);
        }
    }
    Ok(Some(out))
}

/// Asks for the signed manifest. `Ok(None)`: nothing newer, or the latest release has no manifest.
pub async fn check(
    src: &Source,
    current: &str,
    platform: Option<&str>,
    replace: bool,
    bad: &[String],
) -> Result<Option<Offer>, Bad> {
    let http = client(src);
    let url = format!("{}{MANIFEST}", src.base);
    let Some(json) = get(&http, &url, MAX_SMALL).await? else {
        return Ok(None);
    };
    // A manifest without its signature is never read.
    let sig = get(&http, &format!("{url}{SIG}"), MAX_SMALL)
        .await?
        .ok_or(Bad::Signature)?;
    let m = read_manifest(&src.keys, &json, &String::from_utf8_lossy(&sig))?;
    Ok(offer(m, src, current, platform, replace, bad))
}

/// A build downloaded and checked, waiting in the update folder for "Restart to update".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    pub offer: Offer,
    pub file: PathBuf,
}

/// Downloads the offer's build into `dir` once its size, SHA-256 and signature match. Older downloads there go.
pub async fn download(src: &Source, offer: Offer, dir: &Path) -> Result<Staged, Bad> {
    let build = offer.build.clone().ok_or(Bad::Manifest)?;
    let http = client(src);
    let bytes = get(&http, &build.url, build.size.min(MAX_BYTES))
        .await?
        .ok_or(Bad::Network)?;
    check_build(&src.keys, &build, &bytes)?;
    let dir = dir.to_path_buf();
    let file = dir.join(format!("{}-{}", offer.version, build.name));
    let f = file.clone();
    tokio::task::spawn_blocking(move || -> io::Result<()> {
        std::fs::create_dir_all(&dir)?;
        for e in std::fs::read_dir(&dir)?.flatten() {
            if e.file_name() != BAD {
                let _ = std::fs::remove_file(e.path());
            }
        }
        let part = with_suffix(&f, ".part");
        std::fs::write(&part, &bytes)?;
        std::fs::rename(&part, &f)
    })
    .await
    .map_err(|e| Bad::Disk(e.to_string()))?
    .map_err(|e| Bad::Disk(e.to_string()))?;
    Ok(Staged { offer, file })
}

/// "Restart to update": checks the waiting file again (it sat on disk) and swaps it in for `target`.
pub fn install<K: AsRef<str>>(staged: &Staged, target: &Path, keys: &[K]) -> Result<(), String> {
    let build = staged
        .offer
        .build
        .as_ref()
        .ok_or("This version can not be installed here.")?;
    let bytes = std::fs::read(&staged.file)
        .map_err(|_| "The download is gone. Vesper will fetch it again.")?;
    check_build(keys, build, &bytes).map_err(|_| "The download did not match its signature.")?;
    unpack_and_swap(target, &build.name, &bytes)
        .map_err(|e| format!("The update could not be installed: {e}."))?;
    let _ = std::fs::remove_file(&staged.file);
    Ok(())
}

/// Puts `new` in `target`'s place: `target` becomes `<target>.old` (an older `.old` goes), and `new` is moved in. If
/// the last step fails the old file is put back. `new` must be on the same disk (it is unpacked beside `target`).
pub fn swap(target: &Path, new: &Path) -> io::Result<()> {
    let old = with_suffix(target, ".old");
    // Before the last copy for a rollback goes: the new file must be there (on every system, not only where the
    // permissions step below would notice).
    if !std::fs::metadata(new)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "the new app is not a file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(new, std::fs::Permissions::from_mode(0o755))?;
    }
    match std::fs::remove_file(&old) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    std::fs::rename(target, &old)?;
    if let Err(e) = std::fs::rename(new, target) {
        let _ = std::fs::rename(&old, target);
        return Err(e);
    }
    Ok(())
}

/// Undoes [`swap`]: `target` becomes `<target>.failed` and `<target>.old` takes its name again.
pub fn rollback(target: &Path) -> io::Result<()> {
    let (old, failed) = (with_suffix(target, ".old"), with_suffix(target, ".failed"));
    if !old.is_file() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "no old copy"));
    }
    let _ = std::fs::remove_file(&failed);
    std::fs::rename(target, &failed)?;
    if let Err(e) = std::fs::rename(&old, target) {
        let _ = std::fs::rename(&failed, target);
        return Err(e);
    }
    Ok(())
}

pub fn with_suffix(p: &Path, s: &str) -> PathBuf {
    let mut o = p.as_os_str().to_owned();
    o.push(s);
    o.into()
}

/// After the checks passed: unpacks `bytes` in a new folder beside `target` and swaps the app file in.
pub fn unpack_and_swap(target: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let dir = target.parent().ok_or(io::ErrorKind::NotFound)?;
    let work = dir.join(format!(".vesper-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir(&work)?;
    let done = (|| {
        let file = work.join(name);
        std::fs::write(&file, bytes)?;
        let new = if name.ends_with(".AppImage") {
            file
        } else {
            unpack(&file, &work)?;
            let exe = if cfg!(windows) {
                "Vesper.exe"
            } else {
                "vesper-desktop"
            };
            [work.join("Vesper").join(exe), work.join(exe)]
                .into_iter()
                .find(|p| p.is_file())
                .ok_or(io::Error::new(
                    io::ErrorKind::NotFound,
                    "the app is not in the download",
                ))?
        };
        swap(target, &new)
    })();
    let _ = std::fs::remove_dir_all(&work);
    done
}

/// The system's tar: GNU or bsdtar on Linux, bsdtar on Windows 10 and later (which also reads zip files).
fn unpack(archive: &Path, into: &Path) -> io::Result<()> {
    let tar = std::env::var_os("SystemRoot")
        .filter(|_| cfg!(windows))
        .map_or_else(
            || PathBuf::from("tar"),
            |r| Path::new(&r).join(r"System32\tar.exe"),
        );
    let ok = Command::new(tar)
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(into)
        .status()?
        .success();
    if ok {
        Ok(())
    } else {
        Err(io::Error::other("the download could not be unpacked"))
    }
}

/// After [`install`]: starts the old build (now `<target>.old`) as the watcher, which starts the new one. This app
/// quits next.
pub fn restart(target: &Path, version: &str, dir: &Path) -> io::Result<()> {
    Command::new(with_suffix(target, ".old"))
        .arg(WATCH_ARG)
        .arg(target)
        .arg(version)
        .arg(dir)
        .spawn()
        .map(drop)
}

/// How a watch ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Watched {
    /// The new build said it runs.
    Started,
    /// It quit by itself without an error before it said so (someone closed it at once).
    Quit,
    /// It crashed or hung: the old build is back, started, and the version is marked bad.
    RolledBack,
}

/// When this process was started as the watcher: watches and returns true (the process then ends).
pub fn watch_main() -> bool {
    let args: Vec<OsString> = std::env::args_os().collect();
    match args.as_slice() {
        [_, w, target, version, dir] if w == WATCH_ARG => {
            let (target, dir) = (Path::new(target), Path::new(dir));
            let version = version.to_string_lossy();
            let outcome = watch(target, &version, dir, START_LIMIT);
            let line = format!("{version}: {outcome:?}\n");
            let _ = std::fs::write(dir.join("last-update.txt"), line);
            true
        }
        _ => false,
    }
}

/// Starts `target` (the new build) and waits up to `limit` for it to say it runs. Rolls back when it does not.
pub fn watch(target: &Path, version: &str, dir: &Path, limit: Duration) -> io::Result<Watched> {
    let _ = std::fs::create_dir_all(dir);
    let ok = dir.join("started-ok");
    let _ = std::fs::remove_file(&ok);
    let mut ok_arg = OsString::from(OK_ARG);
    ok_arg.push(&ok);
    let started = Instant::now();
    let outcome = match Command::new(target).arg(UPDATED_ARG).arg(ok_arg).spawn() {
        Err(_) => Watched::RolledBack,
        Ok(mut child) => loop {
            if ok.exists() {
                break Watched::Started;
            }
            match child.try_wait() {
                Ok(Some(s)) if s.success() => break Watched::Quit,
                Ok(Some(_)) | Err(_) => break Watched::RolledBack,
                Ok(None) if started.elapsed() > limit => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Watched::RolledBack;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            }
        },
    };
    let _ = std::fs::remove_file(&ok);
    if outcome == Watched::RolledBack {
        record_bad(dir, version);
        rollback(target)?;
        Command::new(target).spawn()?;
    }
    Ok(outcome)
}

/// The file to make once this build runs, when it was started by the watcher.
pub fn ok_file() -> Option<PathBuf> {
    std::env::args_os().find_map(|a| {
        let s = a.to_str()?;
        s.strip_prefix(OK_ARG).map(PathBuf::from)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(platform: &str, url: &str) -> Build {
        Build {
            platform: platform.into(),
            name: "vesper-desktop-linux-x64.tar.gz".into(),
            url: url.into(),
            size: 3,
            sha256: "a".repeat(64),
            signature: String::new(),
        }
    }

    fn manifest(v: &str, assets: Vec<Build>) -> Manifest {
        Manifest {
            version: v.into(),
            notes: "https://github.com/Toby-Faucher/vesper/releases/tag/v9.0.0".into(),
            assets,
        }
    }

    #[test]
    fn versions_compare_as_numbers_and_pre_releases_are_never_offered() {
        assert_eq!(version("v2.10.0"), Some((2, 10, 0)));
        assert_eq!(version("2.2.1"), Some((2, 2, 1)));
        assert!(version("v2.10.0") > version("v2.9.9"));
        assert_eq!(version("v2.3.0-rc.1"), None);
        assert_eq!(version("v2.3"), None);
        assert_eq!(version("v2.3.0.1"), None);
        assert_eq!(version("desktop-v2.3.0"), None);
        let src = Source::release();
        let all = || vec![build("linux-x64", "https://x/a")];
        let o =
            |v: &str, cur: &str| offer(manifest(v, all()), &src, cur, Some("linux-x64"), true, &[]);
        assert!(o("2.2.0", "2.2.0").is_none());
        assert!(o("2.1.9", "2.2.0").is_none());
        assert!(o("3.0.0-rc.1", "2.2.0").is_none());
        assert!(o("2.3.0", "garbage").is_none());
        assert_eq!(
            o("v2.10.0", "2.9.0").map(|o| o.version),
            Some("2.10.0".into())
        );
    }

    #[test]
    fn the_offer_picks_this_systems_build_or_says_it_is_out() {
        let src = Source::release();
        let m = || {
            manifest(
                "9.0.0",
                vec![
                    build("windows-x64", "https://x/w"),
                    build("linux-x64", "https://x/l"),
                    build("linux-x64-appimage", "https://x/a"),
                ],
            )
        };
        let o = offer(m(), &src, "2.2.0", Some("linux-x64-appimage"), true, &[]).unwrap();
        assert_eq!(o.build.unwrap().url, "https://x/a");
        assert!(o.notes.starts_with("https://github.com/"));
        // Cannot replace itself, or no build for this system: an offer to update by hand.
        let o = offer(m(), &src, "2.2.0", Some("linux-x64"), false, &[]).unwrap();
        assert_eq!((o.version.as_str(), o.build), ("9.0.0", None));
        assert!(
            offer(m(), &src, "2.2.0", None, true, &[])
                .unwrap()
                .build
                .is_none()
        );
        // A version that did not start here is never offered again.
        assert!(
            offer(
                m(),
                &src,
                "2.2.0",
                Some("linux-x64"),
                true,
                &["9.0.0".into()]
            )
            .is_none()
        );
        // Plain http, a path in the name or a bad hash: not taken.
        let mut b = build("linux-x64", "http://x/l");
        assert!(
            offer(
                manifest("9.0.0", vec![b.clone()]),
                &src,
                "2.2.0",
                Some("linux-x64"),
                true,
                &[]
            )
            .unwrap()
            .build
            .is_none()
        );
        b.url = "https://x/l".into();
        b.name = "../vesper".into();
        assert!(
            offer(
                manifest("9.0.0", vec![b.clone()]),
                &src,
                "2.2.0",
                Some("linux-x64"),
                true,
                &[]
            )
            .unwrap()
            .build
            .is_none()
        );
        b.name = "ok.tar.gz".into();
        b.sha256 = "z".repeat(64);
        assert!(
            offer(
                manifest("9.0.0", vec![b]),
                &src,
                "2.2.0",
                Some("linux-x64"),
                true,
                &[]
            )
            .unwrap()
            .build
            .is_none()
        );
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            assert_eq!(platform(false), Some("linux-x64"));
            assert_eq!(platform(true), Some("linux-x64-appimage"));
        }
    }

    /// A manifest from `scripts/release-manifest.sh` over four files of the text `test build <name>\n`, read with
    /// `keys`.
    fn check_fixture(keys: &[&str], json: &[u8], sig: &str) {
        let m = read_manifest(keys, json, sig).unwrap();
        assert_eq!(m.version, "0.0.1");
        assert_eq!(m.assets.len(), 4);
        for b in &m.assets {
            let bytes = format!("test build {}\n", b.name);
            assert_eq!(check_build(keys, b, bytes.as_bytes()), Ok(()), "{}", b.name);
            assert_eq!(check_build(keys, b, b"tampered"), Err(Bad::Size));
            assert!(
                b.url.starts_with(
                    "https://github.com/Toby-Faucher/vesper/releases/download/v0.0.1/"
                )
            );
        }
        let platforms: Vec<_> = m.assets.iter().map(|b| b.platform.as_str()).collect();
        for p in [platform(false), platform(true)].into_iter().flatten() {
            assert!(platforms.contains(&p), "no {p} build in the manifest");
        }
        let mut tampered = json.to_vec();
        tampered[20] ^= 1;
        assert_eq!(read_manifest(keys, &tampered, sig), Err(Bad::Signature));
        assert_eq!(verify(keys, b"x", "not a signature"), Err(Bad::Signature));
    }

    /// `tests/fixtures/release-key-check.json` was signed by the script with the real release key. It proves the
    /// secret key matches [`KEY`], and that the script's manifest is what this module reads.
    #[test]
    fn the_release_key_signed_the_scripts_manifest() {
        let json = include_bytes!("../tests/fixtures/release-key-check.json");
        let sig = include_str!("../tests/fixtures/release-key-check.json.minisig");
        check_fixture(&[KEY], json, sig);
        check_fixture(KEYS, json, sig);
        assert_eq!(read_manifest(&[BACKUP_KEY], json, sig), Err(Bad::Signature));
    }

    /// `tests/fixtures/backup-key-check.json` was signed by the script with the backup key when it was made. It proves
    /// the kept secret key matches [`BACKUP_KEY`] and that an app takes a release signed with it.
    #[test]
    fn the_backup_key_signed_the_scripts_manifest() {
        let json = include_bytes!("../tests/fixtures/backup-key-check.json");
        let sig = include_str!("../tests/fixtures/backup-key-check.json.minisig");
        check_fixture(&[BACKUP_KEY], json, sig);
        check_fixture(KEYS, json, sig);
        assert_eq!(read_manifest(&[KEY], json, sig), Err(Bad::Signature));
    }

    #[test]
    fn the_two_built_in_keys_differ() {
        assert_eq!(KEYS, [KEY, BACKUP_KEY]);
        assert_ne!(KEY.lines().nth(1), BACKUP_KEY.lines().nth(1));
    }

    #[test]
    fn retries_double_from_15_minutes_up_to_6_hours() {
        let m = |n| retry_in(n).as_secs() / 60;
        assert_eq!(
            [m(0), m(1), m(2), m(3), m(5), m(6), m(40)],
            [360, 15, 30, 60, 240, 360, 360]
        );
        let t0 = Instant::now();
        let mut s = Schedule::default();
        assert!(s.due(t0), "at start");
        assert!(!s.due(t0), "not while one runs");
        s.done(false, t0);
        assert!(!s.due(t0 + Duration::from_secs(14 * 60)));
        assert!(s.due(t0 + RETRY));
        s.done(false, t0);
        assert!(!s.due(t0 + RETRY));
        assert!(s.due(t0 + 2 * RETRY));
        s.done(true, t0);
        assert_eq!(s.fails, 0);
        assert!(!s.due(t0 + EVERY - Duration::from_secs(1)));
        assert!(s.due(t0 + EVERY));
    }

    #[test]
    fn only_a_copy_in_a_folder_it_owns_replaces_itself() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("vesper-desktop");
        let none = |_: &str| None;
        assert!(can_replace(Some(&app), none));
        assert!(!can_replace(None, none));
        assert!(!can_replace(Some(&app), |k: &str| (k == "FLATPAK_ID")
            .then(|| "x".into())));
        assert!(!can_replace(Some(&app), |k: &str| (k == "SNAP").then(|| "x".into())));
        if cfg!(unix) {
            assert!(!can_replace(
                Some(Path::new("/usr/bin/vesper-desktop")),
                none
            ));
            assert!(!can_replace(
                Some(Path::new("/opt/vesper/vesper-desktop")),
                none
            ));
        }
        assert!(!can_replace(
            Some(&dir.path().join("missing/vesper-desktop")),
            none
        ));
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            0,
            "the probe is gone"
        );
    }

    #[test]
    fn the_swap_keeps_the_old_copy_and_a_rollback_puts_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("vesper-desktop");
        std::fs::write(&app, b"v1").unwrap();
        let new = dir.path().join("new");
        std::fs::write(&new, b"v2").unwrap();
        swap(&app, &new).unwrap();
        assert_eq!(std::fs::read(&app).unwrap(), b"v2");
        assert_eq!(
            std::fs::read(dir.path().join("vesper-desktop.old")).unwrap(),
            b"v1"
        );
        assert!(!new.exists());
        // A failed swap leaves the app and its rollback copy as they were.
        let e = swap(&app, &dir.path().join("missing")).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        assert_eq!(std::fs::read(&app).unwrap(), b"v2");
        assert_eq!(
            std::fs::read(dir.path().join("vesper-desktop.old")).unwrap(),
            b"v1",
            "the rollback copy is kept"
        );
        rollback(&app).unwrap();
        assert_eq!(std::fs::read(&app).unwrap(), b"v1");
        assert_eq!(
            std::fs::read(dir.path().join("vesper-desktop.failed")).unwrap(),
            b"v2"
        );
        let e = rollback(&app).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound, "no .old left");
        assert_eq!(std::fs::read(&app).unwrap(), b"v1");

        // A tarball as the workflow makes it: Vesper/vesper-desktop.
        if cfg!(unix) {
            let src = tempfile::tempdir().unwrap();
            std::fs::create_dir(src.path().join("Vesper")).unwrap();
            std::fs::write(src.path().join("Vesper/vesper-desktop"), b"v3").unwrap();
            let tgz = src.path().join("t.tar.gz");
            let ok = Command::new("tar")
                .arg("-czf")
                .arg(&tgz)
                .arg("-C")
                .arg(src.path())
                .arg("Vesper")
                .status()
                .unwrap()
                .success();
            assert!(ok);
            let bytes = std::fs::read(tgz).unwrap();
            unpack_and_swap(&app, "vesper-desktop-linux-x64.tar.gz", &bytes).unwrap();
            assert_eq!(std::fs::read(&app).unwrap(), b"v3");
            assert_eq!(
                std::fs::read(dir.path().join("vesper-desktop.old")).unwrap(),
                b"v1"
            );
            // The work folder is gone, and garbage leaves the app as it was.
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
            let e = unpack_and_swap(&app, "vesper-desktop-linux-x64.tar.gz", b"junk").unwrap_err();
            assert_eq!(e.to_string(), "the download could not be unpacked");
            assert_eq!(std::fs::read(&app).unwrap(), b"v3");
        }
    }
}
