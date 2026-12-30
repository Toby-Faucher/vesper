//! Voice presence: who is in which room, muted, deafened or force-muted. Media lives in the SFU;
//! this module keeps the two in step and tells every socket that can see the room (see
//! `Hub::broadcast_room`), so the room list shows who is talking even outside the call.
//!
//! A user is their account id, so a second join by the same account (another tab) replaces the
//! first voice session; the first tab's socket stays open and gets `PeerLeft` for itself. Every
//! join gets a fresh session number; messages from a socket whose session is no longer current
//! are ignored, because the SFU keys sessions by user alone and would otherwise apply them to
//! the new session.
//!
//! Who gets what: `PeerJoined` and `PeerState` go to every socket that can see the room except
//! the session's own socket (it has `Joined` or sent the change). `PeerLeft` also goes to the
//! session's own socket, which is how a tab learns its call ended (kick, other tab, SFU).
//!
//! A socket that drops without `Leave` does not end its call at once: the member is held for
//! [`CALL_GRACE`] while the media goes on over UDP, and nobody is told. A new socket of the same
//! device takes the call back with `resume` (see [`Voice::resume`]); otherwise the grace ends it
//! as a leave would. The SFU ending the session (ICE lost) ends a held call at once, as always.

mod game;

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::{OwnedMutexGuard, mpsc, oneshot};
use tracing::warn;
use vesper_protocol::{
    ClientMsg, ErrorCode, Feature, Peer, Role, RoomInfo, RoomKind, ServerMsg, ShareCodec,
    ShareInfo, ToTv, TvInput, TvTab, UserInfo,
};
use vesper_sfu::{JoinError, SfuEvent, SfuHandle};
use vesper_store::random_hex;

use crate::api_rooms::can_see;
use crate::hub::{Broadcast, Hub, Outbox};
use crate::tv::{Asker, Did, Refused, Services, TV_LIMIT, TvSet};
use crate::tvbox::Orders;

/// How long a rejoin waits for the SFU to confirm the old session closed.
const REPLACE_TIMEOUT: Duration = Duration::from_secs(2);
/// How long the call of a socket that dropped waits for a `resume` before it ends. The web and
/// desktop clients notice a silent socket within 25 s and reconnect a few seconds later.
pub const CALL_GRACE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinResult {
    pub user_id: String,
    pub session: u64,
    /// The room was empty before this join ("started voice").
    pub first: bool,
}

#[derive(Clone)]
pub struct Voice(Arc<Inner>);

/// A count of who is in voice ([`Voice::stats`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VoiceStats {
    /// People in a call, those whose socket is away included.
    pub participants: u64,
    /// Rooms with at least one participant.
    pub rooms: u64,
    /// Participants whose socket dropped and whose call waits for a `resume`.
    pub away: u64,
    /// Participants sharing their screen.
    pub sharing: u64,
    /// Connection checks running.
    pub checks: u64,
}

struct Inner {
    sfu: SfuHandle,
    hub: Hub,
    max_room_size: usize,
    /// How long a DM ring lasts if nobody answers.
    ring_timeout: Duration,
    next_session: AtomicU64,
    /// [`CALL_GRACE`], shorter in tests.
    grace: Mutex<Duration>,
    /// Serialises joins per user and per room (see [`JoinLocks`]).
    join_locks: JoinLocks,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    members: HashMap<String, Member>,
    /// The latest known version of each room, for `broadcast_room`. Set by joins and `refresh`.
    rooms: HashMap<i64, RoomInfo>,
    /// Force-muted account ids. Kept across leave and rejoin until lifted or, for a timed one,
    /// until it ends (not across restarts).
    force_muted: HashMap<String, ForceMute>,
    next_force_mute: u64,
    /// SFU ids of the connection checks that run.
    checks: HashSet<String>,
    /// The DM ring that is up, by room: one per call.
    rings: HashMap<i64, Ring>,
    next_ring: u64,
    /// The TV of each call that has one on (ADR 0022).
    tvs: HashMap<i64, TvSet>,
    next_tv: u64,
    /// The TV's own machine, while it is connected (ADR 0023). One, so its browser is in one call at a time.
    tvbox: Option<TvBox>,
    /// The server can look YouTube videos up.
    youtube: bool,
    /// The machine with a game, while it is connected (ADR 0026).
    game: Option<game::GameBox>,
}

/// Who enters a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum As {
    Person,
    /// The TV's machine (ADR 0023).
    Tv,
    /// A game's machine (ADR 0026).
    Game,
}

/// The connected machine with the TV's browser.
struct TvBox {
    /// Tells this connection from a later one.
    id: u64,
    /// Who it is in a call: a new id for each connection, never an account's.
    user_id: String,
    orders: Orders,
    files: Vec<String>,
    /// Most tabs its browser takes. 0: it is from before tabs.
    tabs_max: u32,
    /// What it was told to show.
    on: Option<OnBox>,
    /// Counts the browsers it was told to open, so what it says of an earlier one, maybe another call's, is not taken for this
    /// one's.
    page: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OnBox {
    room: i64,
    /// The TV (`TvSet::token`) and its item.
    tv: u64,
    item: u32,
}

/// A force-mute that holds.
#[derive(Clone, Copy)]
struct ForceMute {
    /// When a timed one lifts on its own (Unix ms).
    until_ms: Option<i64>,
    /// Its timer's token: a newer mute or a lift makes the old timer do nothing.
    id: u64,
}

struct Ring {
    id: u64,
    caller: String,
    callee: String,
}

struct Member {
    room: i64,
    name: String,
    muted: bool,
    deafened: bool,
    force_muted: bool,
    share: Option<ShareInfo>,
    /// The codec this member's share may be in, as they were last told.
    codec: ShareCodec,
    /// The join offer had an m-line for share sound: without one a share has none.
    can_sound: bool,
    /// Its app and its join offer have a gamepad's data channel.
    can_play: bool,
    /// Sharers whose screen this member receives.
    watching: HashSet<String>,
    session: u64,
    /// The login session (device) that joined: only it may `resume` the call.
    device: i64,
    /// The socket of the call. A `resume` swaps in the new one.
    tx: Outbox,
    /// Set while the socket is gone and the call waits for a `resume`: the grace timer's token.
    away: Option<u64>,
    /// The SFU offer that has no answer yet, sent again on `resume` (it may have been lost).
    offer: Option<String>,
    /// Fires once the SFU reports this session closed.
    sfu_closed: Option<oneshot::Receiver<()>>,
}

impl Member {
    fn peer(&self, user_id: &str) -> Peer {
        Peer {
            user_id: user_id.into(),
            name: self.name.clone(),
            room_id: self.room,
            muted: self.muted,
            deafened: self.deafened,
            force_muted: self.force_muted,
            share: self.share,
        }
    }

    fn state_msg(&self, user_id: &str) -> ServerMsg {
        ServerMsg::PeerState {
            user_id: user_id.into(),
            muted: self.muted,
            deafened: self.deafened,
            force_muted: self.force_muted,
        }
    }
}

impl State {
    /// `msg` to every socket that can see `room`, except `skip`.
    fn tell(&self, hub: &Hub, room: i64, msg: ServerMsg, skip: &[&Outbox]) {
        if let Some(room) = self.rooms.get(&room) {
            hub.broadcast_room_except(room, msg, skip);
        }
    }
}

impl State {
    /// `user_id`'s member, only if `session` is still its current one.
    fn current_mut(&mut self, user_id: &str, session: u64) -> Option<&mut Member> {
        self.members
            .get_mut(user_id)
            .filter(|m| m.session == session)
    }

    /// Tell `sharer` how many people in their call watch the share, and before that the codec it may be in, if that
    /// changed. Nothing if no share runs.
    fn send_watchers(&mut self, sharer: &str) {
        if let Some(count) = self.send_codec(sharer) {
            self.members[sharer].tx.send(ServerMsg::Watchers { count });
        }
    }

    /// Tell `sharer` the codec its share may be in, if that changed: H.264 while everyone who watches shows it (ADR 0027).
    /// While nobody watches it stays as it is. Returns how many watch, or None if no share runs.
    fn send_codec(&mut self, sharer: &str) -> Option<u32> {
        let s = self.members.get(sharer).filter(|s| s.share.is_some())?;
        let watch = self
            .members
            .values()
            .filter(|m| m.room == s.room && m.watching.contains(sharer));
        let (count, h264) = watch.fold((0, 0), |(n, h), m| {
            (n + 1, h + u32::from(m.tx.has(Feature::ShareH264)))
        });
        // A sharer that would not hear of a change stays with VP8.
        let codec = match count {
            0 => s.codec,
            _ if h264 == count && s.tx.has(Feature::ShareH264) => ShareCodec::H264,
            _ => ShareCodec::Vp8,
        };
        let s = self.members.get_mut(sharer).expect("checked above");
        if s.codec != codec {
            s.codec = codec;
            s.tx.send(ServerMsg::ShareCodec { codec });
        }
        Some(count)
    }
}

impl State {
    /// The ids of the people in `room`'s call whose app has the TV. The others cannot vote or hold the remote, so they
    /// do not count.
    fn tv_people(&self, room: i64) -> Vec<&str> {
        self.members
            .iter()
            .filter(|(_, m)| m.room == room && m.tx.has(Feature::Tv))
            .map(|(id, _)| id.as_str())
            .collect()
    }

    /// `room`'s TV as it is now, for one socket.
    fn tv_msg(&mut self, room_id: i64) -> ServerMsg {
        let people = self.tv_people(room_id).len();
        let services = self.services(room_id);
        if let Some(tv) = self.tvs.get_mut(&room_id) {
            tv.services = services;
        }
        ServerMsg::TvState {
            room_id,
            tv: self
                .tvs
                .get(&room_id)
                .map(|tv| tv.state(people, Instant::now())),
        }
    }

    /// Tell everyone in the call what its TV is now.
    fn send_tv(&mut self, room: i64) {
        let mut b = Broadcast::new(self.tv_msg(room));
        for m in self.members.values().filter(|m| m.room == room) {
            m.tx.send_broadcast(&mut b);
        }
    }

    /// What `room`'s TV can play now.
    fn services(&self, room: i64) -> Services {
        let b = self
            .tvbox
            .as_ref()
            .filter(|b| b.on.is_none_or(|on| on.room == room));
        Services {
            youtube: self.youtube,
            browser: b.is_some(),
            files: b.map(|b| b.files.clone()).unwrap_or_default(),
            tabs_max: b.map_or(0, |b| b.tabs_max),
            screen: b
                .map(|b| &b.user_id)
                .filter(|id| self.members.get(*id).is_some_and(|m| m.room == room))
                .cloned(),
        }
    }

    /// Tell every call with a TV: the browser came, went or got busy.
    fn send_tvs(&mut self) {
        for room in self.tvs.keys().copied().collect::<Vec<_>>() {
            self.send_tv(room);
        }
    }

    /// Make the TV's machine show what `room`'s TV has on, after that TV changed. True when the browser came free or
    /// was taken, which the other calls' TVs show.
    fn sync_tvbox(&mut self, room: i64) -> bool {
        let tv = self.tvs.get(&room);
        let want = tv.and_then(|tv| Some((tv.token, tv.in_browser()?)));
        let Some(b) = &mut self.tvbox else {
            return false;
        };
        if b.on.is_some_and(|on| on.room != room) {
            return false;
        }
        let was = b.on;
        b.on = want.map(|(tv, item)| OnBox {
            room,
            tv,
            item: item.id,
        });
        if b.on == was {
            return false;
        }
        b.page += 1;
        let msg = want.map_or(ToTv::Close, |(_, item)| ToTv::Open {
            kind: item.kind,
            target: item.target.clone(),
            page: Some(b.page),
        });
        let free = |on: Option<OnBox>| on.is_none();
        let changed = free(was) != free(b.on);
        self.tell_tvbox(msg);
        changed
    }

    /// Queue `msg` for the TV's machine. One that is too far behind to take it loses its socket, whose task then takes it out
    /// of the call and of here ([`Voice::tvbox_gone`]).
    fn tell_tvbox(&self, msg: ToTv) {
        if let Some(b) = &self.tvbox
            && !b.orders.push(msg)
        {
            warn!("the TV's machine is not keeping up: its socket ends");
        }
    }

    /// The TV's machine is gone: what it showed is off.
    fn drop_tvbox(&mut self) {
        let Some(b) = self.tvbox.take() else { return };
        b.orders.close();
        if let Some(tv) = b.on.and_then(|on| self.tvs.get_mut(&on.room)) {
            tv.browser_gone(Instant::now());
        }
        self.send_tvs();
    }

    /// `user_id` left `room`'s call, which turns its TV off when nobody who can use it is left.
    fn left_tv(&mut self, room: i64, user_id: &str) {
        let held = self.tvs.get(&room).and_then(TvSet::holder) == Some(user_id);
        if self.tv_people(room).is_empty() {
            self.tvs.remove(&room);
        } else if let Some(tv) = self.tvs.get_mut(&room) {
            tv.left(user_id);
            self.send_tv(room);
        }
        self.after_tv(room, held);
    }

    /// The TV of `room` changed: the machine and the other calls follow. `passed`: the remote is not where it was.
    fn after_tv(&mut self, room: i64, passed: bool) {
        if passed
            && self
                .tvbox
                .as_ref()
                .and_then(|b| b.on)
                .is_some_and(|on| on.room == room)
        {
            self.tell_tvbox(ToTv::Release);
        }
        if self.sync_tvbox(room) {
            self.send_tvs();
        }
        self.pass_orders(room);
    }

    /// What the holder wants of the browser that runs goes to the machine.
    fn pass_orders(&mut self, room: i64) {
        let orders = self.tvs.get_mut(&room).map(TvSet::orders);
        let on = self.tvbox.as_ref().and_then(|b| b.on);
        if on.is_some_and(|on| on.room == room) {
            for o in orders.unwrap_or_default() {
                self.tell_tvbox(o);
            }
        }
    }
}

/// Most the shares of one room may add up to, counting each one once per viewer who could watch
/// it (kbps). The highest total the video load test passed (4 people, two cores); higher totals were not tested.
const MAX_ROOM_SHARE_KBPS: u64 = 120_000;

/// The bitrate a new or changed share gets: what it asked for, lowered to what is left of the room's budget when
/// other shares (`others`, already counted per viewer) use most of it. None when less than the lowest valid bitrate
/// is left. `sound` is what the share's own sound takes. The budget counts declared bitrates, not what is really sent.
fn granted_kbps(asked: u32, sound: u64, others: u64, viewers: u64) -> Option<u32> {
    if viewers == 0 {
        return Some(asked);
    }
    let left = (MAX_ROOM_SHARE_KBPS.saturating_sub(others) / viewers).saturating_sub(sound);
    let granted = u64::from(asked).min(left) as u32;
    (granted >= MIN_SHARE_KBPS).then_some(granted)
}

/// What a share's sound adds to its bitrate in the room's budget (kbps): the clients send it at this rate.
const SHARE_SOUND_KBPS: u32 = 128;

/// What a share counts for in the room's budget, per viewer (kbps).
fn share_kbps(info: &ShareInfo) -> u64 {
    u64::from(info.bitrate_kbps + if info.sound { SHARE_SOUND_KBPS } else { 0 })
}

/// The lowest bitrate a share may ask for (kbps).
const MIN_SHARE_KBPS: u32 = 500;

/// The highest frame rate and bitrate (kbps) a share may ask for.
pub const MAX_SHARE_FPS: u8 = 60;
pub const MAX_SHARE_KBPS: u32 = 30_000;

/// The frame rates and bitrates a share may ask for. The clients offer 5, 15, 30 and 60 fps (Sharp starts at 15).
fn valid_share(info: &ShareInfo) -> bool {
    (1..=MAX_SHARE_FPS).contains(&info.fps)
        && (MIN_SHARE_KBPS..=MAX_SHARE_KBPS).contains(&info.bitrate_kbps)
}

fn sfu_error(who: &str, e: JoinError) -> ErrorCode {
    match e {
        // Not the parser's text: it can echo SDP (addresses) from an untrusted client.
        JoinError::BadOffer(_) => warn!("join by {who}: bad sdp offer"),
        // The SFU thread logs its own death once at error level.
        JoinError::Shutdown => warn!("join by {who}: the SFU has shut down"),
    }
    ErrorCode::BadMessage
}

/// The locks a join holds: the user's, so a rejoin finishes closing the old session before the same user joins again,
/// then the room's, so the room-size check cannot race another join into that room. Always in that order, and nothing
/// takes a user's lock while it holds a room's, so two joins cannot wait on each other. A slow rejoin (up to
/// [`REPLACE_TIMEOUT`]) holds up only joins to its own room. One entry per user and room that ever joined: the
/// accounts and rooms of one server, so the maps stay small.
#[derive(Default)]
struct JoinLocks {
    users: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    rooms: Mutex<HashMap<i64, Arc<tokio::sync::Mutex<()>>>>,
}

impl JoinLocks {
    async fn lock(&self, user_id: &str, room: i64) -> [OwnedMutexGuard<()>; 2] {
        let user = Self::entry(&self.users, user_id.to_owned())
            .lock_owned()
            .await;
        let room = Self::entry(&self.rooms, room).lock_owned().await;
        [user, room]
    }

    /// The map only hands out locks, so a panic elsewhere cannot leave it half changed: recover from poison.
    fn entry<K: Hash + Eq>(
        map: &Mutex<HashMap<K, Arc<tokio::sync::Mutex<()>>>>,
        key: K,
    ) -> Arc<tokio::sync::Mutex<()>> {
        map.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(key)
            .or_default()
            .clone()
    }
}

impl Voice {
    pub fn new(sfu: SfuHandle, hub: Hub, max_room_size: usize, ring_timeout: Duration) -> Voice {
        Voice(Arc::new(Inner {
            sfu,
            hub,
            max_room_size,
            ring_timeout,
            next_session: AtomicU64::new(1),
            grace: Mutex::new(CALL_GRACE),
            join_locks: JoinLocks::default(),
            state: Mutex::default(),
        }))
    }

    /// The server has a key for YouTube, so TVs may play its videos (ADR 0022).
    pub fn turn_youtube_on(&self) {
        self.lock().youtube = true;
    }

    pub fn sfu_alive(&self) -> bool {
        self.0.sfu.is_alive()
    }

    /// A poisoned voice state is not served from: the caller's task panics, `/health` says 503
    /// and an operator restart recovers (docs/deploy.md).
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|_| {
            tracing::error!("voice lock poisoned by an earlier panic; restart the server");
            panic!("voice lock poisoned")
        })
    }

    /// True once a task panicked while it held the voice lock. `/health` reports it.
    pub fn poisoned(&self) -> bool {
        self.0.state.is_poisoned()
    }

    /// Test seam: poison the voice lock, as a panic in a socket task would.
    #[doc(hidden)]
    pub fn poison_for_test(&self) {
        let voice = self.clone();
        let _ = std::thread::spawn(move || {
            let _g = voice.0.state.lock();
            panic!("poison_for_test");
        })
        .join();
    }

    /// Test seam: how long a dropped socket's call waits for a `resume` ([`CALL_GRACE`]).
    #[doc(hidden)]
    pub fn set_call_grace(&self, grace: Duration) {
        *self.0.grace.lock().unwrap_or_else(PoisonError::into_inner) = grace;
    }

    /// Check access, replace any earlier session of the same user, start the SFU session and
    /// enter `room` from the login session `device`. `user` and `room` must be fresh from the
    /// store. On success `Joined` has been queued on `tx`. The room cap, a dead SFU and a malformed offer are refused before
    /// the user's earlier session ends; an SFU refusal after that ends it.
    pub async fn join(
        &self,
        user: &UserInfo,
        room: &RoomInfo,
        offer: String,
        device: i64,
        tx: Outbox,
    ) -> Result<JoinResult, ErrorCode> {
        if user.banned || !can_see(user, room) {
            return Err(ErrorCode::Forbidden);
        }
        self.enter(user, room, offer, device, tx, As::Person).await
    }

    /// [`Voice::join`] after its access check. A machine is no account, takes nobody's place in the call and only sends.
    async fn enter(
        &self,
        user: &UserInfo,
        room: &RoomInfo,
        offer: String,
        device: i64,
        tx: Outbox,
        who: As,
    ) -> Result<JoinResult, ErrorCode> {
        let person = who == As::Person;
        let user_id = &user.user_id;
        let _serial = self.0.join_locks.lock(user_id, room.id).await;

        // Under the room's join lock the room can only shrink until the insert below.
        if person && self.room_size_without(room.id, user_id) >= self.0.max_room_size {
            return Err(ErrorCode::RoomFull);
        }
        if !self.sfu_alive() {
            return Err(sfu_error(user_id, JoinError::Shutdown));
        }
        let shape = vesper_sfu::check_offer(&offer, self.0.sfu.takes_games())
            .map_err(|e| sfu_error(user_id, e))?;

        if let Some(mut old) = self.remove(user_id, |_| true, Some(&tx))
            && let Some(closed) = old.sfu_closed.take()
            && tokio::time::timeout(REPLACE_TIMEOUT, closed).await.is_err()
        {
            warn!("old session of {user_id} did not close in {REPLACE_TIMEOUT:?}");
        }

        let (sfu, sfu_room) = (&self.0.sfu, format!("room-{}", room.id));
        let ok = match who {
            As::Person => sfu.join(sfu_room, user_id.clone(), offer).await,
            As::Tv => sfu.join_send_only(sfu_room, user_id.clone(), offer).await,
            As::Game => sfu.join_game(sfu_room, user_id.clone(), offer).await,
        }
        .map_err(|e| sfu_error(user_id, e))?;

        let session = self.0.next_session.fetch_add(1, Ordering::Relaxed);
        let (closed_tx, closed_rx) = oneshot::channel();
        let first;
        {
            let mut st = self.lock();
            // A change since `room` was read is already here (`refresh`): never put the old copy
            // back, and check access against the new one.
            let cached = st.rooms.entry(room.id).or_insert_with(|| room.clone());
            if person && !can_see(user, cached) {
                self.0.sfu.leave(user_id);
                return Err(ErrorCode::Forbidden);
            }
            let force_mute = st.force_muted.get(user_id).copied();
            let force_muted = force_mute.is_some();
            let member = Member {
                room: room.id,
                name: user.display_name.clone(),
                muted: force_muted,
                deafened: false,
                force_muted,
                share: None,
                codec: ShareCodec::Vp8,
                can_sound: shape.sound,
                can_play: Self::can_play(&tx, shape.channel),
                watching: HashSet::new(),
                session,
                device,
                tx: tx.clone(),
                away: None,
                offer: None,
                sfu_closed: Some(closed_rx),
            };
            let peers = st
                .members
                .iter()
                .filter(|(_, m)| m.room == room.id)
                .map(|(id, m)| m.peer(id))
                .collect();
            // Queued under the lock, so every later presence message for this room follows it.
            tx.send(ServerMsg::Joined {
                user_id: user_id.clone(),
                answer: ok.answer_sdp,
                peers,
                session,
                ice_restart: true,
            });
            if let Some(f) = force_mute {
                tx.send(ServerMsg::ForceMuted {
                    muted: true,
                    until_ms: f.until_ms,
                });
            }
            let joined = ServerMsg::PeerJoined {
                peer: member.peer(user_id),
            };
            st.tell(&self.0.hub, room.id, joined, &[&tx]);
            first = !st.members.values().any(|m| m.room == room.id);
            st.members.insert(user_id.clone(), member);
            // To the others too: one more person changes how many votes open something.
            if st.tvs.contains_key(&room.id) {
                st.send_tv(room.id);
            }
            if st.has_game(room.id) {
                st.send_game(room.id);
            }
            if st.rings.get(&room.id).is_some_and(|r| r.callee == *user_id) {
                self.stop_ring(&mut st, room.id);
            }
        }

        tokio::spawn(
            self.clone()
                .forward_events(user_id.clone(), session, ok.events, closed_tx),
        );
        Ok(JoinResult {
            user_id: user_id.clone(),
            session,
            first,
        })
    }

    /// The connection check: an SFU session under a random id in a room of its own, so it
    /// neither shows in presence nor ends the user's own call (the SFU keys sessions by user).
    /// `Joined` (with no peers) is queued on `tx`; end it with [`Voice::end_check`].
    pub async fn check(&self, offer: String, tx: Outbox) -> Result<JoinResult, ErrorCode> {
        let id = random_hex(16);
        let ok = self
            .0
            .sfu
            .join(format!("check-{id}"), id.clone(), offer)
            .await
            .map_err(|e| sfu_error("a check", e))?;
        self.lock().checks.insert(id.clone());
        // Events are dropped: alone in its room, the session gets no renegotiation offers.
        tx.send(ServerMsg::Joined {
            user_id: id.clone(),
            answer: ok.answer_sdp,
            peers: vec![],
            session: 0,
            ice_restart: false,
        });
        Ok(JoinResult {
            user_id: id,
            session: 0,
            first: false,
        })
    }

    pub fn end_check(&self, id: &str) {
        self.lock().checks.remove(id);
        self.0.sfu.leave(id);
    }

    /// Who is in voice now, for `/metrics`.
    pub fn stats(&self) -> VoiceStats {
        let s = self.lock();
        let mut rooms: Vec<i64> = s.members.values().map(|m| m.room).collect();
        rooms.sort_unstable();
        rooms.dedup();
        VoiceStats {
            participants: s.members.len() as u64,
            rooms: rooms.len() as u64,
            away: s.members.values().filter(|m| m.away.is_some()).count() as u64,
            sharing: s.members.values().filter(|m| m.share.is_some()).count() as u64,
            checks: s.checks.len() as u64,
        }
    }

    /// How many connection checks run.
    pub fn checks(&self) -> usize {
        self.lock().checks.len()
    }

    /// Pump one session's SFU events to its socket until the SFU closes the session. The socket
    /// is the member's at the time, so after a `resume` they go to the new one.
    async fn forward_events(
        self,
        user_id: String,
        session: u64,
        mut events: mpsc::UnboundedReceiver<SfuEvent>,
        closed_tx: oneshot::Sender<()>,
    ) {
        while let Some(ev) = events.recv().await {
            match ev {
                // A replaced or left session's offers must not reach a socket that rejoined.
                SfuEvent::Offer(sdp) => {
                    if let Some(m) = self.lock().current_mut(&user_id, session) {
                        m.offer = Some(sdp.clone());
                        m.tx.send(ServerMsg::Offer { sdp });
                    }
                }
                SfuEvent::ShareCut => self.cut_share(&user_id, session),
                SfuEvent::Closed => break,
            }
        }
        // SfuEvent::Closed (or the SFU went away). If the session was still current the SFU
        // ended it: leave, which tells the socket with `PeerLeft` (the socket stays open).
        let _ = closed_tx.send(());
        self.leave(&user_id, session);
    }

    /// Leave if `session` is still `user_id`'s current one; true if it was.
    pub fn leave(&self, user_id: &str, session: u64) -> bool {
        self.remove(user_id, |m| m.session == session, None)
            .is_some()
    }

    /// The socket `tx` leaves its call, only if it is still the call's socket: a socket whose
    /// call was resumed on another one cannot end it.
    pub fn leave_from(&self, user_id: &str, session: u64, tx: &Outbox) {
        self.remove(user_id, |m| m.session == session && m.tx.same(tx), None);
    }

    /// The socket `tx` dropped without `Leave`: hold its call for the grace, waiting for a
    /// `resume`. Nothing if `tx` is no longer the call's socket.
    pub fn hold(&self, user_id: &str, session: u64, tx: &Outbox) {
        let token = self.0.next_session.fetch_add(1, Ordering::Relaxed);
        {
            let mut st = self.lock();
            let Some(m) = st.current_mut(user_id, session).filter(|m| m.tx.same(tx)) else {
                return;
            };
            m.away = Some(token);
            let room = m.room;
            // Under the lock, like every SFU command that must not pass a leave.
            self.0.sfu.hold(user_id, true);
            self.away_from_game(&mut st, room, user_id);
        }
        let grace = *self.0.grace.lock().unwrap_or_else(PoisonError::into_inner);
        let (voice, user_id) = (self.clone(), user_id.to_string());
        tokio::spawn(async move {
            tokio::time::sleep(grace).await;
            if voice
                .remove(&user_id, |m| m.away == Some(token), None)
                .is_some()
            {
                tracing::info!("call of {user_id} ended: no resume in {grace:?}");
            }
        });
    }

    /// Give the call of `user` (session `session` in `room`, joined from the login session
    /// `device`) to the socket `tx`, held or not. `user` and `room` must be fresh from the store:
    /// access is checked again as for a join. On success `Resumed`, then what the client may
    /// have missed, is queued on `tx`.
    #[allow(clippy::too_many_arguments)]
    pub fn resume(
        &self,
        user: &UserInfo,
        room: &RoomInfo,
        session: u64,
        device: i64,
        muted: bool,
        deafened: bool,
        tx: &Outbox,
    ) -> Option<JoinResult> {
        if user.banned || !can_see(user, room) {
            return None;
        }
        let user_id = &user.user_id;
        let mut st = self.lock();
        if !st.rooms.get(&room.id).is_some_and(|r| can_see(user, r)) {
            return None;
        }
        let m = st
            .current_mut(user_id, session)
            .filter(|m| m.room == room.id && m.device == device)?;
        m.tx = tx.clone();
        m.away = None;
        self.0.sfu.hold(user_id, false);
        let muted = muted || m.force_muted;
        let changed = (m.muted, m.deafened) != (muted, deafened);
        (m.muted, m.deafened) = (muted, deafened);
        let (force_muted, offer) = (m.force_muted, m.offer.clone());
        // Said again below: a change while the socket was gone went nowhere.
        let (sharing, codec) = (m.share.is_some(), m.codec);
        let watching = m.watching.clone();
        let state = m.state_msg(user_id);
        let peers = st
            .members
            .iter()
            .filter(|(_, o)| o.room == room.id)
            .map(|(id, o)| o.peer(id))
            .collect();
        tx.send(ServerMsg::Resumed { peers });
        // Always: a force mute may have been set or lifted meanwhile.
        let until_ms = st.force_muted.get(user_id).and_then(|f| f.until_ms);
        tx.send(ServerMsg::ForceMuted {
            muted: force_muted,
            until_ms,
        });
        if let Some(sdp) = offer {
            tx.send(ServerMsg::Offer { sdp });
        }
        if sharing {
            tx.send(ServerMsg::ShareCodec { codec });
            st.send_watchers(user_id);
        }
        // The new socket may be of an app that shows less, or more.
        for sharer in &watching {
            st.send_codec(sharer);
        }
        // Always: the TV may have been turned off meanwhile.
        tx.send(st.tv_msg(room.id));
        if st.has_game(room.id) {
            st.send_game(room.id); // they can have the pad again
        } else {
            tx.send(st.game_msg(room.id));
        }
        if changed {
            st.tell(&self.0.hub, room.id, state, &[tx]);
        }
        Some(JoinResult {
            user_id: user_id.clone(),
            session,
            first: false,
        })
    }

    /// End the calls joined from login sessions for which `ended(user_id, device)` is true (sign
    /// out, a revoked device, a password change): a held call has no socket left to close.
    pub fn end_devices(&self, ended: impl Fn(&str, i64) -> bool) {
        let gone: Vec<(String, u64)> = self
            .lock()
            .members
            .iter()
            .filter(|(id, m)| ended(id, m.device))
            .map(|(id, m)| (id.clone(), m.session))
            .collect();
        for (id, session) in gone {
            self.leave(&id, session);
        }
    }

    pub fn is_current(&self, user_id: &str, session: u64) -> bool {
        self.lock()
            .members
            .get(user_id)
            .is_some_and(|m| m.session == session)
    }

    /// Set the session's mute and deafen state and tell the room (ignored if the session was
    /// replaced). A force-muted user stays muted.
    pub fn set_state(&self, user_id: &str, session: u64, muted: bool, deafened: bool) {
        let mut st = self.lock();
        let Some(m) = st.current_mut(user_id, session) else {
            return;
        };
        let muted = muted || m.force_muted;
        if (m.muted, m.deafened) == (muted, deafened) {
            return;
        }
        (m.muted, m.deafened) = (muted, deafened);
        let (room, msg, tx) = (m.room, m.state_msg(user_id), m.tx.clone());
        st.tell(&self.0.hub, room, msg, &[&tx]);
    }

    /// Start `user_id`'s screen share, or change its settings. Group rooms only. Ignored if
    /// `session` was replaced.
    pub fn share_start(
        &self,
        user_id: &str,
        session: u64,
        info: ShareInfo,
    ) -> Result<(), ErrorCode> {
        let mut st = self.lock();
        let Some(m) = st.current_mut(user_id, session) else {
            return Ok(());
        };
        let room = m.room;
        let can_sound = m.can_sound;
        if st.rooms.get(&room).is_none_or(|r| r.kind == RoomKind::Dm) {
            return Err(ErrorCode::Forbidden);
        }
        if !valid_share(&info) {
            return Err(ErrorCode::BadMessage);
        }
        let viewers = st.members.values().filter(|o| o.room == room).count() as u64 - 1;
        let others: u64 = st
            .members
            .iter()
            .filter(|(id, o)| o.room == room && id.as_str() != user_id)
            .filter_map(|(_, o)| o.share)
            .map(|sh| share_kbps(&sh) * viewers)
            .sum();
        let mut info = info;
        info.sound &= can_sound;
        let asked = info.bitrate_kbps;
        let sound = share_kbps(&info) - u64::from(asked);
        info.bitrate_kbps = granted_kbps(asked, sound, others, viewers).ok_or_else(|| {
            tracing::info!(
                asked,
                others,
                viewers,
                "share refused: the room's share budget is used up"
            );
            ErrorCode::ShareCap
        })?;
        let lowered = info.bitrate_kbps < asked;
        if lowered {
            tracing::info!(
                asked,
                granted = info.bitrate_kbps,
                others,
                viewers,
                "share lowered to fit the room's budget"
            );
        }
        let m = st.members.get_mut(user_id).expect("checked above");
        let began = m.share.replace(info).is_none();
        if began {
            m.codec = ShareCodec::Vp8;
            self.0.sfu.set_sharing(user_id, true);
        }
        self.0.sfu.set_share_sound(user_id, info.sound);
        let tx = m.tx.clone();
        let msg = ServerMsg::PeerShare {
            user_id: user_id.into(),
            share: Some(info),
        };
        // The sharer hears of its own share only when it got less than it asked for, to send at that rate.
        let skip: &[&Outbox] = if lowered { &[] } else { &[&tx] };
        st.tell(&self.0.hub, room, msg, skip);
        if began {
            st.send_watchers(user_id);
        }
        Ok(())
    }

    /// End `user_id`'s screen share, if one runs. Ignored if `session` was replaced.
    pub fn share_stop(&self, user_id: &str, session: u64) {
        self.end_share(user_id, session, None);
    }

    /// The SFU cut `user_id`'s share for going over the rate ceiling: end it for everyone and
    /// tell the sharer why. Ignored if `session` was replaced.
    pub fn cut_share(&self, user_id: &str, session: u64) {
        let why = ServerMsg::Error {
            code: ErrorCode::RateLimited,
            message: "Your screen share sent more than 35 Mbps and was stopped.".into(),
        };
        self.end_share(user_id, session, Some(why));
    }

    /// A moderator (`by`) ends `user_id`'s share as if they had stopped it, and the sharer is
    /// told with `ShareStopped`. Only in a group room `by` can see. False if no such share runs.
    /// Nothing holds afterwards: they may share again.
    pub fn moderator_stop_share(&self, user_id: &str, by: &UserInfo) -> bool {
        let session = {
            let st = self.lock();
            let Some(m) = st.members.get(user_id).filter(|m| m.share.is_some()) else {
                return false;
            };
            match st.rooms.get(&m.room) {
                Some(r) if r.kind != RoomKind::Dm && can_see(by, r) => m.session,
                _ => return false,
            }
        };
        self.end_share(user_id, session, Some(ServerMsg::ShareStopped))
    }

    /// `why` goes to the sharer after the share's end, when they did not ask for the stop.
    /// False if no share ran for this session.
    fn end_share(&self, user_id: &str, session: u64, why: Option<ServerMsg>) -> bool {
        let mut st = self.lock();
        let Some(m) = st.current_mut(user_id, session) else {
            return false;
        };
        if m.share.take().is_none() {
            return false;
        }
        self.0.sfu.set_sharing(user_id, false);
        self.0.sfu.set_share_sound(user_id, false);
        let (room, tx) = (m.room, m.tx.clone());
        let msg = ServerMsg::PeerShare {
            user_id: user_id.into(),
            share: None,
        };
        st.tell(&self.0.hub, room, msg.clone(), &[&tx]);
        if let Some(why) = why {
            tx.send(msg);
            tx.send(why);
        }
        true
    }

    /// `user_id` starts or stops receiving `sharer`'s screen. Ignored if `session` was replaced
    /// or `user_id` is `sharer`. Starting also needs `sharer` in the same call; stopping always
    /// applies, so a viewer's watch is theirs to end even after the sharer left.
    pub fn watch(&self, user_id: &str, session: u64, sharer: &str, on: bool) {
        let mut st = self.lock();
        let Some(m) = st.members.get(user_id) else {
            return;
        };
        if m.session != session
            || user_id == sharer
            || (on && st.members.get(sharer).is_none_or(|s| s.room != m.room))
        {
            return;
        }
        let m = st.members.get_mut(user_id).expect("checked above");
        let changed = if on {
            m.watching.insert(sharer.into())
        } else {
            m.watching.remove(sharer)
        };
        self.0.sfu.watch(user_id, sharer, on);
        if changed {
            st.send_watchers(sharer);
        }
    }

    /// `user_id` points at a spot on `sharer`'s screen: everyone else in the call sees it.
    pub fn point(
        &self,
        user_id: &str,
        session: u64,
        sharer: &str,
        x: f32,
        y: f32,
    ) -> Result<(), ErrorCode> {
        let unit = 0.0..=1.0;
        if !unit.contains(&x) || !unit.contains(&y) {
            return Err(ErrorCode::BadMessage);
        }
        let st = self.lock();
        let Some(m) = st.members.get(user_id) else {
            return Ok(());
        };
        if m.session != session
            || !st
                .members
                .get(sharer)
                .is_some_and(|s| s.room == m.room && s.share.is_some())
        {
            return Ok(());
        }
        let msg = ServerMsg::Point {
            user_id: sharer.into(),
            from: user_id.into(),
            x,
            y,
        };
        let mut b = Broadcast::new(msg);
        for (id, o) in &st.members {
            if o.room == m.room && id != user_id {
                o.tx.send_broadcast(&mut b);
            }
        }
        Ok(())
    }

    /// `user_id` plays soundboard clip `sound_id`: everyone in the call gets `sound_play`, the player too
    /// ([ADR 0018](../../../docs/decisions/0018-soundboard-plays-on-each-client.md)). Sockets without the `soundboard`
    /// feature drop it in their adapter. `Forbidden` while a moderator holds the player muted; nothing when `session`
    /// was replaced.
    pub fn play_sound(&self, user_id: &str, session: u64, sound_id: i64) -> Result<(), ErrorCode> {
        let st = self.lock();
        let Some(m) = st.members.get(user_id).filter(|m| m.session == session) else {
            return Ok(());
        };
        if m.force_muted {
            return Err(ErrorCode::Forbidden);
        }
        let msg = ServerMsg::SoundPlay {
            sound_id,
            user_id: user_id.into(),
        };
        let mut b = Broadcast::new(msg);
        for o in st.members.values().filter(|o| o.room == m.room) {
            o.tx.send_broadcast(&mut b);
        }
        Ok(())
    }

    /// A `tv_*` message from `user_id`, for the TV of their call (ADR 0022). Group rooms only, as shares. Nothing when
    /// `session` was replaced.
    pub fn tv(
        &self,
        user_id: &str,
        session: u64,
        moderator: bool,
        msg: ClientMsg,
    ) -> Result<(), Refused> {
        let who = Asker { user_id, moderator };
        let on = msg == ClientMsg::TvOn;
        self.change_tv(who, session, on, |tv, people| {
            tv.handle(who, msg, people, Instant::now())
        })
    }

    /// `text` as someone typed it in the TV's field (`TvSet::go`). `title`: what YouTube calls the video.
    pub fn tv_go(
        &self,
        user_id: &str,
        session: u64,
        text: &str,
        new_tab: bool,
        title: Option<String>,
    ) -> Result<(), Refused> {
        let who = Asker {
            user_id,
            moderator: false,
        };
        self.change_tv(who, session, false, |tv, people| {
            tv.go(who, text, new_tab, title, people, Instant::now())
        })
    }

    /// Whether `user_id` holds the remote of the TV of their call.
    pub fn holds_remote(&self, user_id: &str) -> bool {
        let st = self.lock();
        let room = st.members.get(user_id).map(|m| m.room);
        room.and_then(|r| st.tvs.get(&r)).and_then(TvSet::holder) == Some(user_id)
    }

    /// `change` the TV of the call `who` is in, and tell everyone what came of it. `on`: a TV that is off comes on first.
    fn change_tv(
        &self,
        who: Asker,
        session: u64,
        on: bool,
        change: impl FnOnce(&mut TvSet, &[&str]) -> Result<Did, Refused>,
    ) -> Result<(), Refused> {
        let mut st = self.lock();
        let Some(room) = st.current_mut(who.user_id, session).map(|m| m.room) else {
            return Ok(());
        };
        if st.rooms.get(&room).is_none_or(|r| r.kind == RoomKind::Dm) {
            return Err((ErrorCode::Forbidden, "The TV is only in group rooms."));
        }
        // Taken out while it changes, so the call can be read; a refusal puts it back as it was.
        let mut tv = match st.tvs.remove(&room) {
            Some(tv) => tv,
            None if on => {
                st.next_tv += 1;
                self.end_tv_later(room, st.next_tv);
                TvSet::new(who.user_id, st.next_tv, Services::default(), Instant::now())
            }
            None => return Err((ErrorCode::BadMessage, "The TV is off.")),
        };
        tv.services = st.services(room);
        let holder = tv.holder().map(str::to_string);
        let did = change(&mut tv, &st.tv_people(room));
        let passed = tv.holder() != holder.as_deref();
        if did != Ok(Did::Off) {
            st.tvs.insert(room, tv);
        }
        if did? != Did::Nothing {
            st.send_tv(room);
            st.after_tv(room, passed);
        }
        st.pass_orders(room);
        Ok(())
    }

    /// The TV's mouse and keyboard, from the person with the remote and nobody else (ADR 0023). Checked for each message,
    /// so nothing gets through after the remote was passed. What is not taken is dropped without an error: a move that was
    /// on its way when the remote passed or the browser closed is nobody's mistake.
    pub fn tv_input(&self, user_id: &str, session: u64, input: TvInput) {
        let mut st = self.lock();
        let Some(room) = st.current_mut(user_id, session).map(|m| m.room) else {
            return;
        };
        let holds = st.tvs.get(&room).and_then(TvSet::holder) == Some(user_id);
        let on = st.tvbox.as_ref().and_then(|b| b.on);
        if holds && input.valid() && on.is_some_and(|on| on.room == room) {
            st.tell_tvbox(ToTv::Input { input });
        }
    }

    /// The TV's machine connected, in place of an earlier connection. Its number, and who it is in a call.
    pub fn tvbox_ready(&self, orders: Orders, files: Vec<String>, tabs_max: u32) -> (u64, String) {
        let old = self.lock().tvbox.as_ref().map(|b| b.id);
        if let Some(old) = old {
            self.tvbox_gone(old);
        }
        let id = self.0.next_session.fetch_add(1, Ordering::Relaxed);
        let user_id = random_hex(16);
        let mut st = self.lock();
        st.tvbox = Some(TvBox {
            id,
            user_id: user_id.clone(),
            orders,
            files,
            tabs_max,
            on: None,
            page: 0,
        });
        st.send_tvs();
        (id, user_id)
    }

    /// The tabs of the machine's browser number `page` changed.
    pub fn tvbox_tabs(&self, id: u64, page: u32, tabs: Vec<TvTab>) {
        let mut st = self.lock();
        let b = st.tvbox.as_ref();
        let b = b.filter(|b| b.id == id && b.page == page);
        let Some(room) = b.and_then(|b| b.on).map(|on| on.room) else {
            return;
        };
        if st.tvs.get_mut(&room).is_some_and(|tv| tv.set_tabs(tabs)) {
            st.send_tv(room);
        }
    }

    /// The connection `id` of the TV's machine ended.
    pub fn tvbox_gone(&self, id: u64) {
        self.tvbox_leave(id);
        let mut st = self.lock();
        if st.tvbox.as_ref().is_some_and(|b| b.id == id) {
            st.drop_tvbox();
        }
    }

    /// The machine shows nothing any more: it leaves its call.
    pub fn tvbox_leave(&self, id: u64) {
        let user = self
            .lock()
            .tvbox
            .as_ref()
            .filter(|b| b.id == id)
            .map(|b| b.user_id.clone());
        if let Some(user) = user {
            self.remove(&user, |_| true, None);
        }
    }

    /// The machine cannot show what is on, or a moderator stopped it: that is off.
    pub fn tvbox_stopped(&self, id: u64) {
        let mut st = self.lock();
        let Some(room) = st
            .tvbox
            .as_ref()
            .filter(|b| b.id == id)
            .and_then(|b| b.on)
            .map(|on| on.room)
        else {
            return;
        };
        if let Some(tv) = st.tvs.get_mut(&room) {
            tv.browser_gone(Instant::now());
            st.send_tv(room);
            st.after_tv(room, false);
        }
    }

    /// The machine joins the call that has its browser on, as "Vesper TV". It is no account: it can only send, and it is
    /// offered nobody's voice or screen. `Joined` is queued on `tx`.
    pub async fn tvbox_join(&self, id: u64, offer: String, tx: Outbox) -> Result<(), ErrorCode> {
        let (user_id, room) = {
            let st = self.lock();
            let b = st
                .tvbox
                .as_ref()
                .filter(|b| b.id == id)
                .ok_or(ErrorCode::Forbidden)?;
            let room =
                b.on.and_then(|on| st.rooms.get(&on.room))
                    .ok_or(ErrorCode::Forbidden)?;
            (b.user_id.clone(), room.clone())
        };
        let user = UserInfo {
            user_id,
            username: "vesper-tv".into(),
            display_name: "Vesper TV".into(),
            accent: String::new(),
            role: Role::Member,
            banned: false,
            bio: String::new(),
            avatar: None,
            ui_accent: None,
        };
        self.enter(&user, &room, offer, 0, tx, As::Tv).await?;
        // The TV may have been turned off while it joined.
        let mut st = self.lock();
        let on = st.tvbox.as_ref().filter(|b| b.id == id).and_then(|b| b.on);
        if on.is_none_or(|on| on.room != room.id) {
            drop(st);
            self.remove(&user.user_id, |_| true, None);
        } else {
            st.send_tv(room.id);
        }
        Ok(())
    }

    /// The machine's picture and sound run: everyone in the call can watch them, as any share.
    pub fn tvbox_share(&self, id: u64, info: ShareInfo) -> Result<(), ErrorCode> {
        let who = {
            let st = self.lock();
            let b = st.tvbox.as_ref().filter(|b| b.id == id);
            b.and_then(|b| Some((b.user_id.clone(), st.members.get(&b.user_id)?.session)))
        };
        let (user_id, session) = who.ok_or(ErrorCode::Forbidden)?;
        self.share_start(&user_id, session, info)
    }

    /// Turn the TV `token` of `room` off once its time is up.
    fn end_tv_later(&self, room: i64, token: u64) {
        let voice = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(TV_LIMIT).await;
            let mut st = voice.lock();
            if st.tvs.get(&room).is_some_and(|tv| tv.token == token) {
                st.tvs.remove(&room);
                st.send_tv(room);
                st.after_tv(room, false);
            }
        });
    }

    /// Everyone in voice in a room for which `visible(room_id)` is true.
    pub fn peers(&self, visible: impl Fn(i64) -> bool) -> Vec<Peer> {
        self.lock()
            .members
            .iter()
            .filter(|(_, m)| visible(m.room))
            .map(|(id, m)| m.peer(id))
            .collect()
    }

    /// Take `user_id` out of voice (moderator kick). False if they were not in voice.
    pub fn kick(&self, user_id: &str) -> bool {
        self.remove(user_id, |_| true, None).is_some()
    }

    /// Set or lift a force-mute and tell the user's sockets with `ForceMuted`. It holds across
    /// leave and rejoin until lifted, or with `for_time` until that much time has passed; a new
    /// force-mute replaces the old one and its time. Lifting does not unmute: the user does that.
    /// The SFU drops their audio while it holds, so a client that ignores it is not heard. True if
    /// the user is in voice now.
    pub fn force_mute(&self, user_id: &str, muted: bool, for_time: Option<Duration>) -> bool {
        let mut st = self.lock();
        let mut until_ms = None;
        if muted {
            let id = st.next_force_mute;
            st.next_force_mute += 1;
            if let Some(d) = for_time {
                let ms = i64::try_from(d.as_millis()).unwrap_or(i64::MAX);
                until_ms = Some(vesper_store::now_ms().saturating_add(ms));
                let (voice, user) = (self.clone(), user_id.to_owned());
                tokio::spawn(async move {
                    tokio::time::sleep(d).await;
                    voice.force_mute_ended(&user, id);
                });
            }
            st.force_muted
                .insert(user_id.into(), ForceMute { until_ms, id });
        } else {
            st.force_muted.remove(user_id);
        }
        self.apply_force_mute(&mut st, user_id, muted, until_ms)
    }

    /// A timed force-mute's time is up: lift it, unless a newer mute or a lift came since.
    fn force_mute_ended(&self, user_id: &str, id: u64) {
        let mut st = self.lock();
        if st.force_muted.get(user_id).is_none_or(|f| f.id != id) {
            return;
        }
        st.force_muted.remove(user_id);
        self.apply_force_mute(&mut st, user_id, false, None);
    }

    fn apply_force_mute(
        &self,
        st: &mut State,
        user_id: &str,
        muted: bool,
        until_ms: Option<i64>,
    ) -> bool {
        // Under the lock, so two force-mutes reach the SFU in the order they change `force_muted`.
        self.0.sfu.set_muted(user_id, muted);
        self.0
            .hub
            .send_user(user_id, ServerMsg::ForceMuted { muted, until_ms });
        let Some(m) = st.members.get_mut(user_id) else {
            return false;
        };
        m.force_muted = muted;
        m.muted |= muted;
        let (room, msg, tx) = (m.room, m.state_msg(user_id), m.tx.clone());
        st.tell(&self.0.hub, room, msg, &[&tx]);
        true
    }

    /// The room list or a role changed: remember the new rooms and take out of voice everyone
    /// who can no longer see their room (or whose room or account is gone, or who is banned).
    pub fn refresh(&self, rooms: &[RoomInfo], users: &[UserInfo]) {
        let lost: Vec<(String, u64)> = {
            let mut st = self.lock();
            st.rooms = rooms.iter().map(|r| (r.id, r.clone())).collect();
            let tv = st.tvbox.as_ref().map(|b| b.user_id.as_str());
            st.members
                .iter()
                .filter(|(id, m)| {
                    // The machine of the TV or of a game is nobody's account: it stays as long as its room is there.
                    if tv == Some(id.as_str()) || st.is_game(id) {
                        return !st.rooms.contains_key(&m.room);
                    }
                    let user = users.iter().find(|u| &u.user_id == *id);
                    let room = st.rooms.get(&m.room);
                    !matches!((user, room), (Some(u), Some(r)) if !u.banned && can_see(u, r))
                })
                .map(|(id, m)| (id.clone(), m.session))
                .collect()
        };
        for (id, session) in lost {
            self.leave(&id, session);
        }
    }

    /// Ask the SFU for an ICE restart of `session` (`restart_ice`), unless it has been replaced. Sent under the lock,
    /// like the answer, so it cannot reach a newer session of the same user.
    pub fn restart_ice(&self, user_id: &str, session: u64) {
        let mut st = self.lock();
        if st.current_mut(user_id, session).is_some() {
            self.0.sfu.restart_ice(user_id);
        }
    }

    /// Pass an SDP answer to the SFU, unless `session` has been replaced: the SFU cannot tell
    /// which offer an answer belongs to.
    pub fn answer(&self, user_id: &str, session: u64, sdp: String) {
        if let Some(m) = self.lock().current_mut(user_id, session) {
            m.offer = None;
            self.0.sfu.answer(user_id, sdp);
        }
    }

    /// Remove `user_id` (only if `which` holds for its member), tell the room and the session's
    /// own socket, and end the SFU session. The SFU leave is sent under the lock: a
    /// rejoin's `remove` takes the same lock before its SFU join, so this Leave can never land
    /// after (and kill) that Join. `joining` is the socket of a rejoin, which gets `Joined`
    /// instead.
    fn remove(
        &self,
        user_id: &str,
        which: impl FnOnce(&Member) -> bool,
        joining: Option<&Outbox>,
    ) -> Option<Member> {
        let mut st = self.lock();
        if !st.members.get(user_id).is_some_and(which) {
            return None;
        }
        let m = st.members.remove(user_id)?;
        self.0.sfu.leave(user_id);
        if st.rings.get(&m.room).is_some_and(|r| r.caller == user_id) {
            self.stop_ring(&mut st, m.room);
        }
        let left = ServerMsg::PeerLeft {
            user_id: user_id.into(),
        };
        let skip: Vec<&Outbox> = [Some(&m.tx), joining].into_iter().flatten().collect();
        st.tell(&self.0.hub, m.room, left.clone(), &skip);
        m.tx.send(left);
        for sharer in &m.watching {
            st.send_watchers(sharer);
        }
        st.left_tv(m.room, user_id);
        self.left_game(&mut st, m.room, user_id);
        Some(m)
    }

    /// Ring the other member of a DM after `caller` joined its voice. Nothing for a room, when the
    /// other member is already in the call, or when a ring is already up. It ends when the caller
    /// leaves, the other member joins or declines, or after the timeout.
    pub fn ring(&self, room: &RoomInfo, caller: &str) {
        if room.kind != RoomKind::Dm {
            return;
        }
        let Some(callee) = room.members.iter().find(|m| *m != caller) else {
            return;
        };
        let id = {
            let mut st = self.lock();
            let in_call = |u: &str| st.members.get(u).is_some_and(|m| m.room == room.id);
            if !in_call(caller) || in_call(callee) || st.rings.contains_key(&room.id) {
                return;
            }
            st.next_ring += 1;
            let id = st.next_ring;
            let ring = Ring {
                id,
                caller: caller.into(),
                callee: callee.clone(),
            };
            st.rings.insert(room.id, ring);
            let msg = ServerMsg::RingStart {
                room_id: room.id,
                user_id: caller.into(),
            };
            self.0.hub.send_user(callee, msg);
            id
        };
        let (voice, room_id) = (self.clone(), room.id);
        tokio::spawn(async move {
            tokio::time::sleep(voice.0.ring_timeout).await;
            let mut st = voice.lock();
            if st.rings.get(&room_id).is_some_and(|r| r.id == id) {
                voice.stop_ring(&mut st, room_id);
            }
        });
    }

    /// `user_id` declines the ring in `room`: it stops for them, the caller stays in the call.
    pub fn decline_ring(&self, user_id: &str, room: i64) {
        let mut st = self.lock();
        if st.rings.get(&room).is_some_and(|r| r.callee == user_id) {
            self.stop_ring(&mut st, room);
        }
    }

    fn stop_ring(&self, st: &mut State, room: i64) {
        if let Some(r) = st.rings.remove(&room) {
            let msg = ServerMsg::RingStop { room_id: room };
            self.0.hub.send_user(&r.callee, msg);
        }
    }

    /// People in voice in `room`, not counting `user_id`, whose join would replace their own.
    fn room_size_without(&self, room: i64, user_id: &str) -> usize {
        self.lock()
            .members
            .iter()
            .filter(|(id, m)| m.room == room && *id != user_id)
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::assert_matches;
    use vesper_sfu::{Sfu, SfuConfig};

    /// Polls the join once: `Some` if it got its locks at once, `None` if it waits.
    fn try_join(locks: &JoinLocks, user: &str, room: i64) -> Option<[OwnedMutexGuard<()>; 2]> {
        use futures_util::FutureExt;
        locks.lock(user, room).now_or_never()
    }

    #[tokio::test]
    async fn a_join_waits_only_for_its_own_room_and_user() {
        let locks = JoinLocks::default();
        let held = try_join(&locks, "a", 1).expect("free locks");
        assert!(
            try_join(&locks, "b", 2).is_some(),
            "another room and user waited"
        );
        assert!(
            try_join(&locks, "b", 1).is_none(),
            "a join into the same room did not wait"
        );
        assert!(
            try_join(&locks, "a", 2).is_none(),
            "a second join by the same user did not wait"
        );
        drop(held);
        assert!(try_join(&locks, "b", 1).is_some(), "the room stayed locked");
        assert!(try_join(&locks, "a", 2).is_some(), "the user stayed locked");
    }

    fn member(tx: Outbox, share: Option<ShareInfo>, session: u64) -> Member {
        Member {
            room: 1,
            name: "n".into(),
            muted: false,
            deafened: false,
            force_muted: false,
            share,
            codec: ShareCodec::Vp8,
            can_sound: false,
            can_play: false,
            watching: HashSet::new(),
            session,
            device: 1,
            tx,
            away: None,
            offer: None,
            sfu_closed: None,
        }
    }

    #[test]
    fn a_share_gets_what_is_left_of_the_budget() {
        assert_eq!(granted_kbps(10_000, 0, 0, 3), Some(10_000));
        assert_eq!(granted_kbps(30_000, 0, 90_000, 3), Some(10_000));
        assert_eq!(
            granted_kbps(5_000, 0, 118_800, 3),
            None,
            "400 kbps left is under the lowest"
        );
        assert_eq!(
            granted_kbps(5_000, 0, 200_000, 3),
            None,
            "over already, after people joined"
        );
        assert_eq!(
            granted_kbps(30_000, 0, 0, 0),
            Some(30_000),
            "nobody to watch"
        );
    }

    /// Runs the tasks that the clock woke, so a timer that fired has done its work.
    async fn settle() {
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn a_timed_force_mute_lifts_and_a_newer_one_cancels_its_timer() {
        let sfu = Sfu::spawn(SfuConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        })
        .unwrap();
        let voice = Voice::new(sfu, Hub::default(), 12, Duration::from_secs(30));
        tokio::time::pause();
        let held = |u: &str| voice.lock().force_muted.contains_key(u);

        voice.force_mute("a", true, Some(Duration::from_secs(60)));
        settle().await; // the timer task starts its sleep
        tokio::time::advance(Duration::from_secs(59)).await;
        settle().await;
        assert!(held("a"), "held before its time");
        tokio::time::advance(Duration::from_secs(2)).await;
        settle().await;
        assert!(!held("a"), "lifted when its time is up");

        voice.force_mute("b", true, Some(Duration::from_secs(60)));
        settle().await;
        voice.force_mute("b", true, None);
        settle().await; // the timer task starts its sleep
        tokio::time::advance(Duration::from_secs(61)).await;
        settle().await;
        assert!(held("b"), "the old timer does not lift a newer mute");
    }

    #[tokio::test]
    async fn stale_session_offers_are_not_forwarded() {
        let sfu = Sfu::spawn(SfuConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        })
        .unwrap();
        let voice = Voice::new(sfu, Hub::default(), 12, Duration::from_secs(30));
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let (tx, mut rx) = crate::hub::outbox();
        let (closed_tx, closed_rx) = oneshot::channel();
        voice.lock().members.insert("u".into(), member(tx, None, 8));
        // Session 7 of "u" is not current: 8 is.
        let pump = tokio::spawn(
            voice
                .clone()
                .forward_events("u".into(), 7, ev_rx, closed_tx),
        );
        ev_tx.send(SfuEvent::Offer("v=0".into())).unwrap();
        ev_tx.send(SfuEvent::Closed).unwrap();
        pump.await.unwrap();
        closed_rx.await.expect("closed signal fires");
        assert!(rx.queue.try_recv().is_err(), "nothing forwarded");
        assert_eq!(*rx.close.borrow(), None, "no close");
        assert!(voice.is_current("u", 8), "the current session stays");
    }

    #[tokio::test]
    async fn cut_share_tells_everyone() {
        let sfu = Sfu::spawn(SfuConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        })
        .unwrap();
        let hub = Hub::default();
        let voice = Voice::new(sfu, hub.clone(), 12, Duration::from_secs(30));
        let (a_tx, mut a_rx) = crate::hub::outbox();
        let (b_tx, mut b_rx) = crate::hub::outbox();
        let bob = UserInfo {
            user_id: "b".repeat(32),
            username: "bob".into(),
            display_name: "bob".into(),
            accent: String::new(),
            role: vesper_protocol::Role::Member,
            banned: false,
            bio: String::new(),
            avatar: None,
            ui_accent: None,
        };
        hub.add(bob, 1, b_tx.clone());
        let info = ShareInfo {
            fps: 30,
            bitrate_kbps: 2000,
            sound: false,
        };
        {
            let mut st = voice.lock();
            st.rooms.insert(
                1,
                RoomInfo {
                    id: 1,
                    ..RoomInfo::default()
                },
            );
            st.members
                .insert("alice".into(), member(a_tx, Some(info), 5));
            st.members.insert("bob".into(), member(b_tx, None, 5));
        }
        voice.cut_share("alice", 5);
        let gone = ServerMsg::PeerShare {
            user_id: "alice".into(),
            share: None,
        };
        assert_eq!(b_rx.try_next().unwrap(), gone);
        assert_eq!(a_rx.try_next().unwrap(), gone);
        assert_matches!(
            a_rx.try_next().unwrap(),
            ServerMsg::Error {
                code: ErrorCode::RateLimited,
                ..
            }
        );
    }

    /// A share's sound comes off what is left for its own picture, and off what other shares get.
    #[test]
    fn share_sound_counts_in_the_rooms_budget() {
        let share = |sound| {
            share_kbps(&ShareInfo {
                fps: 30,
                bitrate_kbps: 30_000,
                sound,
            })
        };
        assert_eq!((share(false), share(true)), (30_000, 30_128));
        // Three viewers; another share takes 90 000 without sound, 90 384 with.
        assert_eq!(granted_kbps(30_000, 0, share(false) * 3, 3), Some(10_000));
        assert_eq!(granted_kbps(30_000, 128, share(false) * 3, 3), Some(9_872));
        assert_eq!(granted_kbps(30_000, 128, share(true) * 3, 3), Some(9_744));
        assert_eq!(granted_kbps(4_000, 128, 0, 0), Some(4_000));
        // Room for the least picture, but not with sound on top.
        assert_eq!(granted_kbps(500, 0, 118_500, 3), Some(500));
        assert_eq!(granted_kbps(500, 128, 118_500, 3), None);
    }

    #[test]
    fn share_settings_are_checked() {
        let ok = |fps, bitrate_kbps| {
            valid_share(&ShareInfo {
                fps,
                bitrate_kbps,
                sound: false,
            })
        };
        assert!(ok(30, 500) && ok(60, 30000) && ok(5, 4000) && ok(15, 4000));
        assert!(!ok(61, 8000) && !ok(60, 499) && !ok(60, 30001) && !ok(0, 8000));
    }
}
