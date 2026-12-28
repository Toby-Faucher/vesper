//! The browser's side, run as the browser's own user: the X screen, the sound server and Chromium. The agent asks for a
//! page over a Unix socket. Each page gets a new Chromium with an empty profile, and all of it is gone when the page
//! closes or the agent goes away.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};
use vesper_protocol::{ToTv, TvKind};

use crate::{DISPLAY, HEIGHT, WIDTH, shared_dir, videos_dir};

/// A browser that ends sooner than this after its start is not started again at once.
const CRASH: Duration = Duration::from_secs(5);

/// A program in a process group of its own, which ends as a whole.
struct Group(Child);

impl Group {
    fn start(cmd: &mut Command) -> std::io::Result<Group> {
        cmd.process_group(0).stdin(Stdio::null()).spawn().map(Group)
    }

    fn ended(&mut self) -> bool {
        !matches!(self.0.try_wait(), Ok(None))
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        let group = Pid::from_child(&self.0);
        let _ = kill_process_group(group, Signal::TERM);
        let until = Instant::now() + Duration::from_secs(2);
        while !self.ended() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        // Its children too, also after the first one ended.
        let _ = kill_process_group(group, Signal::KILL);
        let _ = self.0.wait();
    }
}

/// One program. It stays in the stage's own process group, so it also ends when that is ended from outside.
struct Single(Child);

impl Single {
    fn start(cmd: &mut Command) -> std::io::Result<Single> {
        cmd.stdin(Stdio::null()).spawn().map(Single)
    }
}

impl Drop for Single {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The screen and the sound, up while a page is on. Chromium ends when its screen does.
struct Stage {
    _screen: Single,
    _sound: Single,
}

struct Page {
    browser: Group,
    url: String,
    started: Instant,
}

/// The address of what to show. A file is a plain name in the videos folder, never a path.
fn address(kind: TvKind, target: &str, videos: &Path) -> Option<String> {
    match kind {
        TvKind::Web => ["https://", "http://"]
            .iter()
            .any(|s| target.starts_with(s))
            .then(|| target.to_string()),
        TvKind::File => {
            if target.is_empty() || target.starts_with('.') || target.contains('/') {
                return None;
            }
            let mut url = format!("file://{}/", videos.display());
            for b in target.bytes() {
                if b.is_ascii_alphanumeric() || b"-_.".contains(&b) {
                    url.push(char::from(b));
                } else {
                    url += &format!("%{b:02X}");
                }
            }
            Some(url)
        }
        TvKind::Youtube | TvKind::Countdown => None,
    }
}

/// Chromium's own arguments. What it may do is mostly policy (`tv/policy.json`), which a page or a person at the remote
/// cannot change.
fn browser(url: &str, profile: &Path) -> Command {
    let bin = std::env::var_os("VESPER_TV_CHROMIUM").unwrap_or_else(|| "chromium".into());
    let mut c = Command::new(bin);
    c.args([
        "--kiosk",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-breakpad",
        "--disable-component-update",
        "--disable-session-crashed-bubble",
        "--hide-crash-restore-bubble",
        "--disable-gpu",
        "--disable-smooth-scrolling",
        "--autoplay-policy=no-user-gesture-required",
        "--window-position=0,0",
        "--ozone-platform=x11",
        "--password-store=basic",
    ])
    .arg(format!("--window-size={WIDTH},{HEIGHT}"))
    .arg(format!("--user-data-dir={}", profile.display()))
    // After this nothing is read as an argument.
    .arg("--")
    .arg(url);
    c.env("DISPLAY", DISPLAY)
        .env("PULSE_SERVER", pulse())
        .env("HOME", profile)
        .env("XDG_CONFIG_HOME", profile)
        .env("XDG_CACHE_HOME", profile)
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .stdout(Stdio::null());
    c
}

pub fn pulse() -> String {
    format!("unix:{}", shared_dir().join("pulse").display())
}

/// Waits until `path` is there.
fn wait_for(path: &Path) -> std::io::Result<()> {
    let until = Instant::now() + Duration::from_secs(10);
    while !path.exists() {
        if Instant::now() > until {
            return Err(std::io::Error::other(format!(
                "{} did not come up",
                path.display()
            )));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

impl Stage {
    fn up() -> std::io::Result<Stage> {
        let dir = shared_dir();
        let x_socket = PathBuf::from(format!("/tmp/.X11-unix/X{}", &DISPLAY[1..]));
        let sound = dir.join("pulse");
        let lock = PathBuf::from(format!("/tmp/.X{}-lock", &DISPLAY[1..]));
        for stale in [&x_socket, &sound, &lock] {
            let _ = std::fs::remove_file(stale);
        }
        // No TCP, and no access control: only this machine's two users can reach the socket. The screen's memory is a
        // file, which the agent reads a frame from without a copy through X.
        let screen = Single::start(
            Command::new("Xvfb")
                .arg(DISPLAY)
                .args(["-screen", "0", &format!("{WIDTH}x{HEIGHT}x24")])
                .arg("-fbdir")
                .arg(&dir)
                .args(["-ac", "-nolisten", "tcp", "-noreset", "-dpi", "96"]),
        )?;
        let load = format!(
            "module-native-protocol-unix auth-anonymous=1 socket={}",
            sound.display()
        );
        let daemon = Single::start(
            Command::new("pulseaudio")
                .args([
                    "-n",
                    "--daemonize=no",
                    "--exit-idle-time=-1",
                    "--use-pid-file=no",
                ])
                .args(["--disable-shm=yes", "--log-level=error", "-L"])
                .arg("module-null-sink sink_name=tv rate=48000 channels=2")
                .arg("-L")
                .arg(load)
                .env("HOME", &dir)
                .env("PULSE_RUNTIME_PATH", dir.join("pulse-run")),
        )?;
        let stage = Stage {
            _screen: screen,
            _sound: daemon,
        };
        wait_for(&x_socket)?;
        wait_for(&sound)?;
        Ok(stage)
    }
}

/// An empty profile folder: each page starts with nothing of the one before.
fn fresh_profile(dir: &Path) -> std::io::Result<PathBuf> {
    let p = dir.join("profile");
    if p.exists() {
        std::fs::remove_dir_all(&p)?;
    }
    std::fs::create_dir(&p)?;
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700))?;
    Ok(p)
}

fn open(url: String, dir: &Path) -> std::io::Result<Page> {
    let profile = fresh_profile(dir)?;
    Ok(Page {
        browser: Group::start(&mut browser(&url, &profile))?,
        url,
        started: Instant::now(),
    })
}

/// One agent, until it goes away. Everything it had on ends with it.
fn serve(agent: UnixStream, profiles: &Path) -> std::io::Result<()> {
    let mut answer = agent.try_clone()?;
    let (tx, asks) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(agent).lines() {
            let Ok(line) = line else { return };
            if tx.send(line).is_err() {
                return;
            }
        }
    });
    let mut stage: Option<Stage> = None;
    let mut page: Option<Page> = None;
    loop {
        match asks.recv_timeout(Duration::from_millis(250)) {
            Ok(line) => match serde_json::from_str(&line) {
                Ok(ToTv::Open { kind, target }) => {
                    drop(page.take());
                    let Some(url) = address(kind, &target, &videos_dir()) else {
                        writeln!(answer, "refused")?;
                        continue;
                    };
                    if stage.is_none() {
                        stage = Some(Stage::up()?);
                    }
                    page = Some(open(url, profiles)?);
                    writeln!(answer, "ready")?;
                }
                Ok(ToTv::Close) => {
                    drop(page.take());
                    drop(stage.take());
                    let _ = fresh_profile(profiles);
                }
                _ => return Err(std::io::Error::other("not a message for the stage")),
            },
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
        // The last page was closed, or Chromium crashed: the same page again.
        if let Some(p) = &mut page
            && p.browser.ended()
        {
            if p.started.elapsed() < CRASH {
                std::thread::sleep(CRASH);
            }
            let url = p.url.clone();
            drop(page.take());
            page = Some(open(url, profiles)?);
        }
    }
    Ok(())
}

pub fn run() -> Result<(), String> {
    let e = |e: std::io::Error| e.to_string();
    let dir = shared_dir();
    // The profile stays out of the agent's reach, in memory (`VESPER_TV_PROFILES`, a tmpfs of the browser's user).
    let profiles =
        std::env::var_os("VESPER_TV_PROFILES").map_or_else(|| dir.clone(), PathBuf::from);
    let path = dir.join("stage");
    let _ = std::fs::remove_file(&path);
    let socket = UnixListener::bind(&path).map_err(e)?;
    // The folder says who reaches it (`docs/tv.md`): its group is the agent's.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o660)).map_err(e)?;
    for agent in socket.incoming() {
        if let Err(err) = serve(agent.map_err(e)?, &profiles) {
            eprintln!("vesper-tv stage: {err}");
        }
        let _ = fresh_profile(&profiles);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_a_name_in_the_folder() {
        let at = |t: &str| address(TvKind::File, t, Path::new("/videos"));
        assert_eq!(
            at("big buck.webm").unwrap(),
            "file:///videos/big%20buck.webm"
        );
        assert_eq!(
            at("a?b#c%.webm").unwrap(),
            "file:///videos/a%3Fb%23c%25.webm"
        );
        for bad in ["", "..", "../etc/passwd", "/etc/passwd", ".profile"] {
            assert_eq!(at(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_website_is_http() {
        let at = |t: &str| address(TvKind::Web, t, Path::new("/videos"));
        assert_eq!(at("https://example.com").unwrap(), "https://example.com");
        for bad in [
            "file:///etc/passwd",
            "chrome://settings",
            "--no-sandbox",
            "",
        ] {
            assert_eq!(at(bad), None, "{bad}");
        }
    }
}
