//! `/ws/tv`: the socket of the TV's own machine (ADR 0023). It signs in with a token of its own that is good for this
//! route only, and it speaks [`FromTv`] and [`ToTv`], not the clients' messages: it gets no chat, no users and no
//! rooms, and it is in a call only while that call has its browser on.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use tokio::sync::Notify;
use tokio::time::Instant;
use vesper_protocol::compat::Wire;
use vesper_protocol::{FromTv, MAX_MSG_BYTES, ServerMsg, ShareInfo, TV_TARGET_MAX, ToTv, TvTab};

use crate::auth::hash_token;
use crate::hub::outbox_for;
use crate::limits::Kind;
use crate::tv::one_line;
use crate::ws::WsState;

/// Messages waiting for the machine. Input is the bulk of it; a machine this far behind is dropped.
const QUEUE: usize = 256;
/// Most video files it can name, and the longest name in bytes.
const FILES_MAX: usize = 200;
const FILE_NAME_MAX: usize = 200;
/// Most tabs a machine can have, whatever it says.
const TABS_MAX: u32 = 20;

/// What waits to be sent to the machine. Unlike a channel it can take things back: input that waits when the remote is passed or
/// another page comes on the screen was meant for before that, so it is thrown away. Closing it throws all of it away and ends the socket.
#[derive(Clone, Default)]
pub struct Orders(Arc<OrdersInner>);

#[derive(Default)]
struct OrdersInner {
    /// None: closed.
    waiting: Mutex<Option<VecDeque<ToTv>>>,
    changed: Notify,
}

impl Orders {
    pub fn new() -> Orders {
        let o = Orders::default();
        *o.lock() = Some(VecDeque::new());
        o
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<VecDeque<ToTv>>> {
        self.0
            .waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Queue `m`. False when that closed it, because the machine is too far behind, or when it is closed.
    pub fn push(&self, m: ToTv) -> bool {
        let mut w = self.lock();
        let Some(q) = &mut *w else { return false };
        if matches!(
            m,
            ToTv::Release | ToTv::Open { .. } | ToTv::Go { .. } | ToTv::Tab { .. } | ToTv::Close
        ) {
            q.retain(|m| !matches!(m, ToTv::Input { .. }));
        }
        let room = q.len() < QUEUE;
        if room {
            q.push_back(m);
        } else {
            *w = None;
        }
        self.0.changed.notify_one();
        room
    }

    pub fn close(&self) {
        *self.lock() = None;
        self.0.changed.notify_one();
    }

    /// The next message, or None once it is closed. For one reader.
    async fn next(&self) -> Option<ToTv> {
        loop {
            match &mut *self.lock() {
                None => return None,
                Some(q) => {
                    if let Some(m) = q.pop_front() {
                        return Some(m);
                    }
                }
            }
            self.0.changed.notified().await;
        }
    }

    async fn closed(&self) {
        while self.lock().is_some() {
            self.0.changed.notified().await;
        }
    }
}

/// Whether `h` carries the machine's token. The compared values are hashes, so the time it takes says nothing of the token.
pub(crate) fn allowed(h: &HeaderMap, want: &[u8; 32]) -> bool {
    h.get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .and_then(hash_token)
        .is_some_and(|got| got == *want)
}

pub async fn upgrade(ws: WebSocketUpgrade, State(st): State<WsState>, h: HeaderMap) -> Response {
    let Some(want) = &st.app.cfg.tv_token_sha256 else {
        return (StatusCode::NOT_FOUND, "this server has no TV").into_response();
    };
    if !allowed(&h, want) {
        tracing::warn!("a socket for the TV with no token or a wrong one");
        return (StatusCode::UNAUTHORIZED, "not the TV").into_response();
    }
    if st
        .app
        .limits
        .check(Kind::TvBox, "", st.app.limits.now())
        .is_err()
    {
        return (StatusCode::TOO_MANY_REQUESTS, "too many connections").into_response();
    }
    ws.max_message_size(MAX_MSG_BYTES)
        .max_frame_size(MAX_MSG_BYTES)
        .on_upgrade(move |socket| handle(socket, st))
}

/// The names in `files` that can be shown and sent as they are.
fn usable(mut files: Vec<String>) -> Vec<String> {
    files.retain(|f| {
        !f.is_empty()
            && f.len() <= FILE_NAME_MAX
            && !f.starts_with('.')
            && !f.contains(['/', '\\'])
            && !f.chars().any(char::is_control)
    });
    files.truncate(FILES_MAX);
    files
}

/// `tabs` as everyone in the call gets them. Titles and addresses are a page's words, and the machine only passes them on.
fn shown(mut tabs: Vec<TvTab>, files: &[String]) -> Vec<TvTab> {
    let mut seen = std::collections::HashSet::new();
    tabs.retain(|t| seen.insert(t.id));
    tabs.truncate(TABS_MAX as usize);
    for t in &mut tabs {
        t.title = one_line(&t.title);
        let web = t.url.starts_with("https://") || t.url.starts_with("http://");
        let fits = t.url.len() <= TV_TARGET_MAX && !t.url.chars().any(char::is_control);
        if !fits || !(web || files.contains(&t.url)) {
            t.url.clear();
        }
    }
    tabs
}

/// What a message of the call means to the machine. Everything else a client would get is dropped here.
fn for_tv(m: ServerMsg, me: &str) -> Option<ToTv> {
    match m {
        ServerMsg::Joined { answer, .. } => Some(ToTv::Answer { sdp: answer }),
        // Its own share, sent back only when it got less than it asked for.
        ServerMsg::PeerShare {
            user_id,
            share: Some(s),
        } if user_id == me => Some(ToTv::Rate {
            kbps: s.bitrate_kbps,
        }),
        ServerMsg::Watchers { count } => Some(ToTv::Watchers { count }),
        _ => None,
    }
}

async fn handle(mut socket: WebSocket, st: WsState) {
    let voice = &st.app.voice;
    let orders = Orders::new();
    // The call writes to it as to a client without features.
    let (tx, mut inbox) = outbox_for(Wire::negotiate(None, None).expect("protocol 2 is served"));
    let mut me: Option<(u64, String)> = None;
    let mut names = vec![];
    let mut ping = tokio::time::interval(st.ping_interval);
    let mut last_seen = Instant::now();
    loop {
        let out = tokio::select! {
            // None: a newer socket of the machine took over, or this one fell behind.
            c = orders.next() => match c {
                Some(c) => c,
                None => break,
            },
            Some(frame) = inbox.queue.recv() => {
                let Some((id, user)) = &me else { continue };
                match serde_json::from_str::<ServerMsg>(&frame) {
                    // A moderator or the rate ceiling ended its share: that turns off what is on.
                    Ok(ServerMsg::ShareStopped | ServerMsg::Error { .. }) => {
                        voice.tvbox_stopped(*id);
                        continue;
                    }
                    Ok(m) => match for_tv(m, user) {
                        Some(c) => c,
                        None => continue,
                    },
                    Err(_) => continue,
                }
            }
            _ = inbox.close.changed() => break,
            m = socket.recv() => {
                let Some(Ok(m)) = m else { break };
                last_seen = Instant::now();
                let text = match m {
                    Message::Text(t) => t,
                    Message::Close(_) => break,
                    _ => continue,
                };
                let said = serde_json::from_str::<FromTv>(&text);
                // A page can change its title as often as it likes. The machine sends what holds at the end of it.
                if let (Ok(FromTv::Tabs { page, tabs }), Some((id, _))) = (&said, &me) {
                    if st.app.limits.check(Kind::TvTabs, "", st.app.limits.now()).is_ok() {
                        voice.tvbox_tabs(*id, *page, shown(tabs.clone(), &names));
                    }
                    continue;
                }
                // What it says goes to everyone in the call.
                if st.app.limits.check(Kind::TvBox, "", st.app.limits.now()).is_err() {
                    tracing::warn!("the TV's machine says too much: disconnected");
                    break;
                }
                match (said, &me) {
                    (Ok(FromTv::Ready { files, tabs }), None) => {
                        names = usable(files);
                        // It takes the place of an older socket: the machine restarted.
                        me = Some(voice.tvbox_ready(orders.clone(), names.clone(), tabs.min(TABS_MAX)));
                        tracing::info!("the TV's machine is connected");
                    }
                    (Ok(FromTv::Join { offer }), Some((id, _))) => {
                        if let Err(e) = voice.tvbox_join(*id, offer, tx.clone()).await {
                            tracing::warn!("the TV could not join: {e:?}");
                            voice.tvbox_stopped(*id);
                        }
                    }
                    (Ok(FromTv::Share { fps, bitrate_kbps }), Some((id, _))) => {
                        let info = ShareInfo { fps, bitrate_kbps, sound: true };
                        if let Err(e) = voice.tvbox_share(*id, info) {
                            tracing::warn!("the TV could not share: {e:?}");
                            voice.tvbox_stopped(*id);
                        }
                    }
                    (bad, _) => {
                        tracing::warn!("unexpected message from the TV's machine: {:?}", bad.err());
                        break;
                    }
                }
                continue;
            }
            _ = tokio::time::sleep_until(last_seen + st.ping_interval * 2) => break,
            _ = ping.tick() => {
                if socket.send(Message::Ping(Default::default())).await.is_err() {
                    break;
                }
                continue;
            }
        };
        // Its place in the call goes with what it shows.
        if let (ToTv::Close, Some((id, _))) = (&out, &me) {
            voice.tvbox_leave(*id);
        }
        let text = serde_json::to_string(&out).expect("ToTv serialises");
        let sent = tokio::time::timeout(Duration::from_secs(5), socket.send(Message::text(text)));
        let sent = tokio::select! {
            r = sent => matches!(r, Ok(Ok(()))),
            _ = orders.closed() => false,
        };
        if !sent {
            break;
        }
    }
    if let Some((id, _)) = me {
        voice.tvbox_gone(id);
        tracing::info!("the TV's machine disconnected");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_token_opens_it() {
        let token = "ab".repeat(32);
        let want = hash_token(&token).unwrap();
        let with = |v: String| {
            let mut h = HeaderMap::new();
            h.insert(header::AUTHORIZATION, v.parse().unwrap());
            allowed(&h, &want)
        };
        assert!(with(format!("Bearer {token}")));
        assert!(!allowed(&HeaderMap::new(), &want));
        for bad in [
            token.clone(),
            format!("Bearer {}", "cd".repeat(32)),
            "Bearer ".into(),
            format!("Basic {token}"),
        ] {
            assert!(!with(bad.clone()), "{bad}");
        }
    }

    #[tokio::test]
    async fn waiting_input_goes_when_the_remote_passes() {
        let input = |x| ToTv::Input {
            input: vesper_protocol::TvInput::Move { x, y: 0. },
        };
        let open = ToTv::Open {
            kind: vesper_protocol::TvKind::Web,
            target: "https://example.com".into(),
            page: Some(1),
        };
        let go = ToTv::Go {
            kind: vesper_protocol::TvKind::Web,
            target: "https://example.com".into(),
            new_tab: false,
        };
        let tab = ToTv::Tab {
            tab: 1,
            to: vesper_protocol::TvTabTo::Show,
        };
        for end in [ToTv::Release, ToTv::Close, open, go, tab] {
            let o = Orders::new();
            assert!(o.push(ToTv::Rate { kbps: 1 }) && o.push(input(0.1)) && o.push(input(0.2)));
            assert!(o.push(end.clone()) && o.push(input(0.3)));
            let mut got = vec![];
            for _ in 0..3 {
                got.push(o.next().await.unwrap());
            }
            assert_eq!(got, [ToTv::Rate { kbps: 1 }, end, input(0.3)]);
        }
    }

    #[tokio::test]
    async fn a_machine_too_far_behind_is_closed_at_once() {
        let o = Orders::new();
        for _ in 0..QUEUE {
            assert!(o.push(ToTv::Watchers { count: 1 }));
        }
        assert!(!o.push(ToTv::Release));
        o.closed().await;
        assert_eq!(o.next().await, None, "nothing that waited is still sent");
        assert!(!o.push(ToTv::Close));
    }

    #[test]
    fn tabs_say_only_what_can_be_shown() {
        let tab = |id, title: &str, url: &str| TvTab {
            id,
            title: title.into(),
            url: url.into(),
            active: false,
        };
        let files = ["a.webm".to_string()];
        let urls = |url: &str| shown(vec![tab(1, "", url)], &files)[0].url.clone();
        for good in ["https://example.com/x", "http://example.com", "a.webm"] {
            assert_eq!(urls(good), good);
        }
        let long = format!("https://example.com/{}", "x".repeat(TV_TARGET_MAX));
        for bad in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "chrome://settings",
            "b.webm",
            "https://a.example/\n",
            &long,
        ] {
            assert_eq!(urls(bad), "", "{bad}");
        }
        let t = shown(vec![tab(1, "a\nb", ""), tab(1, "again", "")], &files);
        assert_eq!(t, [tab(1, "a b", "")], "one tab for each id");
        let title = &shown(vec![tab(1, &"é".repeat(500), "")], &files)[0].title;
        assert_eq!(title.chars().count(), vesper_protocol::TV_TITLE_MAX);
        let turned = &shown(
            vec![tab(1, "\u{202e}moc.knab\u{2069}\u{200b} \u{feff}ok", "")],
            &files,
        )[0]
        .title;
        assert_eq!(turned, "moc.knab ok", "a title reads as it is written");
        let many = (0..99).map(|i| tab(i, "", "")).collect();
        assert_eq!(shown(many, &files).len(), TABS_MAX as usize);
    }

    #[test]
    fn file_names_are_plain_names() {
        let files = [
            "a.webm",
            "../x",
            "a/b",
            ".hidden",
            "",
            "x\ny",
            &"l".repeat(201),
        ];
        assert_eq!(usable(files.map(String::from).to_vec()), ["a.webm"]);
        assert_eq!(usable(vec!["a".into(); 500]).len(), FILES_MAX);
    }

    /// The machine reads nothing of the call but its own answer, rate and audience.
    #[test]
    fn the_calls_people_do_not_reach_it() {
        let me = "a".repeat(32);
        let share = |user_id: &str| ServerMsg::PeerShare {
            user_id: user_id.into(),
            share: Some(ShareInfo {
                fps: 30,
                bitrate_kbps: 900,
                sound: true,
            }),
        };
        assert_eq!(for_tv(share(&me), &me), Some(ToTv::Rate { kbps: 900 }));
        assert_eq!(for_tv(share("b"), &me), None);
        let left = ServerMsg::PeerLeft {
            user_id: "b".into(),
        };
        assert_eq!(for_tv(left, &me), None);
        assert_eq!(for_tv(ServerMsg::Offer { sdp: "v=0".into() }, &me), None);
    }
}
