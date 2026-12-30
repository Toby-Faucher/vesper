//! Signaling end to end: the real server on random ports, a real websocket client per tab (with
//! a session cookie and our Origin) and `vesper_sfu::testing::FakeClient` playing the browser's
//! WebRTC side.

mod common;

use std::assert_matches;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::{Method, StatusCode};
use common::{ORIGIN, PASSWORD, Session, TestServer, get, post, request, spawn_sfu};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_tungstenite::MaybeTlsStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use vesper_protocol::{
    CLOSE_DISCONNECTED, CLOSE_SESSION_ENDED, ClientMsg, ErrorCode, Feature, FromGame, FromTv, Game,
    MAX_MSG_BYTES, Peer, Role, RoomInfo, ServerMsg, ShareCodec, ShareInfo, ToGame, ToTv, Tv,
    TvInput, TvKind, TvTab, TvTabTo,
};
use vesper_server::hub::QUEUE;
use vesper_sfu::testing::{FakeClient, MediaKind};
use vesper_sfu::{Sfu, SfuConfig};

/// Generous: CI machines can be slow and ICE/DTLS takes a few round trips.
const WAIT: Duration = Duration::from_secs(10);

type Ws = tokio_tungstenite::WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

/// Open `/ws` with an optional cookie and Origin. `small_buffer` shrinks the client's TCP receive
/// buffer, so a client that stops reading backs the server up after a few messages.
async fn connect(
    addr: SocketAddr,
    cookie: Option<&str>,
    origin: Option<&str>,
    small_buffer: bool,
) -> Result<Ws, tokio_tungstenite::tungstenite::Error> {
    connect_to(addr, "/ws", cookie, origin, small_buffer).await
}

/// [`connect`] to `path`, which may carry the protocol query (`/ws?protocol=3`).
async fn connect_to(
    addr: SocketAddr,
    path: &str,
    cookie: Option<&str>,
    origin: Option<&str>,
    small_buffer: bool,
) -> Result<Ws, tokio_tungstenite::tungstenite::Error> {
    let mut req = format!("ws://{addr}{path}").into_client_request().unwrap();
    if let Some(c) = cookie {
        req.headers_mut().insert("cookie", c.parse().unwrap());
    }
    if let Some(o) = origin {
        req.headers_mut().insert("origin", o.parse().unwrap());
    }
    let sock = tokio::net::TcpSocket::new_v4().unwrap();
    if small_buffer {
        sock.set_recv_buffer_size(4096).unwrap();
    }
    let tcp = sock.connect(addr).await.unwrap();
    let (ws, _) = tokio_tungstenite::client_async(req, MaybeTlsStream::Plain(tcp)).await?;
    Ok(ws)
}

fn http_status(r: Result<Ws, tokio_tungstenite::tungstenite::Error>) -> u16 {
    match r {
        Err(tokio_tungstenite::tungstenite::Error::Http(r)) => r.status().as_u16(),
        Err(e) => panic!("expected an HTTP refusal, got {e}"),
        Ok(_) => panic!("expected an HTTP refusal, the upgrade succeeded"),
    }
}

/// One websocket. A background task answers SFU renegotiation offers through the fake client
/// (so sessions are not closed for leaving an offer unanswered) and passes every other message on.
struct Conn {
    client: Arc<FakeClient>,
    out: mpsc::UnboundedSender<Message>,
    msgs: mpsc::UnboundedReceiver<ServerMsg>,
    task: JoinHandle<()>,
    freeze: Option<oneshot::Sender<()>>,
    thaw: Option<oneshot::Sender<()>>,
    /// The code of the server's close frame, once one arrived.
    close_code: Arc<Mutex<Option<u16>>>,
    /// The `type` of every text frame the server sent, offers too, in order.
    types: Arc<Mutex<Vec<String>>>,
    hello: ServerMsg,
    /// The call number from the last `Joined`, for `Resume`.
    session: u64,
}

impl Conn {
    async fn open(server: &TestServer, s: &Session) -> Conn {
        Conn::open_with(server, s, false).await
    }

    async fn open_with(server: &TestServer, s: &Session, small_buffer: bool) -> Conn {
        let client = Arc::new(FakeClient::new().expect("fake client"));
        Conn::open_client(server, s, small_buffer, client).await
    }

    /// A socket whose offers are answered by `client`: the media side of a call that outlives
    /// its first socket.
    async fn open_client(
        server: &TestServer,
        s: &Session,
        small_buffer: bool,
        client: Arc<FakeClient>,
    ) -> Conn {
        Conn::open_at(server, s, "/ws", small_buffer, client).await
    }

    /// A socket opened at `path`, which may say the protocol (`/ws?protocol=3&features=polls`).
    async fn open_at(
        server: &TestServer,
        s: &Session,
        path: &str,
        small_buffer: bool,
        client: Arc<FakeClient>,
    ) -> Conn {
        let ws = connect_to(
            server.addr,
            path,
            Some(&s.cookie),
            Some(ORIGIN),
            small_buffer,
        )
        .await
        .expect("websocket connects");
        let (out, mut out_rx) = mpsc::unbounded_channel::<Message>();
        let (msgs_tx, mut msgs) = mpsc::unbounded_channel();
        let (freeze, mut frozen) = oneshot::channel::<()>();
        let (thaw, mut thawed) = oneshot::channel::<()>();
        let close_code = Arc::new(Mutex::new(None));
        let types = Arc::new(Mutex::new(Vec::new()));
        let task = {
            let client = client.clone();
            let close_code = close_code.clone();
            let types = types.clone();
            tokio::spawn(async move {
                let (mut sink, mut stream) = ws.split();
                let mut was_frozen = false;
                loop {
                    tokio::select! {
                        // sink and stream stay alive (TCP open) but are not polled: pings go
                        // unanswered and nothing is read until thawed.
                        Ok(()) = &mut frozen, if !was_frozen => {
                            was_frozen = true;
                            let _ = (&mut thawed).await;
                        }
                        m = out_rx.recv() => match m {
                            Some(m) => if sink.send(m).await.is_err() { return },
                            None => return,
                        },
                        m = stream.next() => {
                            let text = match m {
                                Some(Ok(Message::Text(t))) => t,
                                Some(Ok(Message::Close(f))) => {
                                    *close_code.lock().unwrap() = f.map(|f| f.code.into());
                                    return;
                                }
                                Some(Err(_)) | None => return,
                                Some(Ok(_)) => continue,
                            };
                            let v: Value = serde_json::from_str(&text).expect("JSON");
                            types.lock().unwrap().push(v["type"].as_str().unwrap_or("").to_string());
                            let msg: ServerMsg = serde_json::from_str(&text).expect("valid ServerMsg");
                            match &msg {
                                ServerMsg::Offer { sdp } => {
                                    let sdp = client.accept_offer(sdp).expect("fake client answers");
                                    let a = serde_json::to_string(&ClientMsg::Answer { sdp }).unwrap();
                                    // A failed send (server closing) is fine: read on to the close frame.
                                    let _ = sink.send(Message::text(a)).await;
                                    continue;
                                }
                                ServerMsg::Joined { answer, .. } => {
                                    client.accept_answer(answer).expect("fake client accepts answer");
                                }
                                _ => {}
                            }
                            let _ = msgs_tx.send(msg);
                        }
                    }
                }
            })
        };
        let hello = tokio::time::timeout(WAIT, msgs.recv())
            .await
            .expect("Hello in time")
            .expect("socket open");
        assert_matches!(hello, ServerMsg::Hello { .. }, "first message: {hello:?}");
        Conn {
            client,
            out,
            msgs,
            task,
            freeze: Some(freeze),
            thaw: Some(thaw),
            close_code,
            types,
            hello,
            session: 0,
        }
    }

    /// Stay connected but go silent, like a peer behind a dead NAT mapping.
    fn freeze(&mut self) {
        let _ = self.freeze.take().unwrap().send(());
    }

    fn thaw(&mut self) {
        let _ = self.thaw.take().unwrap().send(());
    }

    fn send(&self, m: &ClientMsg) {
        self.send_raw(serde_json::to_string(m).unwrap());
    }

    fn send_raw(&self, text: String) {
        self.out
            .send(Message::text(text))
            .expect("connection task alive");
    }

    fn join(&self, room_id: i64) {
        self.send(&ClientMsg::Join {
            room_id,
            offer: self.client.offer().into(),
        });
    }

    fn mute(&self, muted: bool) {
        self.send(&ClientMsg::SetVoiceState {
            muted,
            deafened: false,
        });
    }

    /// Next non-offer message; panics if none arrives in time or the socket closed.
    async fn next(&mut self) -> ServerMsg {
        tokio::time::timeout(WAIT, self.msgs.recv())
            .await
            .expect("message in time")
            .expect("socket still open")
    }

    /// Skip messages until one matches.
    async fn until(&mut self, what: &str, f: impl Fn(&ServerMsg) -> bool) -> ServerMsg {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            let m = tokio::time::timeout_at(deadline, self.msgs.recv())
                .await
                .unwrap_or_else(|_| panic!("no {what} in time"))
                .unwrap_or_else(|| panic!("socket closed before {what}"));
            if f(&m) {
                return m;
            }
        }
    }

    /// Open a socket for `s`, join `room_id` and return (conn, user_id, peers).
    async fn joined(server: &TestServer, s: &Session, room_id: i64) -> (Conn, String, Vec<Peer>) {
        Conn::open(server, s).await.join_as(room_id).await
    }

    /// Join; presence events that were already on the way (this socket hears every room it
    /// can see) are skipped.
    async fn join_as(mut self, room_id: i64) -> (Conn, String, Vec<Peer>) {
        self.join(room_id);
        loop {
            match self.next().await {
                ServerMsg::Joined {
                    user_id,
                    peers,
                    session,
                    ..
                } => {
                    self.session = session;
                    return (self, user_id, peers);
                }
                ServerMsg::PeerJoined { .. }
                | ServerMsg::PeerLeft { .. }
                | ServerMsg::PeerState { .. } => {}
                other => panic!("expected Joined, got {other:?}"),
            }
        }
    }

    async fn expect_error(&mut self, code: ErrorCode) {
        match self.next().await {
            ServerMsg::Error { code: c, .. } => assert_eq!(c, code),
            other => panic!("expected Error {code:?}, got {other:?}"),
        }
    }

    /// Wait until the server closes the socket, skipping messages; returns the close code.
    async fn expect_closed_within(&mut self, wait: Duration) -> Option<u16> {
        let deadline = tokio::time::Instant::now() + wait;
        while tokio::time::timeout_at(deadline, self.msgs.recv())
            .await
            .expect("socket closes in time")
            .is_some()
        {}
        *self.close_code.lock().unwrap()
    }

    async fn expect_closed(&mut self) -> Option<u16> {
        self.expect_closed_within(WAIT).await
    }

    /// Messages up to (not including) the `PeerState` for `user_id`: a barrier that needs no
    /// sleep, since everything the server queued for this socket earlier arrives first.
    async fn until_state(&mut self, user_id: &str) -> Vec<ServerMsg> {
        let mut seen = vec![];
        loop {
            match self.next().await {
                ServerMsg::PeerState { user_id: u, .. } if u == user_id => return seen,
                m => seen.push(m),
            }
        }
    }

    /// Drop the TCP connection without a close frame or `Leave`.
    fn drop_abruptly(self) {
        self.task.abort();
    }
}

async fn wait_until(what: &str, f: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn rooms(server: &TestServer) -> Vec<RoomInfo> {
    server.state.store.rooms().await.unwrap()
}

async fn general(server: &TestServer) -> i64 {
    rooms(server)
        .await
        .into_iter()
        .find(|r| r.name == "general")
        .unwrap()
        .id
}

fn peer(s: &Session, room_id: i64) -> Peer {
    Peer {
        user_id: s.user.user_id.clone(),
        name: s.user.display_name.clone(),
        room_id,
        muted: false,
        deafened: false,
        force_muted: false,
        share: None,
    }
}

#[tokio::test]
async fn upgrade_without_cookie_is_401() {
    let server = TestServer::new().await;
    assert_eq!(
        http_status(connect(server.addr, None, Some(ORIGIN), false).await),
        401
    );
    let junk = format!("vesper_session={}", "0".repeat(64));
    assert_eq!(
        http_status(connect(server.addr, Some(&junk), Some(ORIGIN), false).await),
        401
    );
}

#[tokio::test]
async fn wrong_origin_upgrade_is_403() {
    let server = TestServer::new().await;
    let alice = server.account("alice", Role::Member).await;
    for origin in [Some("http://evil.example"), Some("null"), None] {
        let r = connect(server.addr, Some(&alice.cookie), origin, false).await;
        assert_eq!(http_status(r), 403, "{origin:?}");
    }
}

#[tokio::test]
async fn hello_is_first_message() {
    let server = TestServer::new().await;
    let alice = server.account("alice", Role::Member).await;
    let c = Conn::open(&server, &alice).await;
    let ServerMsg::Hello {
        me,
        users,
        rooms,
        voice,
        unread,
        protocol,
        features,
    } = c.hello
    else {
        unreachable!()
    };
    assert_eq!(me.user.user_id, alice.user.user_id);
    assert_eq!(me.user.user_id.len(), 32);
    assert_eq!(me.server.build, "test-build");
    assert_eq!(me.server.version, env!("CARGO_PKG_VERSION"));
    assert!(rooms.iter().any(|r| r.name == "general"), "{rooms:?}");
    assert!(users.iter().any(|u| u.user_id == alice.user.user_id));
    assert!(voice.is_empty());
    // This socket did not say its protocol: protocol 2, no features.
    assert_eq!((protocol, features), (2, vec![]));
    // One entry per visible room, nothing unread on a fresh server.
    let ids: Vec<i64> = rooms.iter().map(|r| r.id).collect();
    let unread_ids: Vec<i64> = unread.iter().map(|u| u.room_id).collect();
    assert_eq!(unread_ids, ids);
    assert!(unread.iter().all(|u| u.unread == 0 && u.mentions == 0));
}

#[tokio::test]
async fn join_returns_answer_and_peer_list() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let (alice, bob) = (
        server.account("alice", Role::Member).await,
        server.account("bob", Role::Member).await,
    );
    let (mut a, a_id, peers) = Conn::joined(&server, &alice, room).await;
    assert!(peers.is_empty());
    assert_eq!(a_id, alice.user.user_id);

    let (b, b_id, peers) = Conn::joined(&server, &bob, room).await;
    assert_eq!(peers, vec![peer(&alice, room)]);
    assert_eq!(b_id, bob.user.user_id);
    match a.next().await {
        ServerMsg::PeerJoined { peer: p } => assert_eq!(p, peer(&bob, room)),
        other => panic!("expected PeerJoined, got {other:?}"),
    }
    // A socket opened later sees both in Hello.
    let carol = server.account("carol", Role::Member).await;
    let ServerMsg::Hello { voice, .. } = Conn::open(&server, &carol).await.hello else {
        unreachable!()
    };
    assert_eq!(voice.len(), 2, "{voice:?}");
    // The answers were real: media sessions come up and each side gets the other's track.
    wait_until("ICE connected", || {
        a.client.is_connected() && b.client.is_connected()
    })
    .await;
    wait_until("remote tracks", || {
        a.client.remote_tracks() == 1 && b.client.remote_tracks() == 1
    })
    .await;
}

#[tokio::test]
async fn voice_state_reaches_the_room() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (mut a, _, _) = Conn::joined(&server, &alice, room).await;
    let (b, b_id, _) = Conn::joined(&server, &bob, room).await;
    b.send(&ClientMsg::SetVoiceState {
        muted: true,
        deafened: true,
    });
    let m = a
        .until("PeerState", |m| matches!(m, ServerMsg::PeerState { .. }))
        .await;
    assert_eq!(
        m,
        ServerMsg::PeerState {
            user_id: b_id,
            muted: true,
            deafened: true,
            force_muted: false
        }
    );
}

/// A second tab of the same account joining voice takes the call over. The first tab's socket
/// stays open for chat and gets `PeerLeft` for itself.
#[tokio::test]
async fn second_tab_join_replaces_first_voice_session() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (mut a1, a_id, _) = Conn::joined(&server, &alice, room).await;
    let (mut b, _, _) = Conn::joined(&server, &bob, room).await;
    assert_matches!(a1.next().await, ServerMsg::PeerJoined { .. });

    let (a2, a2_id, peers) = Conn::joined(&server, &alice, room).await;
    assert_eq!(a2_id, a_id);
    assert_eq!(peers.len(), 1, "only bob: {peers:?}");
    assert_eq!(
        a1.next().await,
        ServerMsg::PeerLeft {
            user_id: a_id.clone()
        }
    );
    // Still open: it sees the new session's presence like any other socket.
    match a1.next().await {
        ServerMsg::PeerJoined { peer } => assert_eq!(peer.user_id, a_id),
        other => panic!("expected PeerJoined, got {other:?}"),
    }

    a2.mute(true);
    let seen = b.until_state(&a_id).await;
    assert_matches!(
        &seen[..], [ServerMsg::PeerLeft { user_id: l }, ServerMsg::PeerJoined { peer }]
            if *l == a_id && peer.user_id == a_id,
        "{seen:?}"
    );
    let carol = server.account("carol", Role::Member).await;
    let ServerMsg::Hello { voice, .. } = Conn::open(&server, &carol).await.hello else {
        unreachable!()
    };
    assert_eq!(voice.iter().filter(|p| p.user_id == a_id).count(), 1);
    assert_eq!(voice.len(), 2, "{voice:?}");

    // The first tab may join again: its old session is gone, so this is not an "already
    // joined" refusal (the offer is junk so the fake client is not reused).
    a1.send(&ClientMsg::Join {
        room_id: room,
        offer: "v=0 not an sdp".into(),
    });
    match a1
        .until("Error", |m| matches!(m, ServerMsg::Error { .. }))
        .await
    {
        ServerMsg::Error { message, .. } => assert_eq!(message, "invalid offer"),
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn presence_reaches_sockets_outside_the_room() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let carol = server.account("carol", Role::Member).await;
    let mut c = Conn::open(&server, &carol).await;
    let (a, a_id, _) = Conn::joined(&server, &alice, room).await;
    assert_eq!(
        c.next().await,
        ServerMsg::PeerJoined {
            peer: peer(&alice, room)
        }
    );
    a.send(&ClientMsg::Leave);
    assert_eq!(c.next().await, ServerMsg::PeerLeft { user_id: a_id });
}

#[tokio::test]
async fn voice_state_broadcasts_deafened() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let carol = server.account("carol", Role::Member).await;
    let mut c = Conn::open(&server, &carol).await;
    let (a, a_id, _) = Conn::joined(&server, &alice, room).await;
    a.send(&ClientMsg::SetVoiceState {
        muted: false,
        deafened: true,
    });
    let m = c
        .until("PeerState", |m| matches!(m, ServerMsg::PeerState { .. }))
        .await;
    assert_eq!(
        m,
        ServerMsg::PeerState {
            user_id: a_id,
            muted: false,
            deafened: true,
            force_muted: false
        }
    );
}

/// The owner makes a restricted room listing `members`; returns its id.
async fn restricted_room(server: &TestServer, owner: &Session, members: &[&Session]) -> i64 {
    let id = open_room(server, owner).await;
    restrict(server, owner, id, members).await;
    id
}

/// The owner makes an open room named `secret`; returns its id.
async fn open_room(server: &TestServer, owner: &Session) -> i64 {
    let (status, _, room) = server
        .call(post("/api/rooms", json!({ "name": "secret" }), owner))
        .await;
    assert_eq!(status, StatusCode::CREATED);
    room["id"].as_i64().unwrap()
}

/// Make room `id` restricted to `members` (the list first, so listed people never lose sight).
async fn restrict(server: &TestServer, owner: &Session, id: i64, members: &[&Session]) {
    set_members(server, owner, id, members).await;
    let path = format!("/api/rooms/{id}");
    let body = json!({ "restricted": true });
    let (status, _, _) = server
        .call(request(
            Method::PATCH,
            &path,
            Some(&body),
            Some(&owner.cookie),
        ))
        .await;
    assert_eq!(status, StatusCode::OK);
}

async fn set_members(server: &TestServer, owner: &Session, room: i64, members: &[&Session]) {
    let ids: Vec<&str> = members.iter().map(|s| s.user.user_id.as_str()).collect();
    let path = format!("/api/rooms/{room}/members");
    let body = json!({ "user_ids": ids });
    let (status, _, v) = server
        .call(request(
            Method::PUT,
            &path,
            Some(&body),
            Some(&owner.cookie),
        ))
        .await;
    assert_eq!(status, StatusCode::OK, "{v}");
}

fn is_rooms_changed(m: &ServerMsg) -> bool {
    matches!(m, ServerMsg::RoomsChanged { .. })
}

#[tokio::test]
async fn restricted_room_presence_is_private() {
    let server = TestServer::new().await;
    let open = general(&server).await;
    let owner = server.account("owner", Role::Owner).await;
    let bob = server.account("bob", Role::Member).await;
    let carol = server.account("carol", Role::Member).await;
    let alice = server.account("alice", Role::Member).await;
    let secret = restricted_room(&server, &owner, &[&bob]).await;
    let mut c = Conn::open(&server, &carol).await;
    let mut o = Conn::open(&server, &owner).await;
    let (_b, b_id, _) = Conn::joined(&server, &bob, secret).await;
    // Staff see it.
    match o.next().await {
        ServerMsg::PeerJoined { peer } => assert_eq!(peer.user_id, b_id),
        other => panic!("expected PeerJoined, got {other:?}"),
    }
    // Barrier: alice's join in the open room is the first thing carol hears.
    let (_a, a_id, _) = Conn::joined(&server, &alice, open).await;
    match c.next().await {
        ServerMsg::PeerJoined { peer } => assert_eq!(peer.user_id, a_id),
        other => panic!("expected alice's PeerJoined, got {other:?}"),
    }
    let ServerMsg::Hello { voice, .. } = Conn::open(&server, &carol).await.hello else {
        unreachable!()
    };
    assert_eq!(voice.len(), 1, "only alice: {voice:?}");
    c.join(secret);
    let hidden = c.next().await;
    // An unknown room id is refused the same way, word for word.
    c.join(999_999);
    let unknown = c.next().await;
    assert_matches!(
        &hidden,
        ServerMsg::Error {
            code: ErrorCode::Forbidden,
            ..
        },
        "{hidden:?}"
    );
    assert_eq!(hidden, unknown);
}

/// A store failure during join is `internal`, not an invalid offer.
#[tokio::test]
async fn a_store_failure_on_join_is_internal() {
    let server = TestServer::new().await;
    let alice = server.account("alice", Role::Member).await;
    let general = server.state.store.rooms().await.unwrap()[0].id;
    let mut c = Conn::open(&server, &alice).await;
    server.state.store.pool().close().await;
    c.join(general);
    c.expect_error(ErrorCode::Internal).await;
}

/// Presence messages (peer_joined, peer_left, peer_state) up to, not including, `user_id`'s
/// `PeerJoined`: a barrier, since everything queued earlier for this socket arrives first.
async fn peer_msgs_until_joined(c: &mut Conn, user_id: &str) -> Vec<ServerMsg> {
    let mut seen = vec![];
    loop {
        match c.next().await {
            ServerMsg::PeerJoined { peer } if peer.user_id == user_id => return seen,
            m @ (ServerMsg::PeerJoined { .. }
            | ServerMsg::PeerLeft { .. }
            | ServerMsg::PeerState { .. }) => seen.push(m),
            _ => {}
        }
    }
}

/// An open room becomes restricted while people are in it and watching it.
#[tokio::test]
async fn presence_stops_when_room_becomes_restricted() {
    let server = TestServer::new().await;
    let open = general(&server).await;
    let owner = server.account("owner", Role::Owner).await;
    let [alice, bob, carol, dave, eve, frank] = {
        let mut v = vec![];
        for n in ["alice", "bob", "carol", "dave", "eve", "frank"] {
            v.push(server.account(n, Role::Member).await);
        }
        v.try_into().ok().unwrap()
    };
    let secret = open_room(&server, &owner).await;
    let mut c = Conn::open(&server, &carol).await;
    let mut d = Conn::open(&server, &dave).await;
    let (_a, _, _) = Conn::joined(&server, &alice, secret).await;
    let (mut e, e_id, _) = Conn::joined(&server, &eve, secret).await;
    // Carol sees the open room's voice.
    assert_eq!(peer_msgs_until_joined(&mut c, &e_id).await.len(), 1);

    // Eve is not listed: she is taken out of voice.
    restrict(&server, &owner, secret, &[&alice, &bob, &dave]).await;
    e.until(
        "own PeerLeft",
        |m| matches!(m, ServerMsg::PeerLeft { user_id } if *user_id == e_id),
    )
    .await;
    assert!(
        !server
            .state
            .voice
            .peers(|_| true)
            .iter()
            .any(|p| p.user_id == e_id)
    );
    let (b, b_id, _) = Conn::joined(&server, &bob, secret).await;
    // Dave is listed and sees bob arrive.
    peer_msgs_until_joined(&mut d, &b_id).await;

    // Dave is taken off the list: bob's mute no longer reaches him.
    set_members(&server, &owner, secret, &[&alice, &bob]).await;
    b.mute(true);
    let (_f, f_id, _) = Conn::joined(&server, &frank, open).await;
    let seen = peer_msgs_until_joined(&mut c, &f_id).await;
    assert!(seen.is_empty(), "carol: {seen:?}");
    let seen = peer_msgs_until_joined(&mut d, &f_id).await;
    assert!(seen.is_empty(), "dave: {seen:?}");
}

/// A join that read the room before it was restricted must not put the old copy back: presence
/// follows the new member list, and a joiner no longer listed is refused.
#[tokio::test]
async fn join_with_room_read_before_restrict_follows_new_rule() {
    let server = TestServer::new().await;
    let open = general(&server).await;
    let owner = server.account("owner", Role::Owner).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let carol = server.account("carol", Role::Member).await;
    let dave = server.account("dave", Role::Member).await;
    let secret = open_room(&server, &owner).await;
    let stale = rooms(&server)
        .await
        .into_iter()
        .find(|r| r.id == secret)
        .unwrap();
    let mut c = Conn::open(&server, &carol).await;
    // The change lands between the join's read and its insert.
    restrict(&server, &owner, secret, &[&bob]).await;

    let voice = &server.state.voice;
    let (tx, _rx) = vesper_server::hub::outbox();
    let client = FakeClient::new().unwrap();
    let r = voice
        .join(&bob.user, &stale, client.offer().into(), 0, tx)
        .await;
    assert!(r.is_ok(), "{r:?}");
    let (_a, a_id, _) = Conn::joined(&server, &alice, open).await;
    let seen = peer_msgs_until_joined(&mut c, &a_id).await;
    assert!(seen.is_empty(), "carol: {seen:?}");

    let (tx, _rx2) = vesper_server::hub::outbox();
    let client2 = FakeClient::new().unwrap();
    let r = voice
        .join(&dave.user, &stale, client2.offer().into(), 0, tx)
        .await;
    assert_eq!(r, Err(ErrorCode::Forbidden));
    assert_eq!(voice.peers(|_| true).len(), 2, "bob and alice");
}

/// A second tab's join that fails before the SFU leaves the first tab's call up.
#[tokio::test]
async fn failed_second_join_keeps_first_call() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (mut a1, a_id, _) = Conn::joined(&server, &alice, room).await;
    let (b, b_id, _) = Conn::joined(&server, &bob, room).await;
    let mut a2 = Conn::open(&server, &alice).await;
    a2.send(&ClientMsg::Join {
        room_id: room,
        offer: "v=0 not an sdp".into(),
    });
    a2.until("Error", |m| matches!(m, ServerMsg::Error { .. }))
        .await;
    b.mute(true);
    let seen = a1.until_state(&b_id).await;
    assert!(
        !seen.iter().any(|m| matches!(m, ServerMsg::PeerLeft { .. })),
        "{seen:?}"
    );
    assert!(
        server
            .state
            .voice
            .peers(|_| true)
            .iter()
            .any(|p| p.user_id == a_id)
    );
}

#[tokio::test]
async fn twelfth_joins_thirteenth_is_full() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let hangout = rooms(&server)
        .await
        .into_iter()
        .find(|r| r.name == "hangout")
        .unwrap()
        .id;
    let mut members = vec![];
    let mut sessions = vec![];
    for i in 0..12 {
        let s = server.account(&format!("user{i}"), Role::Member).await;
        let (c, id, peers) = Conn::joined(&server, &s, room).await;
        assert_eq!(peers.len(), i);
        members.push((c, id));
        sessions.push(s);
    }
    let late_s = server.account("user12", Role::Member).await;
    let mut late = Conn::open(&server, &late_s).await;
    late.join(room);
    late.expect_error(ErrorCode::RoomFull).await;

    let (first, first_id) = &members[0];
    first.mute(true);
    let first_id = first_id.clone();
    for (i, (c, _)) in members.iter_mut().enumerate().skip(1) {
        let seen = c.until_state(&first_id).await;
        // Only the PeerJoined of later members; nothing about user12, nobody left.
        assert_eq!(seen.len(), 11 - i, "{seen:?}");
        assert!(
            seen.iter()
                .all(|m| matches!(m, ServerMsg::PeerJoined { peer } if peer.name != "user12")),
            "{seen:?}"
        );
    }

    // user12 in another room: a second tab refused by the full room leaves that call alone.
    let (mut late, late_id, _) = late.join_as(hangout).await;
    let mut late2 = Conn::open(&server, &late_s).await;
    late2.join(room);
    late2.expect_error(ErrorCode::RoomFull).await;
    let (second, second_id) = &members[1];
    second.mute(true);
    let seen = late.until_state(second_id).await;
    assert!(
        !seen.iter().any(|m| matches!(m, ServerMsg::PeerLeft { .. })),
        "{seen:?}"
    );
    let peers = server.state.voice.peers(|_| true);
    assert!(
        peers
            .iter()
            .any(|p| p.user_id == late_id && p.room_id == hangout)
    );

    // A member's own second tab still fits: it replaces their place.
    let (_t, id, peers) = Conn::joined(&server, &sessions[0], room).await;
    assert_eq!(id, members[0].1);
    assert_eq!(peers.len(), 11);
}

/// Two joins race for the last place: exactly one gets it. Both run on one task, so without the
/// join lock both would pass the size check while the SFU answers the first.
#[tokio::test]
async fn two_joins_race_for_the_twelfth_place() {
    let server = TestServer::new().await;
    let room = rooms(&server)
        .await
        .into_iter()
        .find(|r| r.name == "general")
        .unwrap();
    let voice = &server.state.voice;
    let mut keep = vec![];
    let mut join = async |name: String| {
        let s = server.account(&name, Role::Member).await;
        let (tx, rx) = vesper_server::hub::outbox();
        let client = FakeClient::new().unwrap();
        let offer = client.offer().to_string();
        keep.push((rx, client));
        (s, tx, offer)
    };
    for i in 0..11 {
        let (s, tx, offer) = join(format!("user{i}")).await;
        voice.join(&s.user, &room, offer, 0, tx).await.unwrap();
    }
    let (x, x_tx, x_offer) = join("userx".into()).await;
    let (y, y_tx, y_offer) = join("usery".into()).await;
    let (rx, ry) = tokio::join!(
        voice.join(&x.user, &room, x_offer, 0, x_tx),
        voice.join(&y.user, &room, y_offer, 0, y_tx),
    );
    assert_matches!(
        (&rx, &ry),
        (Ok(_), Err(ErrorCode::RoomFull)) | (Err(ErrorCode::RoomFull), Ok(_)),
        "{rx:?} {ry:?}"
    );
    assert_eq!(voice.peers(|_| true).len(), 12);
}

/// Losing sight of a room (member list or demotion) takes you out of its voice.
#[tokio::test]
async fn losing_access_leaves_voice() {
    let server = TestServer::new().await;
    let owner = server.account("owner", Role::Owner).await;
    let bob = server.account("bob", Role::Member).await;
    let moder = server.account("moder", Role::Moderator).await;
    let secret = restricted_room(&server, &owner, &[&bob]).await;
    let mut o = Conn::open(&server, &owner).await;
    let (mut b, b_id, _) = Conn::joined(&server, &bob, secret).await;
    let (mut m, m_id, _) = Conn::joined(&server, &moder, secret).await;
    assert_matches!(b.next().await, ServerMsg::PeerJoined { .. });

    set_members(&server, &owner, secret, &[]).await;
    assert_eq!(
        b.next().await,
        ServerMsg::PeerLeft {
            user_id: b_id.clone()
        }
    );
    assert!(is_rooms_changed(&b.next().await));
    assert_eq!(m.next().await, ServerMsg::PeerLeft { user_id: b_id });

    let path = format!("/api/users/{m_id}/role");
    let body = json!({ "role": "member" });
    let (status, _, v) = server
        .call(request(
            Method::PATCH,
            &path,
            Some(&body),
            Some(&owner.cookie),
        ))
        .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    m.until(
        "own PeerLeft",
        |x| matches!(x, ServerMsg::PeerLeft { user_id } if *user_id == m_id),
    )
    .await;
    o.until(
        "PeerLeft",
        |x| matches!(x, ServerMsg::PeerLeft { user_id } if *user_id == m_id),
    )
    .await;
    assert!(server.state.voice.peers(|_| true).is_empty());
}

#[tokio::test]
async fn banned_user_cannot_join() {
    let server = TestServer::new().await;
    let owner = server.account("owner", Role::Owner).await;
    let alice = server.account("alice", Role::Member).await;
    let path = format!("/api/users/{}/ban", alice.user.user_id);
    let (status, _, _) = server.call(post(&path, json!({}), &owner)).await;
    assert_eq!(status, StatusCode::OK);
    // As if the socket had been accepted just before the ban.
    let user = server.state.store.user(&alice.user.user_id).await.unwrap();
    let room = rooms(&server).await.remove(0);
    let (tx, _rx) = vesper_server::hub::outbox();
    let client = FakeClient::new().unwrap();
    let r = server
        .state
        .voice
        .join(&user, &room, client.offer().into(), 0, tx)
        .await;
    assert_eq!(r, Err(ErrorCode::Forbidden));
    assert!(server.state.voice.peers(|_| true).is_empty());
}

#[tokio::test]
async fn force_mute_holds_until_lifted() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let moder = server.account("moder", Role::Moderator).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (mut a, a_id, _) = Conn::joined(&server, &alice, room).await;
    let (mut b, _, _) = Conn::joined(&server, &bob, room).await;
    assert_matches!(a.next().await, ServerMsg::PeerJoined { .. });
    let path = format!("/api/users/{a_id}/force-mute");
    let state = |muted, deafened, force_muted| ServerMsg::PeerState {
        user_id: a_id.clone(),
        muted,
        deafened,
        force_muted,
    };

    let (status, _, v) = server
        .call(post(&path, json!({ "muted": true }), &moder))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{v}");
    assert_eq!(
        a.next().await,
        ServerMsg::ForceMuted {
            muted: true,
            until_ms: None
        }
    );
    assert_eq!(b.next().await, state(true, false, true));
    a.send(&ClientMsg::SetVoiceState {
        muted: false,
        deafened: true,
    });
    assert_eq!(b.next().await, state(true, true, true));

    // Leaving and rejoining does not shake it off.
    a.send(&ClientMsg::Leave);
    let left = ServerMsg::PeerLeft {
        user_id: a_id.clone(),
    };
    assert_eq!(a.next().await, left);
    assert_eq!(b.next().await, left);
    // From a new tab (a fake client cannot negotiate twice).
    let (mut a, _, _) = Conn::joined(&server, &alice, room).await;
    assert_eq!(
        a.next().await,
        ServerMsg::ForceMuted {
            muted: true,
            until_ms: None
        }
    );
    match b.next().await {
        ServerMsg::PeerJoined { peer } => assert!(peer.muted && peer.force_muted, "{peer:?}"),
        other => panic!("expected PeerJoined, got {other:?}"),
    }

    let (status, _, _) = server
        .call(post(&path, json!({ "muted": false }), &moder))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        a.next().await,
        ServerMsg::ForceMuted {
            muted: false,
            until_ms: None
        }
    );
    // Lifting does not unmute; the user does.
    assert_eq!(b.next().await, state(true, false, false));
    a.mute(false);
    assert_eq!(b.next().await, state(false, false, false));
}

/// A timed force-mute holds across a rejoin, says when it ends, and lifts on its own.
#[tokio::test]
async fn timed_force_mute_lifts_on_its_own() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let moder = server.account("moder", Role::Moderator).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (mut a, a_id, _) = Conn::joined(&server, &alice, room).await;
    let (mut b, _, _) = Conn::joined(&server, &bob, room).await;
    assert_matches!(a.next().await, ServerMsg::PeerJoined { .. });
    let path = format!("/api/users/{a_id}/force-mute");

    for bad in [
        json!({ "muted": true, "seconds": 0 }),
        json!({ "muted": true, "seconds": 604_801 }),
        json!({ "muted": false, "seconds": 60 }),
    ] {
        let (status, _, v) = server.call(post(&path, bad.clone(), &moder)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad} {v}");
    }

    let before = vesper_store::now_ms();
    let (status, _, v) = server
        .call(post(&path, json!({ "muted": true, "seconds": 2 }), &moder))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{v}");
    let until = match a.next().await {
        ServerMsg::ForceMuted {
            muted: true,
            until_ms: Some(u),
        } => u,
        other => panic!("expected a timed ForceMuted, got {other:?}"),
    };
    assert!((before + 2_000..before + 3_000).contains(&until), "{until}");
    assert_matches!(
        b.next().await,
        ServerMsg::PeerState {
            force_muted: true,
            ..
        }
    );

    // A rejoin gets the same end time.
    a.send(&ClientMsg::Leave);
    assert_matches!(a.next().await, ServerMsg::PeerLeft { .. });
    assert_matches!(b.next().await, ServerMsg::PeerLeft { .. });
    let (mut a, _, _) = Conn::joined(&server, &alice, room).await;
    assert_eq!(
        a.next().await,
        ServerMsg::ForceMuted {
            muted: true,
            until_ms: Some(until),
        }
    );
    assert_matches!(b.next().await, ServerMsg::PeerJoined { .. });

    // It lifts on its own; like a moderator's lift, it does not unmute.
    let lifted = tokio::time::timeout(Duration::from_secs(5), a.next())
        .await
        .expect("lifted within 5 s");
    assert_eq!(
        lifted,
        ServerMsg::ForceMuted {
            muted: false,
            until_ms: None,
        }
    );
    assert!(vesper_store::now_ms() >= until);
    assert_eq!(
        b.next().await,
        ServerMsg::PeerState {
            user_id: a_id.clone(),
            muted: true,
            deafened: false,
            force_muted: false,
        }
    );
}

/// The SFU enforces a force-mute: audio from a client that keeps sending is not forwarded.
#[tokio::test(flavor = "multi_thread")]
async fn force_mute_stops_forwarding_in_the_sfu() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let moder = server.account("moder", Role::Moderator).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (a, a_id, _) = Conn::joined(&server, &alice, room).await;
    let (b, _, _) = Conn::joined(&server, &bob, room).await;
    wait_until("media up", || {
        a.client.is_connected() && b.client.is_connected() && b.client.remote_tracks() >= 1
    })
    .await;
    // Alice's packets from index `start` on that bob received.
    let from_a_since = |start: usize| {
        let sent = a.client.sent();
        let sent = &sent[start.min(sent.len())..];
        b.client
            .received()
            .iter()
            .filter(|p| sent.contains(p))
            .count()
    };
    // Bob's fake client counts the track once it has answered the SFU's offer, but the SFU
    // forwards to him only after that answer came back over the websocket; packets before that
    // are dropped (#113). Prime one packet at a time until one gets through, then count from there.
    let deadline = Instant::now() + WAIT;
    let mut start = 0;
    while from_a_since(0) == 0 {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the forward path"
        );
        if a.client.sent().len() == start {
            a.client.send_audio(1);
            start += 1;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let from_a = || from_a_since(start);
    a.client.send_audio(10);
    wait_until("bob hears alice", || from_a() == 10).await;

    let path = format!("/api/users/{a_id}/force-mute");
    let (status, _, _) = server
        .call(post(&path, json!({ "muted": true }), &moder))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    // Alice's client ignores the mute and keeps sending.
    a.client.send_audio(20);
    wait_until("alice sent 30", || a.client.sent().len() == start + 30).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(from_a(), 10, "bob heard force-muted alice");

    let (status, _, _) = server
        .call(post(&path, json!({ "muted": false }), &moder))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    a.client.send_audio(10);
    wait_until("bob hears alice again", || from_a() >= 18).await;
}

#[tokio::test]
async fn moderator_cannot_kick_owner() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let owner = server.account("owner", Role::Owner).await;
    let moder = server.account("moder", Role::Moderator).await;
    let (_o, o_id, _) = Conn::joined(&server, &owner, room).await;
    let (status, _, _) = server
        .call(post(&format!("/api/users/{o_id}/kick"), json!({}), &moder))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(server.state.voice.peers(|_| true).len(), 1);
}

/// Every caller role against every target role, for all three voice actions. A refusal changes
/// nothing: the target stays in voice, not force-muted, socket open.
#[tokio::test]
async fn voice_actions_check_roles() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let owner = server.account("owner", Role::Owner).await;
    let mod1 = server.account("mod1", Role::Moderator).await;
    let mod2 = server.account("mod2", Role::Moderator).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let mut conns = vec![];
    for s in [&owner, &mod1, &mod2, &alice, &bob] {
        conns.push(Conn::joined(&server, s, room).await.0);
    }
    let actions: [(&str, Value); 3] = [
        ("kick", json!({})),
        ("force-mute", json!({ "muted": true })),
        ("disconnect", json!({})),
    ];
    let untouched = |who: &str| {
        let peers = server.state.voice.peers(|_| true);
        assert!(
            peers.len() == 5 && peers.iter().all(|p| !p.force_muted),
            "after {who}: {peers:?}"
        );
    };
    let refused = [
        (&alice, &bob),
        (&alice, &mod1),
        (&alice, &owner),
        (&alice, &alice),
        (&mod1, &mod2),
        (&mod1, &owner),
        (&mod1, &mod1),
        (&owner, &owner),
    ];
    for (actor, target) in refused {
        for (action, body) in &actions {
            let path = format!("/api/users/{}/{action}", target.user.user_id);
            let (status, _, _) = server.call(post(&path, body.clone(), actor)).await;
            let who = format!("{} {action} {}", actor.user.username, target.user.username);
            assert_eq!(status, StatusCode::FORBIDDEN, "{who}");
            untouched(&who);
        }
    }
    // Unknown id and wrong body.
    let path = format!("/api/users/{}/kick", "f".repeat(32));
    assert_eq!(
        server.call(post(&path, json!({}), &owner)).await.0,
        StatusCode::NOT_FOUND
    );
    let path = format!("/api/users/{}/force-mute", bob.user.user_id);
    let (status, _, _) = server.call(post(&path, json!({}), &owner)).await;
    assert!(status.is_client_error(), "{status}");
    untouched("bad requests");
    // Nobody's socket was closed: everyone still hears a new state.
    conns[4].mute(true);
    for c in &mut conns[..4] {
        c.until_state(&bob.user.user_id).await;
    }

    // Allowed: a moderator on a member, the owner on a moderator.
    for (actor, target) in [(&mod1, &bob), (&owner, &mod2)] {
        let id = &target.user.user_id;
        let call = |action: &str, body: Value| {
            let path = format!("/api/users/{id}/{action}");
            server.call(post(&path, body, actor))
        };
        assert_eq!(
            call("force-mute", json!({ "muted": true })).await.0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(call("kick", json!({})).await.0, StatusCode::NO_CONTENT);
        assert!(
            !server
                .state
                .voice
                .peers(|_| true)
                .iter()
                .any(|p| p.user_id == *id)
        );
        // Not in voice any more.
        assert_eq!(call("kick", json!({})).await.0, StatusCode::NOT_FOUND);
        assert_eq!(
            call("disconnect", json!({})).await.0,
            StatusCode::NO_CONTENT
        );
    }
    let bob_conn = &mut conns[4];
    assert_eq!(bob_conn.expect_closed().await, Some(CLOSE_DISCONNECTED));
    assert_eq!(conns[2].expect_closed().await, Some(CLOSE_DISCONNECTED));
}

#[tokio::test]
async fn disconnect_closes_with_4003_and_leaves_voice() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let moder = server.account("moder", Role::Moderator).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (mut a, a_id, _) = Conn::joined(&server, &alice, room).await;
    let mut a_chat = Conn::open(&server, &alice).await;
    let (mut b, _, _) = Conn::joined(&server, &bob, room).await;
    let path = format!("/api/users/{a_id}/disconnect");
    let (status, _, _) = server.call(post(&path, json!({}), &moder)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let wait = Duration::from_secs(1);
    assert_eq!(a.expect_closed_within(wait).await, Some(CLOSE_DISCONNECTED));
    assert_eq!(
        a_chat.expect_closed_within(wait).await,
        Some(CLOSE_DISCONNECTED)
    );
    b.until(
        "PeerLeft",
        |m| matches!(m, ServerMsg::PeerLeft { user_id } if *user_id == a_id),
    )
    .await;
    // The session still works: a reconnect is allowed (a ban is what keeps someone out).
    Conn::open(&server, &alice).await;
}

/// The caller's role is read for each call: a demoted moderator is refused, a promoted member
/// is allowed.
#[tokio::test]
async fn voice_actions_read_the_role_per_call() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let owner = server.account("owner", Role::Owner).await;
    let moder = server.account("moder", Role::Moderator).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (_b, b_id, _) = Conn::joined(&server, &bob, room).await;
    let set_role = async |s: &Session, role: &str| {
        let path = format!("/api/users/{}/role", s.user.user_id);
        let body = json!({ "role": role });
        let req = request(Method::PATCH, &path, Some(&body), Some(&owner.cookie));
        assert_eq!(server.call(req).await.0, StatusCode::OK);
    };
    let kick = format!("/api/users/{b_id}/kick");
    set_role(&moder, "member").await;
    let (status, _, _) = server.call(post(&kick, json!({}), &moder)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(server.state.voice.peers(|_| true).len(), 1);
    set_role(&alice, "moderator").await;
    let (status, _, _) = server.call(post(&kick, json!({}), &alice)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(server.state.voice.peers(|_| true).is_empty());
}

/// `leave` and a closed socket both end the connection check.
#[tokio::test]
async fn check_ends_on_leave_and_on_close() {
    let server = TestServer::new().await;
    let alice = server.account("alice", Role::Member).await;
    let voice = &server.state.voice;
    let check = async || {
        let mut c = Conn::open(&server, &alice).await;
        c.send(&ClientMsg::Check {
            offer: c.client.offer().into(),
        });
        assert_matches!(c.next().await, ServerMsg::Joined { .. });
        c
    };
    let mut c = check().await;
    assert_eq!(voice.checks(), 1);
    c.send(&ClientMsg::Leave);
    // Barrier: messages are handled in order, and this one fails since no call runs.
    c.mute(true);
    c.expect_error(ErrorCode::BadMessage).await;
    assert_eq!(voice.checks(), 0);

    let c = check().await;
    assert_eq!(voice.checks(), 1);
    drop(c);
    wait_until("check ended on close", || voice.checks() == 0).await;
}

/// The connection check runs on its own SFU session: the user's call in another tab stays up
/// and nobody sees a peer event.
#[tokio::test]
async fn check_does_not_touch_presence_or_own_call() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (mut a1, a_id, _) = Conn::joined(&server, &alice, room).await;
    let (b, b_id, _) = Conn::joined(&server, &bob, room).await;
    assert_matches!(a1.next().await, ServerMsg::PeerJoined { .. });
    let mut a2 = Conn::open(&server, &alice).await;
    a2.send(&ClientMsg::Check {
        offer: a2.client.offer().into(),
    });
    match a2.next().await {
        ServerMsg::Joined { user_id, peers, .. } => {
            assert!(peers.is_empty(), "{peers:?}");
            assert_ne!(user_id, a_id);
            assert_eq!(user_id.len(), 32);
        }
        other => panic!("expected Joined, got {other:?}"),
    }
    wait_until("check media", || a2.client.is_connected()).await;
    // Barrier: nothing reached a1 between bob's PeerJoined and his mute.
    b.mute(true);
    assert!(a1.until_state(&b_id).await.is_empty());
    assert_eq!(server.state.voice.peers(|_| true).len(), 2);
}

#[tokio::test]
async fn malformed_and_oversized_messages_do_not_crash() {
    let server = TestServer::new().await;
    // A failed read holds the call like any drop; a short grace ends it here.
    server
        .state
        .voice
        .set_call_grace(Duration::from_millis(200));
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let xavier = server.account("xavier", Role::Member).await;
    let (mut a, _, _) = Conn::joined(&server, &alice, room).await;

    let mut x = Conn::open(&server, &xavier).await;
    x.send_raw("this is not json".into());
    x.expect_error(ErrorCode::BadMessage).await;
    x.send_raw(r#"{"type":"nope"}"#.into());
    x.expect_error(ErrorCode::BadMessage).await;
    x.send_raw(r#"{"type":"join","room":"main","name":"x","key":"k","offer":"o"}"#.into());
    x.expect_error(ErrorCode::BadMessage).await;
    x.join(999_999);
    x.expect_error(ErrorCode::Forbidden).await;
    x.mute(true);
    x.expect_error(ErrorCode::BadMessage).await;
    x.send(&ClientMsg::Join {
        room_id: room,
        offer: "v=0 not an sdp".into(),
    });
    x.expect_error(ErrorCode::BadMessage).await;
    // Many failures do not close an authenticated socket.
    for _ in 0..10 {
        x.send_raw("{".into());
        x.expect_error(ErrorCode::BadMessage).await;
    }

    // Still usable after all that.
    let (mut x, x_id, _) = x.join_as(room).await;
    assert_matches!(a.next().await, ServerMsg::PeerJoined { .. });

    x.send_raw("x".repeat(MAX_MSG_BYTES + 1));
    x.expect_closed().await;
    match a.next().await {
        ServerMsg::PeerLeft { user_id } => assert_eq!(user_id, x_id),
        other => panic!("expected PeerLeft, got {other:?}"),
    }
    let yuki = server.account("yuki", Role::Member).await;
    let (_y, _, peers) = Conn::joined(&server, &yuki, room).await;
    assert_eq!(peers.len(), 1);
}

#[tokio::test]
async fn abrupt_close_removes_presence_after_the_grace() {
    let server = TestServer::new().await;
    server
        .state
        .voice
        .set_call_grace(Duration::from_millis(300));
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (mut a, _, _) = Conn::joined(&server, &alice, room).await;
    let (b, b_id, _) = Conn::joined(&server, &bob, room).await;
    assert_matches!(a.next().await, ServerMsg::PeerJoined { .. });

    b.drop_abruptly();
    let got = tokio::time::timeout(Duration::from_secs(15), a.msgs.recv())
        .await
        .expect("PeerLeft within 15 s");
    match got {
        Some(ServerMsg::PeerLeft { user_id }) => assert_eq!(user_id, b_id),
        other => panic!("expected PeerLeft, got {other:?}"),
    }
}

#[tokio::test]
async fn revoked_session_closes_socket() {
    let server = TestServer::new().await;
    let alice = server.account("alice", Role::Member).await;
    let phone = server.session(&alice.user).await;
    let mut on_phone = Conn::open(&server, &phone).await;
    let mut on_laptop = Conn::open(&server, &alice).await;
    let (status, _, devices) = server.call(get("/api/sessions", &alice)).await;
    assert_eq!(status, StatusCode::OK);
    let other = devices
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["current"] == false)
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let path = format!("/api/sessions/{other}");
    let (status, _, _) = server
        .call(request(Method::DELETE, &path, None, Some(&alice.cookie)))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        on_phone.expect_closed_within(Duration::from_secs(1)).await,
        Some(CLOSE_SESSION_ENDED)
    );
    // The laptop's socket is untouched: it still gets events.
    let (status, _, _) = server
        .call(request(
            Method::PATCH,
            "/api/me",
            Some(&json!({ "display_name": "Alice" })),
            Some(&alice.cookie),
        ))
        .await;
    assert_eq!(status, StatusCode::OK);
    on_laptop
        .until(
            "UserUpdated",
            |m| matches!(m, ServerMsg::UserUpdated { user } if user.display_name == "Alice"),
        )
        .await;
    // Logout ends the last one.
    let (status, _, _) = server.call(post("/api/logout", json!({}), &alice)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(on_laptop.expect_closed().await, Some(CLOSE_SESSION_ENDED));
}

#[tokio::test]
async fn reset_link_closes_every_socket_of_that_account() {
    let server = TestServer::new().await;
    let owner = server.owner().await;
    let bob = server.member("bob").await;
    let mut a = Conn::open(&server, &bob).await;
    let mut o = Conn::open(&server, &owner).await;
    let path = format!("/api/users/{}/reset", bob.user.user_id);
    let (status, _, v) = server
        .call(post(&path, json!({ "password": PASSWORD }), &owner))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{v}");
    let code = v["url"].as_str().unwrap().split_once('#').unwrap().1;
    let body = json!({ "code": code, "password": "test-password-2" });
    let (status, _, v) = server
        .call(request(Method::POST, "/api/reset", Some(&body), None))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{v}");
    assert_eq!(
        a.expect_closed_within(Duration::from_secs(1)).await,
        Some(CLOSE_SESSION_ENDED)
    );
    // The owner's socket stays: it still hears a change.
    let patch = json!({ "display_name": "Boss" });
    let (status, _, _) = server
        .call(request(
            Method::PATCH,
            "/api/me",
            Some(&patch),
            Some(&owner.cookie),
        ))
        .await;
    assert_eq!(status, StatusCode::OK);
    o.until(
        "UserUpdated",
        |m| matches!(m, ServerMsg::UserUpdated { user } if user.display_name == "Boss"),
    )
    .await;
}

#[tokio::test]
async fn password_change_closes_other_sessions_only() {
    let server = TestServer::new().await;
    let first = server.owner().await;
    let second = server.login("owner").await;
    let mut a = Conn::open(&server, &first).await;
    let mut b = Conn::open(&server, &second).await;
    let change = json!({ "old": PASSWORD, "new": "test-password-2" });
    let (status, _, v) = server.call(post("/api/me/password", change, &first)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{v}");
    assert_eq!(
        b.expect_closed_within(Duration::from_secs(1)).await,
        Some(CLOSE_SESSION_ENDED)
    );
    let (status, _, _) = server
        .call(request(
            Method::PATCH,
            "/api/me",
            Some(&json!({ "display_name": "Owner" })),
            Some(&first.cookie),
        ))
        .await;
    assert_eq!(status, StatusCode::OK);
    a.until("UserUpdated", |m| {
        matches!(m, ServerMsg::UserUpdated { .. })
    })
    .await;
}

#[tokio::test]
async fn ban_closes_socket_and_voice() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let owner = server.account("owner", Role::Owner).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (mut a, a_id, _) = Conn::joined(&server, &alice, room).await;
    let (mut b, _, _) = Conn::joined(&server, &bob, room).await;
    let path = format!("/api/users/{a_id}/ban");
    let (status, _, v) = server.call(post(&path, json!({}), &owner)).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(
        a.expect_closed_within(Duration::from_secs(1)).await,
        Some(CLOSE_SESSION_ENDED)
    );
    // Voice is left, and the ban reaches everyone as a user update (in either order).
    let (mut left, mut updated) = (false, false);
    while !(left && updated) {
        match b.next().await {
            ServerMsg::PeerLeft { user_id } if user_id == a_id => left = true,
            ServerMsg::UserUpdated { user } if user.user_id == a_id => {
                assert!(user.banned);
                updated = true;
            }
            _ => {}
        }
    }
    // The cookie cannot reconnect.
    assert_eq!(
        http_status(connect(server.addr, Some(&alice.cookie), Some(ORIGIN), false).await),
        401
    );
}

#[tokio::test]
async fn ban_between_upgrade_and_hub_add_closes_with_4001() {
    let server = TestServer::new().await;
    let owner = server.account("owner", Role::Owner).await;
    let alice = server.account("alice", Role::Member).await;
    // The upgrade passes, then the socket waits before it joins the hub.
    let gate = server.state.hub.hold_adds().await;
    let mut ws = connect(server.addr, Some(&alice.cookie), Some(ORIGIN), false)
        .await
        .expect("upgrade passes before the ban");
    let path = format!("/api/users/{}/ban", alice.user.user_id);
    let (status, _, v) = server.call(post(&path, json!({}), &owner)).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    drop(gate);
    // A push right after: it must not reach the dead socket either.
    let (status, _, _) = server
        .call(request(
            Method::PATCH,
            "/api/me",
            Some(&json!({ "display_name": "Owner" })),
            Some(&owner.cookie),
        ))
        .await;
    assert_eq!(status, StatusCode::OK);
    match tokio::time::timeout(WAIT, ws.next())
        .await
        .expect("frame in time")
    {
        Some(Ok(Message::Close(Some(f)))) => assert_eq!(u16::from(f.code), CLOSE_SESSION_ENDED),
        other => panic!("expected close 4001 before any message, got {other:?}"),
    }
}

#[tokio::test]
async fn message_flood_is_rate_limited_then_closed() {
    let server = TestServer::new().await;
    let alice = server.account("alice", Role::Member).await;
    let mut a = Conn::open(&server, &alice).await;
    // A burst of 20 passes; `typing` gets no reply, so the first reply is the refusal.
    for _ in 0..21 {
        a.send(&ClientMsg::Typing { room_id: 1 });
    }
    a.expect_error(ErrorCode::RateLimited).await;
    for _ in 0..40 {
        a.send(&ClientMsg::Typing { room_id: 1 });
    }
    assert_eq!(
        a.expect_closed().await,
        Some(vesper_server::ws::CLOSE_RATE_LIMITED)
    );
}

#[tokio::test]
async fn restricted_room_changes_reach_only_members() {
    let server = TestServer::new().await;
    let owner = server.account("owner", Role::Owner).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let mut a = Conn::open(&server, &alice).await;
    let mut b = Conn::open(&server, &bob).await;
    let (status, _, room) = server
        .call(post("/api/rooms", json!({ "name": "secret" }), &owner))
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let id = room["id"].as_i64().unwrap();
    let path = format!("/api/rooms/{id}");
    let (status, _, _) = server
        .call(request(
            Method::PATCH,
            &path,
            Some(&json!({ "restricted": true })),
            Some(&owner.cookie),
        ))
        .await;
    assert_eq!(status, StatusCode::OK);
    let path = format!("/api/rooms/{id}/members");
    let body = json!({ "user_ids": [bob.user.user_id] });
    let (status, _, _) = server
        .call(request(
            Method::PUT,
            &path,
            Some(&body),
            Some(&owner.cookie),
        ))
        .await;
    assert_eq!(status, StatusCode::OK);

    let has_secret = |m: &ServerMsg| match m {
        ServerMsg::RoomsChanged { rooms } => rooms.iter().any(|r| r.name == "secret"),
        other => panic!("expected RoomsChanged, got {other:?}"),
    };
    // Created (open), restricted, members set.
    let alice_sees: Vec<bool> = vec![
        has_secret(&a.next().await),
        has_secret(&a.next().await),
        has_secret(&a.next().await),
    ];
    assert_eq!(alice_sees, [true, false, false]);
    let bob_sees: Vec<bool> = vec![
        has_secret(&b.next().await),
        has_secret(&b.next().await),
        has_secret(&b.next().await),
    ];
    assert_eq!(bob_sees, [true, false, true]);
    // Voice in a room you cannot see is refused.
    a.join(id);
    a.expect_error(ErrorCode::Forbidden).await;
}

#[tokio::test]
async fn full_queue_closes_only_that_socket() {
    let server = TestServer::new().await;
    let owner = server.account("owner", Role::Owner).await;
    // Big RoomsChanged messages (about 3 KB each), so the stalled socket backs up quickly.
    for i in 0..30 {
        let name = format!("{i:02}{}", "x".repeat(30));
        let (status, _, _) = server
            .call(post("/api/rooms", json!({ "name": name }), &owner))
            .await;
        assert_eq!(status, StatusCode::CREATED);
    }
    // Its own account, so `hub.online` tells when the server dropped this socket.
    let reader = server.account("reader", Role::Member).await;
    let general = general(&server).await;
    let mut fast = Conn::open(&server, &owner).await;
    let mut slow = Conn::open_with(&server, &reader, true).await;
    slow.freeze();
    let path = format!("/api/rooms/{general}");
    // Send until the server drops the stalled socket, not a fixed count: how much the kernel's
    // TCP buffers absorb first varies (send buffer autotuning goes up to 4 MB, #95). The fast
    // socket reads each event before the next one, so its queue never fills.
    let deadline = Instant::now() + 6 * WAIT;
    let mut sent = 0;
    while server.state.hub.online(&reader.user.user_id) {
        assert!(
            Instant::now() < deadline,
            "stalled socket still open after {sent} events"
        );
        let body = json!({ "name": format!("general{}", sent % 2) });
        let (status, _, _) = server
            .call(request(
                Method::PATCH,
                &path,
                Some(&body),
                Some(&owner.cookie),
            ))
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_matches!(fast.next().await, ServerMsg::RoomsChanged { .. });
        sent += 1;
    }
    assert!(
        sent > QUEUE,
        "closed after {sent} events, before its queue could fill"
    );
    slow.thaw();
    let mut got = 0;
    while tokio::time::timeout(WAIT, slow.msgs.recv())
        .await
        .expect("slow socket ends in time")
        .is_some()
    {
        got += 1;
    }
    assert!(got < sent, "the stalled socket got all {got} events");
    // The close code itself is asserted in the hub unit test. On the wire it is not reliable: a
    // full TCP buffer can keep the close frame from arriving, and the kernel may reset the
    // connection instead (the CI kernel did).
    // The other socket still works.
    let (status, _, _) = server
        .call(request(
            Method::PATCH,
            &path,
            Some(&json!({ "name": "general" })),
            Some(&owner.cookie),
        ))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_matches!(fast.next().await, ServerMsg::RoomsChanged { .. });
}

#[tokio::test]
async fn resolve_public_returns_loopback() {
    let addrs = vesper_server::public_addr::resolve_public("localhost", 40000).await;
    assert!(
        addrs
            .iter()
            .any(|a| a.ip().is_loopback() && a.port() == 40000),
        "{addrs:?}"
    );
}

async fn health(addr: SocketAddr) -> String {
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    s.write_all(b"GET /health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut resp = String::new();
    s.read_to_string(&mut resp).await.unwrap();
    resp
}

#[tokio::test]
async fn health_returns_ok() {
    let resp = health(TestServer::new().await.addr).await;
    assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
    // JSON for people and monitors; `curl -f` only needs the 200. The test config's build id.
    let body = resp.split("\r\n\r\n").nth(1).unwrap();
    let v: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(v["status"], "ok");
    assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(v["build"], "test-build");
}

/// A panic while a task holds the hub or voice lock poisons it for good; `/health` says so with a
/// 503 so the compose healthcheck shows it.
#[tokio::test]
async fn poisoned_hub_or_voice_lock_fails_health() {
    for (which, why) in [
        ("hub", "hub lock poisoned"),
        ("voice", "voice lock poisoned"),
    ] {
        let server = TestServer::new().await;
        assert!(health(server.addr).await.starts_with("HTTP/1.1 200"));
        match which {
            "hub" => server.state.hub.poison_for_test(),
            _ => server.state.voice.poison_for_test(),
        }
        let resp = health(server.addr).await;
        assert!(resp.starts_with("HTTP/1.1 503"), "{which}: {resp}");
        let body = resp.split("\r\n\r\n").nth(1).unwrap();
        let v: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(v["status"], why);
    }
}

#[tokio::test]
async fn dead_sfu_fails_health_and_joins_say_why() {
    let sfu = spawn_sfu();
    let server = TestServer::with(|_| {}, sfu.clone()).await;
    let alice = server.account("alice", Role::Member).await;
    assert!(health(server.addr).await.starts_with("HTTP/1.1 200"));
    sfu.crash_for_test();
    wait_until("SFU death", || !sfu.is_alive()).await;
    let resp = health(server.addr).await;
    assert!(resp.starts_with("HTTP/1.1 503"), "{resp}");
    assert!(resp.contains(r#""status":"sfu down""#), "{resp}");
    let mut c = Conn::open(&server, &alice).await;
    c.join(general(&server).await);
    match c.next().await {
        ServerMsg::Error { code, message } => {
            assert_eq!(code, ErrorCode::BadMessage);
            assert_eq!(message, "server voice engine unavailable");
        }
        other => panic!("expected Error, got {other:?}"),
    }
}

// Multi-threaded: the fake clients' setup and SDP work is blocking CPU work, and on one thread a
// busy machine stalls it past the 400 ms idle window, so `a` (or `b` before its freeze) went too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unanswered_pings_remove_presence() {
    let server = TestServer::with(
        // 1 s, so a live socket may go 2 s without a pong: at 200 ms (400 ms) a busy machine
        // stalled the process long enough that `a` was dropped with `b`.
        |c| c.ping_interval = Duration::from_secs(1),
        spawn_sfu(),
    )
    .await;
    // The call is held after the socket died; a short grace so its end shows here.
    server
        .state
        .voice
        .set_call_grace(Duration::from_millis(200));
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (mut a, _, _) = Conn::joined(&server, &alice, room).await;
    let (mut b, b_id, _) = Conn::joined(&server, &bob, room).await;
    assert_matches!(a.next().await, ServerMsg::PeerJoined { .. });
    // Renegotiation done, so the SFU's answer timeout cannot be what removes bob.
    wait_until("tracks negotiated", || {
        a.client.remote_tracks() == 1 && b.client.remote_tracks() == 1
    })
    .await;
    b.freeze();
    // `a` keeps answering pings, so it outlives several intervals and sees bob go after about
    // 2 s, before the SFU's answer (10 s) or ICE (~19 s) timeouts could.
    let left = tokio::time::timeout(Duration::from_secs(6), a.msgs.recv()).await;
    match left.expect("PeerLeft within 6 s").expect("a still open") {
        ServerMsg::PeerLeft { user_id } => assert_eq!(user_id, b_id),
        other => panic!("expected PeerLeft, got {other:?}"),
    }
}

#[tokio::test]
async fn socket_cap_rejects_extra_upgrade_and_releases_slot() {
    let server = TestServer::with(|c| c.max_sockets = 2, spawn_sfu()).await;
    let alice = server.account("alice", Role::Member).await;
    let _a = Conn::open(&server, &alice).await;
    let b = Conn::open(&server, &alice).await;
    let third = connect(server.addr, Some(&alice.cookie), Some(ORIGIN), false).await;
    assert_eq!(http_status(third), 503);
    b.drop_abruptly();
    let deadline = Instant::now() + WAIT;
    while connect(server.addr, Some(&alice.cookie), Some(ORIGIN), false)
        .await
        .is_err()
    {
        assert!(Instant::now() < deadline, "slot never released");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Page refresh: the old socket drops while the new one joins as the same user. Whatever
/// order the server sees them in, the old session's SFU leave must not end the new session.
// Multi-threaded so the two sockets' handlers really run in parallel on the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rejoin_while_old_socket_closes_keeps_new_session() {
    for i in 0..10 {
        let server = TestServer::new().await;
        // No grace: the old call ends as soon as its socket drops, which is the race tested here.
        server.state.voice.set_call_grace(Duration::ZERO);
        let room = general(&server).await;
        let alice = server.account("alice", Role::Member).await;
        let bob = server.account("bob", Role::Member).await;
        let (mut b, b_id, _) = Conn::joined(&server, &bob, room).await;
        let (a1, _, _) = Conn::joined(&server, &alice, room).await;
        assert_matches!(b.next().await, ServerMsg::PeerJoined { .. });
        let a2 = Conn::open(&server, &alice).await;
        a1.drop_abruptly();
        if i % 2 == 0 {
            // Join right after the server has dropped the old session from presence, which
            // is when its SFU leave used to be still in flight.
            match b.next().await {
                ServerMsg::PeerLeft { .. } => {}
                other => panic!("iteration {i}: expected PeerLeft, got {other:?}"),
            }
        }
        let (mut a2, _, peers) = a2.join_as(room).await;
        assert_eq!(peers.len(), 1, "iteration {i}: {peers:?}");
        wait_until("new session media", || {
            a2.client.is_connected() && b.client.is_connected() && a2.client.remote_tracks() >= 1
        })
        .await;
        b.client.send_audio(10);
        wait_until("audio reaches the new session", || {
            !a2.client.received().is_empty()
        })
        .await;
        b.mute(true);
        let seen = a2.until_state(&b_id).await;
        assert!(seen.is_empty(), "iteration {i}: {seen:?}");
        while let Ok(m) = b.msgs.try_recv() {
            assert!(
                !matches!(m, ServerMsg::Error { .. }),
                "iteration {i}: {m:?}"
            );
        }
    }
}

#[tokio::test]
async fn watch_sfu_fires_after_crash_and_not_while_healthy() {
    let sfu = spawn_sfu();
    let (tx, mut rx) = mpsc::unbounded_channel();
    vesper_server::watch_sfu(sfu.clone(), Duration::from_millis(20), move || {
        let _ = tx.send(());
    });
    // Healthy for many intervals: nothing fires.
    assert!(
        tokio::time::timeout(Duration::from_millis(300), rx.recv())
            .await
            .is_err(),
        "on_dead fired for a healthy SFU"
    );
    sfu.crash_for_test();
    tokio::time::timeout(WAIT, rx.recv())
        .await
        .expect("on_dead did not fire after crash")
        .unwrap();
    // FnOnce: exactly once, then the sender is dropped.
    assert!(rx.recv().await.is_none());
}

/// A signup reaches every open socket as `user_created` (so nobody shows as "Someone"), and a new
/// picture or bio reaches them as `user_updated`.
#[tokio::test]
async fn signup_and_profile_changes_reach_every_socket() {
    let server = TestServer::new().await;
    let alice = server.member("alice").await;
    let owner = server.account("owner", Role::Owner).await;
    let mut a = Conn::open(&server, &alice).await;
    let mut o = Conn::open(&server, &owner).await;
    let bob = server.member("bob").await;
    for c in [&mut a, &mut o] {
        let m = c
            .until("UserCreated", |m| {
                matches!(m, ServerMsg::UserCreated { .. })
            })
            .await;
        let ServerMsg::UserCreated { user } = m else {
            unreachable!()
        };
        assert_eq!(user, bob.user);
    }
    let mut b = Conn::open(&server, &bob).await;
    let (status, _, _) = server
        .call(request(
            Method::PATCH,
            "/api/me",
            Some(&json!({ "bio": "hello" })),
            Some(&bob.cookie),
        ))
        .await;
    assert_eq!(status, StatusCode::OK);
    for c in [&mut a, &mut o, &mut b] {
        c.until(
            "UserUpdated",
            |m| matches!(m, ServerMsg::UserUpdated { user } if user.bio == "hello"),
        )
        .await;
    }
    let png = [
        &b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\x01\0\0\0\x01\0\x08\x06\0\0\0\0\0\0\0"[..],
        b"\0\0\0\0IEND\0\0\0\0",
    ]
    .concat();
    let req = axum::http::Request::builder()
        .method(Method::PUT)
        .uri("/api/me/avatar")
        .header("origin", ORIGIN)
        .header("cookie", &bob.cookie)
        .body(axum::body::Body::from(png))
        .unwrap();
    let (status, _, v) = server.call(req).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    a.until(
        "UserUpdated",
        |m| matches!(m, ServerMsg::UserUpdated { user } if user.avatar.is_some()),
    )
    .await;
}

/// Archiving a room ends its calls, the owner's too, and pushes the room list to everyone.
#[tokio::test]
async fn archive_ends_voice_in_the_room() {
    let server = TestServer::new().await;
    let owner = server.account("owner", Role::Owner).await;
    let bob = server.account("bob", Role::Member).await;
    let carol = server.account("carol", Role::Member).await;
    let secret = open_room(&server, &owner).await;
    let mut c = Conn::open(&server, &carol).await;
    let (mut o, o_id, _) = Conn::joined(&server, &owner, secret).await;
    let (mut b, b_id, _) = Conn::joined(&server, &bob, secret).await;
    let (status, _, _) = server
        .call(request(
            Method::PATCH,
            &format!("/api/rooms/{secret}"),
            Some(&json!({ "archived": true })),
            Some(&owner.cookie),
        ))
        .await;
    assert_eq!(status, StatusCode::OK);
    for (conn, id) in [(&mut o, &o_id), (&mut b, &b_id)] {
        conn.until(
            "own PeerLeft",
            |m| matches!(m, ServerMsg::PeerLeft { user_id } if user_id == id),
        )
        .await;
    }
    match c.until("RoomsChanged", is_rooms_changed).await {
        ServerMsg::RoomsChanged { rooms } => assert!(rooms.iter().all(|r| r.id != secret)),
        _ => unreachable!(),
    }
    match o.until("RoomsChanged", is_rooms_changed).await {
        ServerMsg::RoomsChanged { rooms } => {
            assert!(rooms.iter().any(|r| r.id == secret && r.archived));
        }
        _ => unreachable!(),
    }
    assert!(server.state.voice.peers(|_| true).is_empty());
    b.join(secret);
    let refused = b
        .until("Error", |m| matches!(m, ServerMsg::Error { .. }))
        .await;
    assert_matches!(
        refused,
        ServerMsg::Error {
            code: ErrorCode::Forbidden,
            ..
        },
        "{refused:?}"
    );
}

// DM ring: the other member's open sockets hear `RingStart` when someone joins a DM's voice.

async fn dm_room(server: &TestServer, from: &Session, to: &Session) -> i64 {
    let (status, _, v) = server
        .call(post(
            "/api/dms",
            json!({ "user_id": to.user.user_id }),
            from,
        ))
        .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    v["id"].as_i64().unwrap()
}

fn is_ring(m: &ServerMsg) -> bool {
    matches!(m, ServerMsg::RingStart { .. } | ServerMsg::RingStop { .. })
}

/// Everything `c` is sent until a hub-wide `ForceMuted`, which cannot overtake earlier messages.
/// Call it after the server handled the join (see `settled`).
async fn drain(server: &TestServer, c: &mut Conn) -> Vec<ServerMsg> {
    server.state.hub.broadcast(ServerMsg::ForceMuted {
        muted: false,
        until_ms: None,
    });
    let mut seen = vec![];
    loop {
        match c.next().await {
            ServerMsg::ForceMuted { .. } => return seen,
            m => seen.push(m),
        }
    }
}

/// `caller` has joined and the server has finished the join (the ring is sent after `Joined`):
/// a mute is handled in order after it, and `observer` (who can see the room) hears it.
async fn settled(caller: &Conn, observer: &mut Conn, caller_id: &str) {
    caller.mute(true);
    observer.until_state(caller_id).await;
}

#[tokio::test]
async fn ring_reaches_only_the_other_member() {
    let server = TestServer::new().await;
    let alice = server.member("alice").await;
    let bob = server.member("bob").await;
    let carol = server.member("carol").await;
    let dm = dm_room(&server, &alice, &bob).await;
    let mut b1 = Conn::open(&server, &bob).await;
    let mut b2 = Conn::open(&server, &bob).await;
    let mut c = Conn::open(&server, &carol).await;
    let mut a_other = Conn::open(&server, &alice).await;
    let (a, a_id, _) = Conn::joined(&server, &alice, dm).await;
    for b in [&mut b1, &mut b2] {
        let m = b.until("RingStart", is_ring).await;
        assert_eq!(
            m,
            ServerMsg::RingStart {
                room_id: dm,
                user_id: a_id.clone()
            }
        );
    }
    settled(&a, &mut b1, &a_id).await;
    for other in [&mut c, &mut a_other] {
        let seen = drain(&server, other).await;
        assert!(!seen.iter().any(is_ring), "{seen:?}");
    }
}

#[tokio::test]
async fn a_room_does_not_ring() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.member("alice").await;
    let bob = server.member("bob").await;
    let mut b = Conn::open(&server, &bob).await;
    let (a, a_id, _) = Conn::joined(&server, &alice, room).await;
    settled(&a, &mut b, &a_id).await;
    let seen = drain(&server, &mut b).await;
    assert!(!seen.iter().any(is_ring), "{seen:?}");
}

#[tokio::test]
async fn no_ring_when_the_other_member_is_already_in_the_call() {
    let server = TestServer::new().await;
    let alice = server.member("alice").await;
    let bob = server.member("bob").await;
    let dm = dm_room(&server, &alice, &bob).await;
    let mut a = Conn::open(&server, &alice).await;
    let (b, _, _) = Conn::joined(&server, &bob, dm).await;
    // Bob's call rang alice; alice joining stops it and does not ring bob back.
    a.until("RingStart", is_ring).await;
    a.join(dm);
    a.until("Joined", |m| matches!(m, ServerMsg::Joined { .. }))
        .await;
    a.until("RingStop", is_ring).await;
    let mut b = b;
    let a_id = alice.user.user_id.clone();
    settled(&a, &mut b, &a_id).await;
    let seen = drain(&server, &mut b).await;
    assert!(!seen.iter().any(is_ring), "bob was rung: {seen:?}");
}

#[tokio::test]
async fn ring_stops_when_the_caller_leaves() {
    let server = TestServer::new().await;
    let alice = server.member("alice").await;
    let bob = server.member("bob").await;
    let dm = dm_room(&server, &alice, &bob).await;
    let mut b = Conn::open(&server, &bob).await;
    let (a, _, _) = Conn::joined(&server, &alice, dm).await;
    b.until("RingStart", is_ring).await;
    a.send(&ClientMsg::Leave);
    let m = b.until("RingStop", is_ring).await;
    assert_eq!(m, ServerMsg::RingStop { room_id: dm });
}

#[tokio::test]
async fn ring_stops_when_the_other_member_joins_in_any_tab() {
    let server = TestServer::new().await;
    let alice = server.member("alice").await;
    let bob = server.member("bob").await;
    let dm = dm_room(&server, &alice, &bob).await;
    let mut b1 = Conn::open(&server, &bob).await;
    let (_a, _, _) = Conn::joined(&server, &alice, dm).await;
    b1.until("RingStart", is_ring).await;
    let b2 = Conn::open(&server, &bob).await;
    let _b2 = b2.join_as(dm).await;
    let m = b1.until("RingStop", is_ring).await;
    assert_eq!(m, ServerMsg::RingStop { room_id: dm });
}

#[tokio::test]
async fn decline_silences_the_ring_and_keeps_the_caller_in_the_call() {
    let server = TestServer::new().await;
    let alice = server.member("alice").await;
    let bob = server.member("bob").await;
    let dm = dm_room(&server, &alice, &bob).await;
    let mut b = Conn::open(&server, &bob).await;
    let (_a, a_id, _) = Conn::joined(&server, &alice, dm).await;
    b.until("RingStart", is_ring).await;
    b.send(&ClientMsg::DeclineRing { room_id: dm });
    let m = b.until("RingStop", is_ring).await;
    assert_eq!(m, ServerMsg::RingStop { room_id: dm });
    assert!(
        server
            .state
            .voice
            .peers(|r| r == dm)
            .iter()
            .any(|p| p.user_id == a_id)
    );
}

#[tokio::test]
async fn only_the_called_member_can_decline() {
    let server = TestServer::new().await;
    let alice = server.member("alice").await;
    let bob = server.member("bob").await;
    let carol = server.member("carol").await;
    let dm = dm_room(&server, &alice, &bob).await;
    let mut b = Conn::open(&server, &bob).await;
    let c = Conn::open(&server, &carol).await;
    let (a, a_id, _) = Conn::joined(&server, &alice, dm).await;
    b.until("RingStart", is_ring).await;
    c.send(&ClientMsg::DeclineRing { room_id: dm });
    a.send(&ClientMsg::DeclineRing { room_id: dm });
    // The mute is handled after both declines; bob hears it before any stop.
    a.mute(true);
    let seen = b.until_state(&a_id).await;
    assert!(!seen.iter().any(is_ring), "{seen:?}");
    a.send(&ClientMsg::Leave);
    b.until("RingStop", is_ring).await;
}

#[tokio::test]
async fn ring_times_out() {
    let server =
        TestServer::with(|c| c.ring_timeout = Duration::from_millis(300), spawn_sfu()).await;
    let alice = server.member("alice").await;
    let bob = server.member("bob").await;
    let dm = dm_room(&server, &alice, &bob).await;
    let mut b = Conn::open(&server, &bob).await;
    let (_a, a_id, _) = Conn::joined(&server, &alice, dm).await;
    b.until("RingStart", is_ring).await;
    let m = b.until("RingStop", is_ring).await;
    assert_eq!(m, ServerMsg::RingStop { room_id: dm });
    assert!(
        server
            .state
            .voice
            .peers(|r| r == dm)
            .iter()
            .any(|p| p.user_id == a_id),
        "the caller stays"
    );
}

fn share_start(c: &Conn, fps: u8, bitrate_kbps: u32) {
    c.send(&ClientMsg::ShareStart {
        fps,
        bitrate_kbps,
        sound: false,
    });
}

fn is_share(m: &ServerMsg) -> bool {
    matches!(m, ServerMsg::PeerShare { .. })
}

#[tokio::test]
async fn share_reaches_the_room() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (a, a_id, _) = Conn::joined(&server, &alice, room).await;
    let (mut b, _, _) = Conn::joined(&server, &bob, room).await;
    share_start(&a, 60, 8000);
    let m = b.until("PeerShare", is_share).await;
    assert_eq!(
        m,
        ServerMsg::PeerShare {
            user_id: a_id,
            share: Some(ShareInfo {
                fps: 60,
                bitrate_kbps: 8000,
                sound: false,
            })
        }
    );
}

#[tokio::test]
async fn share_stop_reaches_the_room() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (a, a_id, _) = Conn::joined(&server, &alice, room).await;
    let (mut b, _, _) = Conn::joined(&server, &bob, room).await;
    share_start(&a, 30, 2000);
    b.until("PeerShare", is_share).await;
    a.send(&ClientMsg::ShareStop);
    let m = b.until("PeerShare", is_share).await;
    assert_eq!(
        m,
        ServerMsg::PeerShare {
            user_id: a_id,
            share: None
        }
    );
}

/// A moderator ends a share like the sharer's own stop, and the sharer hears why. A member may
/// not; a stopped sharer may share again. The SFU side is `sharing_off_stops_video`.
#[tokio::test]
async fn moderator_stops_a_share() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let moder = server.account("moder", Role::Moderator).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (mut a, a_id, _) = Conn::joined(&server, &alice, room).await;
    let (mut b, _, _) = Conn::joined(&server, &bob, room).await;
    share_start(&a, 30, 2000);
    b.until("PeerShare", is_share).await;
    a.until("Watchers", is_watchers).await;
    let path = format!("/api/users/{a_id}/stop-share");
    let sharing = || {
        server
            .state
            .voice
            .peers(|_| true)
            .iter()
            .any(|p| p.share.is_some())
    };

    let (status, _, _) = server.call(post(&path, json!({}), &bob)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a member may not");
    assert!(sharing());

    let (status, _, _) = server.call(post(&path, json!({}), &moder)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let gone = ServerMsg::PeerShare {
        user_id: a_id.clone(),
        share: None,
    };
    assert_eq!(b.until("PeerShare", is_share).await, gone);
    assert_eq!(a.until("PeerShare", is_share).await, gone);
    assert_eq!(a.next().await, ServerMsg::ShareStopped);
    assert!(!sharing());
    // Nothing to stop now.
    let (status, _, _) = server.call(post(&path, json!({}), &moder)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    share_start(&a, 30, 2000);
    assert!(
        b.until("PeerShare", is_share).await != gone,
        "may share again"
    );
}

#[tokio::test]
async fn share_in_a_dm_is_refused() {
    let server = TestServer::new().await;
    let alice = server.member("alice").await;
    let bob = server.member("bob").await;
    let dm = dm_room(&server, &alice, &bob).await;
    let (mut a, _, _) = Conn::joined(&server, &alice, dm).await;
    share_start(&a, 30, 2000);
    a.expect_error(ErrorCode::Forbidden).await;
}

#[tokio::test]
async fn bad_share_settings_are_refused() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let (mut a, _, _) = Conn::joined(&server, &alice, room).await;
    share_start(&a, 61, 8000);
    a.expect_error(ErrorCode::BadMessage).await;
}

#[tokio::test]
async fn share_over_the_room_total_is_lowered_then_refused() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let mut conns = vec![];
    for name in ["alice", "bob", "carol", "dave"] {
        let acct = server.account(name, Role::Member).await;
        conns.push(Conn::joined(&server, &acct, room).await.0);
    }
    // 30 Mbps to three viewers is 90 000 kbps of the 120 000 budget.
    share_start(&conns[0], 60, 30_000);
    // Wait until the first share is in place, so the order is fixed.
    conns[2].until("PeerShare", is_share).await;
    // A second 30 Mbps share gets what is left: 30 000 / 3 viewers = 10 000, and the sharer is told.
    share_start(&conns[1], 60, 30_000);
    let lowered = |m: &ServerMsg| matches!(m, ServerMsg::PeerShare { share: Some(s), .. } if s.bitrate_kbps == 10_000);
    conns[1].until("PeerShare to the sharer", lowered).await;
    conns[0].until("PeerShare to the others", lowered).await;
    // Nothing is left for a third.
    share_start(&conns[2], 60, 5_000);
    let m = conns[2]
        .until("ShareCap", |m| matches!(m, ServerMsg::Error { .. }))
        .await;
    assert_matches!(
        m,
        ServerMsg::Error {
            code: ErrorCode::ShareCap,
            ..
        }
    );
}

#[tokio::test]
async fn share_needs_a_call() {
    let server = TestServer::new().await;
    let alice = server.account("alice", Role::Member).await;
    let mut a = Conn::open(&server, &alice).await;
    share_start(&a, 30, 2000);
    a.expect_error(ErrorCode::BadMessage).await;
}

#[tokio::test]
async fn hello_lists_the_share() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (a, a_id, _) = Conn::joined(&server, &alice, room).await;
    let (mut b, _, _) = Conn::joined(&server, &bob, room).await;
    share_start(&a, 60, 8000);
    b.until("PeerShare", is_share).await;
    let carol = server.account("carol", Role::Member).await;
    let ServerMsg::Hello { voice, .. } = Conn::open(&server, &carol).await.hello else {
        unreachable!()
    };
    let p = voice.iter().find(|p| p.user_id == a_id).unwrap();
    assert_eq!(
        p.share,
        Some(ShareInfo {
            fps: 60,
            bitrate_kbps: 8000,
            sound: false,
        })
    );
}

#[tokio::test]
async fn rejoin_ends_the_share() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (a, a_id, _) = Conn::joined(&server, &alice, room).await;
    let (mut b, _, _) = Conn::joined(&server, &bob, room).await;
    share_start(&a, 60, 8000);
    b.until("PeerShare", is_share).await;
    let (_a2, _, _) = Conn::joined(&server, &alice, room).await;
    let m = b
        .until(
            "PeerJoined of the rejoin",
            |m| matches!(m, ServerMsg::PeerJoined { peer } if peer.user_id == a_id),
        )
        .await;
    let ServerMsg::PeerJoined { peer } = m else {
        unreachable!()
    };
    assert_eq!(peer.share, None);
}

fn is_watchers(m: &ServerMsg) -> bool {
    matches!(m, ServerMsg::Watchers { .. })
}

async fn watchers(c: &mut Conn) -> u32 {
    match c.until("Watchers", is_watchers).await {
        ServerMsg::Watchers { count } => count,
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn watch_count_reaches_the_sharer() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (mut a, a_id, _) = Conn::joined(&server, &alice, room).await;
    let (b, _, _) = Conn::joined(&server, &bob, room).await;
    let watch = |on| ClientMsg::Watch {
        user_id: a_id.clone(),
        on,
    };
    share_start(&a, 30, 2000);
    assert_eq!(watchers(&mut a).await, 0);
    b.send(&watch(true));
    assert_eq!(watchers(&mut a).await, 1);
    b.send(&watch(false));
    assert_eq!(watchers(&mut a).await, 0);
    b.send(&watch(true));
    assert_eq!(watchers(&mut a).await, 1);
    b.send(&ClientMsg::Leave);
    assert_eq!(watchers(&mut a).await, 0);
}

#[tokio::test]
async fn watch_outside_the_room_is_ignored() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let other = open_room(&server, &server.account("owner", Role::Owner).await).await;
    let alice = server.account("alice", Role::Member).await;
    let carol = server.account("carol", Role::Member).await;
    let (mut a, a_id, _) = Conn::joined(&server, &alice, room).await;
    let (c, _, _) = Conn::joined(&server, &carol, other).await;
    share_start(&a, 30, 2000);
    assert_eq!(watchers(&mut a).await, 0);
    c.send(&ClientMsg::Watch {
        user_id: a_id,
        on: true,
    });
    // A later message from the same socket proves the watch was handled first.
    c.send(&ClientMsg::ShareStop);
    a.send(&ClientMsg::ShareStop);
    tokio::time::sleep(Duration::from_millis(300)).await;
    while let Ok(m) = a.msgs.try_recv() {
        assert!(!is_watchers(&m), "no count change: {m:?}");
    }
}

#[tokio::test]
async fn point_reaches_the_others_in_the_call() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let carol = server.account("carol", Role::Member).await;
    let (a, a_id, _) = Conn::joined(&server, &alice, room).await;
    let (b, b_id, _) = Conn::joined(&server, &bob, room).await;
    let (mut c, _, _) = Conn::joined(&server, &carol, room).await;
    let mut a = a;
    share_start(&a, 30, 2000);
    c.until("PeerShare", is_share).await;
    b.send(&ClientMsg::Point {
        user_id: a_id.clone(),
        x: 0.25,
        y: 0.5,
    });
    let want = ServerMsg::Point {
        user_id: a_id,
        from: b_id,
        x: 0.25,
        y: 0.5,
    };
    let is_point = |m: &ServerMsg| matches!(m, ServerMsg::Point { .. });
    assert_eq!(c.until("Point", is_point).await, want);
    assert_eq!(a.until("Point", is_point).await, want);
}

#[tokio::test]
async fn bad_point_is_refused() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (a, a_id, _) = Conn::joined(&server, &alice, room).await;
    let (mut b, _, _) = Conn::joined(&server, &bob, room).await;
    share_start(&a, 30, 2000);
    b.until("PeerShare", is_share).await;
    b.send(&ClientMsg::Point {
        user_id: a_id,
        x: 1.5,
        y: 0.5,
    });
    b.expect_error(ErrorCode::BadMessage).await;
}

#[tokio::test]
async fn watchers_survive_a_restart() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (mut a, a_id, _) = Conn::joined(&server, &alice, room).await;
    let (b, _, _) = Conn::joined(&server, &bob, room).await;
    b.send(&ClientMsg::Watch {
        user_id: a_id,
        on: true,
    });
    share_start(&a, 30, 2000);
    // Bob's watch and Alice's start come in on two sockets, so the first count may still be 0;
    // the watch then sends 1 as well.
    while watchers(&mut a).await != 1 {}
    a.send(&ClientMsg::ShareStop);
    share_start(&a, 30, 2000);
    assert_eq!(watchers(&mut a).await, 1);
}

#[tokio::test]
async fn watch_off_after_the_sharer_left_is_applied() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (a, a_id, _) = Conn::joined(&server, &alice, room).await;
    let (b, _, _) = Conn::joined(&server, &bob, room).await;
    b.send(&ClientMsg::Watch {
        user_id: a_id.clone(),
        on: true,
    });
    a.send(&ClientMsg::Leave);
    b.send(&ClientMsg::Watch {
        user_id: a_id,
        on: false,
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (mut a2, _, _) = Conn::joined(&server, &alice, room).await;
    share_start(&a2, 30, 2000);
    assert_eq!(watchers(&mut a2).await, 0);
}

#[tokio::test]
async fn self_watch_is_ignored() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let (mut a, a_id, _) = Conn::joined(&server, &alice, room).await;
    a.send(&ClientMsg::Watch {
        user_id: a_id,
        on: true,
    });
    share_start(&a, 30, 2000);
    assert_eq!(watchers(&mut a).await, 0);
}

// Resume: a call outlives its socket for the grace, and a new socket of the same device takes it back.

fn resume_msg(room_id: i64, session: u64) -> ClientMsg {
    ClientMsg::Resume {
        room_id,
        session,
        muted: false,
        deafened: false,
    }
}

/// Fail if a `PeerLeft` for `user_id` reaches `c` within `wait`.
async fn no_peer_left(c: &mut Conn, user_id: &str, wait: Duration) {
    let deadline = tokio::time::Instant::now() + wait;
    while let Ok(m) = tokio::time::timeout_at(deadline, c.msgs.recv()).await {
        let m = m.expect("socket still open");
        assert!(
            !matches!(&m, ServerMsg::PeerLeft { user_id: u } if u == user_id),
            "{m:?}"
        );
    }
}

/// Alice and bob in a call with tracks negotiated, then alice's socket dies without a word.
/// Returns (alice's media client, her call number, bob's socket, room, alice, bob).
async fn alice_drops(server: &TestServer) -> (Arc<FakeClient>, u64, Conn, i64, Session, Session) {
    let room = general(server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (a, _, _) = Conn::joined(server, &alice, room).await;
    let (b, _, _) = Conn::joined(server, &bob, room).await;
    wait_until("tracks negotiated", || {
        a.client.remote_tracks() == 1 && b.client.remote_tracks() == 1
    })
    .await;
    let (client, session) = (a.client.clone(), a.session);
    assert!(session > 0, "joined carries the call number");
    a.drop_abruptly();
    (client, session, b, room, alice, bob)
}

#[tokio::test]
async fn ping_gets_pong() {
    let server = TestServer::new().await;
    let alice = server.account("alice", Role::Member).await;
    let mut c = Conn::open(&server, &alice).await;
    c.send(&ClientMsg::Ping);
    assert_eq!(c.next().await, ServerMsg::Pong);
}

#[tokio::test]
async fn a_dropped_socket_keeps_its_call_and_a_resume_takes_it_back() {
    let server = TestServer::new().await;
    let (client, session, mut b, room, alice, _bob) = alice_drops(&server).await;
    let a_id = alice.user.user_id.clone();
    // Nobody hears of the drop, and alice is still in voice.
    no_peer_left(&mut b, &a_id, Duration::from_millis(800)).await;
    assert!(
        server
            .state
            .voice
            .peers(|_| true)
            .iter()
            .any(|p| p.user_id == a_id)
    );
    // A new socket of the same device, with the same media client, takes the call back.
    let mut a2 = Conn::open_client(&server, &alice, false, client.clone()).await;
    a2.send(&ClientMsg::Resume {
        room_id: room,
        session,
        muted: true,
        deafened: false,
    });
    let peers = match a2
        .until("Resumed", |m| matches!(m, ServerMsg::Resumed { .. }))
        .await
    {
        ServerMsg::Resumed { peers } => peers,
        _ => unreachable!(),
    };
    assert_eq!(peers.len(), 2, "{peers:?}");
    assert!(
        peers.iter().any(|p| p.user_id == a_id && p.muted),
        "{peers:?}"
    );
    assert_eq!(
        a2.next().await,
        ServerMsg::ForceMuted {
            muted: false,
            until_ms: None
        }
    );
    // The state sent with the resume reaches the room.
    let st = b
        .until("PeerState", |m| matches!(m, ServerMsg::PeerState { .. }))
        .await;
    assert_matches!(st, ServerMsg::PeerState { user_id, muted: true, .. } if user_id == a_id);
    // Later SFU offers go to the new socket: carol's track reaches alice's old media session.
    let carol = server.account("carol", Role::Member).await;
    let (c, _, _) = Conn::joined(&server, &carol, room).await;
    wait_until("carol's track at alice", || client.remote_tracks() == 2).await;
    c.client.send_audio(10);
    wait_until("carol heard by alice", || !client.received().is_empty()).await;
    // The resumed socket owns the call: its Leave ends it at once.
    a2.send(&ClientMsg::Leave);
    let left = b
        .until("PeerLeft", |m| matches!(m, ServerMsg::PeerLeft { .. }))
        .await;
    assert_eq!(left, ServerMsg::PeerLeft { user_id: a_id });
}

#[tokio::test]
async fn a_held_call_ends_after_the_grace_and_cannot_be_resumed() {
    let server = TestServer::new().await;
    server
        .state
        .voice
        .set_call_grace(Duration::from_millis(500));
    let (client, session, mut b, room, alice, _bob) = alice_drops(&server).await;
    let a_id = alice.user.user_id.clone();
    let t0 = Instant::now();
    let left = b
        .until("PeerLeft", |m| matches!(m, ServerMsg::PeerLeft { .. }))
        .await;
    assert_eq!(left, ServerMsg::PeerLeft { user_id: a_id });
    assert!(
        t0.elapsed() >= Duration::from_millis(400),
        "{:?}",
        t0.elapsed()
    );
    let mut a2 = Conn::open_client(&server, &alice, false, client).await;
    a2.send(&resume_msg(room, session));
    a2.until("ResumeFailed", |m| *m == ServerMsg::ResumeFailed)
        .await;
}

#[tokio::test]
async fn leave_and_a_plain_close_end_the_call_at_once() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (mut b, _, _) = Conn::joined(&server, &bob, room).await;
    let a_id = alice.user.user_id.clone();
    let is_left = |m: &ServerMsg| matches!(m, ServerMsg::PeerLeft { user_id } if *user_id == alice.user.user_id);
    // The grace is a minute: both ends below come well before.
    let (a, _, _) = Conn::joined(&server, &alice, room).await;
    a.send(&ClientMsg::Leave);
    b.until("PeerLeft after Leave", is_left).await;
    // A tab that closes says so with a close frame (1001): no grace.
    let (a, _, _) = Conn::joined(&server, &alice, room).await;
    let frame = tokio_tungstenite::tungstenite::protocol::CloseFrame {
        code: 1001.into(),
        reason: "".into(),
    };
    a.out.send(Message::Close(Some(frame))).unwrap();
    b.until("PeerLeft after a close", is_left).await;
    // A client that gives up on a stalled socket closes with CLOSE_STALLED: the call is held.
    let (a, _, _) = Conn::joined(&server, &alice, room).await;
    let frame = tokio_tungstenite::tungstenite::protocol::CloseFrame {
        code: vesper_protocol::CLOSE_STALLED.into(),
        reason: "".into(),
    };
    a.out.send(Message::Close(Some(frame))).unwrap();
    no_peer_left(&mut b, &a_id, Duration::from_millis(800)).await;
}

#[tokio::test]
async fn only_the_same_device_and_call_can_resume() {
    let server = TestServer::new().await;
    let (client, session, mut b, room, alice, _bob) = alice_drops(&server).await;
    let a_id = alice.user.user_id.clone();
    // Bob (in the call himself) cannot take alice's call.
    b.send(&resume_msg(room, session));
    // He is in a call on this socket already.
    b.expect_error(ErrorCode::BadMessage).await;
    let carol = server.account("carol", Role::Member).await;
    let mut c = Conn::open(&server, &carol).await;
    c.send(&resume_msg(room, session));
    c.until("ResumeFailed", |m| *m == ServerMsg::ResumeFailed)
        .await;
    // Alice on another device, and alice naming another call or room, are refused too.
    let laptop = server.session(&alice.user).await;
    let mut other = Conn::open(&server, &laptop).await;
    other.send(&resume_msg(room, session));
    other
        .until("ResumeFailed", |m| *m == ServerMsg::ResumeFailed)
        .await;
    let mut a2 = Conn::open_client(&server, &alice, false, client).await;
    a2.send(&resume_msg(room, session + 1000));
    a2.until("ResumeFailed", |m| *m == ServerMsg::ResumeFailed)
        .await;
    a2.send(&resume_msg(room + 1000, session));
    a2.until("ResumeFailed", |m| *m == ServerMsg::ResumeFailed)
        .await;
    // None of that touched the call: the right device still gets it back.
    a2.send(&resume_msg(room, session));
    a2.until("Resumed", |m| matches!(m, ServerMsg::Resumed { .. }))
        .await;
    no_peer_left(&mut b, &a_id, Duration::from_millis(300)).await;
}

#[tokio::test]
async fn sign_out_ends_a_held_call() {
    let server = TestServer::new().await;
    let (_client, _session, mut b, _room, alice, _bob) = alice_drops(&server).await;
    no_peer_left(&mut b, &alice.user.user_id, Duration::from_millis(300)).await;
    let (status, _, _) = server.call(post("/api/logout", json!({}), &alice)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let left = b
        .until("PeerLeft", |m| matches!(m, ServerMsg::PeerLeft { .. }))
        .await;
    assert_eq!(
        left,
        ServerMsg::PeerLeft {
            user_id: alice.user.user_id
        }
    );
}

/// An SFU offer made while the socket was gone is not answered in time: the held session lives
/// on, and the offer comes again on the resume.
#[tokio::test]
async fn an_offer_made_during_the_gap_comes_again_on_resume() {
    let sfu = vesper_sfu::Sfu::spawn(vesper_sfu::SfuConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        answer_timeout: Duration::from_millis(300),
        ..Default::default()
    })
    .unwrap();
    let server = TestServer::with(|_| {}, sfu).await;
    let (client, session, mut b, room, alice, _bob) = alice_drops(&server).await;
    let carol = server.account("carol", Role::Member).await;
    let (_c, _, _) = Conn::joined(&server, &carol, room).await;
    // Well past the answer timeout, with an offer for carol's track waiting for alice.
    no_peer_left(&mut b, &alice.user.user_id, Duration::from_millis(1500)).await;
    assert_eq!(
        client.remote_tracks(),
        1,
        "the offer did not reach alice yet"
    );
    let mut a2 = Conn::open_client(&server, &alice, false, client.clone()).await;
    a2.send(&resume_msg(room, session));
    a2.until("Resumed", |m| matches!(m, ServerMsg::Resumed { .. }))
        .await;
    // The connection task answers the resent offer with alice's media client.
    wait_until("carol's track at alice", || client.remote_tracks() == 2).await;
    no_peer_left(&mut b, &alice.user.user_id, Duration::from_millis(600)).await;
}

/// `restart_ice` after a network change: `joined` says the server takes it, the SFU's next offer carries new ICE
/// credentials, the client answers it like any offer, and the media comes back on the same call. Nobody sees a leave
/// or a join.
#[tokio::test(flavor = "multi_thread")]
async fn restart_ice_brings_the_media_back_on_the_same_call() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let mut a = Conn::open(&server, &alice).await;
    a.join(room);
    let joined = a
        .until("Joined", |m| matches!(m, ServerMsg::Joined { .. }))
        .await;
    assert_matches!(
        joined,
        ServerMsg::Joined {
            ice_restart: true,
            ..
        },
        "{joined:?}"
    );
    let (mut b, _, _) = Conn::joined(&server, &bob, room).await;
    wait_until("media up", || {
        a.client.is_connected()
            && b.client.is_connected()
            && a.client.remote_tracks() == 1
            && b.client.remote_tracks() == 1
    })
    .await;
    // Bob's own join is in alice's queue: start from empty queues.
    for c in [&mut a, &mut b] {
        while c.msgs.try_recv().is_ok() {}
    }

    a.client.rebind().expect("rebind");
    a.send(&ClientMsg::RestartIce);
    // Counted from now: nothing reaches alice's new socket before the restart.
    let (a_from, b_from) = (a.client.sent().len(), b.client.sent().len());
    let heard = |rx: &FakeClient, tx: &FakeClient, from: usize| {
        let sent = tx.sent();
        let sent = &sent[from.min(sent.len())..];
        rx.received().iter().filter(|p| sent.contains(p)).count()
    };
    a.client.send_audio(100);
    b.client.send_audio(100);
    wait_until("bob hears alice again", || {
        heard(&b.client, &a.client, a_from) >= 20
    })
    .await;
    wait_until("alice hears bob again", || {
        heard(&a.client, &b.client, b_from) >= 20
    })
    .await;

    // The same call: no leave, no join, and bob was not offered alice's track again.
    assert_eq!(b.client.remote_tracks(), 1);
    for c in [&mut a, &mut b] {
        while let Ok(m) = c.msgs.try_recv() {
            assert!(
                !matches!(m, ServerMsg::PeerLeft { .. } | ServerMsg::PeerJoined { .. }),
                "{m:?}"
            );
        }
    }
}

#[tokio::test]
async fn restart_ice_needs_a_call() {
    let server = TestServer::new().await;
    let alice = server.account("alice", Role::Member).await;
    let mut a = Conn::open(&server, &alice).await;
    a.send(&ClientMsg::RestartIce);
    a.expect_error(ErrorCode::BadMessage).await;
}

// The protocol contract (ADR 0017): a desktop app from before 3.0 opens `/ws` with no protocol and must keep working.

const V3_PATH: &str =
    "/ws?protocol=3&features=custom_emoji,polls,soundboard,share_sound,tv,tv_tabs";

fn hello_wire(c: &Conn) -> (u16, Vec<vesper_protocol::Feature>) {
    let ServerMsg::Hello {
        protocol, features, ..
    } = &c.hello
    else {
        unreachable!()
    };
    (*protocol, features.clone())
}

/// A message to `room` over REST, as both apps send one.
async fn say(server: &TestServer, room: i64, body: &str, s: &Session) {
    let (status, _, v) = server
        .call(post(
            &format!("/api/rooms/{room}/messages"),
            json!({ "body": body, "reply_to": null, "attachments": [] }),
            s,
        ))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{v}");
}

fn says(body: &'static str) -> impl Fn(&ServerMsg) -> bool {
    move |m| matches!(m, ServerMsg::MessageNew { message } if message.body == body)
}

/// Audio packets `tx` sent from `from` on that `rx` received.
fn heard(rx: &FakeClient, tx: &FakeClient, from: usize) -> usize {
    let sent = tx.sent();
    let sent = &sent[from.min(sent.len())..];
    rx.received().iter().filter(|p| sent.contains(p)).count()
}

#[tokio::test]
async fn a_protocol_2_app_makes_a_full_call_with_a_protocol_3_app() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    // Alice is a 2.x desktop app: no protocol in the URL. She shares her screen, so her client sends video.
    let a_client = Arc::new(FakeClient::with_video().expect("fake client"));
    let a = Conn::open_at(&server, &alice, "/ws", false, a_client).await;
    let b = Conn::open_at(
        &server,
        &bob,
        V3_PATH,
        false,
        // VP8 on, so the SFU can offer bob alice's screen.
        Arc::new(FakeClient::with_video().expect("fake client")),
    )
    .await;
    assert_eq!(hello_wire(&a), (2, vec![]));
    // Everything but games and H.264: this server has neither on.
    let mut features = vesper_protocol::Feature::ALL.to_vec();
    features.retain(|f| ![Feature::Game, Feature::ShareH264].contains(f));
    assert_eq!(hello_wire(&b), (3, features));

    // Join, and voice both ways.
    let (mut a, a_id, _) = a.join_as(room).await;
    let (mut b, b_id, _) = b.join_as(room).await;
    wait_until("media up", || {
        a.client.is_connected()
            && b.client.is_connected()
            && a.client.remote_tracks() >= 1
            && b.client.remote_tracks() >= 1
    })
    .await;
    let (a_from, b_from) = (a.client.sent().len(), b.client.sent().len());
    a.client.send_audio(100);
    b.client.send_audio(100);
    wait_until("bob hears alice", || {
        heard(&b.client, &a.client, a_from) >= 20
    })
    .await;
    wait_until("alice hears bob", || {
        heard(&a.client, &b.client, b_from) >= 20
    })
    .await;
    a.mute(true);
    b.until(
        "alice's mute",
        |m| matches!(m, ServerMsg::PeerState { user_id, muted: true, .. } if *user_id == a_id),
    )
    .await;
    b.mute(true);
    a.until(
        "bob's mute",
        |m| matches!(m, ServerMsg::PeerState { user_id, muted: true, .. } if *user_id == b_id),
    )
    .await;

    // Chat both ways.
    say(&server, room, "from the old app", &alice).await;
    b.until("alice's message", says("from the old app")).await;
    say(&server, room, "from the new app", &bob).await;
    a.until("bob's message", says("from the new app")).await;

    // Alice shares, Bob watches and gets her video.
    share_start(&a, 30, 2000);
    b.until("alice's share", is_share).await;
    b.send(&ClientMsg::Watch {
        user_id: a_id.clone(),
        on: true,
    });
    // The count after the start may come first and say 0.
    a.until("one watcher", |m| {
        matches!(m, ServerMsg::Watchers { count: 1 })
    })
    .await;
    a.client.send_video(300, 1000);
    wait_until("bob gets alice's screen", || {
        !b.client.received_video().is_empty()
    })
    .await;

    b.send(&ClientMsg::Leave);
    a.until(
        "bob leaves",
        |m| matches!(m, ServerMsg::PeerLeft { user_id } if *user_id == b_id),
    )
    .await;

    // Everything alice got is a message a 2.x app knows.
    let types = a.types.lock().unwrap().clone();
    let unknown: Vec<_> = types
        .iter()
        .filter(|t| !vesper_protocol::compat::v2::SERVER_TYPES.contains(&t.as_str()))
        .collect();
    assert!(unknown.is_empty(), "{unknown:?} in {types:?}");
    for t in [
        "hello",
        "joined",
        "offer",
        "peer_state",
        "message_new",
        "peer_left",
        "watchers",
    ] {
        assert!(types.iter().any(|x| x == t), "{t} in {types:?}");
    }
}

#[tokio::test]
async fn a_newer_app_gets_the_servers_protocol_and_only_the_features_it_has() {
    let server = TestServer::new().await;
    let alice = server.account("alice", Role::Member).await;
    let c = Conn::open_at(
        &server,
        &alice,
        "/ws?protocol=9&features=polls,threads",
        false,
        Arc::new(FakeClient::new().expect("fake client")),
    )
    .await;
    assert_eq!(
        hello_wire(&c),
        (
            vesper_protocol::PROTOCOL,
            vec![vesper_protocol::Feature::Polls]
        )
    );
    let ServerMsg::Hello { me, .. } = &c.hello else {
        unreachable!()
    };
    assert_eq!(
        (me.server.protocol, me.server.min_protocol),
        (vesper_protocol::PROTOCOL, vesper_protocol::MIN_PROTOCOL)
    );
}

#[tokio::test]
async fn an_app_older_than_n_minus_1_is_told_and_closed() {
    let server = TestServer::new().await;
    let alice = server.account("alice", Role::Member).await;
    let mut ws = connect_to(
        server.addr,
        "/ws?protocol=1",
        Some(&alice.cookie),
        Some(ORIGIN),
        false,
    )
    .await
    .expect("upgrades");
    let Some(Ok(Message::Text(t))) = tokio::time::timeout(WAIT, ws.next()).await.unwrap() else {
        panic!("a text frame first")
    };
    let m: ServerMsg = serde_json::from_str(&t).unwrap();
    let ServerMsg::Unsupported {
        protocol,
        min_protocol,
        server: build,
    } = m
    else {
        panic!("{m:?}")
    };
    assert_eq!((protocol, min_protocol), (1, vesper_protocol::MIN_PROTOCOL));
    assert_eq!(build.version, env!("CARGO_PKG_VERSION"));
    let Some(Ok(Message::Close(Some(f)))) = tokio::time::timeout(WAIT, ws.next()).await.unwrap()
    else {
        panic!("then a close")
    };
    assert_eq!(u16::from(f.code), vesper_protocol::CLOSE_UNSUPPORTED);
}

#[tokio::test]
async fn a_protocol_that_is_not_a_number_is_400_and_needs_a_session_first() {
    let server = TestServer::new().await;
    let alice = server.account("alice", Role::Member).await;
    let r = connect_to(
        server.addr,
        "/ws?protocol=three",
        Some(&alice.cookie),
        Some(ORIGIN),
        false,
    )
    .await;
    assert_eq!(http_status(r), 400);
    // Without a session the protocol is never looked at.
    let r = connect_to(server.addr, "/ws?protocol=1", None, Some(ORIGIN), false).await;
    assert_eq!(http_status(r), 401);
}

// The soundboard (ADR 0018): a play goes to everyone in the call who has the feature, never to a 2.x app.

async fn a_clip(server: &TestServer, name: &str, by: &str) -> i64 {
    server
        .state
        .store
        .add_sound(
            vesper_store::NewSound {
                name,
                duration_ms: 1000,
                added_by: by,
                version: "0123456789abcdef",
                audio: b"OggS",
            },
            1,
        )
        .await
        .unwrap()
        .id
}

fn is_play(sound: i64, by: &str) -> impl Fn(&ServerMsg) -> bool + '_ {
    move |m| matches!(m, ServerMsg::SoundPlay { sound_id, user_id } if *sound_id == sound && user_id == by)
}

#[tokio::test]
async fn a_clip_plays_for_the_call_but_not_for_a_2x_app() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let carol = server.account("carol", Role::Member).await;
    let new = || Arc::new(FakeClient::new().expect("fake client"));
    let a = Conn::open_at(&server, &alice, V3_PATH, false, new()).await;
    let b = Conn::open_at(&server, &bob, V3_PATH, false, new()).await;
    // Carol is a 2.x app: no protocol in the URL.
    let c = Conn::open_at(&server, &carol, "/ws", false, new()).await;
    let (mut a, a_id, _) = a.join_as(room).await;
    let (mut b, _, _) = b.join_as(room).await;
    let (mut c, _, _) = c.join_as(room).await;
    let bruh = a_clip(&server, "bruh", &a_id).await;

    a.send(&ClientMsg::PlaySound { sound_id: bruh });
    a.until("alice's own play", is_play(bruh, &a_id)).await;
    b.until("alice's play", is_play(bruh, &a_id)).await;
    // Something carol gets after the play: had the play reached her, it would be before this.
    a.mute(true);
    c.until(
        "alice's mute",
        |m| matches!(m, ServerMsg::PeerState { user_id, muted: true, .. } if *user_id == a_id),
    )
    .await;
    let types = c.types.lock().unwrap().clone();
    assert!(!types.iter().any(|t| t.starts_with("sound")), "{types:?}");

    // Carol's own play is refused: her socket does not have the feature.
    c.send(&ClientMsg::PlaySound { sound_id: bruh });
    c.until("carol's refusal", |m| {
        matches!(
            m,
            ServerMsg::Error {
                code: ErrorCode::BadMessage,
                ..
            }
        )
    })
    .await;

    // A clip that is gone.
    a.send(&ClientMsg::PlaySound {
        sound_id: bruh + 100,
    });
    a.until("gone", |m| {
        matches!(m, ServerMsg::Error { code: ErrorCode::BadMessage, message } if message.contains("removed"))
    })
    .await;
}

#[tokio::test]
async fn plays_are_rate_limited_and_need_a_call() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let new = || Arc::new(FakeClient::new().expect("fake client"));
    let mut a = Conn::open_at(&server, &alice, V3_PATH, false, new()).await;
    let clip = a_clip(&server, "nice", &alice.user.user_id).await;

    a.send(&ClientMsg::PlaySound { sound_id: clip });
    a.until("join first", |m| {
        matches!(m, ServerMsg::Error { code: ErrorCode::BadMessage, message } if message.contains("join"))
    })
    .await;

    let (mut a, a_id, _) = a.join_as(room).await;
    // The play before the join was refused before the limit, so all three are left.
    for _ in 0..3 {
        a.send(&ClientMsg::PlaySound { sound_id: clip });
        a.until("a play", is_play(clip, &a_id)).await;
    }
    a.send(&ClientMsg::PlaySound { sound_id: clip });
    a.until("the limit", |m| {
        matches!(
            m,
            ServerMsg::Error {
                code: ErrorCode::RateLimited,
                ..
            }
        )
    })
    .await;
    server.state.limits.advance(Duration::from_secs(4));
    a.send(&ClientMsg::PlaySound { sound_id: clip });
    a.until("a play after the wait", is_play(clip, &a_id)).await;
}

#[tokio::test]
async fn a_force_muted_user_cannot_play_clips() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let new = || Arc::new(FakeClient::new().expect("fake client"));
    let a = Conn::open_at(&server, &alice, V3_PATH, false, new()).await;
    let (mut a, a_id, _) = a.join_as(room).await;
    let clip = a_clip(&server, "gg", &a_id).await;
    assert!(server.state.voice.force_mute(&a_id, true, None));
    a.send(&ClientMsg::PlaySound { sound_id: clip });
    a.until("refused", |m| {
        matches!(
            m,
            ServerMsg::Error {
                code: ErrorCode::Forbidden,
                ..
            }
        )
    })
    .await;
}

/// A share with sound between two clients that have it, beside an older app in the same call. The share is told as one with
/// sound; the watcher gets the sound, the older app the picture; a rejoin starts without a share.
#[tokio::test]
async fn a_share_with_sound_reaches_its_watchers_and_an_older_app_gets_the_picture() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let mut conns = vec![];
    for (name, path, client) in [
        ("alice", V3_PATH, FakeClient::with_share_sound()),
        ("bob", V3_PATH, FakeClient::with_share_sound()),
        ("carol", "/ws", FakeClient::with_video()),
    ] {
        let s = server.account(name, Role::Member).await;
        let client = Arc::new(client.expect("fake client"));
        let c = Conn::open_at(&server, &s, path, false, client).await;
        conns.push(c.join_as(room).await);
    }
    let (mut c, _, _) = conns.pop().unwrap();
    let (mut b, _, _) = conns.pop().unwrap();
    let (a, a_id, _) = conns.pop().unwrap();
    wait_until("media up", || {
        [&a, &b, &c].iter().all(|c| c.client.is_connected()) && b.client.remote_tracks() == 5
    })
    .await;
    let start = ClientMsg::ShareStart {
        fps: 30,
        bitrate_kbps: 2000,
        sound: true,
    };
    a.send(&start);
    let with_sound =
        |m: &ServerMsg| matches!(m, ServerMsg::PeerShare { share: Some(s), .. } if s.sound);
    for v in [&mut b, &mut c] {
        v.until("a share with sound", with_sound).await;
        v.send(&ClientMsg::Watch {
            user_id: a_id.clone(),
            on: true,
        });
    }
    a.client.send_video(300, 1000);
    a.client.send_share_sound(400, 320);
    wait_until("bob gets both", || {
        !b.client.received_video().is_empty() && b.client.received_share_sound().len() >= 20
    })
    .await;
    wait_until("carol gets the picture", || {
        !c.client.received_video().is_empty()
    })
    .await;
    assert!(c.client.received_share_sound().is_empty());
    assert!(c.client.received().is_empty(), "sound on a voice track");

    // Sound off, picture on: the same share, told again.
    a.send(&ClientMsg::ShareStart {
        fps: 30,
        bitrate_kbps: 2000,
        sound: false,
    });
    let without =
        |m: &ServerMsg| matches!(m, ServerMsg::PeerShare { share: Some(s), .. } if !s.sound);
    b.until("the share without sound", without).await;
    // A voice packet sent now arrives after whatever sound was still on its way.
    let after_voice = async |n: usize| {
        a.client.send_audio(n);
        wait_until("bob hears alice's voice", || {
            heard(&b.client, &a.client, 0) >= a.client.sent().len() && a.client.sent().len() >= n
        })
        .await;
        b.client.received_share_sound().len()
    };
    let got = after_voice(1).await;
    let sent = a.client.share_sound_sent();
    wait_until("alice sends on", || {
        a.client.share_sound_sent() >= sent + 10
    })
    .await;
    assert_eq!(after_voice(2).await, got);
}

/// A client whose offer has no m-line for sound cannot say it shares some: the viewers would get a volume for silence.
#[tokio::test]
async fn a_share_has_no_sound_without_the_m_line() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (a, _, _) = Conn::joined(&server, &alice, room).await;
    let (mut b, _, _) = Conn::joined(&server, &bob, room).await;
    a.send(&ClientMsg::ShareStart {
        fps: 30,
        bitrate_kbps: 2000,
        sound: true,
    });
    let m = b.until("PeerShare", is_share).await;
    assert_matches!(m, ServerMsg::PeerShare { share: Some(s), .. } if !s.sound);
}

/// Without the feature the offer with a second audio m-line is refused, as it was before share sound.
#[tokio::test]
async fn an_offer_with_share_sound_needs_the_feature() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    for path in ["/ws", "/ws?protocol=3&features=polls"] {
        let client = Arc::new(FakeClient::with_share_sound().expect("fake client"));
        let mut a = Conn::open_at(&server, &alice, path, false, client).await;
        a.join(room);
        a.expect_error(ErrorCode::BadMessage).await;
    }
    assert!(server.state.voice.peers(|_| true).is_empty());
}

// Vesper TV (ADR 0022): the call shares one TV, the server checks who holds the remote, and apps without the feature see
// nothing of it.

const TV_PATH: &str = "/ws?protocol=3&features=tv,tv_tabs";

/// The next state of the TV that `f` accepts.
async fn tv_until(c: &mut Conn, what: &str, f: impl Fn(&Option<Tv>) -> bool) -> Option<Tv> {
    let m = c
        .until(
            what,
            |m| matches!(m, ServerMsg::TvState { tv, .. } if f(tv)),
        )
        .await;
    let ServerMsg::TvState { tv, .. } = m else {
        unreachable!()
    };
    tv
}

/// The next error is `code`. Presence of people who joined meanwhile may come first.
async fn refused(c: &mut Conn, code: ErrorCode) {
    let m = c
        .until("a refusal", |m| matches!(m, ServerMsg::Error { .. }))
        .await;
    assert_matches!(m, ServerMsg::Error { code: got, .. } if got == code);
}

async fn in_call(server: &TestServer, s: &Session, path: &str, room: i64) -> (Conn, String) {
    let client = Arc::new(FakeClient::new().expect("fake client"));
    let c = Conn::open_at(server, s, path, false, client).await;
    let (c, id, _) = c.join_as(room).await;
    (c, id)
}

#[tokio::test]
async fn a_call_votes_and_only_the_holder_controls() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let carol = server.account("carol", Role::Member).await;
    let (mut a, a_id) = in_call(&server, &alice, TV_PATH, room).await;
    let (mut b, b_id) = in_call(&server, &bob, TV_PATH, room).await;
    let (mut c, _) = in_call(&server, &carol, "/ws?protocol=3&features=polls", room).await;
    let dave = server.account("dave", Role::Member).await;
    let _d = in_call(&server, &dave, "/ws?protocol=3", room).await;

    b.send(&ClientMsg::TvVote {
        item_id: 1,
        on: true,
    });
    refused(&mut b, ErrorCode::BadMessage).await; // off
    a.send(&ClientMsg::TvOn);
    let tv = tv_until(&mut b, "on", Option::is_some).await.unwrap();
    assert_eq!((tv.holder.as_deref(), tv.votes_needed), (Some(&*a_id), 2));

    let suggest = |kind| ClientMsg::TvSuggest {
        kind,
        target: "https://youtu.be/aqz-KE-bpKQ".into(),
        title: "Big Buck Bunny".into(),
    };
    b.send(&suggest(TvKind::Youtube));
    refused(&mut b, ErrorCode::BadMessage).await; // switched off here
    b.send(&suggest(TvKind::Countdown));
    let tv = tv_until(&mut a, "suggested", |t| {
        t.as_ref().is_some_and(|t| !t.queue.is_empty())
    })
    .await
    .unwrap();
    assert!(tv.now.is_none(), "one vote of the two people who can vote");
    a.send(&ClientMsg::TvVote {
        item_id: tv.queue[0].id,
        on: true,
    });
    let opened = |t: &Option<Tv>| t.as_ref().is_some_and(|t| t.now.is_some());
    let tv = tv_until(&mut b, "opened", opened).await.unwrap();
    assert_eq!(tv.now.unwrap().title, "Big Buck Bunny");
    assert!(!tv.clock.playing, "a card waits for the holder");

    // Bob does not hold the remote: refused, and the call hears nothing of it.
    let skip = |ms| ClientMsg::TvSet {
        playing: true,
        position_ms: ms,
    };
    b.send(&skip(500_000));
    refused(&mut b, ErrorCode::Forbidden).await;
    a.send(&skip(60_000));
    let at = |t: &Option<Tv>| t.as_ref().is_some_and(|t| t.clock.position_ms >= 60_000);
    let tv = tv_until(&mut b, "alice's skip", at).await.unwrap();
    assert!(tv.clock.position_ms < 120_000, "{:?}", tv.clock);

    // Passed to bob: his skip works, alice's does not.
    a.send(&ClientMsg::TvPass {
        user_id: b_id.clone(),
    });
    let bobs = |t: &Option<Tv>| t.as_ref().is_some_and(|t| t.holder.as_ref() == Some(&b_id));
    tv_until(&mut a, "bob holds it", bobs).await;
    a.send(&skip(1));
    refused(&mut a, ErrorCode::Forbidden).await;
    b.send(&skip(500_000));
    let at = |t: &Option<Tv>| t.as_ref().is_some_and(|t| t.clock.position_ms >= 500_000);
    tv_until(&mut a, "bob's skip", at).await;

    // Carol's app does not have the feature: nothing reached her, and she cannot use it.
    c.send(&ClientMsg::TvTake);
    refused(&mut c, ErrorCode::BadMessage).await;
    let types = c.types.lock().unwrap().clone();
    assert!(!types.iter().any(|t| t.starts_with("tv")), "{types:?}");
}

#[tokio::test]
async fn the_tv_follows_who_is_in_the_call() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (mut a, _) = in_call(&server, &alice, TV_PATH, room).await;
    a.send(&ClientMsg::TvOn);
    tv_until(&mut a, "on", Option::is_some).await;
    // Someone who joins later sees it.
    let (mut b, b_id) = in_call(&server, &bob, TV_PATH, room).await;
    tv_until(&mut b, "the TV at the join", Option::is_some).await;
    // The holder leaves: the remote is free, and bob takes it.
    a.send(&ClientMsg::Leave);
    let free = |t: &Option<Tv>| t.as_ref().is_some_and(|t| t.holder.is_none());
    tv_until(&mut b, "a free remote", free).await;
    b.send(&ClientMsg::TvTake);
    let bobs = |t: &Option<Tv>| t.as_ref().is_some_and(|t| t.holder.as_ref() == Some(&b_id));
    tv_until(&mut b, "bob's remote", bobs).await;
    // The call empties: the next one starts with the TV off.
    b.send(&ClientMsg::Leave);
    b.until("bob left", |m| matches!(m, ServerMsg::PeerLeft { .. }))
        .await;
    let (mut b, _) = in_call(&server, &bob, TV_PATH, room).await;
    b.send(&ClientMsg::TvClose);
    let off = b
        .until("off", |m| matches!(m, ServerMsg::Error { .. }))
        .await;
    assert_matches!(off, ServerMsg::Error { message, .. } if message == "The TV is off.");
}

#[tokio::test]
async fn a_moderator_turns_a_held_tv_off() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let mo = server.account("mo", Role::Moderator).await;
    let (mut a, _) = in_call(&server, &alice, TV_PATH, room).await;
    let (mut b, _) = in_call(&server, &bob, TV_PATH, room).await;
    let (m, _) = in_call(&server, &mo, TV_PATH, room).await;
    a.send(&ClientMsg::TvOn);
    tv_until(&mut a, "on", Option::is_some).await;
    b.send(&ClientMsg::TvOff);
    refused(&mut b, ErrorCode::Forbidden).await;
    m.send(&ClientMsg::TvOff);
    tv_until(&mut a, "off", Option::is_none).await;
}

#[tokio::test]
async fn suggestions_are_rate_limited() {
    let server = TestServer::new().await;
    server.state.limits.freeze();
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (mut a, _) = in_call(&server, &alice, TV_PATH, room).await;
    let _b = in_call(&server, &bob, TV_PATH, room).await;
    a.send(&ClientMsg::TvOn);
    let card = |i: usize| ClientMsg::TvSuggest {
        kind: TvKind::Countdown,
        target: String::new(),
        title: format!("film {i}"),
    };
    for i in 1..=5 {
        a.send(&card(i));
        let n = |t: &Option<Tv>| t.as_ref().is_some_and(|t| t.queue.len() == i);
        tv_until(&mut a, "a suggestion", n).await;
    }
    a.send(&card(6));
    refused(&mut a, ErrorCode::RateLimited).await;
}

/// Stands in for YouTube's Data API: knows one video, and says nothing at all when asked for `silence-000`.
async fn youtube_stub() -> std::net::SocketAddr {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move {
                let mut got = Vec::new();
                while !got.ends_with(b"\r\n\r\n") {
                    got.push(s.read_u8().await.unwrap());
                }
                let got = String::from_utf8(got).unwrap();
                if got.contains("id=silence-000") {
                    std::future::pending::<()>().await;
                }
                let items = if got.contains("id=aqz-KE-bpKQ") {
                    r#"{"id":"aqz-KE-bpKQ","snippet":{"title":"Big Buck Bunny","liveBroadcastContent":"none"},"status":{"embeddable":true,"madeForKids":false},"contentDetails":{}}"#
                } else {
                    ""
                };
                let body = format!(r#"{{"items":[{items}]}}"#);
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
                s.write_all((head + &body).as_bytes()).await.unwrap();
            });
        }
    });
    addr
}

#[tokio::test]
async fn a_youtube_video_is_looked_up_before_it_is_suggested() {
    let stub = youtube_stub().await;
    let server = TestServer::with(
        |c| {
            c.youtube_key = vesper_server::youtube::Key::new("test-key-1");
            c.youtube_stub = Some(stub);
        },
        spawn_sfu(),
    )
    .await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let (mut a, _) = in_call(&server, &alice, TV_PATH, room).await;
    a.send(&ClientMsg::TvOn);
    let tv = tv_until(&mut a, "on", Option::is_some).await.unwrap();
    assert!(tv.youtube);
    let video = |target: &str| ClientMsg::TvSuggest {
        kind: TvKind::Youtube,
        target: target.into(),
        title: " ".into(),
    };
    a.send(&video("https://youtu.be/not-there-0"));
    refused(&mut a, ErrorCode::BadMessage).await;
    a.send(&video("https://example.com/"));
    refused(&mut a, ErrorCode::BadMessage).await;
    // YouTube says nothing: the rest of the socket goes on meanwhile, here with the next suggestion.
    let t = std::time::Instant::now();
    a.send(&video("silence-000"));
    a.send(&video("https://youtu.be/aqz-KE-bpKQ"));
    let opened = |t: &Option<Tv>| t.as_ref().is_some_and(|t| t.now.is_some());
    let on = tv_until(&mut a, "opened", opened).await.unwrap();
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    let on = (on.now.unwrap(), on.clock);
    assert_eq!(
        (&*on.0.target, &*on.0.title),
        ("aqz-KE-bpKQ", "Big Buck Bunny")
    );
    assert!(on.1.playing && on.1.count_in_ms > 0, "{:?}", on.1);
    refused(&mut a, ErrorCode::BadMessage).await; // the silent one gave up
}

// The TV's own machine on `/ws/tv` (ADR 0023): its token opens nothing else, it hears nothing of the call, and only the
// person with the remote reaches it.

const TV_TOKEN: &str = "abababababababababababababababababababababababababababababababab";

async fn tv_server() -> TestServer {
    let hash = vesper_server::auth::hash_token(TV_TOKEN);
    TestServer::with(|c| c.tv_token_sha256 = hash, spawn_sfu()).await
}

async fn tv_socket(
    server: &TestServer,
    token: Option<&str>,
    path: &str,
) -> Result<Ws, tokio_tungstenite::tungstenite::Error> {
    let mut req = format!("ws://{}{path}", server.addr)
        .into_client_request()
        .unwrap();
    req.headers_mut().insert("origin", ORIGIN.parse().unwrap());
    if let Some(t) = token {
        let v = format!("Bearer {t}").parse().unwrap();
        req.headers_mut().insert("authorization", v);
    }
    let tcp = tokio::net::TcpStream::connect(server.addr).await.unwrap();
    let (ws, _) = tokio_tungstenite::client_async(req, MaybeTlsStream::Plain(tcp)).await?;
    Ok(ws)
}

/// The TV's machine, played by a fake client that shares a picture and sound and has no voice.
struct Machine {
    ws: Ws,
    client: FakeClient,
}

impl Machine {
    async fn connect(server: &TestServer, files: &[&str]) -> Machine {
        let mut m = Machine {
            ws: tv_socket(server, Some(TV_TOKEN), "/ws/tv").await.unwrap(),
            client: FakeClient::with_share_sound_and_no_voice().unwrap(),
        };
        let files = files.iter().map(|f| f.to_string()).collect();
        m.send(&FromTv::Ready { files, tabs: 3 }).await;
        m
    }

    async fn send(&mut self, m: &FromTv) {
        let text = serde_json::to_string(m).unwrap();
        self.ws.send(Message::text(text)).await.unwrap();
    }

    /// The next message, or `None` once the server closed the socket.
    async fn next(&mut self) -> Option<ToTv> {
        loop {
            let m = tokio::time::timeout(Duration::from_secs(10), self.ws.next())
                .await
                .expect("a message for the TV's machine");
            match m {
                Some(Ok(Message::Text(t))) => return Some(serde_json::from_str(&t).unwrap()),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                _ => return None,
            }
        }
    }

    /// Joins the call and starts its share.
    async fn play(&mut self) {
        let offer = self.client.offer().to_string();
        self.send(&FromTv::Join { offer }).await;
        let Some(ToTv::Answer { sdp }) = self.next().await else {
            panic!("no answer to the TV's offer");
        };
        self.client.accept_answer(&sdp).unwrap();
        wait_until("the TV's media", || self.client.is_connected()).await;
        let share = FromTv::Share {
            fps: 30,
            bitrate_kbps: 2000,
        };
        self.send(&share).await;
    }
}

/// Alice turns the TV on and opens example.com with bob's vote; the machine has got the order to show it.
async fn website_on(a: &mut Conn, b: &mut Conn, m: &mut Machine) {
    a.send(&ClientMsg::TvOn);
    tv_until(b, "the TV with a browser", |t| {
        t.as_ref().is_some_and(|t| t.browser)
    })
    .await;
    for c in [&*a, &*b] {
        c.send(&ClientMsg::TvSuggest {
            kind: TvKind::Web,
            target: "example.com".into(),
            title: String::new(),
        });
    }
    let open = ToTv::Open {
        kind: TvKind::Web,
        target: "https://example.com".into(),
        page: Some(1),
    };
    assert_eq!(m.next().await, Some(open));
}

#[tokio::test]
async fn the_tvs_machine_shows_what_won_and_obeys_only_the_holder() {
    let server = tv_server().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let mut m = Machine::connect(&server, &["bunny.webm"]).await;
    let video = || Arc::new(FakeClient::with_video().unwrap());
    let (mut a, _, _) = Conn::open_at(&server, &alice, TV_PATH, false, video())
        .await
        .join_as(room)
        .await;
    let (mut b, b_id, _) = Conn::open_at(&server, &bob, TV_PATH, false, video())
        .await
        .join_as(room)
        .await;
    website_on(&mut a, &mut b, &mut m).await;
    m.play().await;

    // It is in the call under its own name, and the TV says which participant it is.
    let tv = tv_until(&mut b, "the screen", |t| {
        t.as_ref().is_some_and(|t| t.screen.is_some())
    })
    .await
    .unwrap();
    let screen = tv.screen.unwrap();
    assert_eq!(tv.votes_needed, 2, "the TV itself has no vote");
    b.until(
        "the TV's share",
        |m| matches!(m, ServerMsg::PeerShare { user_id, share: Some(_) } if *user_id == screen),
    )
    .await;
    let peers = server.state.voice.peers(|_| true);
    let peer = peers.iter().find(|p| p.user_id == screen).unwrap();
    assert_eq!(peer.name, "Vesper TV");
    b.send(&ClientMsg::Watch {
        user_id: screen.clone(),
        on: true,
    });
    assert_eq!(m.next().await, Some(ToTv::Watchers { count: 0 }));
    assert_eq!(m.next().await, Some(ToTv::Watchers { count: 1 }));
    wait_until("bob sees the TV", || {
        m.client.send_video(1, 200);
        !b.client.received_video().is_empty()
    })
    .await;
    assert_eq!(m.client.remote_tracks(), 0, "it is offered nobody's voice");

    // Bob has no remote: his input does not reach the machine, alice's does. No error answers dropped input, so a refused
    // message after it says it was read.
    let pass = || ClientMsg::TvPass {
        user_id: b_id.clone(),
    };
    let key = |k: &str| TvInput::Key {
        key: k.into(),
        down: true,
    };
    b.send(&ClientMsg::TvInput { input: key("b") });
    b.send(&pass());
    refused(&mut b, ErrorCode::Forbidden).await;
    a.send(&ClientMsg::TvInput {
        input: TvInput::Move { x: 2., y: 0. },
    });
    a.send(&ClientMsg::TvInput { input: key("a") });
    assert_eq!(m.next().await, Some(ToTv::Input { input: key("a") }));

    // Passed on: keys alice still holds are let go, then only bob reaches it.
    a.send(&pass());
    assert_eq!(m.next().await, Some(ToTv::Release));
    a.send(&ClientMsg::TvInput { input: key("a") });
    a.send(&pass());
    refused(&mut a, ErrorCode::Forbidden).await;
    b.send(&ClientMsg::TvInput { input: key("b") });
    assert_eq!(m.next().await, Some(ToTv::Input { input: key("b") }));

    // The call empties: the machine is told to stop, and nobody is left in the room.
    a.send(&ClientMsg::Leave);
    b.send(&ClientMsg::Leave);
    while m.next().await.expect("Close, not the end of the socket") != ToTv::Close {}
    wait_until("an empty call", || {
        server.state.voice.peers(|_| true).is_empty()
    })
    .await;
}

/// The holder steers the browser that runs; the others' addresses are suggestions. Nothing the machine says of an earlier browser
/// is shown.
#[tokio::test]
async fn the_holder_steers_the_tvs_tabs() {
    let server = tv_server().await;
    let (mut a, mut b, mut m, a_id, _) = tv_call(&server).await;
    let tab = |id, url: &str, active| TvTab {
        id,
        title: format!("Page {id}"),
        url: url.into(),
        active,
    };
    let two = vec![
        tab(1, "https://example.com/", false),
        tab(2, "https://example.org/", true),
    ];
    let tabs = |page, tabs: &[TvTab]| FromTv::Tabs {
        page,
        tabs: tabs.to_vec(),
    };
    m.send(&tabs(0, &[tab(9, "https://old.example/", true)]))
        .await;
    m.send(&tabs(1, &two)).await;
    let tv = tv_until(&mut b, "the tabs", |t| {
        let tabs = t.as_ref().and_then(|t| t.tabs.as_ref());
        assert!(tabs.is_none_or(|t| t.iter().all(|t| t.id != 9)));
        tabs.is_some_and(|t| t.len() == 2)
    })
    .await
    .unwrap();
    assert_eq!((tv.tabs_max, tv.now.unwrap().title.as_str()), (3, "Page 2"));

    // Bob has no remote.
    let show = ClientMsg::TvTab {
        tab: 1,
        to: TvTabTo::Show,
    };
    b.send(&show);
    refused(&mut b, ErrorCode::Forbidden).await;
    let go = |text: &str| ClientMsg::TvGo {
        text: text.into(),
        new_tab: true,
    };
    b.send(&go("example.net"));
    let tv = tv_until(&mut a, "bob's suggestion", |t| {
        t.as_ref().is_some_and(|t| !t.queue.is_empty())
    })
    .await
    .unwrap();
    assert_eq!(tv.queue[0].target, "https://example.net");
    a.send(&go("file:///etc/passwd"));
    refused(&mut a, ErrorCode::BadMessage).await;
    a.send(&show);
    a.send(&go("two words"));
    let next = async |m: &mut Machine| loop {
        match m.next().await {
            Some(ToTv::Watchers { .. }) => {}
            o => break o.unwrap(),
        }
    };
    let shown = ToTv::Tab {
        tab: 1,
        to: TvTabTo::Show,
    };
    assert_eq!(next(&mut m).await, shown, "nothing of bob's before it");
    let ToTv::Go {
        target, new_tab, ..
    } = next(&mut m).await
    else {
        panic!("the holder's words go to the browser that runs");
    };
    assert!(target.ends_with("two%20words") && new_tab);

    // Closing the last tab closes the browser.
    m.send(&tabs(1, &two[..1])).await;
    tv_until(&mut a, "one tab", |t| {
        let tabs = t.as_ref().and_then(|t| t.tabs.as_ref());
        tabs.is_some_and(|t| t.len() == 1)
    })
    .await;
    a.send(&ClientMsg::TvTab {
        tab: 1,
        to: TvTabTo::Close,
    });
    assert_eq!(next(&mut m).await, ToTv::Close);
    assert!(server.state.voice.holds_remote(&a_id));
}

/// 3.3.0's machine says nothing of tabs, and a 3.3.0 app has no `tv_tabs`.
#[tokio::test]
async fn a_tv_and_an_app_from_before_tabs_go_on() {
    let server = tv_server().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (mut a, _) = in_call(&server, &alice, TV_PATH, room).await;
    let old = "/ws?protocol=3&features=custom_emoji,polls,soundboard,share_sound,tv";
    let (mut b, _) = in_call(&server, &bob, old, room).await;
    let mut m = Machine {
        ws: tv_socket(&server, Some(TV_TOKEN), "/ws/tv").await.unwrap(),
        client: FakeClient::with_share_sound_and_no_voice().unwrap(),
    };
    let ready = r#"{"type":"ready","files":["bunny.webm"]}"#;
    m.ws.send(Message::text(ready)).await.unwrap();
    website_on(&mut a, &mut b, &mut m).await;
    let tv = tv_until(&mut b, "a page on", |t| {
        t.as_ref().is_some_and(|t| t.now.is_some())
    })
    .await
    .unwrap();
    assert_eq!((tv.tabs, tv.tabs_max), (None, 0));
    let go = ClientMsg::TvGo {
        text: "bunny.webm".into(),
        new_tab: true,
    };
    b.send(&go);
    refused(&mut b, ErrorCode::BadMessage).await;
    a.send(&go);
    let next = ToTv::Open {
        kind: TvKind::File,
        target: "bunny.webm".into(),
        page: Some(2),
    };
    assert_eq!(m.next().await, Some(next), "the page is replaced");
}

#[tokio::test]
async fn the_tvs_token_opens_only_its_own_socket() {
    let server = tv_server().await;
    let status = async |token, path| http_status(tv_socket(&server, token, path).await);
    assert_eq!(status(None, "/ws/tv").await, 401);
    let wrong = "cd".repeat(32);
    assert_eq!(status(Some(&wrong), "/ws/tv").await, 401);
    assert_eq!(status(Some(TV_TOKEN), "/ws").await, 401, "not an account");
    let alice = server.account("alice", Role::Owner).await;
    let as_alice = connect_to(
        server.addr,
        "/ws/tv",
        Some(&alice.cookie),
        Some(ORIGIN),
        false,
    );
    assert_eq!(http_status(as_alice.await), 401, "not even the owner");
    let without = TestServer::new().await;
    let closed = tv_socket(&without, Some(TV_TOKEN), "/ws/tv").await;
    assert_eq!(http_status(closed), 404, "a server with no TV");

    // A client's message ends its socket. Joining with nothing on is refused.
    let mut m = Machine::connect(&server, &[]).await;
    let typed = serde_json::to_string(&ClientMsg::Typing { room_id: 1 }).unwrap();
    m.ws.send(Message::text(typed)).await.unwrap();
    assert_eq!(m.next().await, None);
    let mut m = Machine::connect(&server, &[]).await;
    let offer = m.client.offer().to_string();
    m.send(&FromTv::Join { offer }).await;
    m.send(&FromTv::Ready {
        files: vec![],
        tabs: 0,
    })
    .await; // a second one is not expected: the end of the socket
    assert_eq!(m.next().await, None);
    assert!(server.state.voice.peers(|_| true).is_empty());
}

#[tokio::test]
async fn a_tv_whose_machine_goes_away_shows_nothing() {
    let server = tv_server().await;
    let room = general(&server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (mut a, _) = in_call(&server, &alice, TV_PATH, room).await;
    let (mut b, _) = in_call(&server, &bob, TV_PATH, room).await;
    let mut m = Machine::connect(&server, &[]).await;
    website_on(&mut a, &mut b, &mut m).await;
    m.play().await;
    tv_until(&mut a, "the screen", |t| {
        t.as_ref().is_some_and(|t| t.screen.is_some())
    })
    .await;
    drop(m);
    let off = |t: &Option<Tv>| t.as_ref().is_some_and(|t| t.now.is_none() && !t.browser);
    tv_until(&mut a, "nothing on", off).await;
    assert_eq!(server.state.voice.peers(|_| true).len(), 2);
}

/// Alice and bob in a call with the TV's machine on screen.
async fn tv_call(server: &TestServer) -> (Conn, Conn, Machine, String, Session) {
    let room = general(server).await;
    let alice = server.account("alice", Role::Member).await;
    let bob = server.account("bob", Role::Member).await;
    let (mut a, a_id) = in_call(server, &alice, TV_PATH, room).await;
    let (mut b, _) = in_call(server, &bob, TV_PATH, room).await;
    let mut m = Machine::connect(server, &[]).await;
    website_on(&mut a, &mut b, &mut m).await;
    m.play().await;
    tv_until(&mut a, "the screen", |t| {
        t.as_ref().is_some_and(|t| t.screen.is_some())
    })
    .await;
    (a, b, m, a_id, alice)
}

async fn until_closed(m: &mut Machine) {
    while m.next().await.is_some() {}
}

/// A machine that does not keep up loses its socket and its place in the call, so people can start again.
#[tokio::test]
async fn a_tv_that_falls_behind_leaves_the_call() {
    let server = tv_server().await;
    let (mut a, _b, mut m, a_id, _) = tv_call(&server).await;
    // Straight into the call's state and without a pause, so the socket's task sends nothing in between. Sessions are counted
    // from 1, and only alice's own does something.
    for session in (1..20).cycle().take(20 * 400) {
        let input = TvInput::Move { x: 0.5, y: 0.5 };
        server.state.voice.tv_input(&a_id, session, input);
    }
    until_closed(&mut m).await;
    let off = |t: &Option<Tv>| t.as_ref().is_some_and(|t| t.now.is_none() && !t.browser);
    tv_until(&mut a, "nothing on", off).await;
    assert_eq!(
        server.state.voice.peers(|_| true).len(),
        2,
        "it stays in the call"
    );
    // A new connection works as the first did.
    let mut m = Machine::connect(&server, &[]).await;
    tv_until(&mut a, "the browser is back", |t| {
        t.as_ref().is_some_and(|t| t.browser)
    })
    .await;
    // And a newer one ends that.
    let _newer = Machine::connect(&server, &[]).await;
    until_closed(&mut m).await;
}

/// Someone in the machine cannot use its socket to flood the people in the call, also not by connecting again and again.
#[tokio::test]
async fn a_tv_that_says_too_much_is_disconnected() {
    let server = tv_server().await;
    server.state.limits.freeze();
    let (mut a, b, mut m, ..) = tv_call(&server).await;
    let share = serde_json::to_string(&FromTv::Share {
        fps: 30,
        bitrate_kbps: 2000,
    })
    .unwrap();
    for _ in 0..500 {
        if m.ws.send(Message::text(share.clone())).await.is_err() {
            break;
        }
    }
    until_closed(&mut m).await;
    let off = |t: &Option<Tv>| t.as_ref().is_some_and(|t| t.now.is_none() && !t.browser);
    tv_until(&mut a, "nothing on", off).await;
    let heard = |c: &Conn| {
        c.types
            .lock()
            .unwrap()
            .iter()
            .filter(|t| *t == "peer_share")
            .count()
    };
    assert!(
        heard(&a) < 30 && heard(&b) < 30,
        "{} {}",
        heard(&a),
        heard(&b)
    );
    let again = tv_socket(&server, Some(TV_TOKEN), "/ws/tv").await;
    assert_eq!(http_status(again), 429);
    server.state.limits.advance(Duration::from_secs(5));
    Machine::connect(&server, &[]).await;
}

/// The room list changes for many reasons, a new DM too. The TV is no account, and stays.
#[tokio::test]
async fn a_new_dm_leaves_the_tv_in_the_call() {
    let server = tv_server().await;
    let (_a, _b, _m, _, alice) = tv_call(&server).await;
    let carol = server.account("carol", Role::Member).await;
    let before = server.state.voice.peers(|_| true).len();
    let body = json!({ "user_id": carol.user.user_id });
    let (status, ..) = server.call(post("/api/dms", body, &alice)).await;
    assert!(status.is_success(), "{status}");
    assert_eq!((before, server.state.voice.peers(|_| true).len()), (3, 3));
}

/// What a test's game machine signs in with.
const GAME_TOKEN: &str = "5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e";
const GAME_PATH: &str = "/ws?protocol=3&features=share_sound,game";

async fn game_server() -> TestServer {
    let hash = vesper_server::auth::hash_token(GAME_TOKEN);
    let sfu = Sfu::spawn(SfuConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        game: true,
        ..Default::default()
    });
    TestServer::with(|c| c.game_token_sha256 = hash, sfu.unwrap()).await
}

/// The machine a game runs on, played by a fake client.
struct GameMachine {
    ws: Ws,
    client: FakeClient,
}

impl GameMachine {
    async fn connect(server: &TestServer) -> GameMachine {
        let ws = tv_socket(server, Some(GAME_TOKEN), "/ws/game").await;
        let mut m = GameMachine {
            ws: ws.unwrap(),
            client: FakeClient::game().unwrap(),
        };
        m.send(&FromGame::Ready).await;
        // The server answers a ping once it has read what came before it.
        m.ws.send(Message::Ping(Default::default())).await.unwrap();
        let pong = async { while !matches!(m.ws.next().await, Some(Ok(Message::Pong(_)))) {} };
        tokio::time::timeout(WAIT, pong).await.expect("a pong");
        m
    }

    async fn send(&mut self, m: &FromGame) {
        let text = serde_json::to_string(m).unwrap();
        self.ws.send(Message::text(text)).await.unwrap();
    }

    /// The next message, or `None` once the server closed the socket.
    async fn next(&mut self) -> Option<ToGame> {
        loop {
            let m = tokio::time::timeout(WAIT, self.ws.next())
                .await
                .expect("a message for the game's machine");
            match m {
                Some(Ok(Message::Text(t))) => return Some(serde_json::from_str(&t).unwrap()),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                _ => return None,
            }
        }
    }

    /// Joins the call that asked for it and shows its picture at `bitrate_kbps`.
    async fn play(&mut self, bitrate_kbps: u32) {
        assert_eq!(self.next().await, Some(ToGame::Open));
        self.client = FakeClient::game().unwrap();
        let offer = self.client.offer().to_string();
        self.send(&FromGame::Join { offer }).await;
        let Some(ToGame::Answer { sdp }) = self.next().await else {
            panic!("no answer to the game's offer");
        };
        self.client.accept_answer(&sdp).unwrap();
        wait_until("the game's pad channel", || self.client.channel_open()).await;
        self.send(&FromGame::Share {
            fps: 60,
            bitrate_kbps,
        })
        .await;
    }

    /// Waits for the order to leave.
    async fn closed(&mut self) {
        while self.next().await.expect("the order to leave") != ToGame::Close {}
    }

    /// The buttons of each pad message that came, `None` for "let go of everything". That comes whenever the pad changes
    /// hands, so also before anyone played and twice in a row: those are left out.
    fn buttons(&self) -> Vec<Option<u16>> {
        let one = |m: &Vec<u8>| (m.len() == 12).then(|| u16::from_le_bytes([m[0], m[1]]));
        let mut all: Vec<_> = self.client.messages().iter().map(one).collect();
        all.dedup_by(|b, a| a.is_none() && b.is_none());
        if all.first() == Some(&None) {
            all.remove(0);
        }
        all
    }
}

async fn game_until(c: &mut Conn, what: &str, f: impl Fn(&Option<Game>) -> bool) -> Option<Game> {
    let is = |m: &ServerMsg| matches!(m, ServerMsg::GameState { game, .. } if f(game));
    let ServerMsg::GameState { game, .. } = c.until(what, is).await else {
        unreachable!()
    };
    game
}

fn shown(g: &Option<Game>) -> bool {
    g.as_ref().is_some_and(|g| g.screen.is_some())
}

fn played_by(id: &str) -> impl Fn(&Option<Game>) -> bool {
    move |g| g.as_ref().is_some_and(|g| g.player.as_deref() == Some(id))
}

fn free_pad(g: &Option<Game>) -> bool {
    g.as_ref().is_some_and(|g| g.player.is_none())
}

fn give(id: &str) -> ClientMsg {
    ClientMsg::GamePad {
        user_id: Some(id.into()),
    }
}

const TAKE_BACK: ClientMsg = ClientMsg::GamePad { user_id: None };

/// Someone in the call with an app that sends a gamepad.
async fn with_pad(server: &TestServer, s: &Session, room: i64) -> (Conn, String) {
    let client = Arc::new(FakeClient::with_pad().unwrap());
    let c = Conn::open_at(server, s, GAME_PATH, false, client).await;
    let (c, id, _) = c.join_as(room).await;
    wait_until("the pad channel", || c.client.channel_open()).await;
    (c, id)
}

fn pad_message(seq: u32, buttons: u16) -> [u8; 16] {
    let mut m = [0; 16];
    m[..4].copy_from_slice(&seq.to_le_bytes());
    m[4..6].copy_from_slice(&buttons.to_le_bytes());
    m
}

fn press(c: &Conn, seq: u32, buttons: u16) -> bool {
    c.client.send_message(&pad_message(seq, buttons))
}

/// Mo, a moderator, and bob in a call with a game on screen that mo brought in.
async fn game_call(server: &TestServer) -> (Conn, String, Conn, String, GameMachine) {
    let mo = server.account("mo", Role::Moderator).await;
    let bob = server.account("bob", Role::Member).await;
    game_call_of(server, &mo, &bob).await
}

async fn game_call_of(
    server: &TestServer,
    mo: &Session,
    bob: &Session,
) -> (Conn, String, Conn, String, GameMachine) {
    let room = general(server).await;
    let (mut a, a_id) = with_pad(server, mo, room).await;
    let (b, b_id) = with_pad(server, bob, room).await;
    let mut m = GameMachine::connect(server).await;
    a.send(&ClientMsg::GameOn);
    m.play(20_000).await;
    game_until(&mut a, "the picture", shown).await;
    (a, a_id, b, b_id, m)
}

#[tokio::test]
async fn a_moderator_brings_a_game_in_and_one_person_plays() {
    let server = game_server().await;
    let (mut mo, mo_id, mut bob, bob_id, m) = game_call(&server).await;
    let room = general(&server).await;
    let game = game_until(&mut bob, "the picture", shown).await.unwrap();
    assert_eq!((&game.host, &game.player), (&mo_id, &None));
    let mut both = [mo_id.clone(), bob_id.clone()];
    both.sort();
    assert_eq!(game.able, both);
    let peers = server.state.voice.peers(|_| true);
    let screen = game.screen.unwrap();
    let peer = peers.iter().find(|p| p.user_id == screen).unwrap();
    assert_eq!(peer.name, "Game");

    // Bob is no moderator: he can neither take the pad nor turn the game off, and what his pad says goes nowhere.
    for ask in [give(&bob_id), TAKE_BACK, ClientMsg::GameOff] {
        bob.send(&ask);
        refused(&mut bob, ErrorCode::Forbidden).await;
    }
    assert!(press(&bob, 1, 1));
    // Carol's app has no pad, so she cannot get it, and it hears nothing about the game.
    let carol = server.account("carol", Role::Member).await;
    let (carol, carol_id) = in_call(&server, &carol, TV_PATH, room).await;
    mo.send(&give(&carol_id));
    refused(&mut mo, ErrorCode::BadMessage).await;

    mo.send(&give(&bob_id));
    game_until(&mut bob, "the pad", played_by(&bob_id)).await;
    assert!(press(&bob, 2, 0x0001 | 0x0400), "A and Guide");
    assert!(press(&mo, 1, 0x0002), "mo does not play now");
    let came = |n: usize| {
        let m = &m;
        async move { wait_until("pad messages", || m.buttons().len() >= n).await }
    };
    came(1).await;
    // Taken back in the middle of the press: the game lets go, and nothing of bob's comes after that.
    mo.send(&TAKE_BACK);
    game_until(&mut bob, "the pad is back", free_pad).await;
    came(2).await;
    assert!(press(&bob, 3, 1));
    // The pad's way to the relay is not the socket's. When mo hears bob, whose second packet goes 20 ms later, it is there.
    let from = bob.client.sent().len();
    bob.client.send_audio(2);
    wait_until("mo hears bob", || heard(&mo.client, &bob.client, from) == 2).await;
    // Bob gives it back himself.
    mo.send(&give(&bob_id));
    game_until(&mut bob, "the pad", played_by(&bob_id)).await;
    assert!(press(&bob, 4, 0x1000));
    came(3).await;
    bob.send(&TAKE_BACK);
    game_until(&mut mo, "bob is done", free_pad).await;
    came(4).await;
    assert_eq!(m.buttons(), [Some(1), None, Some(0x1000), None]);

    let types = carol.types.lock().unwrap().clone();
    assert!(!types.iter().any(|t| t.starts_with("game")), "{types:?}");
}

#[tokio::test]
async fn leaving_lets_go_of_the_pad_and_the_game_goes_with_its_host() {
    let server = game_server().await;
    let (mut mo, _, mut bob, bob_id, mut m) = game_call(&server).await;
    mo.send(&give(&bob_id));
    game_until(&mut bob, "the pad", played_by(&bob_id)).await;
    assert!(press(&bob, 1, 1));
    wait_until("the press", || m.buttons() == [Some(1)]).await;
    bob.send(&ClientMsg::Leave);
    game_until(&mut mo, "bob left", |g| {
        free_pad(g) && g.as_ref().is_some_and(|g| g.able.len() == 1)
    })
    .await;
    wait_until("nothing is held", || m.buttons() == [Some(1), None]).await;

    // Bob is back. The host leaves in the middle of his press.
    let user = server.state.store.user(&bob_id).await.unwrap();
    let bob = server.session(&user).await;
    let (mut bob, _) = with_pad(&server, &bob, general(&server).await).await;
    game_until(&mut bob, "the game at the join", shown).await;
    mo.send(&give(&bob_id));
    game_until(&mut bob, "the pad", played_by(&bob_id)).await;
    assert!(press(&bob, 1, 2));
    wait_until("the press", || m.buttons().len() == 3).await;
    mo.send(&ClientMsg::Leave);
    game_until(&mut bob, "no game", Option::is_none).await;
    // The order to leave is also the order to let go: its media may be gone before the relay's word for that arrives.
    m.closed().await;
    wait_until("the machine is out", || {
        server.state.voice.peers(|_| true).len() == 1
    })
    .await;
}

#[tokio::test]
async fn a_game_whose_machine_goes_away_is_gone() {
    let server = game_server().await;
    let (mut mo, _, _bob, _, m) = game_call(&server).await;
    drop(m);
    game_until(&mut mo, "no game", Option::is_none).await;
    assert_eq!(server.state.voice.peers(|_| true).len(), 2);
    mo.send(&ClientMsg::GameOn);
    refused(&mut mo, ErrorCode::BadMessage).await;

    // A machine that wants more than the call has room for is told no, and so is the person who brought it in.
    let mut m = GameMachine::connect(&server).await;
    mo.send(&ClientMsg::GameOn);
    m.play(40_000).await;
    let why = mo.until("why", |m| matches!(m, ServerMsg::Error { .. }));
    assert_matches!(why.await, ServerMsg::Error { message, .. } if message.contains("60 fps and 30 Mbit/s"));
    m.closed().await;
}

/// It lost its way to the relay in the middle of a game and joins on a new one. That is the end of the game, not a new
/// start: whoever had the pad may have something pressed.
#[tokio::test]
async fn a_game_that_joins_again_is_out_of_the_call() {
    let server = game_server().await;
    let (mut mo, _, _bob, bob_id, mut m) = game_call(&server).await;
    mo.send(&give(&bob_id));
    game_until(&mut mo, "the pad", played_by(&bob_id)).await;
    let again = FakeClient::game().unwrap();
    let offer = again.offer().to_string();
    m.send(&FromGame::Join { offer }).await;
    game_until(&mut mo, "no game", Option::is_none).await;
    m.closed().await;
    wait_until("the machine is out", || {
        server.state.voice.peers(|_| true).len() == 2
    })
    .await;
}

/// The socket of the host, or of bob who plays, dies in the middle of bob's press. The media of both goes on, so only the
/// server can stop him.
async fn a_socket_drops_while_bob_plays(host: bool) {
    let server = game_server().await;
    let room = general(&server).await;
    let mo = server.account("mo", Role::Moderator).await;
    let bob = server.account("bob", Role::Member).await;
    let (mut a, _, b, b_id, m) = game_call_of(&server, &mo, &bob).await;
    a.send(&give(&b_id));
    game_until(&mut a, "the pad", played_by(&b_id)).await;
    assert!(press(&b, 1, 1));
    wait_until("the press", || m.buttons() == [Some(1)]).await;

    let (a_client, b_client) = (a.client.clone(), b.client.clone());
    let (gone, who, mut stays) = if host { (a, &mo, b) } else { (b, &bob, a) };
    let (media, call) = (gone.client.clone(), gone.session);
    gone.drop_abruptly();
    let alone = |g: &Option<Game>| free_pad(g) && g.as_ref().is_some_and(|g| g.able.len() == 1);
    let now = game_until(&mut stays, "nobody plays", alone).await;
    assert_ne!(now.unwrap().able[0], who.user.user_id, "they are away");
    // He presses on. When mo's app hears him, whose second packet goes 20 ms later, that is through the relay.
    assert!(b_client.send_message(&pad_message(2, 2)));
    let from = b_client.sent().len();
    b_client.send_audio(2);
    wait_until("bob is heard", || heard(&a_client, &b_client, from) == 2).await;

    // Back on a new socket: they can have the pad and hand it out again, and only from then on he plays.
    let mut back = Conn::open_at(&server, who, GAME_PATH, false, media).await;
    back.send(&resume_msg(room, call));
    let both = |g: &Option<Game>| g.as_ref().is_some_and(|g| g.able.len() == 2);
    let now = game_until(&mut stays, "both are there", both).await;
    assert!(free_pad(&now));
    let mo = if host { &mut back } else { &mut stays };
    mo.send(&give(&b_id));
    game_until(mo, "the pad", played_by(&b_id)).await;
    assert!(b_client.send_message(&pad_message(3, 4)));
    wait_until("the new press", || m.buttons().last() == Some(&Some(4))).await;
    assert_eq!(m.buttons(), [Some(1), None, Some(4)]);
}

#[tokio::test]
async fn nobody_plays_while_the_hosts_socket_is_gone() {
    a_socket_drops_while_bob_plays(true).await;
}

#[tokio::test]
async fn a_player_whose_socket_is_gone_does_not_play() {
    a_socket_drops_while_bob_plays(false).await;
}

#[tokio::test]
async fn the_games_token_opens_only_its_own_socket() {
    let server = game_server().await;
    let status = async |token, path| http_status(tv_socket(&server, token, path).await);
    assert_eq!(status(None, "/ws/game").await, 401);
    assert_eq!(status(Some(TV_TOKEN), "/ws/game").await, 401);
    assert_eq!(status(Some(GAME_TOKEN), "/ws").await, 401, "not an account");
    assert_eq!(status(Some(GAME_TOKEN), "/ws/tv").await, 404);
    // It speaks its own few messages. A client's message ends its socket, and it joins no call that did not ask for it.
    let mut m = GameMachine::connect(&server).await;
    let typed = serde_json::to_string(&ClientMsg::Typing { room_id: 1 }).unwrap();
    m.ws.send(Message::text(typed)).await.unwrap();
    assert_eq!(m.next().await, None);
    let mut m = GameMachine::connect(&server).await;
    let offer = m.client.offer().to_string();
    m.send(&FromGame::Join { offer }).await;
    m.send(&FromGame::Ready).await; // a second one is not expected: the end of the socket
    assert_eq!(m.next().await, None);
    assert!(server.state.voice.peers(|_| true).is_empty());
}

/// Without the setting this is the server it was: no socket for a machine, no game in a client's greeting, and a client's
/// game messages and data channel are refused as they were before there were games.
#[tokio::test]
async fn without_the_setting_there_are_no_games() {
    let server = TestServer::new().await;
    let room = general(&server).await;
    let closed = tv_socket(&server, Some(GAME_TOKEN), "/ws/game").await;
    assert_eq!(http_status(closed), 404);
    let owner = server.account("olive", Role::Owner).await;
    let (mut c, id) = in_call(&server, &owner, GAME_PATH, room).await;
    assert_matches!(&c.hello, ServerMsg::Hello { features, .. } if features == &[Feature::ShareSound]);
    for ask in [ClientMsg::GameOn, ClientMsg::GameOff, give(&id), TAKE_BACK] {
        c.send(&ask);
        refused(&mut c, ErrorCode::BadMessage).await;
    }
    let types = c.types.lock().unwrap().clone();
    assert!(!types.iter().any(|t| t.starts_with("game")), "{types:?}");
    // The same person with an offer that has a pad's channel: no call.
    c.send(&ClientMsg::Leave);
    let pad = Arc::new(FakeClient::with_pad().unwrap());
    let mut c = Conn::open_at(&server, &owner, GAME_PATH, false, pad).await;
    c.join(room);
    refused(&mut c, ErrorCode::BadMessage).await;
}

// Shares in H.264 (ADR 0027): who is told which codec, and that nobody else notices.

const H264_PATH: &str = "/ws?protocol=3&features=share_sound,share_h264";

async fn h264_server(on: bool) -> TestServer {
    let sfu = Sfu::spawn(SfuConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        share_h264: on,
        ..Default::default()
    });
    TestServer::with(|c| c.share_h264 = on, sfu.unwrap()).await
}

/// `name` in the call, with an app that has H.264 (`path` says whether it tells the server so) or one that has VP8 only.
async fn app_in_call(
    server: &TestServer,
    name: &str,
    path: &str,
    client: std::io::Result<FakeClient>,
) -> (Conn, String) {
    let s = server.account(name, Role::Member).await;
    let client = Arc::new(client.unwrap());
    let c = Conn::open_at(server, &s, path, false, client).await;
    let (c, id, _) = c.join_as(general(server).await).await;
    (c, id)
}

fn watch(c: &Conn, sharer: &str, on: bool) {
    c.send(&ClientMsg::Watch {
        user_id: sharer.into(),
        on,
    });
}

/// What the sharer is told up to the next count of watchers: the codec, if it changed, and the count.
async fn told(c: &mut Conn) -> (Option<ShareCodec>, u32) {
    let mut codec = None;
    loop {
        match c.next().await {
            ServerMsg::ShareCodec { codec: to } => {
                assert_eq!(codec.replace(to), None, "told twice");
            }
            ServerMsg::Watchers { count } => return (codec, count),
            _ => {}
        }
    }
}

fn frames(c: &Conn, h264: bool) -> usize {
    let got = c.client.received_video();
    let is = |f: &&Vec<u8>| f.starts_with(&[0, 0, 0, 1]) == h264;
    got.iter().filter(is).count()
}

#[tokio::test]
async fn a_share_is_h264_only_while_everyone_who_watches_shows_it() {
    use ShareCodec::{H264, Vp8};
    let server = h264_server(true).await;
    let (mut a, a_id) = app_in_call(&server, "alice", H264_PATH, FakeClient::with_h264()).await;
    let (b, _) = app_in_call(&server, "bob", H264_PATH, FakeClient::with_h264()).await;
    // A 2.x app, and one of today that shows VP8 only.
    let (c, _) = app_in_call(&server, "carol", "/ws", FakeClient::with_video()).await;
    let (d, _) = app_in_call(&server, "dave", V3_PATH, FakeClient::with_share_sound()).await;
    wait_until("the screens", || {
        [&a, &b, &c, &d]
            .iter()
            .all(|c| c.client.is_connected() && c.client.remote_tracks_of(MediaKind::Video) == 3)
    })
    .await;
    share_start(&a, 30, 2000);
    assert_eq!(told(&mut a).await, (None, 0), "carol and dave do not watch");
    watch(&b, &a_id, true);
    assert_eq!(told(&mut a).await, (Some(H264), 1));
    a.client.use_h264(true);
    a.client.send_video(20, 1000);
    wait_until("bob gets H.264", || frames(&b, true) >= 15).await;

    // Carol opens it: VP8 for everyone.
    watch(&c, &a_id, true);
    assert_eq!(told(&mut a).await, (Some(Vp8), 2));
    a.client.use_h264(false);
    a.client.send_video(20, 1000);
    wait_until("both get VP8", || {
        frames(&b, false) >= 15 && frames(&c, false) >= 15
    })
    .await;
    assert_eq!(frames(&c, true), 0);
    // Dave as well: nothing changes. With one of the two still there, neither.
    watch(&d, &a_id, true);
    assert_eq!(told(&mut a).await, (None, 3));
    watch(&d, &a_id, false);
    assert_eq!(told(&mut a).await, (None, 2));
    // The last of them goes, by closing the picture or by leaving the call.
    watch(&c, &a_id, false);
    assert_eq!(told(&mut a).await, (Some(H264), 1));
    watch(&c, &a_id, true);
    assert_eq!(told(&mut a).await, (Some(Vp8), 2));
    c.send(&ClientMsg::Leave);
    assert_eq!(told(&mut a).await, (Some(H264), 1));
    // While nobody watches it stays as it is.
    watch(&b, &a_id, false);
    assert_eq!(told(&mut a).await, (None, 0));
    watch(&b, &a_id, true);
    assert_eq!(told(&mut a).await, (None, 1));

    // A new share is VP8 until told. Bob still watches.
    a.send(&ClientMsg::ShareStop);
    share_start(&a, 30, 2000);
    assert_eq!(told(&mut a).await, (Some(H264), 1));

    for (c, name) in [(&b, "bob"), (&c, "carol"), (&d, "dave")] {
        let types = c.types.lock().unwrap().clone();
        assert!(!types.contains(&"share_codec".into()), "{name}: {types:?}");
    }
}

/// An app from before this shares as it always did, whoever watches.
#[tokio::test]
async fn a_sharer_without_the_feature_is_told_no_codec() {
    let server = h264_server(true).await;
    for (name, path) in [("alice", "/ws"), ("carol", V3_PATH)] {
        let (mut a, a_id) = app_in_call(&server, name, path, FakeClient::with_video()).await;
        let viewer = format!("{name}2");
        let (b, _) = app_in_call(&server, &viewer, H264_PATH, FakeClient::with_h264()).await;
        share_start(&a, 30, 2000);
        assert_eq!(told(&mut a).await, (None, 0));
        watch(&b, &a_id, true);
        assert_eq!(told(&mut a).await, (None, 1));
        a.client.send_video(300, 1000);
        wait_until("the picture", || frames(&b, false) >= 15).await;
        a.send(&ClientMsg::ShareStop);
    }
}

/// With the setting off the server is, to every app, the one from before.
#[tokio::test]
async fn with_h264_off_nobody_hears_of_it() {
    let server = h264_server(false).await;
    let (mut a, a_id) = app_in_call(&server, "alice", H264_PATH, FakeClient::with_h264()).await;
    let (b, _) = app_in_call(&server, "bob", H264_PATH, FakeClient::with_h264()).await;
    assert_eq!(hello_wire(&a), (3, vec![Feature::ShareSound]));
    share_start(&a, 30, 2000);
    assert_eq!(told(&mut a).await, (None, 0));
    watch(&b, &a_id, true);
    assert_eq!(told(&mut a).await, (None, 1));
    a.client.send_video(300, 1000);
    wait_until("the picture", || frames(&b, false) >= 15).await;
}

/// The sharer's socket was gone while the codec changed: the new one is told where it stands. A viewer who comes back with an
/// app that shows less counts as what it is now.
#[tokio::test]
async fn a_resume_says_the_codec_again() {
    use ShareCodec::{H264, Vp8};
    let server = h264_server(true).await;
    let room = general(&server).await;
    let mut conns = vec![];
    for name in ["alice", "bob"] {
        let s = server.account(name, Role::Member).await;
        let client = Arc::new(FakeClient::with_h264().unwrap());
        let c = Conn::open_at(&server, &s, H264_PATH, false, client).await;
        let (c, id, _) = c.join_as(room).await;
        conns.push((c, id, s));
    }
    let (b, _, bob) = conns.pop().unwrap();
    let (mut a, a_id, alice) = conns.pop().unwrap();
    share_start(&a, 30, 2000);
    watch(&b, &a_id, true);
    while told(&mut a).await != (Some(H264), 1) {}

    let back = async |old: Conn, s: &Session, path: &str| {
        let (client, session) = (old.client.clone(), old.session);
        old.drop_abruptly();
        let mut c = Conn::open_at(&server, s, path, false, client).await;
        c.session = session;
        c.send(&resume_msg(room, session));
        c.until("Resumed", |m| matches!(m, ServerMsg::Resumed { .. }))
            .await;
        c
    };
    let mut a = back(a, &alice, H264_PATH).await;
    assert_eq!(told(&mut a).await, (Some(H264), 1));
    // The same app comes back: nothing to say. The next word is about the one after it.
    let b = back(b, &bob, H264_PATH).await;
    let b = back(b, &bob, V3_PATH).await;
    let about =
        |m: &ServerMsg| matches!(m, ServerMsg::ShareCodec { .. } | ServerMsg::Watchers { .. });
    let vp8 = ServerMsg::ShareCodec { codec: Vp8 };
    assert_eq!(a.until("the codec", about).await, vp8);
    // The count did not change, so the first one comes with the next change.
    watch(&b, &a_id, false);
    assert_eq!(told(&mut a).await, (None, 0));
}
