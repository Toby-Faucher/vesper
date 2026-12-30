//! One WebSocket per tab: JSON `ClientMsg` in, `ServerMsg` out. The upgrade needs our Origin
//! and a live session cookie; the socket then belongs to that session (see `hub.rs`).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tokio::time::Instant;
use vesper_protocol::compat::{Refusal, TooOld, Wire};
use vesper_protocol::{
    CLOSE_SESSION_ENDED, CLOSE_STALLED, CLOSE_UNSUPPORTED, ClientMsg, ErrorCode, Feature,
    MAX_MSG_BYTES, Me, Role, ServerMsg, ShareInfo, TvKind, UserInfo, youtube_id,
};
use vesper_store::{StoreError, now_ms};

use crate::AppState;
use crate::api_accounts::ApiError;
use crate::api_rooms::{listed, visible_room};
use crate::auth::{cookie_token, hash_token};
use crate::hub::{CLOSE_TOO_SLOW, Inbox, Outbox, outbox_for};
use crate::limits::{Bucket, Kind};
use crate::tv::youtube_link;
use crate::voice::JoinResult;

/// Close code when the server cannot build `Hello` (1011, "internal error").
const CLOSE_INTERNAL: u16 = 1011;
/// Close code for a socket that keeps sending past its rate limit (1008, "policy violation").
pub const CLOSE_RATE_LIMITED: u16 = 1008;

/// Budget of one socket for `tv_input`: 90 a second. The web app sends at most 60 moves a second, and keys and clicks.
const INPUT_BURST: f64 = 90.0;
const INPUT_REFILL: Duration = Duration::from_nanos(1_000_000_000 / 90);

/// Inbound budget of one socket: a burst of 20 messages, then 5 a second. `answer` is exempt,
/// since the server asks for it.
const MSG_BURST: f64 = 20.0;
const MSG_REFILL: Duration = Duration::from_millis(200);
/// Refused messages a socket may send (20, then 1 a second) before it is closed.
const REFUSED_BURST: f64 = 20.0;
const REFUSED_REFILL: Duration = Duration::from_secs(1);
/// A client that sends `ping` does so every 10 s, so 30 s with no frame from it means the socket
/// is dead (three pings lost). A client that never sent one (an older app) only answers the
/// WebSocket pings, so it gets two ping intervals (50 s) as before.
const APP_IDLE: Duration = Duration::from_secs(30);

struct Budget {
    msgs: Bucket,
    refused: Bucket,
}

#[derive(Debug, PartialEq)]
enum Admit {
    Yes,
    RateLimited,
    Close,
}

impl Budget {
    fn new(now: std::time::Instant) -> Budget {
        Budget {
            msgs: Bucket::full(MSG_BURST, now),
            refused: Bucket::full(REFUSED_BURST, now),
        }
    }

    fn admit(&mut self, now: std::time::Instant) -> Admit {
        if self.msgs.take(MSG_BURST, MSG_REFILL, now).is_ok() {
            Admit::Yes
        } else if self
            .refused
            .take(REFUSED_BURST, REFUSED_REFILL, now)
            .is_ok()
        {
            Admit::RateLimited
        } else {
            Admit::Close
        }
    }
}

#[derive(Clone)]
pub struct WsState {
    pub app: AppState,
    pub sockets: Arc<Semaphore>,
    pub ping_interval: Duration,
    /// Counts for `/metrics`.
    pub stats: Arc<WsStats>,
}

/// Why an upgrade was refused, for `/metrics`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// 403: no `Origin` or another one.
    Origin,
    /// 401: no session cookie, or one that is not live.
    Auth,
    /// 503: `VESPER_MAX_SOCKETS` are open.
    Full,
    /// The store failed while checking the session.
    Error,
    /// 400: `protocol` is not a number.
    BadProtocol,
    /// Upgraded, then closed with 4005: the client's protocol is older than `MIN_PROTOCOL`.
    TooOld,
}

impl Refused {
    pub const ALL: [Refused; 6] = [
        Refused::Origin,
        Refused::Auth,
        Refused::Full,
        Refused::Error,
        Refused::BadProtocol,
        Refused::TooOld,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Refused::Origin => "origin",
            Refused::Auth => "auth",
            Refused::Full => "full",
            Refused::Error => "error",
            Refused::BadProtocol => "bad_protocol",
            Refused::TooOld => "too_old",
        }
    }
}

/// The upgrade URL's query: what the client speaks (ADR 0017). Both missing is a client from before the contract.
#[derive(Debug, Default, serde::Deserialize)]
pub struct WireQuery {
    protocol: Option<String>,
    features: Option<String>,
}

/// Why an open socket ended, for the log and `/metrics`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// Before `Hello` was written: the write failed or the server closed it first.
    BeforeHello,
    /// The server closed it (sign out, ban, rate limit, a client too slow to read).
    Server,
    /// The client sent a close frame.
    Client,
    WriteFailed,
    PingFailed,
    ReadFailed,
    /// The TCP connection ended without a close frame.
    Gone,
    /// Nothing from the client for too long.
    Idle,
}

impl End {
    pub const ALL: [End; 8] = [
        End::BeforeHello,
        End::Server,
        End::Client,
        End::WriteFailed,
        End::PingFailed,
        End::ReadFailed,
        End::Gone,
        End::Idle,
    ];

    pub fn label(self) -> &'static str {
        match self {
            End::BeforeHello => "before_hello",
            End::Server => "server",
            End::Client => "client",
            End::WriteFailed => "write_failed",
            End::PingFailed => "ping_failed",
            End::ReadFailed => "read_failed",
            End::Gone => "gone",
            End::Idle => "idle",
        }
    }

    fn why(self) -> &'static str {
        match self {
            End::BeforeHello => "ended before hello",
            End::Server => "closed by the server",
            End::Client => "closed by the client",
            End::WriteFailed => "write failed",
            End::PingFailed => "ping write failed",
            End::ReadFailed => "read failed",
            End::Gone => "connection ended",
            End::Idle => "no pong in time",
        }
    }
}

/// WebSocket counts since start, for `/metrics`. No per-user labels.
#[derive(Default)]
pub struct WsStats {
    open: AtomicU64,
    opened: AtomicU64,
    /// Opened per protocol, from `MIN_PROTOCOL` up.
    by_protocol:
        [AtomicU64; (vesper_protocol::PROTOCOL - vesper_protocol::MIN_PROTOCOL + 1) as usize],
    refused: [AtomicU64; Refused::ALL.len()],
    ended: [AtomicU64; End::ALL.len()],
}

impl WsStats {
    /// Sockets open now.
    pub fn open(&self) -> u64 {
        self.open.load(Ordering::Relaxed)
    }

    /// Sockets opened since start.
    pub fn opened(&self) -> u64 {
        self.opened.load(Ordering::Relaxed)
    }

    /// Sockets opened since start that speak `protocol`; 0 for one this server does not serve.
    pub fn opened_with(&self, protocol: u16) -> u64 {
        protocol
            .checked_sub(vesper_protocol::MIN_PROTOCOL)
            .and_then(|i| self.by_protocol.get(i as usize))
            .map_or(0, |n| n.load(Ordering::Relaxed))
    }

    pub fn refused(&self, why: Refused) -> u64 {
        self.refused[why as usize].load(Ordering::Relaxed)
    }

    pub fn ended(&self, why: End) -> u64 {
        self.ended[why as usize].load(Ordering::Relaxed)
    }

    fn refuse(&self, why: Refused) {
        self.refused[why as usize].fetch_add(1, Ordering::Relaxed);
    }
}

/// Counts one open socket while it lives.
struct Open(Arc<WsStats>);

impl Open {
    fn new(stats: Arc<WsStats>, wire: Wire) -> Open {
        stats.opened.fetch_add(1, Ordering::Relaxed);
        if let Some(n) = wire
            .protocol()
            .checked_sub(vesper_protocol::MIN_PROTOCOL)
            .and_then(|i| stats.by_protocol.get(i as usize))
        {
            n.fetch_add(1, Ordering::Relaxed);
        }
        stats.open.fetch_add(1, Ordering::Relaxed);
        Open(stats)
    }

    /// Count the end; the open count drops with `self`.
    fn end(self, why: End) {
        self.0.ended[why as usize].fetch_add(1, Ordering::Relaxed);
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.0.open.fetch_sub(1, Ordering::Relaxed);
    }
}

pub async fn upgrade(
    ws: WebSocketUpgrade,
    State(st): State<WsState>,
    Query(q): Query<WireQuery>,
    h: HeaderMap,
) -> Response {
    // Browsers send Origin on every upgrade; another site's page must not ride our cookie.
    if !crate::auth::origin_ok(&h, &st.app.cfg.origin) {
        st.stats.refuse(Refused::Origin);
        return (StatusCode::FORBIDDEN, "request from another origin").into_response();
    }
    let Some(hash) = cookie_token(&h, st.app.cfg.secure_cookies).and_then(|t| hash_token(&t))
    else {
        st.stats.refuse(Refused::Auth);
        return (StatusCode::UNAUTHORIZED, "not signed in").into_response();
    };
    let (session_id, user) = match st.app.store.session_user(&hash, now_ms()).await {
        Ok(Some(s)) => s,
        Ok(None) => {
            st.stats.refuse(Refused::Auth);
            return (StatusCode::UNAUTHORIZED, "not signed in").into_response();
        }
        Err(e) => {
            st.stats.refuse(Refused::Error);
            return ApiError::from(e).into_response();
        }
    };
    let Ok(permit) = st.sockets.clone().try_acquire_owned() else {
        st.stats.refuse(Refused::Full);
        return (StatusCode::SERVICE_UNAVAILABLE, "too many connections").into_response();
    };
    // The protocol is picked after the session check, so only a signed-in client learns the server's version.
    let wire = match Wire::negotiate(q.protocol.as_deref(), q.features.as_deref()) {
        Ok(w) => {
            let cfg = &st.app.cfg;
            let off = [
                (Feature::Game, cfg.game_token_sha256.is_none()),
                (Feature::ShareH264, !cfg.share_h264),
            ];
            off.iter()
                .filter(|(_, off)| *off)
                .fold(w, |w, (f, _)| w.without(*f))
        }
        Err(Refusal::BadProtocol) => {
            st.stats.refuse(Refused::BadProtocol);
            return (StatusCode::BAD_REQUEST, "protocol is not a number").into_response();
        }
        Err(Refusal::TooOld(old)) => {
            st.stats.refuse(Refused::TooOld);
            let frame = old.frame(st.app.cfg.server_build());
            return ws
                .on_upgrade(move |socket| too_old(socket, frame, old, permit))
                .into_response();
        }
    };
    // Bigger messages make recv() fail, which ends (and closes) this socket only.
    ws.max_message_size(MAX_MSG_BYTES)
        .max_frame_size(MAX_MSG_BYTES)
        .on_upgrade(move |socket| handle(socket, st, user, session_id, hash, wire, permit))
}

/// A client older than `MIN_PROTOCOL`: one frame that says so in words it reads, then the close (ADR 0017).
async fn too_old(mut socket: WebSocket, frame: String, old: TooOld, _permit: OwnedSemaphorePermit) {
    tracing::info!(
        "socket refused: protocol {:?} is older than {}",
        old.asked,
        vesper_protocol::MIN_PROTOCOL
    );
    let sent =
        tokio::time::timeout(Duration::from_secs(5), socket.send(Message::text(frame))).await;
    if matches!(sent, Ok(Ok(()))) {
        close_handshake(&mut socket, CLOSE_UNSUPPORTED).await;
    }
}

/// `Hello` for `user`: everyone, the rooms in this user's list, their voice presence, and what this socket speaks.
async fn hello(
    st: &WsState,
    user: &UserInfo,
    session_id: i64,
    wire: Wire,
) -> Result<ServerMsg, StoreError> {
    let users = st.app.store.users().await?;
    let mut rooms = st.app.store.rooms().await?;
    rooms.retain(|r| listed(user, r));
    let voice = st.app.voice.peers(|id| rooms.iter().any(|r| r.id == id));
    let ids: Vec<i64> = rooms.iter().filter(|r| !r.archived).map(|r| r.id).collect();
    let unread = st.app.store.unread(&user.user_id, &ids).await?;
    Ok(ServerMsg::Hello {
        me: Me {
            user: user.clone(),
            session_id,
            server: st.app.cfg.server_build(),
            upload_max: st.app.cfg.upload_max_bytes as i64,
        },
        users,
        rooms,
        voice,
        unread,
        protocol: wire.protocol(),
        features: wire.features().list(),
    })
}

/// Send `m`, unless the socket is told to close first. False when the socket is done.
async fn send(
    socket: &mut WebSocket,
    close: &mut watch::Receiver<Option<u16>>,
    m: Message,
) -> bool {
    tokio::select! {
        r = socket.send(m) => r.is_ok(),
        _ = close.changed() => false,
    }
}

/// Check the session again, then write `Hello`. False when the socket is done. A failure queues a
/// close on `tx` and returns true, so the loop ends it in order.
async fn greet(
    socket: &mut WebSocket,
    close: &mut watch::Receiver<Option<u16>>,
    st: &WsState,
    user: &UserInfo,
    session_id: i64,
    token_hash: &[u8; 32],
    tx: &Outbox,
) -> bool {
    // A logout or ban between the upgrade's check and `add` found no socket to close, so check
    // again now that later ones will. Nothing queued meanwhile is sent: the close wins.
    match st.app.store.session_user(token_hash, now_ms()).await {
        Ok(Some((id, _))) if id == session_id => match hello(st, user, session_id, tx.wire()).await
        {
            Ok(h) => {
                let text = serde_json::to_string(&h).expect("ServerMsg serialises");
                if !send(socket, close, Message::text(text)).await {
                    return false;
                }
            }
            Err(e) => {
                tracing::error!("hello: store: {e}");
                tx.close(CLOSE_INTERNAL);
            }
        },
        Ok(_) => tx.close(CLOSE_SESSION_ENDED),
        Err(e) => {
            tracing::error!("socket session check: store: {e}");
            tx.close(CLOSE_INTERNAL);
        }
    }
    true
}

async fn handle(
    mut socket: WebSocket,
    st: WsState,
    user: UserInfo,
    session_id: i64,
    token_hash: [u8; 32],
    wire: Wire,
    _permit: OwnedSemaphorePermit,
) {
    // Counted before `Hello`, so a client that read it sees itself in `/metrics`.
    let open = Open::new(st.stats.clone(), wire);
    let (
        tx,
        Inbox {
            mut queue,
            mut close,
        },
    ) = outbox_for(wire);
    // Added before Hello is read, so no event in between is lost. Events queued meanwhile go
    // out after Hello, which is written straight to the socket.
    st.app.hub.wait_gate().await;
    let conn = st.app.hub.add(user.clone(), session_id, tx.clone());
    let user_id = user.user_id.clone();
    let mut calls = Calls::default();
    if !greet(
        &mut socket,
        &mut close,
        &st,
        &user,
        session_id,
        &token_hash,
        &tx,
    )
    .await
    {
        st.app.hub.remove(conn);
        open.end(End::BeforeHello);
        return;
    }
    let mut budget = Budget::new(std::time::Instant::now());
    let mut inputs = Bucket::full(INPUT_BURST, std::time::Instant::now());
    let mut ping = tokio::time::interval(st.ping_interval);
    let mut last_seen = Instant::now();
    // How long the client may stay silent: shorter once it showed it sends `ping`.
    let mut idle = st.ping_interval * 2;
    // Why the socket ended, for the log: a dropped call is otherwise silent here. Every end but
    // a close the server chose for a reason (sign out, rate limit) or a plain close by the client
    // (a tab closed) keeps the call for a `resume`.
    let (why, keep_call) = loop {
        tokio::select! {
            biased;
            _ = close.changed() => break (End::Server, *close.borrow() == Some(CLOSE_TOO_SLOW)),
            Some(frame) = queue.recv() => {
                if !send(&mut socket, &mut close, Message::Text(frame)).await {
                    break (End::WriteFailed, true);
                }
            }
            msg = socket.recv() => {
                let text = match msg {
                    Some(Ok(Message::Text(t))) => t,
                    Some(Ok(Message::Close(f))) => {
                        let stalled = f.is_some_and(|f| f.code == CLOSE_STALLED);
                        break (End::Client, stalled);
                    }
                    Some(Err(_)) => break (End::ReadFailed, true),
                    None => break (End::Gone, true),
                    Some(Ok(_)) => {
                        last_seen = Instant::now();
                        continue;
                    }
                };
                last_seen = Instant::now();
                let parsed = serde_json::from_str::<ClientMsg>(&text);
                // A message for a feature this socket did not get is as bad as one that does not parse.
                let parsed = parsed.and_then(|m| match m.feature() {
                    Some(f) if !wire.accept(&m) => Err(serde::de::Error::custom(format_args!(
                        "this socket does not have the {} feature",
                        f.name()
                    ))),
                    _ => Ok(m),
                });
                if matches!(parsed, Ok(ClientMsg::Ping)) {
                    idle = idle.min(APP_IDLE);
                }
                // The TV's mouse and keyboard come faster than anything else, so they have a budget of their own. Past it they are
                // dropped without a word: the next move says where the pointer is.
                if matches!(parsed, Ok(ClientMsg::TvInput { .. })) {
                    let now = std::time::Instant::now();
                    if inputs.take(INPUT_BURST, INPUT_REFILL, now).is_ok()
                        && let Some((code, message)) =
                            calls.dispatch(&st, &user_id, session_id, &tx, parsed).await
                    {
                        tx.send(ServerMsg::Error { code, message });
                    }
                    continue;
                }
                match admit_msg(&mut budget, &parsed, std::time::Instant::now()) {
                    Admit::Yes => {}
                    Admit::RateLimited => {
                        let message = describe(ErrorCode::RateLimited).into();
                        tx.send(ServerMsg::Error { code: ErrorCode::RateLimited, message });
                        continue;
                    }
                    Admit::Close => {
                        tx.close(CLOSE_RATE_LIMITED);
                        continue;
                    }
                }
                let error = calls.dispatch(&st, &user_id, session_id, &tx, parsed).await;
                if let Some((code, message)) = error {
                    tx.send(ServerMsg::Error { code, message });
                }
            }
            // Catches clients that vanished without a FIN (NAT drop, power loss, a stalled tunnel).
            // After the read: a task that wakes late (a busy server) must see a pong that is already
            // waiting before it calls the client gone.
            _ = tokio::time::sleep_until(last_seen + idle) => break (End::Idle, true),
            _ = ping.tick() => {
                if !send(&mut socket, &mut close, Message::Ping(Default::default())).await {
                    break (End::PingFailed, true);
                }
            }
        }
    };
    // Leave first, so the room sees PeerLeft now, not after the close handshake below.
    st.app.hub.remove(conn);
    if keep_call {
        calls.hold(&st, &tx);
    } else {
        calls.end(&st, &tx);
    }
    let code = *close.borrow();
    tracing::info!(
        "socket of {user_id} ended: {} (close code {code:?}, call kept: {keep_call})",
        why.why()
    );
    open.end(why);
    if let Some(code) = code {
        close_handshake(&mut socket, code).await;
    }
}

/// Send the close frame and wait for the client's close reply, so the frame is not lost to a TCP
/// reset. Bounded: a client that stopped reading cannot hold the task.
async fn close_handshake(socket: &mut WebSocket, code: u16) {
    let frame = CloseFrame {
        code,
        reason: Default::default(),
    };
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        if socket.send(Message::Close(Some(frame))).await.is_ok() {
            while let Some(Ok(m)) = socket.recv().await {
                if matches!(m, Message::Close(_)) {
                    break;
                }
            }
        }
    })
    .await;
}

/// The voice state of one socket: its call and its connection check.
#[derive(Default)]
struct Calls {
    joined: Option<JoinResult>,
    /// The SFU id of this socket's connection check, if one runs.
    check: Option<String>,
}

impl Calls {
    /// Handle one parsed client message. `Some` is the error to send back.
    async fn dispatch(
        &mut self,
        st: &WsState,
        user_id: &str,
        device: i64,
        tx: &Outbox,
        parsed: Result<ClientMsg, serde_json::Error>,
    ) -> Option<(ErrorCode, String)> {
        let voice = &st.app.voice;
        match (parsed, &self.joined) {
            (Err(e), _) => Some((ErrorCode::BadMessage, format!("bad message: {e}"))),
            (Ok(ClientMsg::Ping), _) => {
                tx.send(ServerMsg::Pong);
                None
            }
            (Ok(ClientMsg::Resume { .. }), Some(j)) if voice.is_current(&j.user_id, j.session) => {
                Some((ErrorCode::BadMessage, "already joined: leave first".into()))
            }
            (
                Ok(ClientMsg::Resume {
                    room_id,
                    session,
                    muted,
                    deafened,
                }),
                _,
            ) => {
                let call = Resume {
                    room_id,
                    session,
                    device,
                    muted,
                    deafened,
                };
                match resume(st, user_id, call, tx).await {
                    Ok(Some(j)) => self.joined = Some(j),
                    Ok(None) => tx.send(ServerMsg::ResumeFailed),
                    Err(e) => return Some(e),
                }
                None
            }
            (Ok(ClientMsg::Join { .. }), Some(j)) if voice.is_current(&j.user_id, j.session) => {
                Some((ErrorCode::BadMessage, "already joined: leave first".into()))
            }
            // Not joined, or the session ended under us (kick, other tab, SFU).
            (Ok(ClientMsg::Join { room_id, offer }), _) => {
                match join(st, user_id, room_id, offer, device, tx).await {
                    Ok(j) => {
                        self.joined = Some(j);
                        None
                    }
                    Err(e) => Some(e),
                }
            }
            (Ok(ClientMsg::Check { offer }), _) => {
                if let Some(old) = self.check.take() {
                    voice.end_check(&old);
                }
                match voice.check(offer, tx.clone()).await {
                    Ok(j) => {
                        self.check = Some(j.user_id);
                        None
                    }
                    Err(code) => Some(voice_error(st, code)),
                }
            }
            (Ok(ClientMsg::Typing { room_id }), _) => {
                typing(st, user_id, room_id, tx).await;
                None
            }
            (Ok(ClientMsg::DeclineRing { room_id }), _) => {
                voice.decline_ring(user_id, room_id);
                None
            }
            (Ok(ClientMsg::Answer { sdp }), Some(j)) => {
                voice.answer(&j.user_id, j.session, sdp);
                None
            }
            (Ok(ClientMsg::RestartIce), Some(j)) => {
                voice.restart_ice(&j.user_id, j.session);
                None
            }
            (Ok(ClientMsg::SetVoiceState { muted, deafened }), Some(j)) => {
                voice.set_state(&j.user_id, j.session, muted, deafened);
                None
            }
            (
                Ok(ClientMsg::ShareStart {
                    fps,
                    bitrate_kbps,
                    sound,
                }),
                Some(j),
            ) => {
                let info = ShareInfo {
                    fps,
                    bitrate_kbps,
                    sound,
                };
                match voice.share_start(&j.user_id, j.session, info) {
                    Ok(()) => None,
                    Err(ErrorCode::Forbidden) => Some((
                        ErrorCode::Forbidden,
                        "Screen share is only in group rooms.".into(),
                    )),
                    Err(ErrorCode::ShareCap) => Some((
                        ErrorCode::ShareCap,
                        "Too many screens are being shared right now.".into(),
                    )),
                    Err(code) => Some((code, "Bad share settings.".into())),
                }
            }
            (Ok(ClientMsg::ShareStop), Some(j)) => {
                voice.share_stop(&j.user_id, j.session);
                None
            }
            (
                Ok(ClientMsg::Watch {
                    user_id: sharer,
                    on,
                }),
                Some(j),
            ) => {
                voice.watch(&j.user_id, j.session, &sharer, on);
                None
            }
            (
                Ok(ClientMsg::Point {
                    user_id: sharer,
                    x,
                    y,
                }),
                Some(j),
            ) => voice
                .point(&j.user_id, j.session, &sharer, x, y)
                .err()
                .map(|code| (code, "Bad pointer position.".into())),
            (Ok(ClientMsg::PlaySound { sound_id }), Some(j)) => {
                play_sound(st, j, sound_id).await.err()
            }
            (
                Ok(
                    m @ (ClientMsg::TvOn
                    | ClientMsg::TvOff
                    | ClientMsg::TvSuggest { .. }
                    | ClientMsg::TvGo { .. }
                    | ClientMsg::TvTab { .. }
                    | ClientMsg::TvVote { .. }
                    | ClientMsg::TvRemove { .. }
                    | ClientMsg::TvOpen { .. }
                    | ClientMsg::TvClose
                    | ClientMsg::TvPass { .. }
                    | ClientMsg::TvTake
                    | ClientMsg::TvSet { .. }),
                ),
                Some(j),
            ) => tv(st, j, tx, m).await.err(),
            (Ok(ClientMsg::TvInput { input }), Some(j)) => {
                st.app.voice.tv_input(&j.user_id, j.session, input);
                None
            }
            (
                Ok(m @ (ClientMsg::GameOn | ClientMsg::GameOff | ClientMsg::GamePad { .. })),
                Some(j),
            ) => game(st, j, m).await.err(),
            // Ends the call and the connection check, whichever runs.
            (Ok(ClientMsg::Leave), j) if j.is_some() || self.check.is_some() => {
                self.end(st, tx);
                None
            }
            (Ok(_), _) => Some((ErrorCode::BadMessage, "join first".into())),
        }
    }

    /// Leave the call and end the connection check, whichever runs.
    fn end(&mut self, st: &WsState, tx: &Outbox) {
        if let Some(j) = self.joined.take() {
            st.app.voice.leave_from(&j.user_id, j.session, tx);
        }
        if let Some(c) = self.check.take() {
            st.app.voice.end_check(&c);
        }
    }

    /// The socket dropped: hold the call for a `resume`, end the connection check.
    fn hold(&mut self, st: &WsState, tx: &Outbox) {
        if let Some(j) = self.joined.take() {
            st.app.voice.hold(&j.user_id, j.session, tx);
        }
        self.end(st, tx);
    }
}

/// A soundboard play: the rate limit first, so a flood never reaches the store, then the clip must exist.
async fn play_sound(
    st: &WsState,
    j: &JoinResult,
    sound_id: i64,
) -> Result<(), (ErrorCode, String)> {
    let limits = &st.app.limits;
    if limits.check(Kind::Sound, &j.user_id, limits.now()).is_err() {
        return Err((
            ErrorCode::RateLimited,
            "Too many clips. Wait a moment.".into(),
        ));
    }
    match st.app.store.sound(sound_id).await {
        Ok(_) => {}
        Err(StoreError::NotFound) => {
            return Err((ErrorCode::BadMessage, "That clip was removed.".into()));
        }
        Err(e) => {
            tracing::error!("play_sound: {e}");
            return Err((ErrorCode::Internal, describe(ErrorCode::Internal).into()));
        }
    }
    st.app
        .voice
        .play_sound(&j.user_id, j.session, sound_id)
        .map_err(|code| (code, "A moderator muted you.".into()))
}

/// A Vesper TV message: the rate limit first, then the role as it is now (a moderator may take the remote and turn the
/// TV off). Who holds the remote is checked in `Voice::tv`, for every message.
async fn tv(
    st: &WsState,
    j: &JoinResult,
    tx: &Outbox,
    msg: ClientMsg,
) -> Result<(), (ErrorCode, String)> {
    let limits = &st.app.limits;
    // What the text of a `tv_go` links to on YouTube.
    let video = match &msg {
        ClientMsg::TvGo { text, .. } => youtube_link(text),
        ClientMsg::TvSuggest {
            kind: TvKind::Youtube,
            target,
            ..
        } => youtube_id(target),
        _ => None,
    };
    let kind = match msg {
        ClientMsg::TvSuggest { .. } => Kind::TvSuggest,
        // An address of the holder's is no suggestion, but a video is looked up at YouTube.
        ClientMsg::TvGo { .. } if video.is_some() || !st.app.voice.holds_remote(&j.user_id) => {
            Kind::TvSuggest
        }
        _ => Kind::Tv,
    };
    if limits.check(kind, &j.user_id, limits.now()).is_err() {
        return Err((
            ErrorCode::RateLimited,
            "Too many TV requests. Wait a moment.".into(),
        ));
    }
    if let Some(yt) = &st.app.youtube
        && let Some(id) = video
    {
        // Beside the socket: YouTube may take seconds, and this person's call goes on meanwhile. `Voice::tv` checks that they
        // are still in it.
        let (yt, voice, tx) = (yt.clone(), st.app.voice.clone(), tx.clone());
        let (user_id, session) = (j.user_id.clone(), j.session);
        let id = id.to_string();
        tokio::spawn(async move {
            let done = match yt.look_up(&id).await {
                Ok(v) => match msg {
                    ClientMsg::TvGo { text, new_tab } => {
                        voice.tv_go(&user_id, session, &text, new_tab, Some(v.title))
                    }
                    ClientMsg::TvSuggest { kind, title, .. } => {
                        let msg = ClientMsg::TvSuggest {
                            kind,
                            target: id,
                            title: if title.trim().is_empty() {
                                v.title
                            } else {
                                title
                            },
                        };
                        voice.tv(&user_id, session, false, msg)
                    }
                    _ => Ok(()),
                },
                Err(why) => Err((ErrorCode::BadMessage, why)),
            };
            if let Err((code, message)) = done {
                tx.send(ServerMsg::Error {
                    code,
                    message: message.into(),
                });
            }
        });
        return Ok(());
    }
    if let ClientMsg::TvGo { text, new_tab } = &msg {
        return st
            .app
            .voice
            .tv_go(&j.user_id, j.session, text, *new_tab, None)
            .map_err(|(code, text)| (code, text.into()));
    }
    let moderator = match msg {
        ClientMsg::TvOff | ClientMsg::TvTake | ClientMsg::TvRemove { .. } => {
            let user = st.app.store.user(&j.user_id).await.map_err(|e| {
                tracing::error!("tv: store: {e}");
                (ErrorCode::Internal, describe(ErrorCode::Internal).into())
            })?;
            user.role != Role::Member
        }
        _ => false,
    };
    st.app
        .voice
        .tv(&j.user_id, j.session, moderator, msg)
        .map_err(|(code, text)| (code, text.into()))
}

/// A game message: the rate limit first, then the role as it is now. The rest is checked in `Voice::game`.
async fn game(st: &WsState, j: &JoinResult, msg: ClientMsg) -> Result<(), (ErrorCode, String)> {
    let limits = &st.app.limits;
    // Taking the pad back is never refused for having asked too much: it is the way to stop someone.
    let back = matches!(
        msg,
        ClientMsg::GameOff | ClientMsg::GamePad { user_id: None }
    );
    if !back && limits.check(Kind::Game, &j.user_id, limits.now()).is_err() {
        let why = "Too many game requests. Wait a moment.";
        return Err((ErrorCode::RateLimited, why.into()));
    }
    let user = st.app.store.user(&j.user_id).await.map_err(|e| {
        tracing::error!("game: store: {e}");
        (ErrorCode::Internal, describe(ErrorCode::Internal).into())
    })?;
    st.app
        .voice
        .game(&j.user_id, j.session, user.role != Role::Member, msg)
        .map_err(|(code, text)| (code, text.into()))
}

/// What a `resume` names: the call, and the login session the socket belongs to.
struct Resume {
    room_id: i64,
    session: u64,
    device: i64,
    muted: bool,
    deafened: bool,
}

/// Look the user and the room up (as `join` does, so a ban or a lost room counts), then take the
/// call back. `Ok(None)` when there is no such call of this device to take back.
async fn resume(
    st: &WsState,
    user_id: &str,
    call: Resume,
    tx: &Outbox,
) -> Result<Option<JoinResult>, (ErrorCode, String)> {
    let internal = |e: vesper_store::StoreError| {
        tracing::error!("store: {e}");
        (ErrorCode::Internal, "server error".to_string())
    };
    let user = st.app.store.user(user_id).await.map_err(internal)?;
    let room = match visible_room(&st.app, &user, call.room_id).await {
        Ok(room) => room,
        Err(StoreError::NotFound) => return Ok(None),
        Err(e) => return Err(internal(e)),
    };
    let Resume {
        session,
        device,
        muted,
        deafened,
        ..
    } = call;
    Ok(st
        .app
        .voice
        .resume(&user, &room, session, device, muted, deafened, tx))
}

/// Charge the socket's budget for a message. `answer` is exempt, since the server asks for it.
fn admit_msg(
    budget: &mut Budget,
    parsed: &Result<ClientMsg, serde_json::Error>,
    now: std::time::Instant,
) -> Admit {
    if matches!(parsed, Ok(ClientMsg::Answer { .. })) {
        Admit::Yes
    } else {
        budget.admit(now)
    }
}

/// Look the user and the room up, so the access check in `Voice::join` uses the current role,
/// ban and member list (not the ones at connect), then join voice.
async fn join(
    st: &WsState,
    user_id: &str,
    room_id: i64,
    offer: String,
    device: i64,
    tx: &Outbox,
) -> Result<JoinResult, (ErrorCode, String)> {
    let internal = |e: vesper_store::StoreError| {
        tracing::error!("store: {e}");
        (ErrorCode::Internal, "server error".to_string())
    };
    let user = st.app.store.user(user_id).await.map_err(internal)?;
    // An unknown room gets the same refusal as a hidden one, so a join cannot probe room ids.
    let room = match visible_room(&st.app, &user, room_id).await {
        Ok(room) => room,
        Err(StoreError::NotFound) => return Err(voice_error(st, ErrorCode::Forbidden)),
        Err(e) => return Err(internal(e)),
    };
    let j = st
        .app
        .voice
        .join(&user, &room, offer, device, tx.clone())
        .await
        .map_err(|code| voice_error(st, code))?;
    st.app.voice.ring(&room, user_id);
    if j.first {
        let push = st.app.push.clone();
        tokio::spawn(async move { push.voice_started(&room, &user).await });
    }
    Ok(j)
}

/// `typing` to everyone else who can see the room. Never stored and never answered: over the
/// limit (4 at once, then 4 a second, per room), an unknown or hidden room, or a store error (logged) drops it.
async fn typing(st: &WsState, user_id: &str, room_id: i64, tx: &Outbox) {
    // Fresh user and room, so a role or member list change counts (like `join`).
    let user = match st.app.store.user(user_id).await {
        Ok(user) => user,
        Err(e) => {
            tracing::warn!("typing: store: {e}");
            return;
        }
    };
    let room = match visible_room(&st.app, &user, room_id).await {
        Ok(room) => room,
        Err(StoreError::NotFound) => return,
        Err(e) => {
            tracing::warn!("typing: store: {e}");
            return;
        }
    };
    // Keyed only after the room checks out, so made-up room ids cannot grow the limiter's map.
    let key = format!("{user_id} {room_id}");
    if st
        .app
        .limits
        .check(Kind::Typing, &key, st.app.limits.now())
        .is_err()
    {
        return;
    }
    let msg = ServerMsg::Typing {
        room_id,
        user_id: user_id.to_string(),
    };
    st.app.hub.broadcast_room_except(&room, msg, &[tx]);
}

fn voice_error(st: &WsState, code: ErrorCode) -> (ErrorCode, String) {
    match code {
        // Same wire code (the enum is shared with the client), clearer text: that is what a dead
        // SFU produces.
        ErrorCode::BadMessage if !st.app.voice.sfu_alive() => {
            (code, "server voice engine unavailable".into())
        }
        code => (code, describe(code).into()),
    }
}

fn describe(code: ErrorCode) -> &'static str {
    match code {
        ErrorCode::RoomFull => "the room is full",
        ErrorCode::BadMessage => "invalid offer",
        ErrorCode::Forbidden => "not allowed",
        ErrorCode::RateLimited => "too many requests",
        ErrorCode::ShareCap => "too many screens shared",
        ErrorCode::Internal => "server error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_limits_then_closes() {
        let now = std::time::Instant::now();
        let mut b = Budget::new(now);
        for _ in 0..20 {
            assert_eq!(b.admit(now), Admit::Yes);
        }
        for _ in 0..20 {
            assert_eq!(b.admit(now), Admit::RateLimited);
        }
        assert_eq!(b.admit(now), Admit::Close);
        // 5 a second once the burst is spent.
        let later = now + Duration::from_secs(1);
        for _ in 0..5 {
            assert_eq!(b.admit(later), Admit::Yes);
        }
        assert_eq!(b.admit(later), Admit::RateLimited);
    }

    #[test]
    fn answer_is_exempt_from_the_budget() {
        let now = std::time::Instant::now();
        let mut b = Budget::new(now);
        let answer = serde_json::from_str::<ClientMsg>(r#"{"type":"answer","sdp":"x"}"#);
        assert!(answer.is_ok());
        for _ in 0..100 {
            assert_eq!(admit_msg(&mut b, &answer, now), Admit::Yes);
        }
        let leave = serde_json::from_str::<ClientMsg>(r#"{"type":"leave"}"#);
        assert!(leave.is_ok());
        for _ in 0..20 {
            assert_eq!(admit_msg(&mut b, &leave, now), Admit::Yes);
        }
        assert_eq!(admit_msg(&mut b, &leave, now), Admit::RateLimited);
    }
}
