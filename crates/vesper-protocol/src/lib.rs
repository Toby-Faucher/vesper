#![forbid(unsafe_code)]

pub mod api;
pub use api::*;
pub mod passkeys;
pub use passkeys::*;
pub mod sounds;
pub use sounds::*;
pub mod game;
pub mod tv;
pub mod tvbox;
pub use game::*;
pub use tv::*;
pub use tvbox::*;
pub mod compat;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub const MAX_MSG_BYTES: usize = 64 * 1024;

/// The release these types belong to (the workspace version, as the server's `ServerBuild::version`). The desktop
/// app compares it with the server's to say when the server is newer.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The wire protocol this build speaks ([ADR 0017](../../../docs/decisions/0017-protocol-contract.md)). It goes up only in
/// a MAJOR release, and only when a message changes shape or goes away. Everything before 3.0 is protocol 2.
pub const PROTOCOL: u16 = 3;
/// The oldest protocol a server still serves: the one before [`PROTOCOL`] (N-1).
pub const MIN_PROTOCOL: u16 = PROTOCOL - 1;
/// The protocol of a client or server that does not say: every build before the protocol contract.
pub const PROTOCOL_UNSAID: u16 = 2;

/// WebSocket close code: the session is over (logout, revoked device, password change, ban).
/// The client should go back to the login page instead of reconnecting.
pub const CLOSE_SESSION_ENDED: u16 = 4001;
/// WebSocket close code: a moderator disconnected this user.
pub const CLOSE_DISCONNECTED: u16 = 4003;
/// WebSocket close code a client sends when it gives up on a silent socket. The server keeps the client's call for
/// a `resume`, as after a drop. Any other close by the client ends the call at once.
pub const CLOSE_STALLED: u16 = 4004;
/// WebSocket close code: the client's protocol is older than the server's `MIN_PROTOCOL`. It follows one `unsupported`
/// (or, for a client that did not say its protocol, a `hello` it cannot read). The client should not reconnect.
pub const CLOSE_UNSUPPORTED: u16 = 4005;

/// Something a client and server use only when both list it. A socket's features are those both sides list; a
/// protocol 2 socket has none. A message that needs one names it in `ServerMsg::feature` or `ClientMsg::feature`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Feature {
    CustomEmoji,
    Polls,
    Soundboard,
    /// A screen share's sound: a second audio m-line in the join offer, and `sound` in `share_start`
    /// ([ADR 0021](../../../docs/decisions/0021-share-sound.md)).
    ShareSound,
    /// The call's shared TV (ADR 0022).
    Tv,
    /// The TV's one field and its browser's tabs (ADR 0024): `tv_go` and `tv_tab`.
    TvTabs,
    /// A game in the call that one person plays (ADR 0026), and a data channel in the join offer for the pad. Only a server
    /// with `VESPER_GAME_TOKEN_SHA256` lists it.
    Game,
    /// This app shows a screen share in H.264 (ADR 0027), and one that shares follows `share_codec`. An app lists it only where
    /// it can decode that. Only a server with `VESPER_SHARE_H264` lists it.
    ShareH264,
}

impl Feature {
    pub const ALL: [Feature; 8] = [
        Feature::CustomEmoji,
        Feature::Polls,
        Feature::Soundboard,
        Feature::ShareSound,
        Feature::Tv,
        Feature::TvTabs,
        Feature::Game,
        Feature::ShareH264,
    ];

    /// The name on the wire and in the upgrade URL.
    pub fn name(self) -> &'static str {
        match self {
            Feature::CustomEmoji => "custom_emoji",
            Feature::Polls => "polls",
            Feature::Soundboard => "soundboard",
            Feature::ShareSound => "share_sound",
            Feature::Tv => "tv",
            Feature::TvTabs => "tv_tabs",
            Feature::Game => "game",
            Feature::ShareH264 => "share_h264",
        }
    }

    pub fn from_name(s: &str) -> Option<Feature> {
        Feature::ALL.into_iter().find(|f| f.name() == s)
    }
}

/// A running screen share: the frame rate and video bitrate its sender chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ShareInfo {
    pub fps: u8,
    pub bitrate_kbps: u32,
    /// The share has sound, which goes to its watchers with the picture. False from an older server.
    #[serde(default)]
    pub sound: bool,
}

/// What a screen share's picture is encoded in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ShareCodec {
    Vp8,
    H264,
}

/// Someone in a voice room. `user_id` is the account id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Peer {
    pub user_id: String,
    pub name: String,
    #[ts(type = "number")]
    pub room_id: i64,
    pub muted: bool,
    pub deafened: bool,
    pub force_muted: bool,
    /// Set while this person shares their screen.
    #[serde(default)]
    pub share: Option<ShareInfo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ErrorCode {
    RoomFull,
    BadMessage,
    Forbidden,
    RateLimited,
    /// A screen share would take the room's shares over the server's total.
    ShareCap,
    /// The server failed (a store error). The cause is in the server log.
    Internal,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum ClientMsg {
    /// `offer` has one audio m-line (the voice) and at most one video m-line (the screen). With `share_sound` it may have a
    /// second audio m-line, the share's sound.
    Join {
        #[ts(type = "number")]
        room_id: i64,
        offer: String,
    },
    Answer {
        sdp: String,
    },
    SetVoiceState {
        muted: bool,
        deafened: bool,
    },
    /// Start sharing the screen, or change the settings of a share that runs.
    ShareStart {
        fps: u8,
        bitrate_kbps: u32,
        /// Send the share's sound too. Only a client whose join offer had the second audio m-line can: from another one
        /// the share starts without.
        #[serde(default)]
        sound: bool,
    },
    ShareStop,
    /// Start or stop receiving `user_id`'s screen share.
    Watch {
        user_id: String,
        on: bool,
    },
    /// Point at a spot on `user_id`'s shared screen. `x` and `y` run from 0 to 1.
    Point {
        user_id: String,
        x: f32,
        y: f32,
    },
    Leave,
    /// Connectivity check: a voice session that is not shown to anyone.
    Check {
        offer: String,
    },
    Typing {
        #[ts(type = "number")]
        room_id: i64,
    },
    /// Silence the ring of a DM call for this user. The caller stays in the call.
    DeclineRing {
        #[ts(type = "number")]
        room_id: i64,
    },
    /// Heartbeat: the server answers `pong` at once. Clients send one every 10 s.
    Ping,
    /// Take back the call of a socket that dropped. `session` is from its `joined`; `muted` and `deafened` are the
    /// state now. Answered with `resumed`, or `resume_failed` (then join again).
    Resume {
        #[ts(type = "number")]
        room_id: i64,
        #[ts(type = "number")]
        session: u64,
        muted: bool,
        deafened: bool,
    },
    /// The call's media connection is lost, or the network changed (`joined` said `ice_restart`). The SFU sends an `offer`
    /// with new ICE credentials (an ICE restart, RFC 8445 section 9), at once, or once an outstanding offer is answered.
    /// Answer it as any offer. The call, its tracks and its DTLS session stay. A session that does not connect again
    /// within 15 s of that answer ends, as a lost one does.
    RestartIce,
    /// Play a soundboard clip for everyone in this socket's call. Needs `soundboard`. Answered with `sound_play` to the
    /// whole call, or `error` (`rate_limited`, or `bad_message` for a clip that is gone or when not in a call).
    PlaySound {
        #[ts(type = "number")]
        sound_id: i64,
    },
    /// Turn on the TV of this socket's call (ADR 0022). Whoever does holds the remote. Every `tv_*` message needs `tv`
    /// and a call in a group room, and is answered with `tv_state` to the whole call, or `error`.
    TvOn,
    /// Turn it off. The holder may, anyone while nobody holds the remote, and a moderator.
    TvOff,
    /// Suggest something. The person who suggests votes for it too. The same thing again is a vote for the first one.
    TvSuggest {
        kind: TvKind,
        target: String,
        title: String,
    },
    /// Vote for a suggestion, or take the vote back. With votes from more than half of the call it opens.
    TvVote {
        item_id: u32,
        on: bool,
    },
    /// Take a suggestion off the list: your own, or any while you hold the remote.
    TvRemove {
        item_id: u32,
    },
    /// Holder: open a suggestion that has the most votes (a tie counts), without waiting for more than half.
    TvOpen {
        item_id: u32,
    },
    /// Holder: close what is on.
    TvClose,
    /// Holder: hand the remote to someone in the call.
    TvPass {
        user_id: String,
    },
    /// Take a remote nobody holds. A moderator may take it from the holder.
    TvTake,
    /// Holder: play or pause at a position. A skip is the same message with a new position.
    TvSet {
        playing: bool,
        #[ts(type = "number")]
        position_ms: i64,
    },
    /// What someone typed in the TV's one field: a link, a file's name or words to search for. The server finds out which.
    /// The holder goes there at once, in a new tab of the browser with `new_tab`; from anyone else it is a suggestion.
    TvGo {
        text: String,
        new_tab: bool,
    },
    /// Holder: show or close a tab of the TV's browser.
    TvTab {
        tab: u32,
        to: TvTabTo,
    },
    /// Holder: the TV's mouse and keyboard, while its browser is on.
    TvInput {
        input: TvInput,
    },
    /// Moderator: bring the game in (ADR 0026). Every `game_*` message needs `game` and a call in a group room, and is answered
    /// with `game_state` to the whole call, or `error`.
    GameOn,
    /// Take it out again. Whoever brought it in may, and a moderator.
    GameOff,
    /// Give the pad to `user_id`: whoever brought the game in may. With none, take it back: they, a moderator and the one who
    /// has it may.
    GamePad {
        user_id: Option<String>,
    },
}

impl ClientMsg {
    /// The feature a socket must have for the server to take this message. No catch-all: a new message names one, or
    /// `None` when protocol 2 clients may send it too ([ADR 0017](../../../docs/decisions/0017-protocol-contract.md)).
    pub fn feature(&self) -> Option<Feature> {
        match self {
            ClientMsg::Join { offer, .. } | ClientMsg::Check { offer } => {
                offers_share_sound(offer).then_some(Feature::ShareSound)
            }
            ClientMsg::Answer { .. }
            | ClientMsg::SetVoiceState { .. }
            | ClientMsg::ShareStart { .. }
            | ClientMsg::ShareStop
            | ClientMsg::Watch { .. }
            | ClientMsg::Point { .. }
            | ClientMsg::Leave
            | ClientMsg::Typing { .. }
            | ClientMsg::DeclineRing { .. }
            | ClientMsg::Ping
            | ClientMsg::Resume { .. }
            | ClientMsg::RestartIce => None,
            ClientMsg::PlaySound { .. } => Some(Feature::Soundboard),
            ClientMsg::TvOn
            | ClientMsg::TvOff
            | ClientMsg::TvSuggest { .. }
            | ClientMsg::TvVote { .. }
            | ClientMsg::TvRemove { .. }
            | ClientMsg::TvOpen { .. }
            | ClientMsg::TvClose
            | ClientMsg::TvPass { .. }
            | ClientMsg::TvTake
            | ClientMsg::TvSet { .. }
            | ClientMsg::TvInput { .. } => Some(Feature::Tv),
            ClientMsg::TvGo { .. } | ClientMsg::TvTab { .. } => Some(Feature::TvTabs),
            ClientMsg::GameOn | ClientMsg::GameOff | ClientMsg::GamePad { .. } => {
                Some(Feature::Game)
            }
        }
    }
}

/// Whether an SDP offer has the second audio m-line of [`Feature::ShareSound`].
fn offers_share_sound(sdp: &str) -> bool {
    sdp.lines().filter(|l| l.starts_with("m=audio ")).count() > 1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum ServerMsg {
    /// The first message on every socket. `rooms` and `voice` hold only what this user can see.
    /// `protocol` and `features` are what the server picked for this socket; a server from before the protocol contract
    /// sends neither (protocol 2, no features).
    Hello {
        me: Me,
        users: Vec<UserInfo>,
        rooms: Vec<RoomInfo>,
        voice: Vec<Peer>,
        unread: Vec<Unread>,
        #[serde(default = "protocol_unsaid")]
        protocol: u16,
        #[serde(default)]
        features: Vec<Feature>,
    },
    /// The client's protocol is too old for this server. The socket closes with `CLOSE_UNSUPPORTED` next.
    Unsupported {
        /// The protocol the client asked for.
        protocol: u16,
        min_protocol: u16,
        server: ServerBuild,
    },
    Joined {
        user_id: String,
        answer: String,
        peers: Vec<Peer>,
        /// This call's number, for `resume`. 0 (no resume) from an older server.
        #[serde(default)]
        #[ts(type = "number")]
        session: u64,
        /// The server takes `restart_ice` for this call. False from an older server.
        #[serde(default)]
        ice_restart: bool,
    },
    /// The call is back on this socket, on the same media session. `peers` is everyone in the call now, you too. An
    /// SFU offer left unanswered meanwhile follows.
    Resumed {
        peers: Vec<Peer>,
    },
    /// No call to take back (it ended, or it is not this device's): join again.
    ResumeFailed,
    /// The answer to `ping`.
    Pong,
    Offer {
        sdp: String,
    },
    PeerJoined {
        peer: Peer,
    },
    PeerLeft {
        user_id: String,
    },
    PeerState {
        user_id: String,
        muted: bool,
        deafened: bool,
        force_muted: bool,
    },
    /// Someone started, changed or stopped (`None`) a screen share.
    PeerShare {
        user_id: String,
        share: Option<ShareInfo>,
    },
    /// To a sharer: how many people watch the share.
    Watchers {
        count: u32,
    },
    /// Someone pointed at `user_id`'s shared screen.
    Point {
        user_id: String,
        from: String,
        x: f32,
        y: f32,
    },
    /// The rooms this user can see, after any change.
    RoomsChanged {
        rooms: Vec<RoomInfo>,
    },
    UserUpdated {
        user: UserInfo,
    },
    /// Someone signed up. Sent to every socket: every member sees the user list.
    UserCreated {
        user: UserInfo,
    },
    /// To every socket of the user: a moderator muted them (or lifted it). `until_ms` (Unix ms)
    /// is when a timed force-mute lifts on its own; missing while it holds until lifted.
    ForceMuted {
        muted: bool,
        #[serde(default)]
        #[ts(optional, type = "number | null")]
        until_ms: Option<i64>,
    },
    /// To a sharer, after its own `PeerShare` with no share: a moderator stopped the share.
    ShareStopped,
    /// A new message in a room this user can see.
    MessageNew {
        message: Message,
    },
    /// An edit, delete, reaction or pin change: the whole message.
    MessageUpdated {
        message: Message,
    },
    /// Someone is typing in a room. There is no stop event: clients drop it after 5 s.
    Typing {
        #[ts(type = "number")]
        room_id: i64,
        user_id: String,
    },
    /// This user's read marker moved (sent to all of their sockets).
    Read {
        #[ts(type = "number")]
        room_id: i64,
        #[ts(type = "number")]
        last_read_id: i64,
    },
    Error {
        code: ErrorCode,
        message: String,
    },
    /// Someone started voice in a DM with this user. Sent to this user's open sockets only.
    RingStart {
        #[ts(type = "number")]
        room_id: i64,
        /// The caller's account id.
        user_id: String,
    },
    /// The ring is over: the caller left, someone joined or declined, or it timed out.
    RingStop {
        #[ts(type = "number")]
        room_id: i64,
    },
    /// The custom emoji changed (one was added or deleted): all of them now, by name.
    EmojiChanged {
        emoji: Vec<CustomEmoji>,
    },
    /// To everyone in a call, the player too: play this clip now ([ADR 0018](../../../docs/decisions/0018-soundboard-plays-on-each-client.md)).
    /// `user_id` is who played it.
    SoundPlay {
        #[ts(type = "number")]
        sound_id: i64,
        user_id: String,
    },
    /// To every socket: the clips after one was added, renamed or removed. Oldest first.
    SoundsChanged {
        sounds: Vec<Sound>,
    },
    /// Someone voted, changed or took back a vote on a poll: the whole poll now. Only a server up to 3.0.1 sends it; a newer one
    /// sends `message_updated`, which carries the message's `updated_at`. Clients read both.
    PollUpdated {
        #[ts(type = "number")]
        room_id: i64,
        #[ts(type = "number")]
        message_id: i64,
        poll: Poll,
    },
    /// To everyone in a call: its TV after any change, or none once it is off. Also after `joined` when one is on, and
    /// after every `resumed`.
    TvState {
        #[ts(type = "number")]
        room_id: i64,
        tv: Option<Tv>,
    },
    /// To everyone in a call: its game after any change, or none once it is gone. Also after `joined` when one is in, and
    /// after every `resumed`.
    GameState {
        #[ts(type = "number")]
        room_id: i64,
        game: Option<Game>,
    },
    /// To a sharer: the codec its share may be in from now on. Every share starts in `vp8`, without this message. `h264` means
    /// everyone who watches shows it, and is an offer: a sharer without a good encoder for it stays with VP8. `vp8` is
    /// not: someone who watches shows nothing else.
    ShareCodec {
        codec: ShareCodec,
    },
}

pub(crate) fn protocol_unsaid() -> u16 {
    PROTOCOL_UNSAID
}

impl ServerMsg {
    /// The feature a socket must have to get this message; without it the socket's adapter drops it. No catch-all: a
    /// new message names one, or `None` when a protocol 2 client can read it
    /// ([ADR 0017](../../../docs/decisions/0017-protocol-contract.md)).
    pub fn feature(&self) -> Option<Feature> {
        match self {
            ServerMsg::Hello { .. }
            | ServerMsg::Unsupported { .. }
            | ServerMsg::Joined { .. }
            | ServerMsg::Resumed { .. }
            | ServerMsg::ResumeFailed
            | ServerMsg::Pong
            | ServerMsg::Offer { .. }
            | ServerMsg::PeerJoined { .. }
            | ServerMsg::PeerLeft { .. }
            | ServerMsg::PeerState { .. }
            | ServerMsg::PeerShare { .. }
            | ServerMsg::Watchers { .. }
            | ServerMsg::Point { .. }
            | ServerMsg::RoomsChanged { .. }
            | ServerMsg::UserUpdated { .. }
            | ServerMsg::UserCreated { .. }
            | ServerMsg::ForceMuted { .. }
            | ServerMsg::ShareStopped
            | ServerMsg::MessageNew { .. }
            | ServerMsg::MessageUpdated { .. }
            | ServerMsg::Typing { .. }
            | ServerMsg::Read { .. }
            | ServerMsg::Error { .. }
            | ServerMsg::RingStart { .. }
            | ServerMsg::RingStop { .. } => None,
            ServerMsg::EmojiChanged { .. } => Some(Feature::CustomEmoji),
            ServerMsg::SoundPlay { .. } | ServerMsg::SoundsChanged { .. } => {
                Some(Feature::Soundboard)
            }
            ServerMsg::PollUpdated { .. } => Some(Feature::Polls),
            ServerMsg::TvState { .. } => Some(Feature::Tv),
            ServerMsg::GameState { .. } => Some(Feature::Game),
            ServerMsg::ShareCodec { .. } => Some(Feature::ShareH264),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_roundtrips_json() {
        let m = ClientMsg::Join {
            room_id: 1,
            offer: "o".into(),
        };
        let s = serde_json::to_string(&m).unwrap();
        assert!(s.contains(r#""type":"join""#));
        assert_eq!(serde_json::from_str::<ClientMsg>(&s).unwrap(), m);
    }

    #[test]
    fn restart_ice_is_a_bare_type() {
        let s = serde_json::to_string(&ClientMsg::RestartIce).unwrap();
        assert_eq!(s, r#"{"type":"restart_ice"}"#);
        assert_eq!(
            serde_json::from_str::<ClientMsg>(&s).unwrap(),
            ClientMsg::RestartIce
        );
    }

    #[test]
    fn joined_from_an_older_server_takes_no_restart() {
        let old = r#"{"type":"joined","user_id":"u","answer":"a","peers":[],"session":3}"#;
        let ServerMsg::Joined { ice_restart, .. } = serde_json::from_str(old).unwrap() else {
            panic!("not joined");
        };
        assert!(!ice_restart);
        let new = ServerMsg::Joined {
            user_id: "u".into(),
            answer: "a".into(),
            peers: vec![],
            session: 3,
            ice_restart: true,
        };
        let s = serde_json::to_string(&new).unwrap();
        assert!(s.contains(r#""ice_restart":true"#));
        assert_eq!(serde_json::from_str::<ServerMsg>(&s).unwrap(), new);
    }

    #[test]
    fn unknown_type_is_error() {
        assert!(serde_json::from_str::<ClientMsg>(r#"{"type":"nope"}"#).is_err());
    }

    #[test]
    fn export_ts_bindings() {
        // explicit export: the generated export_bindings_* tests run in parallel with this one
        ClientMsg::export().unwrap();
        let p =
            std::path::Path::new(&std::env::var("TS_RS_EXPORT_DIR").unwrap()).join("ClientMsg.ts");
        assert!(p.exists(), "{p:?}");
    }
}
