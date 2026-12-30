//! The browser's side, run as the browser's own user: the X screen, the sound server and Chromium. The agent asks for a
//! page over a Unix socket. Each page gets a new Chromium with an empty profile, and all of it is gone when the page
//! closes or the agent goes away. Its tabs are steered over its DevTools pipe (`tabs.rs`), which only this program holds.
//!
//! In the machine each page is a service of its own (`vesper-tv page`, started by systemd for each connection to
//! `VESPER_TV_PAGES`). So what gets out of Chromium's sandbox is still in that service's control group, which the browser's user
//! cannot leave, and systemd ends all of it with the page (`guard.rs`).

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};
use vesper_protocol::{ToTv, TvKind, TvTab};

use crate::above::Above;
use crate::tabs::Tabs;
use crate::{DISPLAY, HEIGHT, WIDTH, shared_dir, videos_dir};

/// A browser that ends sooner than this after its start is not started again at once.
const CRASH: Duration = Duration::from_secs(5);

/// One that lasted this long did not end because of its first page.
const STEADY: Duration = Duration::from_secs(60);

/// A program in a process group of its own, which ends as a whole.
struct Group(Child);

impl Group {
    fn start(cmd: &mut Command) -> std::io::Result<Group> {
        cmd.process_group(0).spawn().map(Group)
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

/// A page that is on: the connection to its `vesper-tv page`, which ends when either side does.
struct Page {
    line: UnixStream,
    /// What it says, until `pass_on`.
    lines: Option<BufReader<UnixStream>>,
    /// Without systemd (`web/e2e/tv-browser.mjs`): the page's program itself.
    _own: Option<Group>,
    /// The last address it was sent to.
    url: String,
    /// Where the tab on the screen is, as it last said.
    shown: Arc<Mutex<String>>,
    /// It took the place of one that ended.
    again: bool,
    started: Instant,
    ended: Arc<AtomicBool>,
}

/// The next line about the tabs, with its end. None: the other side is gone, or it says more than any set of tabs takes. What it
/// runs may have broken out of Chromium's sandbox.
pub fn line(from: &mut impl BufRead) -> Option<Vec<u8>> {
    let mut line = vec![];
    from.take(256 * 1024).read_until(b'\n', &mut line).ok()?;
    line.ends_with(b"\n").then_some(line)
}

/// What a page says once its browser is started.
const UP: &str = "up";
/// The least between two lists of the tabs.
const TELL: Duration = Duration::from_millis(100);
/// How often Chromium is asked for the tabs' titles, and told again which one is in front.
const TICK: Duration = Duration::from_millis(500);
/// The most a page takes to end, or to start.
const PAGE: Duration = Duration::from_secs(8);

impl Page {
    fn open(url: String) -> std::io::Result<Page> {
        let until = Instant::now() + PAGE;
        loop {
            let (line, own) = match std::env::var_os("VESPER_TV_PAGES") {
                Some(socket) => (UnixStream::connect(socket)?, None),
                None => {
                    let (ours, theirs) = UnixStream::pair()?;
                    let mut c = Command::new(std::env::current_exe()?);
                    c.arg("page").stdin(std::os::fd::OwnedFd::from(theirs));
                    (ours, Some(Group::start(&mut c)?))
                }
            };
            line.set_read_timeout(Some(PAGE))?;
            // One page at a time: while the last one still ends, systemd closes the connection of the next.
            let mut said = String::new();
            let asked = writeln!(&line, "{url}");
            let mut lines = BufReader::new(line.try_clone()?);
            if asked.is_ok() && lines.read_line(&mut said).is_ok() && said.trim() == UP {
                line.set_read_timeout(None)?;
                return Ok(Page {
                    line,
                    lines: Some(lines),
                    _own: own,
                    shown: Arc::new(Mutex::new(url.clone())),
                    url,
                    again: false,
                    started: Instant::now(),
                    ended: Arc::default(),
                });
            }
            if Instant::now() > until {
                return Err(std::io::Error::other("the page did not start"));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// From here on what it says of its tabs goes to the agent, a line at a time.
    fn pass_on(&mut self, agent: &UnixStream) -> std::io::Result<()> {
        let Some(mut lines) = self.lines.take() else {
            return Ok(());
        };
        let (mut agent, ended) = (agent.try_clone()?, self.ended.clone());
        let shown = self.shown.clone();
        std::thread::spawn(move || {
            while let Some(line) = line(&mut lines) {
                if let Some(url) = front(&line, &videos_dir()) {
                    *shown.lock().unwrap_or_else(PoisonError::into_inner) = url;
                }
                if agent.write_all(&line).is_err() {
                    break;
                }
            }
            ended.store(true, Ordering::Release);
        });
        Ok(())
    }

    fn ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }

    /// The same again after it ended, at the page that was on the screen. One that soon ends again may do so because of that page: then
    /// at the address that someone chose.
    fn reopen(self) -> std::io::Result<Page> {
        let shown = self
            .shown
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let url = self.url.clone();
        let at = if self.again && self.started.elapsed() < STEADY {
            url.clone()
        } else {
            shown
        };
        drop(self);
        let mut p = Page::open(at)?;
        p.url = url;
        p.again = true;
        Ok(p)
    }

    /// Passes on what the holder wants of its tabs.
    fn tell(&mut self, m: &ToTv) -> std::io::Result<()> {
        if let ToTv::Go { kind, target, .. } = m {
            let Some(url) = address(*kind, target, &videos_dir()) else {
                return Ok(());
            };
            self.url.clone_from(&url);
            *self.shown.lock().unwrap_or_else(PoisonError::into_inner) = url;
        }
        // One that just ended is started again, at the new address.
        let _ = writeln!(&self.line, "{}", serde_json::to_string(m)?);
        Ok(())
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        let _ = self.line.shutdown(std::net::Shutdown::Write);
        let until = Instant::now() + PAGE;
        while !self.ended() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// What reaches the page's program.
enum Heard {
    /// From Chromium.
    Browser(serde_json::Value),
    /// From the stage.
    Order(ToTv),
    /// Either is gone.
    End,
}

/// Chromium's messages, each with a zero byte behind it.
fn read_browser(from: impl Read, to: &Sender<Heard>) {
    let mut from = BufReader::new(from);
    let mut m = vec![];
    while let Ok(1..) = from.read_until(0, &mut m) {
        if m.pop() == Some(0)
            && let Ok(m) = serde_json::from_slice(&m)
            && to.send(Heard::Browser(m)).is_err()
        {
            return;
        }
        m.clear();
    }
    let _ = to.send(Heard::End);
}

/// The stage's orders, a line each.
fn read_orders(from: impl BufRead, to: &Sender<Heard>) {
    for line in from.lines() {
        if let Some(m) = line.ok().and_then(|l| serde_json::from_str(&l).ok())
            && to.send(Heard::Order(m)).is_err()
        {
            return;
        }
    }
    let _ = to.send(Heard::End);
}

/// `vesper-tv page`: one Chromium with an empty profile, for as long as the connection on stdin is open. It gets the address
/// as a line, then orders for the tabs, and says what tabs there are.
pub fn page() -> Result<(), String> {
    let e = |e: std::io::Error| e.to_string();
    let mut asks = BufReader::new(std::io::stdin());
    let mut url = String::new();
    asks.read_line(&mut url).map_err(e)?;
    let url = url.trim();
    if url.is_empty() {
        return Ok(());
    }
    // In memory and closed to the agent: a tmpfs of this service alone, or the stage's folder without systemd.
    let dir = std::env::var_os("RUNTIME_DIRECTORY").map_or_else(shared_dir, PathBuf::from);
    let first = std::env::var_os("VESPER_TV_PROFILE").map(PathBuf::from);
    let profile = fresh_profile(&dir, first.as_deref()).map_err(e)?;
    let mut chromium = Group::start(&mut browser(url, &profile)).map_err(e)?;
    let pipe = chromium.0.stdin.take().zip(chromium.0.stdout.take());
    let (mut to_browser, from_browser) = pipe.ok_or("Chromium has no pipe")?;
    let mut line = UnixStream::from(
        rustix::io::fcntl_dupfd_cloexec(std::io::stdin(), 3).map_err(|e| e.to_string())?,
    );
    writeln!(line, "{UP}").map_err(e)?;
    let (tx, heard) = std::sync::mpsc::channel();
    let orders = tx.clone();
    std::thread::spawn(move || read_orders(asks, &orders));
    std::thread::spawn(move || read_browser(from_browser, &tx));
    let videos = format!("file://{}/", videos_dir().display());
    let above = Above::open().map_err(|e| e.to_string())?;
    let mut tabs = Tabs::start();
    let mut told = vec![];
    let mut tell_at = Instant::now();
    let mut ask_at = Instant::now();
    while !chromium.ended() {
        if Instant::now() >= ask_at {
            // Without a screen there is no browser either.
            let small = above.close().map_err(|e| e.to_string())?;
            tabs.tick(small);
            if tabs.lost() {
                eprintln!("vesper-tv: Chromium mutes no tab any more: it is started again");
                break;
            }
            ask_at = Instant::now() + TICK;
        }
        for m in tabs.out.drain(..) {
            // A pipe that broke is a Chromium that ended.
            let _ = to_browser.write_all(format!("{m}\0").as_bytes());
        }
        // A page can change its title without end: once in a while is enough.
        if Instant::now() >= tell_at {
            let list = tabs.list(&videos);
            if list != told {
                let text = serde_json::to_string(&list).map_err(|e| e.to_string())?;
                writeln!(line, "{text}").map_err(e)?;
                told = list;
                tell_at = Instant::now() + TELL;
            }
        }
        match heard.recv_timeout(TELL) {
            Ok(Heard::Browser(m)) => tabs.hear(&m),
            Ok(Heard::Order(ToTv::Go {
                kind,
                target,
                new_tab,
            })) => {
                if let Some(url) = address(kind, &target, &videos_dir()) {
                    tabs.go(url, new_tab);
                }
            }
            Ok(Heard::Order(ToTv::Tab { tab, to })) => tabs.tab(tab, to),
            Ok(Heard::Order(_)) | Err(RecvTimeoutError::Timeout) => {}
            Ok(Heard::End) | Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    drop(chromium);
    let _ = std::fs::remove_dir_all(&profile);
    Ok(())
}

/// The address of the tab on the screen in a line about the tabs. None: it has none that can be told.
fn front(line: &[u8], videos: &Path) -> Option<String> {
    let tabs: Vec<TvTab> = serde_json::from_slice(line).ok()?;
    let t = tabs.into_iter().find(|t| t.active)?;
    address(TvKind::Web, &t.url, videos).or_else(|| address(TvKind::File, &t.url, videos))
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
///
/// Its DevTools are on a pipe, which nothing but this program can reach: Chromium reads it at 3 and writes at 4. A shell puts
/// its own two ends there, as Rust has no safe way to.
fn browser(url: &str, profile: &Path) -> Command {
    let bin = std::env::var_os("VESPER_TV_CHROMIUM").unwrap_or_else(|| "chromium".into());
    let mut c = Command::new("/bin/sh");
    c.args(["-c", r#"exec "$0" "$@" 3<&0 4>&1 </dev/null >/dev/null"#])
        .arg(bin)
        .args([
            "--kiosk",
            "--remote-debugging-pipe",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-breakpad",
            "--disable-component-update",
            "--disable-session-crashed-bubble",
            "--hide-crash-restore-bubble",
            "--disable-gpu",
            "--disable-smooth-scrolling",
            // A window that a page fills itself and that stays in front of every tab (`above.rs` has the other kind).
            "--disable-features=DocumentPictureInPictureAPI",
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
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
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

/// Copies a folder. A link stays one, and the copy can be written to, unlike what comes from the Nix store.
fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir(to)?;
    for f in std::fs::read_dir(from)? {
        let f = f?;
        let to = to.join(f.file_name());
        let kind = f.file_type()?;
        if kind.is_dir() {
            copy(&f.path(), &to)?;
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(std::fs::read_link(f.path())?, to)?;
        } else {
            std::fs::write(to, std::fs::read(f.path())?)?;
        }
    }
    Ok(())
}

/// A new profile folder: each page starts with nothing of the one before. It is empty, or a copy of `first`: what the machine's image has
/// ready, which is the ad blocker (`tv/nix/adblock`).
fn fresh_profile(dir: &Path, first: Option<&Path>) -> std::io::Result<PathBuf> {
    let p = dir.join("profile");
    if p.exists() {
        std::fs::remove_dir_all(&p)?;
    }
    match first {
        Some(first) => copy(first, &p)?,
        None => std::fs::create_dir(&p)?,
    }
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700))?;
    Ok(p)
}

/// One agent, until it goes away. Everything it had on ends with it.
fn serve(agent: UnixStream) -> std::io::Result<()> {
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
                Ok(ToTv::Open { kind, target, .. }) => {
                    drop(page.take());
                    let Some(url) = address(kind, &target, &videos_dir()) else {
                        writeln!(answer, "refused")?;
                        continue;
                    };
                    if stage.is_none() {
                        stage = Some(Stage::up()?);
                    }
                    let mut p = Page::open(url)?;
                    writeln!(answer, "ready")?;
                    p.pass_on(&answer)?;
                    page = Some(p);
                }
                Ok(m @ (ToTv::Go { .. } | ToTv::Tab { .. })) => {
                    if let Some(p) = &mut page {
                        p.tell(&m)?;
                    }
                }
                Ok(ToTv::Close) => {
                    drop(page.take());
                    drop(stage.take());
                }
                _ => return Err(std::io::Error::other("not a message for the stage")),
            },
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
        // The last page was closed, or Chromium crashed, or it was ended to be started again.
        if let Some(p) = &mut page
            && p.ended()
        {
            if p.started.elapsed() < CRASH {
                std::thread::sleep(CRASH);
            }
            if let Some(p) = page.take() {
                let mut p = p.reopen()?;
                p.pass_on(&answer)?;
                page = Some(p);
            }
        }
    }
    Ok(())
}

pub fn run() -> Result<(), String> {
    let e = |e: std::io::Error| e.to_string();
    let dir = shared_dir();
    let path = dir.join("stage");
    let _ = std::fs::remove_file(&path);
    let socket = UnixListener::bind(&path).map_err(e)?;
    // The folder says who reaches it (`docs/tv.md`): its group is the agent's.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o660)).map_err(e)?;
    for agent in socket.incoming() {
        if let Err(err) = serve(agent.map_err(e)?) {
            eprintln!("vesper-tv stage: {err}");
        }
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
    fn a_new_browser_starts_where_the_screen_was() {
        let at = |url: &str| {
            let line = format!(
                r#"[{{"id":1,"title":"","url":"https://other.example/","active":false}},{{"id":2,"title":"","url":"{url}","active":true}}]"#
            );
            front(line.as_bytes(), Path::new("/videos"))
        };
        assert_eq!(at("https://a.example/").unwrap(), "https://a.example/");
        assert_eq!(
            at("big buck.webm").unwrap(),
            "file:///videos/big%20buck.webm"
        );
        for none in ["", "file:///etc/passwd", "../x"] {
            assert_eq!(at(none), None, "{none}");
        }
    }

    #[test]
    fn a_new_profile_is_a_copy_of_the_first() {
        let dir = std::env::temp_dir().join(format!("vesper-tv-profile-{}", std::process::id()));
        let first = dir.join("first");
        std::fs::create_dir_all(first.join("Default")).unwrap();
        let prefs = first.join("Default/Preferences");
        std::fs::write(&prefs, "{}").unwrap();
        std::fs::set_permissions(&prefs, std::fs::Permissions::from_mode(0o444)).unwrap();
        std::os::unix::fs::symlink("/nowhere", first.join("Default/Extensions")).unwrap();
        for _ in 0..2 {
            let p = fresh_profile(&dir, Some(&first)).unwrap();
            assert_eq!(
                std::fs::read_link(p.join("Default/Extensions")).unwrap(),
                Path::new("/nowhere")
            );
            // The page's own browser writes to it, and the next page has none of that.
            let prefs = p.join("Default/Preferences");
            assert_eq!(std::fs::read_to_string(&prefs).unwrap(), "{}");
            std::fs::write(prefs, "used").unwrap();
        }
        let p = fresh_profile(&dir, None).unwrap();
        assert_eq!(std::fs::read_dir(p).unwrap().count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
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
