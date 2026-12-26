//! System notifications and the unread count on the app's icons. Which messages notify is the web's `shouldNotify`
//! (`web/src/lib/ui/notify.ts`); the count is its title count plus unread direct messages.
//!
//! Linux: freedesktop notifications and the launcher's count (`com.canonical.Unity.LauncherEntry`, read by KDE, Dash
//! to Dock and Plank) over D-Bus with zbus, on one thread; a notification goes when its message is read or its call
//! stops ringing, on any device. Windows: toasts (`tauri-winrt-notification`) under our own
//! app id (`register`). A click opens the room and brings the window up. Message text goes to the notification only,
//! never to the log.

use std::cell::RefCell;
use std::collections::HashSet;

use vesper_protocol::{Message, RoomKind};

use crate::settings::Settings;
use crate::state::AppState;

/// What a notification is about, and so when it is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum About {
    /// Messages in this room: over once it has none unread.
    Messages(i64),
    /// A call in this DM: over once it stops ringing.
    Ring(i64),
    /// The one from Settings.
    Test,
}

impl About {
    /// The room a click opens.
    fn room(self) -> Option<i64> {
        match self {
            About::Messages(r) | About::Ring(r) => Some(r),
            About::Test => None,
        }
    }

    fn over(self, st: &AppState, rings: &[(i64, String)]) -> bool {
        match self {
            About::Messages(r) => st.unread.get(&r).is_none_or(|u| u.unread == 0),
            About::Ring(r) => !rings.iter().any(|(room, _)| *room == r),
            About::Test => false,
        }
    }
}

/// A clicked notification: the room to open, and the token that lets the window come to the front (Wayland).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Click {
    pub room: Option<i64>,
    pub token: Option<String>,
}

/// One notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub title: String,
    pub body: String,
    pub about: About,
}

/// A notification for a new message: a mention of me (mentions on), or any message in a DM (direct messages on), by
/// someone else, not deleted, in a room I am not looking at. `looking_at` is the shown room while the window has
/// focus and the room is on screen.
pub fn for_message(
    st: &AppState,
    m: &Message,
    looking_at: Option<i64>,
    s: &Settings,
) -> Option<Toast> {
    let room = st.find_room(m.room_id)?;
    let dm = room.kind == RoomKind::Dm;
    let me = st.my_id();
    let wanted = if dm {
        s.notify_dms
    } else {
        s.notify_mentions && m.mentions.iter().any(|id| id == me)
    };
    if !wanted || m.author_id == me || m.deleted || looking_at == Some(m.room_id) {
        return None;
    }
    let name = st.name_of(&m.author_id);
    let title = if dm {
        format!("{name} sent you a message")
    } else {
        format!("{name} mentioned you in {}", room.name)
    };
    let text = crate::markdown::plain(&crate::markdown::parse(&m.body));
    Some(Toast {
        title,
        body: text.trim().chars().take(120).collect(),
        about: About::Messages(m.room_id),
    })
}

/// A notification for a DM call while the window does not have focus (with focus, the ring prompt shows).
pub fn for_ring(
    st: &AppState,
    room: i64,
    caller: &str,
    focused: bool,
    s: &Settings,
) -> Option<Toast> {
    (s.notify_dms && !focused).then(|| Toast {
        title: format!("{} is calling you", st.name_of(caller)),
        body: "Open Vesper to answer.".into(),
        about: About::Ring(room),
    })
}

/// The count on the icons: mentions in rooms, every unread message in DMs.
pub fn badge(st: &AppState) -> u32 {
    st.unread
        .values()
        .map(|u| {
            let dm = st.dms.iter().any(|r| r.id == u.room_id);
            if dm { u.unread } else { u.mentions }
        })
        .sum()
}

/// The window title, the web's `titleFor` (the taskbar shows it).
pub fn title(count: u32) -> String {
    if count > 0 {
        format!("({count}) Vesper")
    } else {
        "Vesper".into()
    }
}

enum Msg {
    Show(Toast),
    /// Takes the notifications about this away.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Over(About),
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Count(u32),
}

/// The system side. Sends never block; with no notification service they do nothing.
pub struct Os {
    tx: tokio::sync::mpsc::UnboundedSender<Msg>,
    /// What the shown notifications are about.
    live: RefCell<HashSet<About>>,
}

impl Os {
    /// Starts the notification thread. `clicked` gets each click, on that thread.
    pub fn start(clicked: impl Fn(Click) + Send + Sync + 'static) -> Os {
        Os::start_on(None, clicked)
    }

    /// [`start`](Os::start) on the D-Bus at `bus` (Linux, for the tests), else on the session's.
    fn start_on(bus: Option<String>, clicked: impl Fn(Click) + Send + Sync + 'static) -> Os {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let _ = std::thread::Builder::new()
            .name("vesper-notify".into())
            .spawn(move || run(bus, rx, clicked));
        Os {
            tx,
            live: RefCell::default(),
        }
    }

    pub fn show(&self, t: Toast) {
        self.live.borrow_mut().insert(t.about);
        let _ = self.tx.send(Msg::Show(t));
    }

    /// Takes away the notifications that are over: read, here or on another device, or no longer ringing.
    pub fn settle(&self, st: &AppState, rings: &[(i64, String)]) {
        self.live.borrow_mut().retain(|a| {
            let over = a.over(st, rings);
            if over {
                let _ = self.tx.send(Msg::Over(*a));
            }
            !over
        });
    }

    /// The launcher's count (Linux only; Windows has the dot on the tray and taskbar icons, and the title).
    pub fn count(&self, n: u32) {
        let _ = self.tx.send(Msg::Count(n));
    }
}

/// Text for a server that reads the body as markup: a message that says `<b>` shows those three characters.
#[cfg(any(target_os = "linux", test))]
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The notifications sent, by the server's id.
#[cfg(any(target_os = "linux", test))]
#[derive(Default)]
struct Shown {
    about: std::collections::HashMap<u32, About>,
    /// The token the server gave for this one, just before its click.
    token: Option<(u32, String)>,
}

#[cfg(any(target_os = "linux", test))]
impl Shown {
    /// Kept: the newest 50.
    fn add(&mut self, id: u32, about: About) {
        self.about.retain(|k, _| k.saturating_add(50) > id);
        self.about.insert(id, about);
    }

    /// The ids about `about`, forgotten.
    fn take(&mut self, about: About) -> Vec<u32> {
        self.about
            .extract_if(|_, a| *a == about)
            .map(|(id, _)| id)
            .collect()
    }

    /// Signals reach every app, so those of another app's notifications are left alone.
    fn token(&mut self, id: u32, token: String) {
        if self.about.contains_key(&id) {
            self.token = Some((id, token));
        }
    }

    fn click(&mut self, id: u32) -> Option<Click> {
        let about = self.about.get(&id)?;
        Some(Click {
            room: about.room(),
            token: self.token.take().filter(|t| t.0 == id).map(|t| t.1),
        })
    }
}

#[cfg(target_os = "linux")]
fn run(
    bus: Option<String>,
    mut rx: tokio::sync::mpsc::UnboundedReceiver<Msg>,
    clicked: impl Fn(Click),
) {
    use std::collections::HashMap;

    use futures_util::StreamExt;
    use zbus::zvariant::Value;

    let r = zbus::block_on(async move {
        let conn = match bus {
            Some(b) => {
                zbus::connection::Builder::address(b.as_str())?
                    .build()
                    .await?
            }
            None => zbus::Connection::session().await?,
        };
        let proxy = zbus::Proxy::new(
            &conn,
            "org.freedesktop.Notifications",
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
        )
        .await?;
        // One stream for all its signals: the token comes just before the click it is for.
        let mut signals = proxy.receive_all_signals().await?;
        let shown = RefCell::new(Shown::default());
        let send = async {
            while let Some(m) = rx.recv().await {
                match m {
                    Msg::Show(t) => {
                        // Asked each time: the server can start after us, or be replaced.
                        let markup = proxy
                            .call::<_, _, Vec<String>>("GetCapabilities", &())
                            .await
                            .is_ok_and(|c| c.iter().any(|c| c == "body-markup"));
                        let text = if markup { escape(&t.body) } else { t.body };
                        // `desktop-entry` names the app's .desktop file, for its icon and settings.
                        let hints = HashMap::from([("desktop-entry", Value::from("vesper"))]);
                        let body = (
                            "Vesper",
                            0u32,
                            "vesper",
                            t.title.as_str(),
                            text.as_str(),
                            vec!["default", "Open"],
                            hints,
                            -1i32,
                        );
                        match proxy.call::<_, _, u32>("Notify", &body).await {
                            Ok(id) => shown.borrow_mut().add(id, t.about),
                            Err(e) => log::warn!("notification not shown: {e}"),
                        }
                    }
                    Msg::Over(about) => {
                        let ids = shown.borrow_mut().take(about);
                        for id in ids {
                            // An error means it is gone already.
                            let _ = proxy.call::<_, _, ()>("CloseNotification", &(id,)).await;
                        }
                    }
                    Msg::Count(n) => {
                        let props = HashMap::from([
                            ("count", Value::from(i64::from(n))),
                            ("count-visible", Value::from(n > 0)),
                        ]);
                        let _ = conn
                            .emit_signal(
                                None::<zbus::names::BusName<'_>>,
                                "/com/canonical/unity/launcherentry/vesper",
                                "com.canonical.Unity.LauncherEntry",
                                "Update",
                                &("application://vesper.desktop", props),
                            )
                            .await;
                    }
                }
            }
        };
        let hear = async {
            while let Some(sig) = signals.next().await {
                let head = sig.header();
                let member = head.member().map(|m| m.as_str());
                let Ok((id, text)) = sig.body().deserialize::<(u32, String)>() else {
                    continue; // NotificationClosed: an expired one may still be in the server's list and be clicked
                };
                match member {
                    Some("ActivationToken") => shown.borrow_mut().token(id, text),
                    Some("ActionInvoked") if text == "default" => {
                        let click = shown.borrow_mut().click(id);
                        if let Some(c) = click {
                            clicked(c);
                        }
                    }
                    _ => {}
                }
            }
        };
        futures_util::future::join(send, hear).await;
        Ok::<(), zbus::Error>(())
    });
    if let Err(e) = r {
        log::warn!("no notifications: {e}");
    }
}

#[cfg(windows)]
fn run(
    _bus: Option<String>,
    mut rx: tokio::sync::mpsc::UnboundedReceiver<Msg>,
    clicked: impl Fn(Click) + Send + Sync + 'static,
) {
    use std::sync::Arc;
    use tauri_winrt_notification::Toast as WinToast;

    let id = match register() {
        Ok(()) => APP_ID,
        Err(e) => {
            log::warn!("toasts show as Windows PowerShell: {e}");
            WinToast::POWERSHELL_APP_ID
        }
    };
    let clicked = Arc::new(clicked);
    while let Some(m) = rx.blocking_recv() {
        let Msg::Show(t) = m else { continue };
        let clicked = clicked.clone();
        let room = t.about.room();
        let r = WinToast::new(id)
            .title(&t.title)
            .text1(&t.body)
            .on_activated(move |_| {
                clicked(Click { room, token: None });
                Ok(())
            })
            .show();
        if let Err(e) = r {
            log::warn!("notification not shown: {e}");
        }
    }
}

/// Our app id for toasts. Registered under it, a toast says "Vesper" with our icon; no Start menu shortcut needed.
#[cfg(windows)]
const APP_ID: &str = "Vesper.Desktop";

/// Registers `APP_ID` for the current user (no admin), at every start so a portable copy gets it too. The installer
/// writes the same key and its uninstaller removes it. The icon is `vesper.png` beside Vesper.exe, written if missing;
/// in a folder we cannot write to, the toast shows without it.
#[cfg(windows)]
fn register() -> Result<(), Box<dyn std::error::Error>> {
    let key = windows_registry::CURRENT_USER
        .create(format!(r"Software\Classes\AppUserModelId\{APP_ID}"))?;
    key.set_string("DisplayName", "Vesper")?;
    let icon = std::env::current_exe()?.with_file_name("vesper.png");
    if icon.exists() || std::fs::write(&icon, crate::ui::tray::PNG).is_ok() {
        key.set_string("IconUri", icon.to_string_lossy())?;
    }
    Ok(())
}

#[cfg(not(any(target_os = "linux", windows)))]
fn run(_: Option<String>, _: tokio::sync::mpsc::UnboundedReceiver<Msg>, _: impl Fn(Click)) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests::{hello, msg};
    use vesper_protocol::Unread;

    fn state() -> AppState {
        let mut st = AppState::default();
        st.apply(&hello()); // I am Ann (a); room 1 is general, 3 a DM with Bob (b)
        st
    }

    fn m(room: i64, author: &str, mentions: &[&str], body: &str) -> Message {
        Message {
            mentions: mentions.iter().map(|s| s.to_string()).collect(),
            ..msg(10, room, author, body)
        }
    }

    #[test]
    fn notifies_like_the_web() {
        let st = state();
        let on = Settings::default();
        let t = for_message(&st, &m(1, "b", &["a"], "hi **@ann**"), None, &on).unwrap();
        assert_eq!(t.title, "Bob mentioned you in general");
        assert_eq!((t.body.as_str(), t.about), ("hi @ann", About::Messages(1)));
        let t = for_message(&st, &m(3, "b", &[], "yo"), None, &on).unwrap();
        assert_eq!(t.title, "Bob sent you a message");

        assert!(for_message(&st, &m(1, "b", &[], "no mention"), None, &on).is_none());
        assert!(for_message(&st, &m(1, "a", &["a"], "mine"), None, &on).is_none());
        let gone = Message {
            deleted: true,
            ..m(3, "b", &[], "x")
        };
        assert!(for_message(&st, &gone, None, &on).is_none());
        assert!(
            for_message(&st, &m(3, "b", &[], "x"), Some(3), &on).is_none(),
            "looking at it"
        );
        assert!(for_message(&st, &m(3, "b", &[], "x"), Some(1), &on).is_some());
        assert!(
            for_message(&st, &m(9, "b", &["a"], "x"), None, &on).is_none(),
            "unknown room"
        );
        let off = Settings {
            notify_mentions: false,
            notify_dms: false,
            ..Settings::default()
        };
        assert!(for_message(&st, &m(1, "b", &["a"], "x"), None, &off).is_none());
        assert!(for_message(&st, &m(3, "b", &[], "x"), None, &off).is_none());
        let long = "a".repeat(300);
        let t = for_message(&st, &m(3, "b", &[], &long), None, &on).unwrap();
        assert_eq!(t.body.chars().count(), 120);

        assert_eq!(
            for_ring(&st, 3, "b", false, &on).unwrap().title,
            "Bob is calling you"
        );
        assert!(
            for_ring(&st, 3, "b", true, &on).is_none(),
            "the prompt shows"
        );
        assert!(for_ring(&st, 3, "b", false, &off).is_none());
    }

    #[test]
    fn the_badge_counts_mentions_and_dm_messages() {
        let mut st = state();
        let u = |room_id, unread, mentions| Unread {
            room_id,
            last_read_id: 0,
            unread,
            mentions,
            newest_id: None,
        };
        st.unread.insert(1, u(1, 7, 2));
        st.unread.insert(3, u(3, 3, 0));
        assert_eq!(badge(&st), 5);
        assert_eq!(
            (title(5).as_str(), title(0).as_str()),
            ("(5) Vesper", "Vesper")
        );
    }

    #[test]
    fn a_notification_is_over_once_read_or_no_longer_ringing() {
        let mut st = state();
        let ring = vec![(3, "b".to_string())];
        let unread = |n| Unread {
            room_id: 3,
            last_read_id: 0,
            unread: n,
            mentions: 0,
            newest_id: None,
        };
        st.unread.insert(3, unread(1));
        assert!(!About::Messages(3).over(&st, &[]));
        assert!(!About::Ring(3).over(&st, &ring));
        assert!(About::Ring(3).over(&st, &[]), "unread does not keep a ring");
        st.unread.insert(3, unread(0));
        assert!(About::Messages(3).over(&st, &ring));
        assert!(About::Messages(9).over(&st, &[]), "a room that is gone");
    }

    #[test]
    fn a_click_takes_only_its_own_token() {
        let mut s = Shown::default();
        s.add(1, About::Messages(3));
        s.add(2, About::Ring(3));
        s.token(7, "another app".into());
        assert_eq!(s.click(7), None);
        s.token(1, "one".into());
        let click = |room, token: Option<&str>| {
            Some(Click {
                room: Some(room),
                token: token.map(Into::into),
            })
        };
        assert_eq!(s.click(2), click(3, None));
        s.token(1, "one".into());
        assert_eq!(s.click(1), click(3, Some("one")));
        assert_eq!(s.click(1), click(3, None), "used once");
        assert_eq!(s.take(About::Messages(3)), [1]);
        assert_eq!(s.click(1), None);
    }

    /// The thread against a notification server on a bus of its own.
    #[cfg(target_os = "linux")]
    #[test]
    fn notifications_on_a_real_bus() {
        use std::io::BufRead;
        use std::sync::mpsc::{Receiver, Sender, channel};
        use std::time::Duration;

        struct Server(Sender<String>, u32);
        #[zbus::interface(name = "org.freedesktop.Notifications")]
        impl Server {
            fn get_capabilities(&self) -> Vec<String> {
                vec!["body".into(), "body-markup".into()]
            }
            #[allow(clippy::too_many_arguments, reason = "the D-Bus method's own shape")]
            fn notify(
                &mut self,
                _app: String,
                _replaces: u32,
                _icon: String,
                title: String,
                body: String,
                _actions: Vec<String>,
                _hints: std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
                _expires: i32,
            ) -> u32 {
                self.1 += 1;
                let _ = self.0.send(format!("{} {title}: {body}", self.1));
                self.1
            }
            fn close_notification(&self, id: u32) {
                let _ = self.0.send(format!("close {id}"));
            }
        }
        fn next<T>(rx: &Receiver<T>) -> T {
            rx.recv_timeout(Duration::from_secs(10)).expect("in time")
        }

        struct Daemon(std::process::Child);
        impl Drop for Daemon {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let mut daemon = Daemon(
            std::process::Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address"])
                .stdout(std::process::Stdio::piped())
                .spawn()
                .expect("dbus-daemon is installed"),
        );
        let mut bus = String::new();
        std::io::BufReader::new(daemon.0.stdout.take().unwrap())
            .read_line(&mut bus)
            .unwrap();
        let bus = bus.trim().to_string();

        let (tx, calls) = channel();
        let path = "/org/freedesktop/Notifications";
        let server = zbus::block_on(async {
            zbus::connection::Builder::address(bus.as_str())?
                .serve_at(path, Server(tx, 0))?
                .name("org.freedesktop.Notifications")?
                .build()
                .await
        })
        .unwrap();
        let (tx, clicks) = channel();
        let os = Os::start_on(Some(bus), move |c| {
            let _ = tx.send(c);
        });

        let mut st = state();
        let on = Settings::default();
        let m = m(3, "b", &[], "a <b> & c");
        os.show(for_message(&st, &m, None, &on).unwrap());
        os.show(for_ring(&st, 3, "b", false, &on).unwrap());
        assert_eq!(
            next(&calls),
            "1 Bob sent you a message: a &lt;b&gt; &amp; c"
        );
        assert_eq!(next(&calls), "2 Bob is calling you: Open Vesper to answer.");

        // The app may still wait for the second id: click the first.
        let signal = |name: &'static str, text: &'static str| {
            zbus::block_on(server.emit_signal(
                None::<zbus::names::BusName<'_>>,
                path,
                "org.freedesktop.Notifications",
                name,
                &(1u32, text),
            ))
            .unwrap();
        };
        signal("ActivationToken", "tok-1");
        signal("ActionInvoked", "default");
        let want = Click {
            room: Some(3),
            token: Some("tok-1".into()),
        };
        assert_eq!(next(&clicks), want);

        // The call stops ringing, then the message is read.
        st.apply(&vesper_protocol::ServerMsg::MessageNew { message: m });
        os.settle(&st, &[]);
        assert_eq!(next(&calls), "close 2");
        st.unread.clear();
        os.settle(&st, &[]);
        assert_eq!(next(&calls), "close 1");
    }
}
