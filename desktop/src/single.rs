//! One Vesper at a time. The first one listens on a local socket (a Unix socket in the user's runtime folder, a named
//! pipe on Windows); a second launch finds it, asks it to show its window (and open its `vesper://` link, if it was
//! started with one), and exits. A socket file left by a Vesper that crashed answers nothing: it is removed and taken
//! over.
//!
//! The links: `vesper://room/<id>` and `vesper://invite/<code>?server=<address>`. An invite code is a secret: it is
//! held in a [`Secret`], whose `Debug` prints `***`, and never logged.
//!
//! The same socket carries the key bind commands ([`Act`]): a Wayland compositor gives an app no keys while another
//! has focus, but it runs a command for a key.

use vesper_protocol::Secret;

/// What [`claim`] found.
pub enum Claim {
    /// This is the only Vesper: call [`Listener::serve`] once the window is open. `None` when the socket could not be
    /// made: then this one runs alone, without the check.
    First(Option<Listener>),
    /// Another Vesper was running and was asked to show itself: exit.
    Second,
}

/// Debug builds use their own socket, so a build under work never hands over to the installed app. The parity
/// harness runs many at once, so its runs (`VESPER_DEV_SERVER` set) skip the check.
fn name() -> Option<&'static str> {
    if cfg!(any(debug_assertions, feature = "dev-hooks")) {
        if std::env::var_os("VESPER_DEV_SERVER").is_some() {
            return None;
        }
        Some("vesper-dev")
    } else {
        Some("vesper")
    }
}

/// What a launch asks of the running app: `show\n`, or `open <link>\n`, then `token <t>\n` when it was started
/// with an activation token (`XDG_ACTIVATION_TOKEN`, from the launcher), so the running app may come to the front.
fn ask(link: Option<&str>, token: Option<&str>) -> Vec<u8> {
    let mut m = match link {
        Some(l) => format!("open {l}\n"),
        None => "show\n".to_string(),
    };
    if let Some(t) = token.filter(|t| valid_token(t)) {
        m.push_str(&format!("token {t}\n"));
    }
    m.into_bytes()
}

/// What a launch such as `vesper-desktop --toggle-mute` asks of the running app. The window stays where it is.
/// There is none for push to talk: after the release of a bound key, mango 0.12.8 repeats the bind of its press, which
/// would open the mic again with nobody holding the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    ToggleMute,
    ToggleDeafen,
}

/// What `vesper-desktop --help` prints.
pub const HELP: &str = "\
Usage: vesper-desktop [vesper:// link | command]

Without a command it opens Vesper, or shows the window of the one that runs.

Commands for the running Vesper, to bind to a key in your desktop:
  --toggle-mute     mute or unmute, in a call
  --toggle-deafen   deafen or undeafen, in a call
";

impl Act {
    const ALL: [(Act, &'static str); 2] = [
        (Act::ToggleMute, "toggle-mute"),
        (Act::ToggleDeafen, "toggle-deafen"),
    ];

    fn read(name: &str) -> Option<Act> {
        Act::ALL.iter().find(|(_, n)| *n == name).map(|(a, _)| *a)
    }

    fn message(self) -> Vec<u8> {
        let name = Act::ALL.iter().find(|(a, _)| *a == self).map(|(_, n)| *n);
        format!("do {}\n", name.unwrap_or_default()).into_bytes()
    }
}

/// The command in a launch's arguments, if any.
pub fn act_arg() -> Option<Act> {
    std::env::args()
        .skip(1)
        .find_map(|a| Act::read(a.strip_prefix("--")?))
}

/// Passes the command on to the running app. The exit code: 1 when no Vesper runs. It never starts one.
pub fn send_act(act: Act) -> i32 {
    if name().is_some_and(|n| tell(n, &act.message())) {
        return 0;
    }
    eprintln!("Vesper is not running.");
    1
}

/// The longest message read: a link is far shorter.
const MAX_ASK: usize = 4096;

/// What a second launch asked: the link to open, and the launcher's activation token.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Asked {
    pub link: Option<String>,
    pub token: Option<String>,
    /// A key bind command: it comes alone.
    pub act: Option<Act>,
}

/// The token this launch was started with (Wayland), passed to the running app.
pub fn token_arg() -> Option<String> {
    std::env::var("XDG_ACTIVATION_TOKEN")
        .ok()
        .filter(|t| valid_token(t))
}

/// An activation token is an opaque printable string; anything else is not passed on.
fn valid_token(t: &str) -> bool {
    !t.is_empty() && t.len() <= 512 && t.bytes().all(|b| b.is_ascii_graphic())
}

/// `None` for anything else than [`ask`] writes: nothing happens then.
fn heard(buf: &[u8]) -> Option<Asked> {
    let s = std::str::from_utf8(buf).ok()?.strip_suffix('\n')?;
    if let Some(name) = s.strip_prefix("do ") {
        return Some(Asked {
            act: Some(Act::read(name)?),
            ..Asked::default()
        });
    }
    let mut lines = s.split('\n');
    let first = lines.next()?;
    let token = match lines.next() {
        None => None,
        Some(l) => Some(
            l.strip_prefix("token ")
                .filter(|t| valid_token(t))?
                .to_string(),
        ),
    };
    if lines.next().is_some() {
        return None;
    }
    let link = if first == "show" {
        None
    } else {
        let l = first.strip_prefix("open ")?;
        link(l)?;
        Some(l.to_string())
    };
    Some(Asked {
        link,
        token,
        act: None,
    })
}

/// A `vesper://` link the app opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Room(i64),
    /// `server` is the address the invite is for, when the link says.
    Invite {
        code: Secret,
        server: Option<String>,
    },
}

/// The link in a launch's arguments (the system passes it as one), if any.
pub fn link_arg() -> Option<String> {
    std::env::args().skip(1).find(|a| link(a).is_some())
}

/// Reads a `vesper://` link. An invite code is the server's 64 hex characters, as the web's invite page checks.
pub fn link(s: &str) -> Option<Link> {
    if s.len() > 2048 {
        return None;
    }
    let u = url::Url::parse(s).ok()?;
    if u.scheme() != "vesper" {
        return None;
    }
    let path = u.path().trim_matches('/');
    match u.host_str()? {
        "room" => path.parse().ok().filter(|id| *id > 0).map(Link::Room),
        "invite" if path.len() == 64 && path.bytes().all(|b| b.is_ascii_hexdigit()) => {
            let server = u
                .query_pairs()
                .find(|(k, _)| k == "server")
                .map(|(_, v)| v.into_owned())
                .filter(|v| v.starts_with("https://") || v.starts_with("http://"));
            Some(Link::Invite {
                code: path.to_ascii_lowercase().into(),
                server,
            })
        }
        _ => None,
    }
}

#[cfg(unix)]
use unix::tell;
#[cfg(unix)]
pub use unix::{Listener, claim};

#[cfg(unix)]
mod unix {
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};

    use super::{Asked, Claim, MAX_ASK, ask, heard};

    pub struct Listener(UnixListener);

    /// `$XDG_RUNTIME_DIR` (this user's own, mode 0700), else this user's cache folder.
    fn path(name: &str) -> PathBuf {
        dirs::runtime_dir()
            .unwrap_or_else(|| crate::files::cache_dir(""))
            .join(format!("{name}.sock"))
    }

    pub fn claim(link: Option<&str>) -> Claim {
        match super::name() {
            Some(n) => claim_at(&path(n), link),
            None => Claim::First(None),
        }
    }

    /// Sends `msg` to the running app. False when none answers.
    pub(super) fn tell(name: &str, msg: &[u8]) -> bool {
        tell_at(&path(name), msg)
    }

    pub(super) fn tell_at(path: &Path, msg: &[u8]) -> bool {
        UnixStream::connect(path).is_ok_and(|mut s| s.write_all(msg).is_ok())
    }

    pub(super) fn claim_at(path: &Path, link: Option<&str>) -> Claim {
        if tell_at(path, &ask(link, super::token_arg().as_deref())) {
            return Claim::Second;
        }
        // Nobody answers: no file, or one left by a Vesper that crashed.
        let _ = std::fs::remove_file(path);
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        Claim::First(UnixListener::bind(path).ok().map(Listener))
    }

    impl Listener {
        /// Calls `show` on a thread of its own each time another launch asks, with its link and token if it had them.
        pub fn serve(self, show: impl Fn(Asked) + Send + 'static) {
            std::thread::spawn(move || {
                let Listener(l) = self;
                for s in l.incoming().flatten() {
                    let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                    let mut buf = Vec::new();
                    let _ = s.take(MAX_ASK as u64).read_to_end(&mut buf);
                    if let Some(asked) = heard(&buf) {
                        show(asked);
                    }
                }
            });
        }
    }
}

#[cfg(windows)]
use windows::tell;
#[cfg(windows)]
pub use windows::{Listener, claim};

#[cfg(windows)]
mod windows {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};

    use super::{Asked, Claim, MAX_ASK, ask, heard};

    pub struct Listener(NamedPipeServer, String, tokio::runtime::Runtime);

    /// One pipe per user: another user's Vesper is never asked.
    fn pipe(name: &str) -> String {
        let user = std::env::var("USERNAME").unwrap_or_default();
        format!(r"\\.\pipe\{name}-{user}")
    }

    fn runtime() -> Option<tokio::runtime::Runtime> {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()
    }

    fn tell_on(rt: &tokio::runtime::Runtime, pipe: &str, msg: &[u8]) -> bool {
        rt.block_on(async {
            match ClientOptions::new().open(pipe) {
                Ok(mut c) => c.write_all(msg).await.is_ok(),
                Err(_) => false,
            }
        })
    }

    /// Sends `msg` to the running app. False when none answers.
    pub(super) fn tell(name: &str, msg: &[u8]) -> bool {
        runtime().is_some_and(|rt| tell_on(&rt, &pipe(name), msg))
    }

    pub fn claim(link: Option<&str>) -> Claim {
        let Some(n) = super::name() else {
            return Claim::First(None);
        };
        let pipe = pipe(n);
        let Some(rt) = runtime() else {
            return Claim::First(None);
        };
        if tell_on(&rt, &pipe, &ask(link, None)) {
            return Claim::Second;
        }
        // first_pipe_instance: fails if another process made the pipe first, so none can stand in for Vesper.
        let server = rt.block_on(async {
            ServerOptions::new()
                .first_pipe_instance(true)
                .reject_remote_clients(true)
                .create(&pipe)
        });
        Claim::First(server.ok().map(|s| Listener(s, pipe, rt)))
    }

    impl Listener {
        /// Calls `show` on a thread of its own each time another launch asks, with its link and token if it had them.
        pub fn serve(self, show: impl Fn(Asked) + Send + 'static) {
            std::thread::spawn(move || {
                let Listener(mut server, pipe, rt) = self;
                rt.block_on(async move {
                    loop {
                        if server.connect().await.is_err() {
                            return;
                        }
                        // The client writes one message and closes its end.
                        let mut buf = Vec::new();
                        let mut limited = (&mut server).take(MAX_ASK as u64);
                        let read = limited.read_to_end(&mut buf);
                        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), read).await;
                        if let Some(asked) = heard(&buf) {
                            show(asked);
                        }
                        // The next launch talks to a new instance of the pipe.
                        server = match ServerOptions::new()
                            .reject_remote_clients(true)
                            .create(&pipe)
                        {
                            Ok(s) => s,
                            Err(_) => return,
                        };
                    }
                });
            });
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_second_launch_asks_the_first_and_a_stale_socket_is_taken_over() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v.sock");
        // A file left by a Vesper that crashed: nobody listens on it.
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        assert!(path.exists());
        let Claim::First(Some(l)) = unix::claim_at(&path, None) else {
            panic!("the stale socket is taken over");
        };
        let (tx, rx) = std::sync::mpsc::channel();
        l.serve(move |asked| tx.send(asked.link).unwrap());
        let wait = || rx.recv_timeout(std::time::Duration::from_secs(5));
        assert!(matches!(unix::claim_at(&path, None), Claim::Second));
        assert_eq!(wait().expect("the first was asked to show itself"), None);
        assert!(matches!(
            unix::claim_at(&path, Some("vesper://room/7")),
            Claim::Second
        ));
        assert_eq!(wait().unwrap().as_deref(), Some("vesper://room/7"));
    }

    #[test]
    fn a_key_bind_command_reaches_the_running_app_and_starts_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v.sock");
        assert!(!unix::tell_at(&path, &Act::ToggleMute.message()));
        assert!(!path.exists(), "no Vesper runs, and none was started");
        let Claim::First(Some(l)) = unix::claim_at(&path, None) else {
            panic!("the first");
        };
        let (tx, rx) = std::sync::mpsc::channel();
        l.serve(move |asked| tx.send(asked).unwrap());
        for (act, name) in Act::ALL {
            assert!(
                HELP.contains(&format!("  --{name} ")),
                "{name} is in the help"
            );
            assert_eq!(act.message(), format!("do {name}\n").into_bytes());
            assert!(unix::tell_at(&path, &act.message()));
            let got = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
            let want = Asked {
                act: Some(act),
                ..Asked::default()
            };
            assert_eq!(got, want);
        }
        assert_eq!(heard(b"do quit\n"), None);
        assert_eq!(heard(b"do toggle-mute\ntoken t\n"), None);
    }

    #[test]
    fn links_are_read_strictly() {
        let code = "ab".repeat(32);
        assert_eq!(link("vesper://room/12"), Some(Link::Room(12)));
        assert_eq!(link("vesper://room/12/"), Some(Link::Room(12)));
        assert_eq!(link("vesper://room/x"), None);
        assert_eq!(link("vesper://room/0"), None);
        assert_eq!(
            link(&format!(
                "vesper://invite/{code}?server=https%3A%2F%2Fv.example"
            )),
            Some(Link::Invite {
                code: code.as_str().into(),
                server: Some("https://v.example".into())
            })
        );
        assert_eq!(
            link(&format!("vesper://invite/{code}?server=file%3A%2F%2Fx")),
            Some(Link::Invite {
                code: code.as_str().into(),
                server: None
            })
        );
        assert_eq!(link("vesper://invite/abc"), None);
        assert_eq!(link(&format!("https://invite/{code}")), None);
        assert_eq!(link("vesper://other/1"), None);
        // The hand-off message: anything else is ignored.
        assert_eq!(heard(&ask(None, None)), Some(Asked::default()));
        assert_eq!(
            heard(&ask(Some("vesper://room/3"), Some("tok-1"))),
            Some(Asked {
                link: Some("vesper://room/3".into()),
                token: Some("tok-1".into()),
                act: None
            })
        );
        assert_eq!(
            heard(&ask(None, Some("bad token"))),
            Some(Asked::default()),
            "a token with a space is not passed on"
        );
        assert_eq!(heard(b"show\ntoken a b\n"), None);
        assert_eq!(heard(b"show\ntoken t\nmore\n"), None);
        assert_eq!(heard(b"open https://evil.example\n"), None);
        assert_eq!(heard(b"show"), None);
        // The code never shows in a log line.
        let l = link(&format!("vesper://invite/{code}")).unwrap();
        assert!(!format!("{l:?}").contains(&code));
    }
}
