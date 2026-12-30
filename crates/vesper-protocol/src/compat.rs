//! The protocol contract's one adapter ([ADR 0017](../../../docs/decisions/0017-protocol-contract.md)).
//!
//! A socket's [`Wire`] is fixed when it opens: the protocol it speaks and the features it has. The server builds
//! current messages only and sends each through [`Wire::adapt`], which returns the message as that socket reads it, or
//! nothing. What the socket sends goes through [`Wire::accept`]. Nothing else in the server checks a version.
//!
//! When a message changes shape in protocol 3, its protocol 2 shape is frozen in [`v2`] and `adapt` converts to it.
//! When protocol 2 is no longer served, `v2` goes.

use crate::{
    ClientMsg, Feature, MIN_PROTOCOL, Message, PROTOCOL, PROTOCOL_UNSAID, ServerBuild, ServerMsg,
    emoji_token,
};

/// A set of [`Feature`]s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Features(u16);

impl Features {
    pub const NONE: Features = Features(0);

    /// Every feature this build has.
    pub fn all() -> Features {
        Feature::ALL.into_iter().collect()
    }

    /// From the upgrade URL's `features`: names joined by commas. Names this build does not know are skipped, so a
    /// newer client can ask for more.
    pub fn parse(s: &str) -> Features {
        s.split(',').filter_map(Feature::from_name).collect()
    }

    pub fn has(self, f: Feature) -> bool {
        self.0 & Self::bit(f) != 0
    }

    pub fn and(self, other: Features) -> Features {
        Features(self.0 & other.0)
    }

    /// In the order of [`Feature::ALL`].
    pub fn list(self) -> Vec<Feature> {
        Feature::ALL.into_iter().filter(|f| self.has(*f)).collect()
    }

    /// The upgrade URL's `features` value.
    pub fn query(self) -> String {
        let names: Vec<_> = self.list().into_iter().map(Feature::name).collect();
        names.join(",")
    }

    pub fn without(self, f: Feature) -> Features {
        Features(self.0 & !Self::bit(f))
    }

    fn bit(f: Feature) -> u16 {
        1 << (f as u8)
    }
}

impl FromIterator<Feature> for Features {
    fn from_iter<I: IntoIterator<Item = Feature>>(it: I) -> Features {
        Features(it.into_iter().fold(0, |acc, f| acc | Features::bit(f)))
    }
}

/// What one socket speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wire {
    protocol: u16,
    features: Features,
}

/// Why an upgrade's `protocol` and `features` were not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// `protocol` is not a number: 400.
    BadProtocol,
    /// Older than [`MIN_PROTOCOL`]: the socket gets [`TooOld::frame`] and closes with `CLOSE_UNSUPPORTED`.
    TooOld(TooOld),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooOld {
    /// The protocol the client asked for; `None` when it did not say (a build before the contract).
    pub asked: Option<u16>,
}

impl TooOld {
    /// The one text frame a too old client gets before the close. A client that said its protocol reads
    /// `unsupported`. One that did not (built before the contract) does not know that word, but it does know that a
    /// `hello` it cannot read means "this app cannot talk to this server" (the desktop app since v2.1.0), so it gets
    /// a `hello` with only `unsupported` in it.
    pub fn frame(&self, server: ServerBuild) -> String {
        let protocol = self.asked.unwrap_or(PROTOCOL_UNSAID);
        let msg = ServerMsg::Unsupported {
            protocol,
            min_protocol: MIN_PROTOCOL,
            server,
        };
        match self.asked {
            Some(_) => serde_json::to_string(&msg).expect("ServerMsg serialises"),
            None => {
                let mut v = serde_json::to_value(&msg).expect("ServerMsg serialises");
                if let Some(o) = v.as_object_mut() {
                    o.remove("type");
                }
                serde_json::json!({ "type": "hello", "unsupported": v }).to_string()
            }
        }
    }
}

impl Wire {
    /// What this build speaks, with every feature it has: the web app's and the desktop app's own wire.
    pub fn current() -> Wire {
        Wire {
            protocol: PROTOCOL,
            features: Features::all(),
        }
    }

    /// The server's pick for an upgrade with these query values: `min(asked, PROTOCOL)`, and the features both sides
    /// list. No `protocol` is protocol 2. A protocol 2 socket has no features.
    pub fn negotiate(protocol: Option<&str>, features: Option<&str>) -> Result<Wire, Refusal> {
        let asked = match protocol {
            None => None,
            Some(p) => Some(p.parse::<u16>().map_err(|_| Refusal::BadProtocol)?),
        };
        let speak = asked.unwrap_or(PROTOCOL_UNSAID).min(PROTOCOL);
        if speak < MIN_PROTOCOL {
            return Err(Refusal::TooOld(TooOld { asked }));
        }
        let features = if speak >= 3 {
            Features::parse(features.unwrap_or("")).and(Features::all())
        } else {
            Features::NONE
        };
        Ok(Wire {
            protocol: speak,
            features,
        })
    }

    /// The wire of a REST request, from its `Vesper-Protocol` header. REST has no feature list: a client that says
    /// protocol 3 or later gets every feature this build has (the web app asks for all of them, and the desktop app for
    /// all it knows, which in 3.x is the same list). No header, or one that is not a number, is protocol 2.
    pub fn rest(protocol: Option<&str>) -> Wire {
        match protocol.and_then(|p| p.trim().parse::<u16>().ok()) {
            Some(p) if p >= 3 => Wire::current(),
            _ => Wire {
                protocol: PROTOCOL_UNSAID,
                features: Features::NONE,
            },
        }
    }

    /// What a client learns from `hello`: the protocol and features the server picked.
    pub fn from_hello(protocol: u16, features: &[Feature]) -> Wire {
        Wire {
            protocol,
            features: features.iter().copied().collect(),
        }
    }

    pub fn protocol(&self) -> u16 {
        self.protocol
    }

    pub fn features(&self) -> Features {
        self.features
    }

    pub fn has(&self, f: Feature) -> bool {
        self.features.has(f)
    }

    /// This wire on a server that has `f` turned off: the socket is told of no such feature, and has none.
    pub fn without(self, f: Feature) -> Wire {
        Wire {
            features: self.features.without(f),
            ..self
        }
    }

    /// `msg` as this socket reads it, or `None` when it must not get it (a feature it does not have).
    pub fn adapt(&self, msg: ServerMsg) -> Option<ServerMsg> {
        if msg.feature().is_some_and(|f| !self.has(f)) {
            return None;
        }
        let msg = match msg {
            ServerMsg::MessageNew { message } => ServerMsg::MessageNew {
                message: self.message(message),
            },
            ServerMsg::MessageUpdated { message } => ServerMsg::MessageUpdated {
                message: self.message(message),
            },
            m => m,
        };
        match self.protocol {
            2 => v2::adapt(msg),
            _ => Some(msg),
        }
    }

    /// A message as this socket or request reads it: without what needs a feature it does not have. Without
    /// `custom_emoji` the `:name:` reactions go (a `:name:` in the body is left as text). Without `polls` a poll becomes
    /// text in the body: the question and its options, with no votes.
    pub fn message(&self, mut m: Message) -> Message {
        if !self.has(Feature::CustomEmoji) {
            m.reactions.retain(|r| emoji_token(&r.emoji).is_none());
        }
        if !self.has(Feature::Polls)
            && let Some(p) = m.poll.take()
        {
            m.body = p.as_text();
        }
        m
    }

    /// Whether the server takes `msg` from this socket: not when it needs a feature the socket does not have.
    pub fn accept(&self, msg: &ClientMsg) -> bool {
        msg.feature().is_none_or(|f| self.has(f))
    }
}

/// Protocol 2: the wire of v2.1.0 to v2.5.x, the last before the contract.
pub mod v2 {
    use crate::ServerMsg;

    /// Every `type` a protocol 2 client knows from the server. Frozen: a protocol 2 socket gets nothing else.
    pub const SERVER_TYPES: [&str; 24] = [
        "hello",
        "joined",
        "resumed",
        "resume_failed",
        "pong",
        "offer",
        "peer_joined",
        "peer_left",
        "peer_state",
        "peer_share",
        "watchers",
        "point",
        "rooms_changed",
        "user_updated",
        "user_created",
        "force_muted",
        "share_stopped",
        "message_new",
        "message_updated",
        "typing",
        "read",
        "error",
        "ring_start",
        "ring_stop",
    ];

    /// Every `type` a protocol 2 client may send. Frozen.
    pub const CLIENT_TYPES: [&str; 14] = [
        "join",
        "answer",
        "set_voice_state",
        "share_start",
        "share_stop",
        "watch",
        "point",
        "leave",
        "check",
        "typing",
        "decline_ring",
        "ping",
        "resume",
        "restart_ice",
    ];

    /// A current message in its protocol 2 shape. No message has changed shape since protocol 2 yet; when one does,
    /// its old shape is frozen in this module and converted to here. `unsupported` goes out through
    /// [`super::TooOld::frame`], never through a socket's adapter.
    pub(super) fn adapt(msg: ServerMsg) -> Option<ServerMsg> {
        match msg {
            ServerMsg::Unsupported { .. } => None,
            m => Some(m),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ErrorCode, Me, Role, UserInfo};
    use ts_rs::TS;

    fn build() -> ServerBuild {
        ServerBuild {
            version: "3.0.0".into(),
            build: "abc".into(),
            protocol: PROTOCOL,
            min_protocol: MIN_PROTOCOL,
        }
    }

    /// The `type` tags in a tagged enum's TypeScript declaration.
    fn tags(decl: &str) -> Vec<String> {
        decl.split("\"type\": \"")
            .skip(1)
            .map(|s| s.split('"').next().unwrap().to_string())
            .collect()
    }

    /// One message of each new `type`, for the guard test.
    fn server_sample(t: &str) -> ServerMsg {
        match t {
            "unsupported" => ServerMsg::Unsupported {
                protocol: 1,
                min_protocol: MIN_PROTOCOL,
                server: build(),
            },
            "sound_play" => ServerMsg::SoundPlay {
                sound_id: 1,
                user_id: "a".repeat(32),
            },
            "emoji_changed" => ServerMsg::EmojiChanged { emoji: vec![] },
            "sounds_changed" => ServerMsg::SoundsChanged { sounds: vec![] },
            "poll_updated" => ServerMsg::PollUpdated {
                room_id: 1,
                message_id: 1,
                poll: crate::Poll {
                    question: "q".into(),
                    options: vec![],
                },
            },
            "tv_state" => ServerMsg::TvState {
                room_id: 1,
                tv: None,
            },
            "game_state" => ServerMsg::GameState {
                room_id: 1,
                game: None,
            },
            "share_codec" => ServerMsg::ShareCodec {
                codec: crate::ShareCodec::H264,
            },
            _ => panic!("no sample for server message {t}: add one"),
        }
    }

    fn client_sample(t: &str) -> ClientMsg {
        match t {
            "play_sound" => ClientMsg::PlaySound { sound_id: 1 },
            "tv_on" => ClientMsg::TvOn,
            "tv_off" => ClientMsg::TvOff,
            "tv_suggest" => ClientMsg::TvSuggest {
                kind: crate::TvKind::Countdown,
                target: String::new(),
                title: "t".into(),
            },
            "tv_vote" => ClientMsg::TvVote {
                item_id: 1,
                on: true,
            },
            "tv_remove" => ClientMsg::TvRemove { item_id: 1 },
            "tv_open" => ClientMsg::TvOpen { item_id: 1 },
            "tv_close" => ClientMsg::TvClose,
            "tv_pass" => ClientMsg::TvPass {
                user_id: "b".repeat(32),
            },
            "tv_take" => ClientMsg::TvTake,
            "tv_input" => ClientMsg::TvInput {
                input: crate::TvInput::Nav {
                    to: crate::TvNav::Back,
                },
            },
            "tv_go" => ClientMsg::TvGo {
                text: "example.com".into(),
                new_tab: true,
            },
            "tv_tab" => ClientMsg::TvTab {
                tab: 1,
                to: crate::TvTabTo::Show,
            },
            "tv_set" => ClientMsg::TvSet {
                playing: true,
                position_ms: 0,
            },
            "game_on" => ClientMsg::GameOn,
            "game_off" => ClientMsg::GameOff,
            "game_pad" => ClientMsg::GamePad { user_id: None },
            _ => panic!("no sample for client message {t}: add one"),
        }
    }

    /// N-1: a 2.x app never gets a soundboard message, and the server never takes one from it. A protocol 3 socket
    /// without the feature is treated the same.
    #[test]
    fn only_a_socket_with_the_soundboard_gets_its_messages() {
        let play = server_sample("sound_play");
        let changed = server_sample("sounds_changed");
        let ask = client_sample("play_sound");
        for w in [
            Wire::negotiate(None, Some("soundboard")).unwrap(),
            Wire::negotiate(Some("2"), Some("soundboard")).unwrap(),
            Wire::negotiate(Some("3"), Some("custom_emoji,polls")).unwrap(),
        ] {
            assert_eq!(w.adapt(play.clone()), None, "{w:?}");
            assert_eq!(w.adapt(changed.clone()), None, "{w:?}");
            assert!(!w.accept(&ask), "{w:?}");
        }
        let w3 = Wire::negotiate(Some("3"), Some("soundboard")).unwrap();
        assert_eq!(w3.adapt(play.clone()), Some(play));
        assert_eq!(w3.adapt(changed.clone()), Some(changed));
        assert!(w3.accept(&ask));
    }

    /// `sound` is a field older clients ignore, and one they do not send. An offer with a second audio m-line needs the
    /// feature: without it the server refuses the join as it always did.
    #[test]
    fn share_sound_needs_its_feature_only_in_the_offer() {
        #[derive(serde::Deserialize)]
        struct OldShareInfo {
            fps: u8,
            bitrate_kbps: u32,
        }
        let info = crate::ShareInfo {
            fps: 30,
            bitrate_kbps: 4_000,
            sound: true,
        };
        let old: OldShareInfo =
            serde_json::from_str(&serde_json::to_string(&info).unwrap()).unwrap();
        assert_eq!((old.fps, old.bitrate_kbps), (30, 4_000));
        let ClientMsg::ShareStart { sound, .. } =
            serde_json::from_str(r#"{"type":"share_start","fps":30,"bitrate_kbps":4000}"#).unwrap()
        else {
            panic!("not share_start");
        };
        assert!(!sound);

        let sdp = |lines: &[&str]| lines.join("\r\n");
        let plain = sdp(&["v=0", "m=audio 9 X 111", "a=mid:0", "m=video 9 X 96"]);
        let with = sdp(&[&plain, "m=audio 9 X 111", "a=mid:2"]);
        let msgs = |offer: &str| {
            [
                ClientMsg::Join {
                    room_id: 1,
                    offer: offer.into(),
                },
                ClientMsg::Check {
                    offer: offer.into(),
                },
            ]
        };
        let old = [
            Wire::negotiate(None, None).unwrap(),
            Wire::negotiate(Some("3"), Some("custom_emoji,polls,soundboard")).unwrap(),
        ];
        for w in old {
            assert!(msgs(&plain).iter().all(|m| w.accept(m)), "{w:?}");
            assert!(!msgs(&with).iter().any(|m| w.accept(m)), "{w:?}");
        }
        let new = Wire::negotiate(Some("3"), Some("share_sound")).unwrap();
        assert!(
            msgs(&with)
                .iter()
                .chain(&msgs(&plain))
                .all(|m| new.accept(m))
        );
    }

    /// A server with games off is, to every client, the server from before there were games.
    #[test]
    fn a_feature_turned_off_is_not_there() {
        let asked: Vec<_> = Feature::ALL.map(Feature::name).to_vec();
        let on = Wire::negotiate(Some("3"), Some(&asked.join(","))).unwrap();
        let off = on.without(Feature::Game);
        assert!(on.has(Feature::Game) && on.accept(&ClientMsg::GameOn));
        assert!(!off.features().list().contains(&Feature::Game));
        assert_eq!(off.features().list().len(), Feature::ALL.len() - 1);
        assert!(!off.accept(&ClientMsg::GameOn));
        assert_eq!(off.adapt(server_sample("game_state")), None);
    }

    /// An app from before it, or one that cannot decode H.264, never hears of it, and neither does an app on a server that has
    /// it off.
    #[test]
    fn only_a_socket_that_shows_h264_is_told_a_codec() {
        let told = server_sample("share_codec");
        let s = serde_json::to_string(&told).unwrap();
        assert_eq!(s, r#"{"type":"share_codec","codec":"h264"}"#);
        let new = Wire::negotiate(Some("3"), Some("share_sound,share_h264")).unwrap();
        assert_eq!(new.adapt(told.clone()), Some(told.clone()));
        for w in [
            Wire::negotiate(None, Some("share_h264")).unwrap(),
            Wire::negotiate(Some("3"), Some("share_sound,game")).unwrap(),
            new.without(Feature::ShareH264),
        ] {
            assert_eq!(w.adapt(told.clone()), None, "{w:?}");
        }
    }

    #[test]
    fn a_client_that_does_not_say_speaks_protocol_2_without_features() {
        let w = Wire::negotiate(None, Some("polls")).unwrap();
        assert_eq!((w.protocol(), w.features()), (2, Features::NONE));
    }

    #[test]
    fn the_server_speaks_the_lower_protocol_and_the_shared_features() {
        let w = Wire::negotiate(Some("3"), Some("polls,soundboard")).unwrap();
        assert_eq!(w.protocol(), 3);
        assert_eq!(w.features().list(), [Feature::Polls, Feature::Soundboard]);
        // A newer client: the server's protocol, and names it does not know are skipped.
        let w = Wire::negotiate(Some("9"), Some("custom_emoji,threads,")).unwrap();
        assert_eq!(w.protocol(), PROTOCOL);
        assert_eq!(w.features().list(), [Feature::CustomEmoji]);
        assert_eq!(
            Wire::negotiate(Some("3"), None).unwrap().features(),
            Features::NONE
        );
    }

    #[test]
    fn a_protocol_that_is_not_a_number_is_refused() {
        for p in ["", "three", "-1", "70000"] {
            assert_eq!(
                Wire::negotiate(Some(p), None),
                Err(Refusal::BadProtocol),
                "{p}"
            );
        }
    }

    #[test]
    fn older_than_n_minus_1_is_too_old() {
        assert_eq!(
            Wire::negotiate(Some("1"), None),
            Err(Refusal::TooOld(TooOld { asked: Some(1) }))
        );
        assert_eq!(
            Wire::negotiate(Some(&MIN_PROTOCOL.to_string()), None)
                .unwrap()
                .protocol(),
            MIN_PROTOCOL
        );
    }

    #[test]
    fn a_too_old_client_that_said_its_protocol_reads_unsupported() {
        let f = TooOld { asked: Some(1) }.frame(build());
        let m: ServerMsg = serde_json::from_str(&f).unwrap();
        assert_eq!(
            m,
            ServerMsg::Unsupported {
                protocol: 1,
                min_protocol: MIN_PROTOCOL,
                server: build()
            }
        );
    }

    /// A build before the contract reads the frame as a `hello` it cannot parse, which it shows as "this app cannot
    /// talk to this server". Its `ServerMsg` is today's minus the new fields, all of which have defaults, so a `hello`
    /// without `me` fails for it as it fails here.
    #[test]
    fn a_too_old_client_that_did_not_say_gets_a_hello_it_cannot_read() {
        let f = TooOld { asked: None }.frame(build());
        let e = serde_json::from_str::<ServerMsg>(&f).unwrap_err();
        assert!(e.to_string().contains("missing field `me`"), "{e}");
        let v: serde_json::Value = serde_json::from_str(&f).unwrap();
        assert_eq!(v["type"], "hello");
        assert_eq!(v["unsupported"]["min_protocol"], MIN_PROTOCOL);
        assert_eq!(v["unsupported"]["server"]["version"], "3.0.0");
    }

    #[test]
    fn a_hello_from_a_server_before_the_contract_is_protocol_2() {
        let me = Me {
            user: UserInfo {
                user_id: "a".repeat(32),
                username: "a".into(),
                display_name: "a".into(),
                accent: String::new(),
                role: Role::Member,
                banned: false,
                bio: String::new(),
                avatar: None,
                ui_accent: None,
            },
            session_id: 1,
            server: build(),
            upload_max: 1,
        };
        let mut v = serde_json::to_value(ServerMsg::Hello {
            me,
            users: vec![],
            rooms: vec![],
            voice: vec![],
            unread: vec![],
            protocol: 3,
            features: vec![Feature::Polls],
        })
        .unwrap();
        let o = v.as_object_mut().unwrap();
        o.remove("protocol");
        o.remove("features");
        let server = o["me"]["server"].as_object_mut().unwrap();
        server.remove("protocol");
        server.remove("min_protocol");
        let ServerMsg::Hello {
            me,
            protocol,
            features,
            ..
        } = serde_json::from_value(v).unwrap()
        else {
            panic!("not hello")
        };
        assert_eq!((protocol, features), (2, vec![]));
        assert_eq!((me.server.protocol, me.server.min_protocol), (2, 2));
    }

    /// `Unread.newest_id` is a field older clients may ignore (ADR 0017), so it needs no feature and protocol 2 sockets
    /// get it too.
    #[test]
    fn a_dms_newest_id_is_a_field_older_clients_ignore() {
        #[derive(serde::Deserialize)]
        struct OldUnread {
            room_id: i64,
            last_read_id: i64,
            unread: u32,
            mentions: u32,
        }
        let entry = |newest_id| crate::Unread {
            room_id: 3,
            last_read_id: 1,
            unread: 2,
            mentions: 0,
            newest_id,
        };
        let json = serde_json::to_string(&entry(Some(9))).unwrap();
        let o: OldUnread = serde_json::from_str(&json).unwrap();
        assert_eq!(
            (o.room_id, o.last_read_id, o.unread, o.mentions),
            (3, 1, 2, 0)
        );
        // Absent on the wire when not known, and an older server's entry reads as that.
        let json = serde_json::to_string(&entry(None)).unwrap();
        assert!(!json.contains("newest_id"), "{json}");
        let old = r#"{"room_id":3,"last_read_id":1,"unread":2,"mentions":0}"#;
        assert_eq!(
            serde_json::from_str::<crate::Unread>(old).unwrap(),
            entry(None)
        );
        // 0, "no messages", is sent: it is not the same as absent.
        assert!(
            serde_json::to_string(&entry(Some(0)))
                .unwrap()
                .contains(r#""newest_id":0"#)
        );
        let hello = ServerMsg::Hello {
            me: Me {
                user: UserInfo {
                    user_id: "a".repeat(32),
                    username: "a".into(),
                    display_name: "a".into(),
                    accent: String::new(),
                    role: Role::Member,
                    banned: false,
                    bio: String::new(),
                    avatar: None,
                    ui_accent: None,
                },
                session_id: 1,
                server: build(),
                upload_max: 1,
            },
            users: vec![],
            rooms: vec![],
            voice: vec![],
            unread: vec![entry(Some(9))],
            protocol: 2,
            features: vec![],
        };
        let w2 = Wire::negotiate(None, None).unwrap();
        assert_eq!(w2.adapt(hello.clone()), Some(hello));
    }

    /// The contract's guard: a message protocol 2 does not know must need a feature, so no protocol 2 socket gets it.
    /// A new message that should reach protocol 2 too is a change to a frozen list: that is a MAJOR break.
    #[test]
    fn every_message_new_since_protocol_2_needs_a_feature() {
        let new_server: Vec<_> = tags(&ServerMsg::decl())
            .into_iter()
            .filter(|t| !v2::SERVER_TYPES.contains(&t.as_str()))
            .collect();
        // Each new message, with the feature it needs. `unsupported` never goes through a socket's adapter.
        let gated: [(&str, Option<Feature>); 8] = [
            ("unsupported", None),
            ("emoji_changed", Some(Feature::CustomEmoji)),
            ("sound_play", Some(Feature::Soundboard)),
            ("sounds_changed", Some(Feature::Soundboard)),
            ("poll_updated", Some(Feature::Polls)),
            ("tv_state", Some(Feature::Tv)),
            ("game_state", Some(Feature::Game)),
            ("share_codec", Some(Feature::ShareH264)),
        ];
        assert_eq!(
            new_server,
            gated.iter().map(|(t, _)| t.to_string()).collect::<Vec<_>>(),
            "a server message protocol 2 does not know: add it here with its feature"
        );
        for (t, f) in gated {
            assert_eq!(server_sample(t).feature(), f, "{t}: the feature it needs");
        }
        let new_client: Vec<_> = tags(&ClientMsg::decl())
            .into_iter()
            .filter(|t| !v2::CLIENT_TYPES.contains(&t.as_str()))
            .collect();
        let gated_client: [(&str, Feature); 17] = [
            ("play_sound", Feature::Soundboard),
            ("tv_on", Feature::Tv),
            ("tv_off", Feature::Tv),
            ("tv_suggest", Feature::Tv),
            ("tv_vote", Feature::Tv),
            ("tv_remove", Feature::Tv),
            ("tv_open", Feature::Tv),
            ("tv_close", Feature::Tv),
            ("tv_pass", Feature::Tv),
            ("tv_take", Feature::Tv),
            ("tv_set", Feature::Tv),
            ("tv_go", Feature::TvTabs),
            ("tv_tab", Feature::TvTabs),
            ("tv_input", Feature::Tv),
            ("game_on", Feature::Game),
            ("game_off", Feature::Game),
            ("game_pad", Feature::Game),
        ];
        assert_eq!(
            new_client,
            gated_client
                .iter()
                .map(|(t, _)| t.to_string())
                .collect::<Vec<_>>(),
            "a client message protocol 2 does not know: give it a feature in ClientMsg::feature and list it here"
        );
        for (t, f) in gated_client {
            assert_eq!(
                client_sample(t).feature(),
                Some(f),
                "{t}: the feature it needs"
            );
        }
        assert!(
            tags(&ServerMsg::decl()).len() > 20,
            "tags parse the declaration"
        );
    }

    fn message(reactions: &[&str]) -> Message {
        Message {
            id: 1,
            room_id: 1,
            author_id: "a".repeat(32),
            body: "count me in :sambruh:".into(),
            created_at: 1,
            edited_at: None,
            updated_at: 1,
            deleted: false,
            reply_to: None,
            reactions: reactions
                .iter()
                .map(|e| crate::Reaction {
                    emoji: e.to_string(),
                    user_ids: vec!["b".repeat(32)],
                })
                .collect(),
            attachments: vec![],
            mentions: vec![],
            pinned: false,
            poll: None,
        }
    }

    #[test]
    fn a_socket_without_polls_gets_the_poll_as_text_and_no_votes() {
        let poll = crate::Poll {
            question: "Which game tonight?".into(),
            options: ["The co-op one", "Racing"]
                .map(|t| crate::PollOption {
                    text: t.into(),
                    voters: vec!["b".repeat(32)],
                })
                .to_vec(),
        };
        let mut m = message(&[]);
        m.body = poll.question.clone();
        m.poll = Some(poll.clone());
        let vote = ServerMsg::PollUpdated {
            room_id: 1,
            message_id: 1,
            poll,
        };
        assert_eq!(vote.feature(), Some(Feature::Polls));
        for w in [
            Wire::negotiate(None, None).unwrap(),
            Wire::negotiate(Some("3"), Some("custom_emoji")).unwrap(),
            Wire::rest(None),
        ] {
            assert_eq!(w.adapt(vote.clone()), None, "{w:?}");
            let got = w.message(m.clone());
            assert_eq!(got.poll, None);
            assert_eq!(
                got.body,
                "Poll: Which game tonight?\n- The co-op one\n- Racing"
            );
            // A protocol 2 client never sees the field.
            let json = serde_json::to_value(&got).unwrap();
            assert!(json.get("poll").is_none(), "{json}");
        }
        let w3 = Wire::negotiate(Some("3"), Some("polls")).unwrap();
        assert_eq!(w3.adapt(vote.clone()), Some(vote));
        assert_eq!(w3.message(m.clone()), m);
    }

    #[test]
    fn a_socket_without_custom_emoji_gets_no_emoji_messages_and_no_emoji_reactions() {
        let list = ServerMsg::EmojiChanged { emoji: vec![] };
        assert_eq!(list.feature(), Some(Feature::CustomEmoji));
        let m = message(&["👍", ":sambruh:", ":not a name:"]);
        let plain = message(&["👍", ":not a name:"]);
        for w in [
            Wire::negotiate(None, None).unwrap(),
            Wire::negotiate(Some("3"), Some("polls")).unwrap(),
            Wire::rest(None),
            Wire::rest(Some("2")),
        ] {
            assert_eq!(w.adapt(list.clone()), None, "{w:?}");
            let got = w.adapt(ServerMsg::MessageUpdated { message: m.clone() });
            assert_eq!(
                got,
                Some(ServerMsg::MessageUpdated {
                    message: plain.clone()
                }),
                "{w:?}"
            );
            // The body is text, and stays.
            assert_eq!(w.message(m.clone()).body, m.body);
        }
        let w3 = Wire::negotiate(Some("3"), Some("custom_emoji")).unwrap();
        assert_eq!(w3.adapt(list.clone()), Some(list));
        assert_eq!(w3.message(m.clone()), m);
        assert_eq!(Wire::rest(Some("3")).message(m.clone()), m);
    }

    #[test]
    fn a_rest_request_without_a_protocol_is_protocol_2() {
        for h in [None, Some(""), Some("x"), Some("2")] {
            assert_eq!(Wire::rest(h).protocol(), 2, "{h:?}");
            assert_eq!(Wire::rest(h).features(), Features::NONE);
        }
        assert_eq!(Wire::rest(Some(" 3")), Wire::current());
        assert_eq!(Wire::rest(Some("9")), Wire::current());
    }

    #[test]
    fn a_protocol_2_socket_gets_every_protocol_2_message_and_never_unsupported() {
        let w2 = Wire::negotiate(None, None).unwrap();
        let err = ServerMsg::Error {
            code: ErrorCode::Forbidden,
            message: "no".into(),
        };
        assert_eq!(w2.adapt(err.clone()), Some(err));
        let u = ServerMsg::Unsupported {
            protocol: 1,
            min_protocol: 2,
            server: build(),
        };
        assert_eq!(w2.adapt(u), None);
        assert!(w2.accept(&ClientMsg::Ping));
    }

    /// The web app keeps its own copy of the protocol and feature list (`web/src/lib/protocol.ts`); they must agree.
    #[test]
    fn the_web_app_speaks_this_protocol_with_every_feature() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/src/lib/protocol.ts");
        let ts = std::fs::read_to_string(path).expect("web/src/lib/protocol.ts");
        assert!(
            ts.contains(&format!("export const PROTOCOL = {PROTOCOL};")),
            "PROTOCOL in protocol.ts"
        );
        let names: Vec<_> = Feature::ALL
            .iter()
            .map(|f| format!("'{}'", f.name()))
            .collect();
        assert!(
            ts.contains(&format!(
                "FEATURES: readonly Feature[] = [{}];",
                names.join(", ")
            )),
            "FEATURES in protocol.ts"
        );
    }

    #[test]
    fn features_round_trip_through_the_query() {
        let all = Features::all();
        assert_eq!(
            all.query(),
            "custom_emoji,polls,soundboard,share_sound,tv,tv_tabs,game,share_h264"
        );
        assert_eq!(Features::parse(&all.query()), all);
        assert_eq!(Features::parse(""), Features::NONE);
        let w = Wire::from_hello(3, &[Feature::Soundboard]);
        assert!(w.has(Feature::Soundboard) && !w.has(Feature::Polls));
    }
}
