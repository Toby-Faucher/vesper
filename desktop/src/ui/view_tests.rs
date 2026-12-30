//! The views in GPUI's headless test window, with fake data: no display and no server.

use gpui::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext};
use gpui_component::Root;
use serde_json::json;
use std::assert_matches;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use vesper_protocol::{ForceMute, Me, MessagePage, ServerMsg};

use super::Vesper;
use super::motion::Sun;
use crate::model::{HEADPHONES, Phase, Screen};
use crate::net::{Cmd, Event};
use crate::voice::share::Size;
use crate::voice::{VoiceCmd, VoiceEvent};
use vesper_protocol::ClientMsg;

fn open(
    cx: &mut TestAppContext,
) -> (
    Entity<Vesper>,
    &mut VisualTestContext,
    UnboundedReceiver<Cmd>,
) {
    cx.update(super::init);
    let (tx, rx) = unbounded_channel();
    let (root, cx) = cx.add_window_view(|window, cx| {
        let v = cx.new(|cx| Vesper::new(tx, window, cx));
        Root::new(v, window, cx)
    });
    let view = root.read_with(cx, |r, _| r.view().clone().downcast::<Vesper>().unwrap());
    (view, cx, rx)
}

fn apply(view: &Entity<Vesper>, cx: &mut VisualTestContext, ev: Event) {
    view.update_in(cx, |v, window, cx| v.apply(ev, window, cx));
    cx.run_until_parked();
}

fn drain(rx: &mut UnboundedReceiver<Cmd>) -> Vec<Cmd> {
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}

fn user(id: &str, name: &str) -> serde_json::Value {
    json!({ "user_id": id, "username": name.to_lowercase(), "display_name": name, "accent": "", "role": "member",
            "banned": false, "bio": "", "avatar": null, "ui_accent": null })
}

fn me() -> Me {
    serde_json::from_value(json!({ "user": user("a", "Ann"), "session_id": 1,
        "server": { "version": "2", "build": "b" }, "upload_max": 1 }))
    .unwrap()
}

fn msg(id: i64, author: &str, body: &str) -> serde_json::Value {
    json!({ "id": id, "room_id": 1, "author_id": author, "body": body, "created_at": 1_700_000_000_000_i64 + id,
            "edited_at": null, "updated_at": id, "deleted": false, "reply_to": null, "reactions": [],
            "attachments": [], "mentions": [], "pinned": false })
}

fn signed_in(view: &Entity<Vesper>, cx: &mut VisualTestContext) {
    apply(
        view,
        cx,
        Event::SignedIn {
            me: Box::new(me()),
            server: "https://v.example".into(),
        },
    );
    let room = |id: i64, kind: &str, name: &str, members: &[&str]| {
        json!({ "kind": kind, "id": id, "name": name, "position": id, "restricted": false, "members": members,
                "archived": false })
    };
    let hello: ServerMsg = serde_json::from_value(json!({ "type": "hello", "me": me(),
        "users": [user("a", "Ann"), user("b", "Bob")],
        "rooms": [room(1, "room", "general", &[]), room(2, "room", "hangout", &[]), room(3, "dm", "x", &["a", "b"])],
        "voice": [{ "user_id": "b", "name": "Bob", "room_id": 2, "muted": false, "deafened": false,
                    "force_muted": false, "share": null }],
        "unread": [{ "room_id": 2, "last_read_id": 0, "unread": 4, "mentions": 1 }] }))
    .unwrap();
    apply(view, cx, Event::Server(Box::new(hello)));
    let mut reply = msg(11, "a", "a reply");
    reply["reply_to"] = json!({ "id": 10, "author_id": "b", "excerpt": "first" });
    reply["attachments"] = json!([{ "id": "u1", "name": "notes.txt", "mime": "text/plain", "size": 3, "kind": "file" }]);
    let mut deleted = msg(12, "b", "");
    deleted["deleted"] = json!(true);
    let page: MessagePage = serde_json::from_value(
        json!({ "messages": [msg(10, "b", "first\nsecond line"), reply,
        deleted], "more_before": false, "more_after": false }),
    )
    .unwrap();
    apply(
        view,
        cx,
        Event::Latest {
            room: 1,
            page,
            socket: 1,
        },
    );
}

/// The model drops a page asked for before a reconnect, so the view must not take the room for loaded from it: it would
/// read "No messages yet." until the reload answers.
#[gpui::test]
fn a_dropped_page_does_not_make_a_room_read_as_loaded(cx: &mut TestAppContext) {
    let (view, cx, _rx) = open(cx);
    apply(
        &view,
        cx,
        Event::SignedIn {
            me: Box::new(me()),
            server: "https://v.example".into(),
        },
    );
    for _ in 0..2 {
        let hello = Box::new(crate::state::tests::hello());
        apply(&view, cx, Event::Server(hello));
    }
    let page = || -> MessagePage {
        serde_json::from_value(json!({ "messages": [], "more_before": false, "more_after": false }))
            .unwrap()
    };
    let shown = view.read_with(cx, |v, _| v.model.active.unwrap());
    let latest = |socket| Event::Latest {
        room: shown,
        page: page(),
        socket,
    };
    apply(&view, cx, latest(1));
    view.read_with(cx, |v, _| assert!(!v.tl.loaded.contains(&shown)));
    apply(&view, cx, latest(2));
    view.read_with(cx, |v, _| assert!(v.tl.loaded.contains(&shown)));
}

#[gpui::test]
fn the_sign_in_view_sends_a_login(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    assert_matches!(drain(&mut rx).as_slice(), [Cmd::Restore]);
    apply(
        &view,
        cx,
        Event::SignedOut {
            server: Some("https://v.example".into()),
            notice: String::new(),
        },
    );
    assert!(cx.debug_bounds("sign-in-server").is_some());
    assert!(cx.debug_bounds("composer").is_none());

    view.update_in(cx, |v, window, cx| {
        assert_eq!(
            v.server.read(cx).value(),
            "https://v.example",
            "the stored address is filled in"
        );
        v.username
            .update(cx, |i, cx| i.set_value("ann", window, cx));
        v.password
            .update(cx, |i, cx| i.set_value("test-password-1", window, cx));
    });
    let button = cx.debug_bounds("sign-in-button").unwrap();
    cx.simulate_click(button.center(), Modifiers::none());
    cx.run_until_parked();
    let cmds = drain(&mut rx);
    assert_matches!(
        cmds.as_slice(), [Cmd::Login { server, username, password }]
            if server == "https://v.example" && username == "ann" && &**password == "test-password-1",
        "{cmds:?}"
    );
    view.read_with(cx, |v, cx| {
        assert!(v.model.busy);
        assert_eq!(
            v.password.read(cx).value(),
            "",
            "the password field is cleared"
        );
    });

    apply(
        &view,
        cx,
        Event::SignInFailed("Wrong username or password.".into()),
    );
    assert!(cx.debug_bounds("sign-in-error").is_some());
}

#[gpui::test]
fn an_invite_link_turns_sign_in_into_create_your_account(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    apply(
        &view,
        cx,
        Event::SignedOut {
            server: None,
            notice: String::new(),
        },
    );
    assert!(cx.debug_bounds("sign-up-name").is_none());
    let code = "ab".repeat(32);
    view.update_in(cx, |v, window, cx| {
        let link = format!("vesper://invite/{code}?server=https%3A%2F%2Fv.example");
        v.open_link(&link, window, cx);
        assert_eq!(v.server.read(cx).value(), "https://v.example");
        v.username
            .update(cx, |i, cx| i.set_value("ann", window, cx));
        v.display_name
            .update(cx, |i, cx| i.set_value("Ann", window, cx));
        v.password
            .update(cx, |i, cx| i.set_value("test-password-1", window, cx));
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("sign-up-name").is_some());
    drain(&mut rx);
    click(cx, "sign-in-button");
    let cmds = drain(&mut rx);
    assert_matches!(
        cmds.as_slice(), [Cmd::Signup { invite, display_name, .. }]
            if **invite == code && display_name == "Ann",
        "{cmds:?}"
    );
}

#[gpui::test]
fn an_update_shows_a_quiet_bar_once_downloaded_and_installs_on_the_click(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    assert!(cx.debug_bounds("update-banner").is_none());
    let offer = crate::update::Offer {
        version: "99.0.0".into(),
        notes: "https://github.com/Toby-Faucher/vesper/releases/tag/v99.0.0".into(),
        build: Some(crate::update::Build {
            platform: "linux-x64".into(),
            name: "vesper-desktop-linux-x64.tar.gz".into(),
            url: "https://x/v".into(),
            size: 1,
            sha256: "a".repeat(64),
            signature: String::new(),
        }),
    };
    apply(&view, cx, Event::UpdateChecked(Ok(Some(offer.clone()))));
    assert!(
        cx.debug_bounds("update-banner").is_none(),
        "quiet while it downloads"
    );
    let staged = crate::update::Staged {
        offer,
        file: "/tmp/x".into(),
    };
    apply(&view, cx, Event::UpdateDownloaded(Ok(staged)));
    assert!(cx.debug_bounds("update-banner").is_some());
    drain(&mut rx);
    click(cx, "update-restart");
    assert_matches!(drain(&mut rx).as_slice(), [Cmd::InstallUpdate(_)]);
}

#[gpui::test]
fn a_packaged_copy_only_says_the_version_is_out(cx: &mut TestAppContext) {
    let (view, cx, _rx) = open(cx);
    signed_in(&view, cx);
    let offer = crate::update::Offer {
        version: "99.0.0".into(),
        notes: "https://github.com/Toby-Faucher/vesper/releases/tag/v99.0.0".into(),
        build: None,
    };
    apply(&view, cx, Event::UpdateChecked(Ok(Some(offer))));
    assert!(cx.debug_bounds("update-banner").is_some());
    assert!(cx.debug_bounds("update-notes").is_some());
    assert!(cx.debug_bounds("update-restart").is_none());
}

#[gpui::test]
fn the_room_view_shows_rooms_and_messages_and_sends(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    let cmds = drain(&mut rx);
    assert!(
        cmds.iter().any(|c| matches!(c, Cmd::LoadLatest(1, _))),
        "{cmds:?}"
    );
    assert!(
        cmds.iter()
            .any(|c| matches!(c, Cmd::MarkRead { room: 1, id: 12 })),
        "{cmds:?}"
    );
    view.read_with(cx, |v, _| assert_eq!(v.model.screen, Screen::Main));
    for s in [
        "room-1",
        "room-2",
        "room-3",
        "message-10",
        "message-11",
        "message-12",
        "composer",
    ] {
        assert!(cx.debug_bounds(s).is_some(), "{s} is drawn");
    }
    assert!(cx.debug_bounds("sign-in-server").is_none());

    // Enter sends, Shift+Enter makes a new line.
    view.update_in(cx, |v, window, cx| {
        v.composer.update(cx, |i, cx| i.focus(window, cx));
    });
    cx.simulate_input("hello");
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("world");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let cmds = drain(&mut rx);
    // Typing goes out per keystroke, at most every 250 ms: one or more, however long the typing took here.
    assert_matches!(
        cmds.as_slice(), [typing @ .., Cmd::Send { room: 1, body, .. }]
            if body == "hello\nworld" && !typing.is_empty()
                && typing.iter().all(|c| matches!(c, Cmd::Signal(ClientMsg::Typing { room_id: 1 }))),
        "{cmds:?}"
    );
    view.read_with(cx, |v, cx| assert_eq!(v.composer.read(cx).value(), ""));

    // The focus line: focused, a 2 px accent line runs along the composer box's foot (12 px in from each side, inside its 1 px border) once it
    // has grown out from the press.
    let b = cx.debug_bounds("composer-box").unwrap();
    cx.simulate_click(
        gpui::point(b.origin.x + b.size.width * 0.75, b.bottom() - gpui::px(14.)),
        Modifiers::none(),
    );
    settle(cx);
    let line = cx
        .debug_bounds("composer-focus-line")
        .expect("the focus line is drawn");
    assert!(
        (line.size.width - (b.size.width - gpui::px(26.))).abs() < gpui::px(1.),
        "{line:?} in {b:?}"
    );
    assert_eq!(line.size.height, gpui::px(2.));

    // A live message shows at the bottom.
    let m = serde_json::from_value(msg(13, "b", "live")).unwrap();
    apply(
        &view,
        cx,
        Event::Server(Box::new(ServerMsg::MessageNew { message: m })),
    );
    assert!(cx.debug_bounds("message-13").is_some());

    // A click on another room loads it.
    let hangout = cx.debug_bounds("room-2").unwrap();
    cx.simulate_click(hangout.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(
        drain(&mut rx)
            .iter()
            .any(|c| matches!(c, Cmd::LoadLatest(2, _)))
    );
    view.read_with(cx, |v, _| {
        assert_eq!(v.model.active, Some(2));
        assert!(v.side.gliding(), "the selected fill glides from general");
    });

    // Hide the sidebar: the room's header gets Show sidebar, and the choice is in the settings.
    click(cx, "hide-sidebar");
    view.read_with(cx, |v, _| assert!(v.model.settings.sidebar_collapsed));
    settle(cx);
    click(cx, "show-sidebar");
    view.read_with(cx, |v, _| assert!(!v.model.settings.sidebar_collapsed));
    settle(cx);

    // The account menu: Log out.
    click(cx, "account");
    assert!(cx.debug_bounds("account-menu").is_some());
}

/// Waits out a 220 ms slide and draws once. The test window draws no animation frames, so without this the last
/// frame is the slide's first and the sidebar still covers what is under it. (A caret blink drew a frame by accident.)
fn settle(cx: &mut VisualTestContext) {
    std::thread::sleep(std::time::Duration::from_millis(250));
    cx.update(|w, _| w.refresh());
    cx.run_until_parked();
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let b = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    cx.simulate_click(b.center(), Modifiers::none());
    cx.run_until_parked();
}

/// The engine is faked: its events are applied by hand.
#[gpui::test]
fn the_call_bar_joins_mutes_deafens_and_leaves(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    drain(&mut rx);
    assert!(cx.debug_bounds("call-bar").is_none());
    view.read_with(cx, |v, _| {
        assert_eq!(v.side.glow_target(), Some(0.), "no glow out of a call");
    });

    click(cx, "join-voice");
    let cmds = drain(&mut rx);
    assert_matches!(
        cmds.as_slice(),
        [Cmd::Voice(VoiceCmd::Start { call: 1, .. })],
        "{cmds:?}"
    );
    view.read_with(cx, |v, _| {
        assert_eq!(
            v.side.sun(),
            Some(Sun::Breathe),
            "the band breathes while joining"
        );
    });
    apply(
        &view,
        cx,
        Event::Voice {
            call: 1,
            ev: VoiceEvent::Offer("offer".into()),
        },
    );
    assert_matches!(
        drain(&mut rx).as_slice(),
        [Cmd::Signal(ClientMsg::Join { room_id: 1, .. })]
    );
    // Bob is already in voice in the room shown.
    let bob = serde_json::from_value(
        json!({ "user_id": "b", "name": "Bob", "room_id": 1, "muted": false,
        "deafened": false, "force_muted": false, "share": null }),
    )
    .unwrap();
    let joined = ServerMsg::Joined {
        user_id: "a".into(),
        answer: "answer".into(),
        peers: vec![bob],
        session: 0,
        ice_restart: false,
    };
    apply(&view, cx, Event::Server(Box::new(joined)));
    apply(
        &view,
        cx,
        Event::Voice {
            call: 1,
            ev: VoiceEvent::Connected,
        },
    );
    apply(
        &view,
        cx,
        Event::Voice {
            call: 1,
            ev: VoiceEvent::Speaking {
                me: false,
                peers: vec!["b".into()],
            },
        },
    );
    apply(
        &view,
        cx,
        Event::Voice {
            call: 1,
            ev: VoiceEvent::Devices("Your microphone was disconnected.".into()),
        },
    );
    drain(&mut rx);
    for s in [
        "call-bar",
        "call-devices",
        "call-mute",
        "call-deafen",
        "call-leave",
        "call-person-a",
        "call-person-b",
        "call-quality",
        "speaking-b",
    ] {
        assert!(cx.debug_bounds(s).is_some(), "{s} is drawn");
    }
    assert!(cx.debug_bounds("speaking-a").is_none());
    view.read_with(cx, |v, _| {
        assert_eq!(v.side.glow_target(), Some(1.), "the glow fades in");
        assert_eq!(
            v.side.sun(),
            Some(Sun::Rise),
            "the sun rises once on connect"
        );
    });
    // Motion B, idea 19: Bob's name in the sidebar gets the accent bar under it; the ring stays on his avatar.
    let name = cx.debug_bounds("name-bar-1-b").expect("Bob's name bar");
    let row = cx.debug_bounds("person-1-b").unwrap();
    assert!(
        name.size.height == gpui::px(2.) && name.bottom() <= row.bottom(),
        "a 2 px bar inside his row: {name:?} {row:?}"
    );
    assert!(
        cx.debug_bounds("name-bar-1-a").is_none(),
        "not mine: I am quiet"
    );
    // The room's name is drawn beside the timer, as wide as it needs (it was sized to nothing).
    let name = cx.debug_bounds("call-room").unwrap();
    let quality = cx.debug_bounds("call-quality").unwrap();
    assert!(
        name.size.width > gpui::px(40.),
        "the name has room: {name:?}"
    );
    assert!(
        name.bottom() <= quality.top(),
        "the name line is above the quality line"
    );
    // Bob's card from the bar: above his avatar, with his volume.
    click(cx, "call-person-b");
    cx.run_until_parked();
    let avatar = cx.debug_bounds("call-person-b").unwrap();
    let card = cx.debug_bounds("person-card").expect("the card opens");
    assert!(cx.debug_bounds("volume-b").is_some(), "his volume");
    assert!(
        card.bottom() <= avatar.top() && (card.left() - avatar.left()).abs() < gpui::px(1.),
        "above the avatar, left edges lined up: {card:?} {avatar:?}"
    );
    click(cx, "call-person-a");
    assert!(
        cx.debug_bounds("volume-a").is_none(),
        "no slider for myself"
    );
    view.update(cx, |v, cx| v.close_person(cx));
    view.read_with(cx, |v, _| {
        assert_eq!(v.model.call.phase, Phase::Joined);
        assert!(
            !v.model.call.headphones,
            "echo cancellation is on, so no {HEADPHONES}"
        );
    });

    // Deafen mutes too: the mic's slash draws with the headphones', and Unmute undeafens as well. (The test's
    // debug_bounds keep an element once drawn, so a slash going away is checked on the model.)
    click(cx, "call-deafen");
    drain(&mut rx);
    settle(cx);
    assert!(
        cx.debug_bounds("call-mute-slash").is_some(),
        "deafened: the mic is slashed"
    );
    assert!(cx.debug_bounds("call-deafen-slash").is_some());
    click(cx, "call-mute");
    drain(&mut rx);
    view.read_with(cx, |v, _| {
        assert!(
            !v.model.call.muted && !v.model.call.deafened,
            "unmute undeafens"
        );
    });

    click(cx, "call-mute");
    let cmds = drain(&mut rx);
    assert_matches!(
        cmds.as_slice(),
        [
            Cmd::Voice(VoiceCmd::Muted(true)),
            Cmd::Voice(VoiceCmd::Listen(true)),
            Cmd::Signal(ClientMsg::SetVoiceState {
                muted: true,
                deafened: false
            })
        ],
        "{cmds:?}"
    );
    // Motion B, idea 18: the mic keeps its icon and a slash draws over it from its top left.
    settle(cx);
    let mic = cx.debug_bounds("call-mute").unwrap();
    let slash = cx
        .debug_bounds("call-mute-slash")
        .expect("the slash is drawn");
    assert!(
        inside(slash, mic) && slash.size.width == gpui::px(16.),
        "over the icon, whole once drawn: {slash:?} {mic:?}"
    );
    // Talking while muted: "You're muted" over the mic, which shakes once, and nothing in the status line (one
    // message, not two), once the lost device is back.
    for ev in [
        VoiceEvent::Devices(String::new()),
        VoiceEvent::MutedSpeech(true),
    ] {
        apply(&view, cx, Event::Voice { call: 1, ev });
    }
    let hint = cx.debug_bounds("call-muted-hint").expect("the hint shows");
    // The bar lost its second line with the device notice: the mic moved.
    let mic = cx.debug_bounds("call-mute").unwrap();
    assert!(
        hint.bottom() <= mic.top() && hint.left() < mic.center().x && hint.right() > mic.center().x,
        "above the mic, centred on it: {hint:?} {mic:?}"
    );
    view.read_with(cx, |v, _| {
        assert!(v.model.call.muted_speech);
        assert!(v.bar.heard().is_some(), "the shake started");
    });
    assert!(
        cx.debug_bounds("call-muted-speech").is_none(),
        "not in the status line"
    );
    click(cx, "call-deafen");
    let cmds = drain(&mut rx);
    assert_matches!(
        cmds.as_slice(),
        [
            Cmd::Voice(VoiceCmd::Deafened(true)),
            Cmd::Voice(VoiceCmd::Muted(true)),
            Cmd::Voice(VoiceCmd::Listen(false)),
            Cmd::Signal(ClientMsg::SetVoiceState {
                muted: true,
                deafened: true
            })
        ],
        "{cmds:?}"
    );
    view.read_with(cx, |v, _| {
        assert!(v.model.call.muted && v.model.call.deafened);
        assert!(!v.model.call.muted_speech, "deafened: no longer listening");
    });
    settle(cx);
    assert!(
        cx.debug_bounds("call-deafen-slash").is_some(),
        "deafen draws its own slash"
    );
    assert!(
        cx.debug_bounds("call-mute-slash").is_some(),
        "and the mic keeps its slash: deafen mutes too"
    );
    view.read_with(cx, |v, _| assert!(v.bar.heard().is_none(), "the hint went"));

    // A force mute: the button cannot unmute.
    apply(
        &view,
        cx,
        Event::Server(Box::new(ServerMsg::ForceMuted {
            muted: true,
            until_ms: None,
        })),
    );
    drain(&mut rx);
    click(cx, "call-mute");
    assert!(drain(&mut rx).is_empty());

    click(cx, "call-leave");
    let cmds = drain(&mut rx);
    assert_matches!(
        cmds.as_slice(),
        [Cmd::Signal(ClientMsg::Leave), Cmd::Voice(VoiceCmd::Stop)],
        "{cmds:?}"
    );
    // GPUI 0.2.2 never forgets a debug selector once drawn, so the bar's going is checked on the model.
    view.read_with(cx, |v, _| assert_eq!(v.model.call.phase, Phase::Idle));
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        assert_eq!(v.side.glow_target(), Some(0.), "the glow fades out");
    });

    // A device that does not open: the reason shows, and the app goes on.
    click(cx, "join-voice");
    apply(
        &view,
        cx,
        Event::Voice {
            call: 2,
            ev: VoiceEvent::Failed("No microphone was found.".into()),
        },
    );
    assert!(cx.debug_bounds("call-error").is_some());
    view.read_with(cx, |v, _| {
        assert_eq!(v.model.call.error, "No microphone was found.");
    });
}

/// A sharer in room 1's call: `{ "user_id": id, "name": name, ... "share": ... }`.
/// A narrow window squeezes the call bar: the noise filter line and the room's name go instead of showing a cut "…"
/// (Toby's "three dots at the bottom getting cut off"), Call details turns into an icon so the buttons stay in, and the timer keeps
/// its place clear of the mic. Wide, all show. (debug_bounds keep an element once drawn, so the narrow case comes first.)
#[gpui::test]
fn a_narrow_call_bar_drops_its_cut_lines(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    cx.simulate_resize(gpui::size(gpui::px(840.), gpui::px(600.)));
    signed_in(&view, cx);
    click(cx, "join-voice");
    let call = |ev| Event::Voice { call: 1, ev };
    apply(&view, cx, call(VoiceEvent::Offer("offer".into())));
    let joined = ServerMsg::Joined {
        user_id: "a".into(),
        answer: "answer".into(),
        peers: vec![],
        session: 0,
        ice_restart: false,
    };
    apply(&view, cx, Event::Server(Box::new(joined)));
    apply(&view, cx, call(VoiceEvent::Connected));
    let why = "DeepFilterNet is not available (404), so the noise gate runs for this call.";
    apply(&view, cx, call(VoiceEvent::Filter(why.into())));
    drain(&mut rx);
    settle(cx);
    let filter = cx.debug_bounds("call-filter").expect("the filter's place");
    assert!(
        filter.size.width < gpui::px(56.),
        "squeezed at 840 px: {filter:?}"
    );
    assert!(
        cx.debug_bounds("call-filter-text").is_none(),
        "no cut line in a squeezed place"
    );
    assert!(
        cx.debug_bounds("call-details").is_none() && cx.debug_bounds("call-details-icon").is_some(),
        "Call details is an icon in a narrow bar"
    );
    let small = cx.debug_bounds("call-small").unwrap();
    let bar = cx.debug_bounds("call-bar").unwrap();
    assert!(
        small.right() <= bar.right(),
        "the size button stays in: {small:?} {bar:?}"
    );
    let time = cx.debug_bounds("call-timer").unwrap();
    let mic = cx.debug_bounds("call-mute").unwrap();
    assert!(
        time.right() <= mic.left(),
        "the timer is clear of the mic: {time:?} {mic:?}"
    );

    cx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(900.)));
    settle(cx);
    settle(cx);
    assert!(
        cx.debug_bounds("call-filter-text").is_some(),
        "wide, the filter line shows"
    );
    assert!(
        cx.debug_bounds("call-room-text").is_some(),
        "and the room's name"
    );
    assert!(
        cx.debug_bounds("call-details").is_some(),
        "and Call details"
    );
}

fn sharer(id: &str, name: &str) -> vesper_protocol::Peer {
    serde_json::from_value(
        json!({ "user_id": id, "name": name, "room_id": 1, "muted": false,
        "deafened": false, "force_muted": false, "share": { "fps": 60, "bitrate_kbps": 8000 } }),
    )
    .unwrap()
}

/// A `w` x `h` red picture of `id`'s screen.
fn red(id: &str, w: u32, h: u32) -> crate::voice::Frame {
    crate::voice::Frame {
        user_id: id.into(),
        width: w,
        height: h,
        bgra: std::sync::Arc::new([0u8, 0, 255, 255].repeat((w * h) as usize)),
    }
}

/// `inner` lies inside `outer`.
fn inside(inner: gpui::Bounds<gpui::Pixels>, outer: gpui::Bounds<gpui::Pixels>) -> bool {
    let e = gpui::px(0.5);
    inner.origin.x + e >= outer.origin.x
        && inner.origin.y + e >= outer.origin.y
        && inner.bottom_right().x <= outer.bottom_right().x + e
        && inner.bottom_right().y <= outer.bottom_right().y + e
}

/// The share panel with the engine faked, like `SharePanel.svelte`: every share is watched and drawn whole inside its
/// tile, the struggle shows, a tile hides and shows again, Hide screens and Show, and the layouts.
#[gpui::test]
fn the_share_panel_watches_every_share_and_fits_each_picture(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    click(cx, "join-voice");
    let call = |ev| Event::Voice { call: 1, ev };
    apply(&view, cx, call(VoiceEvent::Offer("offer".into())));
    let joined = ServerMsg::Joined {
        user_id: "a".into(),
        answer: "answer".into(),
        peers: vec![sharer("b", "Bob"), sharer("c", "Cat")],
        session: 0,
        ice_restart: false,
    };
    apply(&view, cx, Event::Server(Box::new(joined)));
    cx.update(|w, _| w.refresh());
    cx.run_until_parked();
    let cmds = drain(&mut rx);
    for id in ["b", "c"] {
        assert!(
            cmds.iter().any(|c| matches!(c, Cmd::Signal(ClientMsg::Watch { user_id, on: true }) if user_id == id)),
            "{id} watched with no click: {cmds:?}"
        );
        // The decoder is told the size each tile is drawn at.
        assert!(
            cmds.iter().any(|c| matches!(c, Cmd::Voice(VoiceCmd::ShareSize { user_id, width, height })
                if user_id == id && *width > 0 && (*width as f32 / *height as f32 - 16. / 9.).abs() < 0.02)),
            "{cmds:?}"
        );
    }

    // Grid: two tiles side by side, inside the stage. A 2560x1440 picture and a 4:3 one, each whole inside its tile.
    apply(&view, cx, call(VoiceEvent::Frame(red("b", 256, 144))));
    apply(&view, cx, call(VoiceEvent::Frame(red("c", 160, 120))));
    let stage = cx.debug_bounds("share-stage").unwrap();
    let (tb, tc) = (
        cx.debug_bounds("share-tile-b").unwrap(),
        cx.debug_bounds("share-tile-c").unwrap(),
    );
    assert!(
        inside(tb, stage) && inside(tc, stage),
        "{tb:?} {tc:?} in {stage:?}"
    );
    assert!(
        tb.origin.y == tc.origin.y && tb.bottom_right().x <= tc.origin.x,
        "side by side: {tb:?} {tc:?}"
    );
    view.read_with(cx, |v, _| {
        assert!(v.model.call.frames.is_empty(), "taken by the view");
        let image = &v.share.screens["b"];
        let size = image.size(0);
        assert_eq!((size.width.0, size.height.0), (256, 144));
        assert_eq!(
            image.as_bytes(0).unwrap()[..4],
            [0, 0, 255, 255],
            "the bytes stay BGRA"
        );
    });

    // Another picture of the same size goes into the drawn one's place with no draw of the window; one of another size,
    // or the first of a share, takes a draw.
    let draws = view.read_with(cx, |v, _| (v.draws, v.share.screens["b"].id));
    cx.update(|w, _| w.set_presented()); // no screen here, so nothing presents
    apply(&view, cx, call(VoiceEvent::Frame(red("b", 256, 144))));
    view.read_with(cx, |v, _| {
        assert!(
            v.model.call.frames.is_empty(),
            "taken, so the decoder sends the next"
        );
        assert_ne!(v.share.screens["b"].id, draws.1, "the new picture");
        assert_eq!(v.draws, draws.0, "no draw");
    });
    apply(&view, cx, call(VoiceEvent::Frame(red("b", 128, 72))));
    view.read_with(cx, |v, _| {
        assert_eq!(v.share.screens["b"].size(0).width.0, 128);
        assert!(v.draws > draws.0, "another size: a draw");
    });
    apply(&view, cx, call(VoiceEvent::Frame(red("b", 256, 144))));

    apply(
        &view,
        cx,
        call(VoiceEvent::Struggling {
            user_id: "b".into(),
            on: true,
        }),
    );
    assert!(cx.debug_bounds("share-struggling").is_some());

    // Motion B, idea 19: Bob speaks. His tile gets the accent edge inside its border and his name the bar; Cat's
    // neither.
    apply(
        &view,
        cx,
        call(VoiceEvent::Speaking {
            me: false,
            peers: vec!["b".into()],
        }),
    );
    let tile = cx.debug_bounds("share-tile-b").unwrap();
    let edge = cx
        .debug_bounds("share-speaking-b")
        .expect("the accent edge");
    assert!(
        inside(edge, tile) && edge.size.width + gpui::px(3.) > tile.size.width,
        "inside the border, all round: {edge:?} {tile:?}"
    );
    let bar = cx.debug_bounds("name-bar-b-Big").expect("the name bar");
    assert!(
        inside(bar, tile) && bar.size.height == gpui::px(2.),
        "{bar:?}"
    );
    assert!(cx.debug_bounds("share-speaking-c").is_none());
    assert!(cx.debug_bounds("name-bar-c-Big").is_none());

    // Point: the next click inside the picture goes to the server as 0 to 1 of it.
    drain(&mut rx);
    click(cx, "share-point-b");
    let tile = cx.debug_bounds("share-tile-b").unwrap();
    cx.simulate_click(tile.center(), Modifiers::none());
    cx.run_until_parked();
    let cmds = drain(&mut rx);
    assert!(
        cmds.iter().any(
            |c| matches!(c, Cmd::Signal(ClientMsg::Point { user_id, x, y })
            if user_id == "b" && (x - 0.5).abs() < 0.02 && (y - 0.5).abs() < 0.02)
        ),
        "{cmds:?}"
    );
    // Zoom: 2x around the middle, and the decoder is asked for pictures twice the size.
    click(cx, "share-zoom-b");
    view.read_with(cx, |v, _| assert!(v.share.zoom.contains_key("b")));
    let cmds = drain(&mut rx);
    assert!(
        cmds.iter().any(
            |c| matches!(c, Cmd::Voice(VoiceCmd::ShareSize { user_id, .. }) if user_id == "b")
        )
    );
    click(cx, "share-zoom-b");
    // The figures received show on the tile.
    apply(
        &view,
        cx,
        call(VoiceEvent::ShareSeen {
            user_id: "b".into(),
            width: 2560,
            height: 1440,
            fps: 59.6,
            kbps: 7_960.,
        }),
    );
    assert!(cx.debug_bounds("share-figures").is_some());
    // Pop out: a window of its own, asked for pictures as sent; again: back in, and the window closes.
    drain(&mut rx);
    click(cx, "share-pop-b");
    view.read_with(cx, |v, _| {
        assert_eq!(v.model.call.popped.as_deref(), Some("b"));
        assert!(v.pop.is_some());
    });
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 2);
    assert!(drain(&mut rx).iter().any(|c| matches!(c,
        Cmd::Voice(VoiceCmd::ShareSize { user_id, width, .. }) if user_id == "b" && *width == 1 << 16)));
    click(cx, "share-pop-b");
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        assert_eq!(v.model.call.popped, None);
        assert!(v.pop.is_none(), "the window closed");
    });
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
    // Full screen: the tile fills the window; Esc leaves.
    click(cx, "share-full-b");
    view.read_with(cx, |v, _| assert!(v.share.full.is_some()));
    // The window's own buttons step aside: they sat on the share's buttons at the top right.
    view.update_in(cx, |v, window, cx| {
        assert!(v.window_controls(window, cx).is_none());
    });
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |v, _| assert!(v.share.full.is_none()));

    // Hide one: its picture goes, and it is named in the head with Show. Shown again within the grace, the watch
    // never went off.
    click(cx, "share-hide-c");
    view.read_with(cx, |v, _| {
        assert!(v.model.call.hidden.contains("c") && !v.share.screens.contains_key("c"));
    });
    drain(&mut rx);
    click(cx, "share-show-c");
    view.read_with(cx, |v, _| assert!(v.model.call.hidden.is_empty()));
    assert!(
        !drain(&mut rx)
            .iter()
            .any(|c| matches!(c, Cmd::Signal(ClientMsg::Watch { .. })))
    );

    // Focus: one big tile, the other a thumbnail under it; a click on the thumbnail makes it the big one.
    click(cx, "share-layout-focus");
    view.read_with(cx, |v, _| {
        assert_eq!(
            v.model.settings.share_layout,
            crate::settings::ShareLayout::Focus
        );
    });
    // Dock: one column and the divider; chat beside it.
    click(cx, "share-layout-dock");
    assert!(cx.debug_bounds("share-divider").is_some());
    let (tb, tc) = (
        cx.debug_bounds("share-tile-b").unwrap(),
        cx.debug_bounds("share-tile-c").unwrap(),
    );
    assert!(
        tb.origin.x == tc.origin.x && tb.bottom_right().y <= tc.origin.y,
        "one column: {tb:?} {tc:?}"
    );
    click(cx, "share-layout-grid");

    // Hide screens: nothing is watched; Show opens the panel again.
    click(cx, "share-hide-all");
    view.read_with(cx, |v, _| assert!(!v.model.call.panel_open));
    click(cx, "share-show-all");
    view.read_with(cx, |v, _| assert!(v.model.call.panel_open));

    // Bob stops: his picture goes.
    let stop = ServerMsg::PeerShare {
        user_id: "b".into(),
        share: None,
    };
    apply(&view, cx, Event::Server(Box::new(stop)));
    view.read_with(cx, |v, _| assert!(!v.share.screens.contains_key("b")));
}

/// Settings from the sidebar: each choice lands in the model, push to talk shows its key and takes a new one from a
/// key press, a missing device says so, and nothing is saved without a settings file (the real app's only).
#[gpui::test]
fn the_settings_view_changes_the_settings(cx: &mut TestAppContext) {
    use crate::settings::Denoise;
    use crate::voice::ptt::KeyMsg;

    let (view, cx, mut rx) = open(cx);
    // Tall enough for all of Settings > Voice without scrolling.
    cx.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(3000.)));
    signed_in(&view, cx);
    let (keys, watched) = std::sync::mpsc::channel();
    view.update(cx, |v, _| {
        v.ptt_tx = Some(keys);
        v.devices = (vec!["USB mic".into()], vec!["Speakers".into()]);
        v.model.settings.output_device = Some("Old headset".into());
    });
    click(cx, "open-settings");
    for s in [
        "settings",
        "settings-bitrate",
        "settings-mic",
        "settings-speakers",
        "settings-missing",
    ] {
        assert!(cx.debug_bounds(s).is_some(), "{s} is drawn");
    }
    assert!(
        cx.debug_bounds("settings-ptt-key").is_none(),
        "voice activity: no key"
    );
    assert!(
        cx.debug_bounds("settings-mic-1").is_none(),
        "the list is closed"
    );

    // The dropdowns: open, pick, closed again.
    click(cx, "settings-noise");
    click(cx, "settings-noise-2");
    view.read_with(cx, |v, _| {
        assert!(v.page.select.is_none(), "picking closes it");
    });
    click(cx, "settings-echo");
    click(cx, "settings-mic");
    click(cx, "settings-mic-1");
    click(cx, "settings-speakers");
    click(cx, "settings-speakers-0");
    view.read_with(cx, |v, _| {
        let s = &v.model.settings;
        assert_eq!(s.denoise, Denoise::Gate);
        assert!(!s.echo_cancel);
        assert_eq!(s.input_device.as_deref(), Some("USB mic"));
        assert_eq!(s.output_device, None, "back to the default");
    });

    click(cx, "settings-ptt");
    assert!(
        watched.try_iter().all(|m| m == KeyMsg::Watch(None)),
        "no call: the key thread does not poll"
    );
    click(cx, "settings-ptt-key");
    assert!(cx.debug_bounds("settings-capturing").is_some());
    cx.simulate_keystrokes("backspace");
    assert!(cx.debug_bounds("settings-key-problem").is_some());
    cx.simulate_keystrokes("ctrl-v");
    view.read_with(cx, |v, _| {
        assert!(v.capturing_key, "a key with Ctrl is refused");
    });
    cx.simulate_keystrokes("v");
    view.read_with(cx, |v, _| {
        assert_eq!(v.model.settings.ptt_key, "V");
        assert!(v.model.settings.push_to_talk && !v.capturing_key);
    });
    assert!(watched.try_iter().all(|m| m == KeyMsg::Watch(None)));

    // Reset to defaults asks first, then puts Talk mode back (push to talk off), not the devices.
    click(cx, "reset-talk-mode");
    click(cx, "reset-confirm");
    view.read_with(cx, |v, _| {
        let s = &v.model.settings;
        assert!(!s.push_to_talk && s.input_device.is_some());
    });
    click(cx, "settings-ptt");

    // Other apps: off, then on with its choices, then Reset puts it back off.
    assert!(
        cx.debug_bounds("settings-duck-amount").is_none(),
        "off: no choices"
    );
    click(cx, "settings-duck");
    for s in [
        "settings-duck-when",
        "settings-duck-amount",
        "settings-duck-down",
        "settings-duck-up",
    ] {
        assert!(cx.debug_bounds(s).is_some(), "{s} is drawn");
    }
    click(cx, "settings-duck-when");
    click(cx, "settings-duck-when-2");
    view.read_with(cx, |v, _| {
        let s = &v.model.settings;
        assert!(s.duck && s.duck_when == crate::settings::DuckWhen::Both);
    });
    click(cx, "reset-other-apps");
    click(cx, "reset-confirm");
    view.read_with(cx, |v, _| {
        let s = &v.model.settings;
        assert!(!s.duck && s.duck_when == crate::settings::DuckWhen::Others);
    });

    // Out of the settings, the window's own V presses and releases push to talk (Wayland has only these).
    click(cx, "settings-close");
    cx.simulate_keystrokes("v");
    // GPUI's test keystrokes are key downs only.
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("v").unwrap(),
    });
    let not_typing = |m: &KeyMsg| !matches!(m, KeyMsg::Typing(_));
    let got: Vec<KeyMsg> = watched.try_iter().filter(not_typing).collect();
    assert_eq!(got, [KeyMsg::Window(true), KeyMsg::Window(false)]);
    cx.simulate_keystrokes("b");
    assert!(watched.try_iter().find(not_typing).is_none(), "another key");

    // The call starts with these settings, closed until the key.
    drain(&mut rx);
    click(cx, "join-voice");
    let cmds = drain(&mut rx);
    assert_matches!(

            cmds.as_slice(),
            [Cmd::Voice(VoiceCmd::Start { setup, .. }), Cmd::Voice(VoiceCmd::Muted(true))]
                if setup.denoise == Denoise::Gate && setup.input.as_deref() == Some("USB mic"),
        "{cmds:?}"
    );
    assert_eq!(
        watched.try_iter().filter(not_typing).last(),
        Some(KeyMsg::Watch(Some(device_query::Keycode::V))),
        "the call watches the key"
    );
    view.update(cx, |v, cx| v.act(|m| m.set_ptt(true), cx));
    cx.run_until_parked();
    assert_matches!(
        drain(&mut rx).as_slice(),
        [Cmd::Voice(VoiceCmd::Muted(false))]
    );
}

/// A key bind's commands do what the mute and deafen keys do, in a call only, and a held key's repeats do nothing.
#[gpui::test]
fn key_bind_commands_act_on_the_call(cx: &mut TestAppContext) {
    use crate::single::Act;

    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    view.update(cx, |v, cx| {
        v.command(Act::ToggleMute, cx);
        assert!(!v.model.call.muted, "no call: nothing to mute");
        v.model.call.phase = crate::model::Phase::Joined;
        v.commanded = None;
    });
    drain(&mut rx);
    view.update(cx, |v, cx| {
        for _ in 0..4 {
            v.command(Act::ToggleMute, cx);
            assert!(v.model.call.muted, "once, and the repeats do nothing");
        }
    });
    assert!(
        !drain(&mut rx).is_empty(),
        "the engine and the server hear it"
    );
    view.update(cx, |v, cx| {
        v.command(Act::ToggleDeafen, cx);
        assert!(v.model.call.deafened, "another command acts at once");
        v.command(Act::ToggleDeafen, cx);
        v.commanded = v.commanded.map(|(a, at)| (a, at - super::COMMAND_REPEAT));
        v.command(Act::ToggleDeafen, cx);
        assert!(!v.model.call.deafened, "the next press");
    });
}

/// Push to talk ignores a press while typing: the key thread hears when a text input gains and loses focus.
#[gpui::test]
fn the_key_thread_hears_when_an_input_has_focus(cx: &mut TestAppContext) {
    use crate::voice::ptt::KeyMsg;
    let (view, cx, _rx) = open(cx);
    signed_in(&view, cx);
    let (keys, heard) = std::sync::mpsc::channel();
    view.update(cx, |v, _| v.ptt_tx = Some(keys));
    cx.update(|window, _| window.activate_window()); // GPUI's focus events need an active window
    cx.run_until_parked();
    let typing = |heard: &std::sync::mpsc::Receiver<KeyMsg>| {
        heard
            .try_iter()
            .filter_map(|m| match m {
                KeyMsg::Typing(t) => Some(t),
                _ => None,
            })
            .last()
    };
    view.update_in(cx, |v, window, cx| {
        v.composer.update(cx, |i, cx| i.focus(window, cx));
    });
    cx.run_until_parked();
    assert_eq!(typing(&heard), Some(true), "the composer has focus");
    cx.deactivate_window();
    assert_eq!(
        typing(&heard),
        Some(false),
        "another window has the keyboard"
    );
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    assert_eq!(typing(&heard), Some(true), "back");
    view.update_in(cx, |v, window, _| v.key_focus.focus(window));
    cx.run_until_parked();
    assert_eq!(typing(&heard), Some(false), "it lost it");
}

// GPUI 0.2.2 never clears `debug_bounds` between frames, so whether something went away is checked in the model.

/// A room with Markdown, a reaction of mine, a link alone, a file and a message of mine to edit.
fn chat_room(view: &Entity<Vesper>, cx: &mut VisualTestContext) {
    signed_in(view, cx);
    let mut md = msg(
        20,
        "b",
        "**bold** and `code` @ann\n- one\n  - two\n> quoted\n```rust\nfn x() {}\n```",
    );
    md["mentions"] = json!(["a"]);
    md["reactions"] = json!([{ "emoji": "\u{1f44d}", "user_ids": ["a", "b"] }]);
    let mut file = msg(22, "b", "notes.txt");
    file["attachments"] = json!([{ "id": "0123456789abcdef0123456789abcdef", "name": "notes.txt",
        "mime": "application/octet-stream", "size": 2048, "kind": "file" }]);
    let mut pic = msg(23, "b", "a picture");
    pic["attachments"] = json!([{ "id": IMAGE_ID, "name": "p.png", "mime": "image/png", "size": 100, "kind": "image" }]);
    let page: MessagePage = serde_json::from_value(json!({ "messages": [msg(10, "b", "first"),
        msg(11, "a", "mine"), md, msg(21, "b", "https://a.test/x"), file, pic],
        "more_before": false, "more_after": false }))
    .unwrap();
    apply(
        view,
        cx,
        Event::Latest {
            room: 1,
            page,
            socket: 1,
        },
    );
}

const IMAGE_ID: &str = "fedcba9876543210fedcba9876543210";

fn tagged(s: String) -> &'static str {
    s.leak()
}

fn focus_composer(view: &Entity<Vesper>, cx: &mut VisualTestContext) {
    view.update_in(cx, |v, window, cx| {
        v.composer.update(cx, |i, cx| i.focus(window, cx));
    });
}

#[gpui::test]
fn markdown_reactions_links_and_files(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    chat_room(&view, cx);
    // An image is fetched once it is drawn, and shows when it comes.
    let cmds = drain(&mut rx);
    let fetches = cmds
        .iter()
        .filter(|c| matches!(c, Cmd::FetchImage(id) if id == IMAGE_ID))
        .count();
    assert_eq!(fetches, 1, "{cmds:?}");
    let picture = crate::files::Picture {
        width: 2,
        height: 2,
        bgra: vec![255; 16],
        delays: vec![],
    };
    apply(
        &view,
        cx,
        Event::Image {
            id: IMAGE_ID.into(),
            picture: Some(picture),
        },
    );
    assert!(
        cx.debug_bounds(tagged(format!("image-{IMAGE_ID}")))
            .is_some()
    );
    view.read_with(cx, |v, _| {
        assert!(matches!(
            v.images.get(IMAGE_ID),
            Some(super::chat::Img::Ready(_))
        ));
    });
    assert!(
        drain(&mut rx)
            .iter()
            .all(|c| !matches!(c, Cmd::FetchImage(_))),
        "fetched once"
    );
    // The Markdown message draws its blocks; the day row heads the first message.
    for s in [
        "message-20",
        "md-20-1",
        "day-10",
        "reactions-20",
        "reaction-20-0",
        "file-0123456789abcdef0123456789abcdef",
    ] {
        assert!(cx.debug_bounds(s).is_some(), "{s} is drawn");
    }
    let blocks = (1..10)
        .filter(|n| cx.debug_bounds(tagged(format!("md-20-{n}"))).is_some())
        .count();
    assert!(blocks >= 4, "paragraph, list items, quote: {blocks}");
    assert!(cx.debug_bounds("day-11").is_none(), "same day");

    // My reaction comes off on a click.
    click(cx, "reaction-20-0");
    assert_matches!(
        drain(&mut rx).as_slice(), [Cmd::React { id: 20, on: false, emoji }] if emoji == "\u{1f44d}"
    );
    // The picker adds another: it opens on Recent, the quick six before any pick.
    click(cx, "react-21");
    assert!(cx.debug_bounds("picker-21").is_some());
    click(cx, "pick-21-1");
    assert_matches!(
        drain(&mut rx).as_slice(),
        [Cmd::React {
            id: 21,
            on: true,
            emoji,
        }] if emoji == "\u{1f602}"
    );
    view.read_with(cx, |v, _| {
        assert_eq!(v.model.picking, None);
        assert_eq!(v.model.settings.recent_emoji, ["\u{1f602}"]);
    });

    // A link opens in the browser.
    let link = cx.debug_bounds("md-21-1").unwrap();
    cx.simulate_click(
        link.origin + gpui::point(gpui::px(4.), gpui::px(4.)),
        Modifiers::none(),
    );
    cx.run_until_parked();
    assert_eq!(cx.opened_url().as_deref(), Some("https://a.test/x"));

    // Save asks where, then downloads there.
    click(cx, "save-0123456789abcdef0123456789abcdef");
    assert!(cx.did_prompt_for_new_path());
    let to = std::env::temp_dir().join("vesper-test-notes.txt");
    cx.simulate_new_path_selection(|_| Some(to.clone()));
    cx.run_until_parked();
    assert_matches!(
        drain(&mut rx).as_slice(), [Cmd::Download { to: t, open: false, .. }] if *t == to
    );

    // A pin, then the pins panel.
    click(cx, "pin-21");
    assert_matches!(drain(&mut rx).as_slice(), [Cmd::Pin { id: 21, on: true }]);
    click(cx, "pins-button");
    assert_matches!(drain(&mut rx).as_slice(), [Cmd::LoadPins(1)]);
    let pinned: vesper_protocol::Message =
        serde_json::from_value(msg(21, "b", "https://a.test/x")).unwrap();
    apply(
        &view,
        cx,
        Event::Pins {
            room: 1,
            pins: Ok(vec![pinned]),
        },
    );
    assert!(cx.debug_bounds("pinned-21").is_some());
}

/// The messages keep their picture (`panes.rs`) while only things around them change, and are drawn again when one of
/// them changes.
#[gpui::test]
fn what_moves_around_the_messages_does_not_draw_them_again(cx: &mut TestAppContext) {
    let (view, cx, _rx) = open(cx);
    signed_in(&view, cx);
    let server = |m: serde_json::Value| Event::Server(Box::new(serde_json::from_value(m).unwrap()));
    let draws = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| (v.draws, v.tl.list_draws));
    cx.update(|w, _| w.refresh());
    cx.run_until_parked();
    let texts = cx.read(super::select::Selection::drawn).len();
    assert!(texts > 3, "{texts}");
    let (all, list) = draws(cx);

    apply(
        &view,
        cx,
        server(json!({ "type": "typing", "room_id": 1, "user_id": "b" })),
    );
    assert!(cx.debug_bounds("typing").is_some());
    let typing = draws(cx);
    assert!(typing.0 > all, "the typing line is drawn");
    view.update_in(cx, |v, window, cx| {
        v.composer.update(cx, |i, cx| i.insert("hey", window, cx));
    });
    cx.run_until_parked();
    let typed = draws(cx);
    assert!(typed.0 > typing.0, "the composer is drawn");
    let button = cx.debug_bounds("send").unwrap();
    cx.simulate_mouse_move(button.center(), None, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(draws(cx).1, list, "not one of them drew the messages");
    assert_eq!(
        cx.read(super::select::Selection::drawn).len(),
        texts,
        "and their text can still be selected"
    );

    // A row's More menu opens, and stays as it is while the messages are not drawn.
    view.update(cx, |v, cx| {
        v.tl.menu = Some(10);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(draws(cx).1 > list, "the row with the menu is drawn");
    let around = |cx: &mut VisualTestContext| {
        view.update_in(cx, |v, _, cx| v.notify_frame(cx));
        cx.run_until_parked();
        draws(cx).1
    };
    let open = around(cx);
    assert_eq!((around(cx), around(cx)), (open, open));

    let mut new = msg(13, "b", "a new one");
    new["created_at"] = json!(1_700_000_000_013_i64);
    apply(
        &view,
        cx,
        server(json!({ "type": "message_new", "message": new })),
    );
    let shown = draws(cx).1;
    assert!(shown > open, "a new message is drawn");
    assert_eq!(around(cx), shown);
    assert!(
        cx.debug_bounds("message-13").is_some(),
        "a test finds it in a frame that kept the picture"
    );
    assert!(
        cx.read(super::select::Selection::drawn)
            .iter()
            .any(|(_, t)| t.as_ref() == "a new one")
    );
}

#[gpui::test]
fn new_messages_rise_a_jump_flashes_and_a_reaction_bumps(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    chat_room(&view, cx);
    view.read_with(cx, |v, _| {
        assert!(v.tl.rising().is_empty(), "history does not rise");
    });
    view.update(cx, |v, _| v.side.unsettle());
    let live = |id: i64| -> Event {
        let m = serde_json::from_value(msg(id, "b", "live")).unwrap();
        Event::Server(Box::new(ServerMsg::MessageNew { message: m }))
    };
    apply(&view, cx, live(30));
    view.read_with(cx, |v, _| {
        assert_eq!(v.tl.rising(), [30], "a live message rises");
    });
    // Mine rises too (my send comes back as the same push).
    let m = serde_json::from_value(msg(31, "a", "mine")).unwrap();
    apply(
        &view,
        cx,
        Event::Server(Box::new(ServerMsg::MessageNew { message: m })),
    );
    view.read_with(cx, |v, _| assert_eq!(v.tl.rising(), [30, 31]));
    // An older page does not.
    let page: MessagePage = serde_json::from_value(json!({ "messages": [msg(5, "b", "old")],
        "more_before": false, "more_after": false }))
    .unwrap();
    apply(
        &view,
        cx,
        Event::Older {
            room: 1,
            page,
            before: 10,
            socket: 1,
        },
    );
    view.read_with(cx, |v, _| assert!(!v.tl.rising().contains(&5)));
    // A reply's quote jumps to the message and flashes it.
    view.update(cx, |v, _| assert!(v.model.jump_to(10)));
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    view.read_with(cx, |v, _| assert_eq!(v.tl.flashing(), Some(10)));
    // A new reaction bumps its whole pill; a new count bumps the count.
    let mut m = msg(20, "b", "x");
    m["updated_at"] = json!(500);
    m["reactions"] = json!([{ "emoji": "\u{1f44d}", "user_ids": ["a", "b", "c"] },
        { "emoji": "\u{1f602}", "user_ids": ["b"] }]);
    apply(
        &view,
        cx,
        Event::Changed(Box::new(serde_json::from_value(m).unwrap())),
    );
    view.read_with(cx, |v, _| {
        let mut b = v.tl.bumped();
        b.sort();
        assert_eq!(
            b,
            [
                (20, "\u{1f44d}".into(), false),
                (20, "\u{1f602}".into(), true)
            ],
            "the count, then a new pill"
        );
    });
    drain(&mut rx);
}

#[gpui::test]
fn a_vote_on_a_poll_half_scrolled_off_keeps_the_place(cx: &mut TestAppContext) {
    let (view, cx, _rx) = open(cx);
    chat_room(&view, cx);
    let mut poll = msg(30, "b", "Which game?");
    poll["poll"] = json!({ "question": "Which game?", "options": [
        { "text": "Co-op", "voters": [] }, { "text": "Racing", "voters": [] }] });
    // The poll, then enough after it that it can be at the top of a scrolled list.
    for m in std::iter::once(poll.clone()).chain((31..80).map(|id| msg(id, "b", "later"))) {
        let message = serde_json::from_value(m).unwrap();
        apply(
            &view,
            cx,
            Event::Server(Box::new(ServerMsg::MessageNew { message })),
        );
    }
    settle(cx);
    let top = |v: &Vesper| {
        let at = v.list.logical_scroll_top();
        let id = v
            .model
            .log()
            .unwrap()
            .messages
            .get(at.item_ix)
            .map(|m| m.id);
        (id, at.offset_in_item)
    };
    view.update(cx, |v, cx| {
        let messages = &v.model.log().unwrap().messages;
        v.list.scroll_to(gpui::ListOffset {
            item_ix: messages.iter().position(|m| m.id == 30).unwrap(),
            offset_in_item: gpui::px(30.),
        });
        cx.notify();
    });
    cx.run_until_parked();
    let held = (Some(30), gpui::px(30.));
    assert_eq!(view.read_with(cx, |v, _| top(v)), held);
    // Someone else votes: the message comes again with a newer stamp, and the row is measured again.
    poll["updated_at"] = json!(500);
    poll["poll"]["options"][1]["voters"] = json!(["b"]);
    let m = serde_json::from_value(poll).unwrap();
    apply(
        &view,
        cx,
        Event::Server(Box::new(ServerMsg::MessageUpdated { message: m })),
    );
    assert_eq!(view.read_with(cx, |v, _| top(v)), held);
}

#[gpui::test]
fn the_new_row_shows_until_read_then_goes(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    // hangout: read up to 1, then two from Bob.
    let page: MessagePage =
        serde_json::from_value(json!({ "messages": [msg(1, "a", "old"), msg(2, "b", "new"),
        msg(3, "b", "newer")], "more_before": false, "more_after": false }))
        .unwrap();
    view.update_in(cx, |v, window, cx| v.open_room(2, window, cx));
    cx.run_until_parked();
    view.update(cx, |v, _| {
        v.model.state.unread.get_mut(&2).unwrap().last_read_id = 1;
    });
    apply(
        &view,
        cx,
        Event::Latest {
            room: 2,
            page,
            socket: 1,
        },
    );
    assert!(cx.debug_bounds("new-row").is_some());
    view.read_with(cx, |v, _| {
        assert!(v.heads[1].new && !v.heads[2].new, "before the first unread");
        assert!(!v.tl.read_done());
    });
    // Read: the row starts its way out.
    view.update(cx, |v, cx| {
        v.model.state.unread.get_mut(&2).unwrap().last_read_id = 3;
        cx.notify();
    });
    cx.run_until_parked();
    view.read_with(cx, |v, _| assert!(v.tl.read_done()));
    drain(&mut rx);
}

#[gpui::test]
fn the_upload_tray_shows_progress_cancels_and_sends(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    chat_room(&view, cx);
    drain(&mut rx);
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a.txt"), dir.path().join("b.txt"));
    std::fs::write(&a, "aaa").unwrap();
    std::fs::write(&b, "bbbb").unwrap();
    view.update(cx, |v, cx| {
        v.model.state.me.as_mut().unwrap().upload_max = 1 << 20;
        v.attach_paths(vec![a.clone(), b.clone(), dir.path().to_path_buf()], cx);
    });
    cx.run_until_parked();
    let cmds = drain(&mut rx);
    assert_matches!(
        cmds.as_slice(), [Cmd::Upload { key: 1, path, .. }, Cmd::Upload { key: 2, .. }] if *path == a,
        "the folder is left out: {cmds:?}"
    );
    for s in ["upload-tray", "upload-1", "upload-2", "upload-remove-1"] {
        assert!(cx.debug_bounds(s).is_some(), "{s} is drawn");
    }
    apply(
        &view,
        cx,
        Event::UploadProgress {
            key: 1,
            progress: 0.5,
        },
    );
    view.read_with(cx, |v, _| assert_eq!(v.model.tray.items[0].progress, 0.5));

    // Cancel stops the running upload and the row goes.
    click(cx, "upload-remove-2");
    assert_matches!(drain(&mut rx).as_slice(), [Cmd::CancelUpload(2)]);
    view.read_with(cx, |v, _| assert_eq!(v.model.tray.items.len(), 1));

    // Sending waits for the file, then takes it.
    focus_composer(&view, cx);
    cx.simulate_keystrokes("enter");
    assert!(cx.debug_bounds("room-error").is_some(), "still uploading");
    let att = serde_json::from_value(json!({ "id": "u1", "name": "a.txt",
        "mime": "application/octet-stream", "size": 3, "kind": "file" }))
    .unwrap();
    apply(
        &view,
        cx,
        Event::Uploaded {
            key: 1,
            attachment: att,
        },
    );
    drain(&mut rx);
    cx.simulate_keystrokes("enter");
    let cmds = drain(&mut rx);
    assert_matches!(
        cmds.as_slice(), [Cmd::Send { body, attachments, .. }] if body.is_empty() && attachments.len() == 1,
        "{cmds:?}"
    );
}

#[gpui::test]
fn edit_reply_delete_mentions_and_typing(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    chat_room(&view, cx);
    drain(&mut rx);

    // Up in the empty composer edits my last message; Enter saves.
    focus_composer(&view, cx);
    cx.simulate_keystrokes("up");
    assert!(cx.debug_bounds("edit-box").is_some());
    view.read_with(cx, |v, cx| {
        assert_eq!(v.model.editing, Some(11));
        assert_eq!(v.edit.read(cx).value(), "mine");
    });
    cx.simulate_input(" again");
    cx.simulate_keystrokes("enter");
    let cmds = drain(&mut rx);
    assert_matches!(
        cmds.as_slice(), [Cmd::Edit { id: 11, body }] if body == "mine again",
        "{cmds:?}"
    );
    let mut edited = msg(11, "a", "mine again");
    (edited["updated_at"], edited["edited_at"]) = (json!(99), json!(99));
    apply(
        &view,
        cx,
        Event::Edited(Box::new(serde_json::from_value(edited).unwrap())),
    );
    view.read_with(cx, |v, _| assert_eq!(v.model.editing, None));
    // Esc leaves an edit without saving.
    cx.simulate_keystrokes("up");
    view.read_with(cx, |v, _| assert_eq!(v.model.editing, Some(11)));
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |v, _| assert_eq!(v.model.editing, None));
    assert!(drain(&mut rx).is_empty());

    // Delete is in the More menu, and asks first.
    click(cx, "more-11");
    assert!(cx.debug_bounds("menu-11").is_some());
    click(cx, "delete-11");
    assert!(cx.debug_bounds("confirm-11").is_some());
    assert!(drain(&mut rx).is_empty());
    click(cx, "confirm-delete");
    assert_matches!(drain(&mut rx).as_slice(), [Cmd::Delete(11)]);
    assert!(
        cx.debug_bounds("delete-10").is_none(),
        "not someone else's, for a member"
    );

    // Reply, with the @ list on the way.
    click(cx, "reply-10");
    assert!(cx.debug_bounds("reply-bar").is_some());
    focus_composer(&view, cx);
    cx.simulate_input("hi @b");
    assert!(cx.debug_bounds("mention-bob").is_some());
    cx.simulate_keystrokes("tab");
    view.read_with(cx, |v, cx| {
        assert_eq!(v.composer.read(cx).value(), "hi @bob ");
    });
    view.read_with(cx, |v, _| assert!(v.mention.is_none()));
    drain(&mut rx);
    cx.simulate_keystrokes("enter");
    assert_matches!(
        drain(&mut rx).as_slice(), [Cmd::Send { body, reply_to: Some(10), .. }] if body == "hi @bob"
    );

    // Someone typing shows under the list.
    apply(
        &view,
        cx,
        Event::Server(Box::new(ServerMsg::Typing {
            room_id: 1,
            user_id: "b".into(),
        })),
    );
    assert!(cx.debug_bounds("typing").is_some());
}

/// A name in the sidebar's voice list opens the person card to its right; a moderator's card acts on a member, and
/// Disconnect asks first.
#[gpui::test]
fn the_person_card_opens_from_the_sidebar_and_moderates(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    view.update(cx, |v, _| {
        v.model.state.me.as_mut().unwrap().user.role = vesper_protocol::Role::Moderator;
    });
    drain(&mut rx);
    click(cx, "person-2-b");
    let row = cx.debug_bounds("person-2-b").unwrap();
    let card = cx.debug_bounds("person-card").expect("the card opens");
    assert!(
        (card.left() - row.right() - gpui::px(4.)).abs() < gpui::px(1.)
            && (card.top() - row.top()).abs() < gpui::px(1.),
        "4 px right of the row, tops lined up: {card:?} {row:?}"
    );
    click(cx, "person-mute-15m");
    let cmds = drain(&mut rx);
    assert_matches!(
        cmds.as_slice(), [Cmd::Moderate { user_id, action: "force-mute", mute: Some(ForceMute { muted: true, seconds: Some(900) }) }] if user_id == "b",
        "{cmds:?}"
    );
    apply(&view, cx, Event::Moderated(Err("Not allowed.".into())));
    assert!(cx.debug_bounds("person-error").is_some());
    click(cx, "person-disconnect");
    assert!(cx.debug_bounds("person-confirm").is_some());
    click(cx, "person-confirm-disconnect");
    let cmds = drain(&mut rx);
    assert_matches!(
        cmds.as_slice(),
        [Cmd::Moderate {
            action: "disconnect",
            mute: None,
            ..
        }],
        "{cmds:?}"
    );

    apply(&view, cx, Event::Moderated(Ok(())));
    // Message opens the DM the server answers with.
    click(cx, "person-2-b");
    click(cx, "person-message");
    assert_matches!(drain(&mut rx).as_slice(), [Cmd::OpenDm(u)] if u == "b");
    let dm = serde_json::from_value(json!({ "kind": "dm", "id": 3, "name": "x", "position": 3,
        "restricted": false, "members": ["a", "b"], "archived": false }))
    .unwrap();
    apply(&view, cx, Event::DmOpened(Box::new(dm)));
    view.read_with(cx, |v, _| {
        assert_eq!(v.model.active, Some(3));
        assert!(v.person.is_none());
    });
}

/// A name in the timeline opens its author's card.
#[gpui::test]
fn a_name_in_the_timeline_opens_the_card(cx: &mut TestAppContext) {
    let (view, cx, _rx) = open(cx);
    signed_in(&view, cx);
    // The list settles its alignment a frame after the page: draw again, so the bounds are the settled ones.
    cx.update(|w, _| w.refresh());
    cx.run_until_parked();
    click(cx, "name-10");
    view.read_with(cx, |v, _| {
        assert_eq!(v.person.as_ref().map(|c| c.user_id.as_str()), Some("b"));
    });
    click(cx, "name-10");
    view.read_with(cx, |v, _| {
        assert!(v.person.is_none(), "a second click closes it");
    });
}

/// A DM call rings: Accept joins it, Decline tells the server.
#[gpui::test]
fn a_ring_is_accepted_or_declined(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    let ring = |room| ServerMsg::RingStart {
        room_id: room,
        user_id: "b".into(),
    };
    apply(&view, cx, Event::Server(Box::new(ring(3))));
    assert!(cx.debug_bounds("ring-prompt").is_some());
    drain(&mut rx);
    click(cx, "ring-decline");
    assert_matches!(
        drain(&mut rx).as_slice(),
        [Cmd::Signal(ClientMsg::DeclineRing { room_id: 3 })]
    );
    apply(&view, cx, Event::Server(Box::new(ring(3))));
    click(cx, "ring-accept");
    let cmds = drain(&mut rx);
    assert!(
        cmds.iter()
            .any(|c| matches!(c, Cmd::Voice(VoiceCmd::Start { .. }))),
        "{cmds:?}"
    );
    view.read_with(cx, |v, _| {
        assert_eq!(v.model.active, Some(3));
        assert!(v.model.rings.is_empty());
    });
}

/// Offline: the banner counts down and Try now asks the socket to try at once.
#[gpui::test]
fn the_connection_banner_retries_now(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    drain(&mut rx);
    apply(
        &view,
        cx,
        Event::Offline {
            retry_in: std::time::Duration::from_secs(4),
        },
    );
    assert!(cx.debug_bounds("connection-banner").is_some());
    click(cx, "retry-now");
    assert_matches!(drain(&mut rx).as_slice(), [Cmd::RetryNow]);
}

// Idle means no redraws: nothing the user can see moves, so no view or input asks to be drawn again. A caret blink
// used to keep going on inputs that were not focused (vendor/gpui-component/PATCHED.txt): the password cleared after
// sign in, and the composer focused by a room that opened and lost the focus before it was drawn.
#[gpui::test]
fn an_idle_window_asks_for_no_redraws(cx: &mut TestAppContext) {
    use std::cell::Cell;
    use std::rc::Rc;
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    view.update_in(cx, |v, window, cx| {
        v.password.update(cx, |i, cx| i.set_value("", window, cx));
        v.open_room(2, window, cx);
        v.key_focus.focus(window);
    });
    // Past every animation (the longest is the 1.5 s sidebar calm).
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(3));
    cx.run_until_parked();
    let notes = Rc::new(Cell::new(0));
    let watched = view.read_with(cx, |v, _| {
        [&v.server, &v.username, &v.password, &v.composer, &v.edit].map(|e| e.clone())
    });
    cx.update(|_, cx| {
        let n = notes.clone();
        cx.observe(&view, move |_, _| n.set(n.get() + 1)).detach();
        for e in watched {
            let n = notes.clone();
            cx.observe(&e, move |_, _| n.set(n.get() + 1)).detach();
        }
    });
    // The caret's blink runs on smol's real-time timer, not the test clock: wait for real, past two blinks.
    for _ in 0..3 {
        std::thread::sleep(std::time::Duration::from_millis(450));
        cx.run_until_parked();
    }
    assert_eq!(notes.get(), 0, "redraws asked for while idle");
    drain(&mut rx);
}

fn new_msg(view: &Entity<Vesper>, cx: &mut VisualTestContext, id: i64) {
    let m = serde_json::from_value(msg(id, "b", "live")).unwrap();
    apply(
        view,
        cx,
        Event::Server(Box::new(ServerMsg::MessageNew { message: m })),
    );
}

fn composer_text(view: &Entity<Vesper>, cx: &mut VisualTestContext) -> String {
    view.read_with(cx, |v, cx| v.composer.read(cx).value().to_string())
}

/// A dialog takes the focus: Enter confirms it (not the composer under it), and a click on its backdrop closes it and
/// reaches nothing under it.
#[gpui::test]
fn a_dialog_takes_enter_and_blocks_clicks(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    chat_room(&view, cx);
    focus_composer(&view, cx);
    cx.simulate_input("half typed");
    click(cx, "more-11");
    click(cx, "delete-11");
    assert!(cx.debug_bounds("confirm-11").is_some());
    drain(&mut rx);
    // The sidebar's room 2 under the backdrop.
    click(cx, "room-2");
    view.read_with(cx, |v, _| {
        assert_eq!(v.model.active, Some(1), "the backdrop took the click");
        assert_eq!(
            v.model.confirm_delete, None,
            "and closed the dialog, as the web's"
        );
    });
    click(cx, "more-11");
    click(cx, "delete-11");
    drain(&mut rx);
    cx.simulate_keystrokes("enter");
    let cmds = drain(&mut rx);
    assert_matches!(cmds.as_slice(), [Cmd::Delete(11)], "{cmds:?}");
    assert_eq!(composer_text(&view, cx), "half typed");
    view.read_with(cx, |v, _| assert_eq!(v.model.confirm_delete, None));
    // The focus is back in the composer.
    cx.simulate_input("!");
    assert_eq!(composer_text(&view, cx), "half typed!");
}

/// Esc closes the topmost thing, like the web: a dialog, the person card, a menu, then declines a ring.
#[gpui::test]
fn escape_closes_dialogs_cards_menus_and_declines_a_ring(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    chat_room(&view, cx);
    apply(
        &view,
        cx,
        Event::Server(Box::new(ServerMsg::RingStart {
            room_id: 3,
            user_id: "b".into(),
        })),
    );
    focus_composer(&view, cx);
    click(cx, "more-11");
    click(cx, "delete-11");
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |v, _| assert_eq!(v.model.confirm_delete, None));
    assert!(drain(&mut rx).iter().all(|c| !matches!(c, Cmd::Delete(_))));

    focus_composer(&view, cx);
    click(cx, "person-2-b");
    view.read_with(cx, |v, _| assert!(v.person.is_some()));
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |v, _| assert!(v.person.is_none()));

    click(cx, "more-11");
    view.read_with(cx, |v, _| assert_eq!(v.tl.menu, Some(11)));
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |v, _| assert_eq!(v.tl.menu, None));

    click(cx, "account");
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |v, _| assert!(!v.side.account_open));

    drain(&mut rx);
    cx.simulate_keystrokes("escape");
    assert_matches!(
        drain(&mut rx).as_slice(),
        [Cmd::Signal(ClientMsg::DeclineRing { room_id: 3 })]
    );
}

/// Joins room 1's call with Bob sharing, watches him and takes a picture.
fn watching_bob(
    view: &Entity<Vesper>,
    cx: &mut VisualTestContext,
    rx: &mut UnboundedReceiver<Cmd>,
) {
    signed_in(view, cx);
    click(cx, "join-voice");
    let call = |ev| Event::Voice { call: 1, ev };
    apply(view, cx, call(VoiceEvent::Offer("offer".into())));
    let bob = serde_json::from_value(
        json!({ "user_id": "b", "name": "Bob", "room_id": 1, "muted": false,
        "deafened": false, "force_muted": false, "share": { "fps": 60, "bitrate_kbps": 8000 } }),
    )
    .unwrap();
    let joined = ServerMsg::Joined {
        user_id: "a".into(),
        answer: "answer".into(),
        peers: vec![bob],
        session: 0,
        ice_restart: false,
    };
    apply(view, cx, Event::Server(Box::new(joined)));
    drain(rx);
}

fn frame() -> crate::voice::Frame {
    crate::voice::Frame {
        user_id: "b".into(),
        width: 16,
        height: 9,
        bgra: std::sync::Arc::new([0u8, 0, 255, 255].repeat(16 * 9)),
    }
}

/// The share counts as not shown, and the timer for its `watch off` runs (the grace is on the real clock, which
/// the model's tests cover).
fn assert_off_due(view: &Entity<Vesper>, cx: &mut VisualTestContext) {
    view.read_with(cx, |v, _| {
        assert!(!v.model.call.share_visible);
        assert!(v.watch_timer.is_some());
    });
}

/// A window that is not drawn (minimised, covered) stops watching: pictures that wait untaken for 2 s say so, and
/// the `watch off` is due after the grace, with no draw.
#[gpui::test]
fn a_share_nobody_draws_is_stopped(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    watching_bob(&view, cx, &mut rx);
    // A picture comes, and no frame is drawn (the model is fed without a notify, as a hidden window would).
    view.update(cx, |v, cx| {
        v.model.call.frames.insert("b".into(), frame());
        v.frame_came(cx);
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(3));
    cx.run_until_parked();
    assert_off_due(&view, cx);
}

/// Closing the window during a call minimises it: the share counts as not shown at once.
#[gpui::test]
fn a_minimised_window_stops_watching(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    watching_bob(&view, cx, &mut rx);
    view.update(cx, |v, cx| v.minimised_by_close(cx));
    cx.update(|w, _| w.refresh());
    cx.run_until_parked();
    assert_off_due(&view, cx);
}

/// Back from the tray, a share is watched again at the first draw, even when the window did not get the focus.
#[gpui::test]
fn a_window_back_from_the_tray_watches_again(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    watching_bob(&view, cx, &mut rx);
    // No draw while it is hidden, as on Wayland: the test platform would draw it.
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.go_to_tray(true, window, cx);
            assert!(v.minimised && !v.model.call.share_visible);
        });
        window.refresh();
    });
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        assert!(!v.minimised);
        assert!(v.model.call.share_visible);
    });
}

/// "Keep running in the tray" counts for the app's own close button too, with no call: it quit before.
#[gpui::test]
fn the_app_s_close_button_follows_the_setting(cx: &mut TestAppContext) {
    let (view, cx, _rx) = open(cx);
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.model.settings.on_close = crate::settings::OnClose::Quit;
            assert!(!v.close_to_tray(window, cx));
            assert!(!v.minimised);
            v.go_to_tray(true, window, cx);
            assert!(v.minimised, "hidden: messages notify, shares stop");
        });
    });
}

/// The "System" theme changes with the system at once, not at the next message; the others stay.
#[gpui::test]
fn the_system_theme_follows_the_system(cx: &mut TestAppContext) {
    use gpui::WindowAppearance;

    use super::theme::Scheme;
    let (view, cx, _rx) = open(cx);
    let look = |scheme: &str, to: WindowAppearance, cx: &mut VisualTestContext| {
        view.update(cx, |v, _| v.model.settings.scheme = scheme.into());
        cx.simulate_appearance(to);
        cx.run_until_parked();
        cx.update(|_, cx| super::theme::tokens(cx).scheme)
    };
    assert_eq!(look("system", WindowAppearance::Dark, cx), Scheme::Dark);
    assert_eq!(look("system", WindowAppearance::Light, cx), Scheme::Light);
    assert_eq!(look("dark", WindowAppearance::Light, cx), Scheme::Dark);
}

/// A share tile's controls show while the pointer is on the tile or on the controls themselves, and go once it
/// leaves both. They occlude the tile (a click on a button never points), so the tile alone counted as left the moment
/// the pointer reached them, and they faded out under it.
#[gpui::test]
fn share_controls_stay_while_the_pointer_is_on_them(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    watching_bob(&view, cx, &mut rx);
    apply(
        &view,
        cx,
        Event::Voice {
            call: 1,
            ev: VoiceEvent::Frame(frame()),
        },
    );
    let shown = |view: &Entity<Vesper>, cx: &mut VisualTestContext| {
        view.read_with(cx, |v, _| v.share.controls_shown("b-Big"))
    };
    let mv = |cx: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>| {
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.run_until_parked();
    };
    let tile = cx.debug_bounds("share-tile-b").expect("the tile");
    let controls = cx.debug_bounds("share-controls-b").expect("the controls");
    let zoom = cx.debug_bounds("share-zoom-b").expect("a button");
    assert!(inside(controls, tile));
    assert!(!shown(&view, cx));

    mv(cx, tile.center());
    assert!(shown(&view, cx), "on the picture");
    mv(
        cx,
        controls.origin + gpui::point(gpui::px(1.), gpui::px(1.)),
    );
    assert!(shown(&view, cx), "on the controls' edge");
    mv(cx, zoom.center());
    assert!(shown(&view, cx), "on a button");
    // Still there once a fade would have run out.
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(500));
    cx.run_until_parked();
    assert!(shown(&view, cx), "still on a button");
    // Back on the picture, then off the tile.
    mv(cx, tile.center());
    assert!(shown(&view, cx));
    mv(
        cx,
        gpui::point(
            tile.origin.x + tile.size.width / 2.,
            tile.origin.y - gpui::px(4.),
        ),
    );
    assert!(!shown(&view, cx), "off the tile");
    // Straight from outside onto the controls.
    mv(cx, zoom.center());
    assert!(shown(&view, cx));
    // A click on Zoom zooms, and does not point (the controls still take the click).
    drain(&mut rx);
    cx.simulate_click(zoom.center(), Modifiers::none());
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        assert!(v.share.zoom.contains_key("b"));
        assert!(v.model.call.markers.is_empty());
    });
    assert!(
        !drain(&mut rx)
            .iter()
            .any(|c| matches!(c, Cmd::Signal(ClientMsg::Point { .. })))
    );
}

/// Each room keeps its own draft, like the web: text typed in one never goes to another.
#[gpui::test]
fn each_room_keeps_its_draft(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    focus_composer(&view, cx);
    cx.simulate_input("for general");
    click(cx, "room-2");
    assert_eq!(composer_text(&view, cx), "");
    cx.simulate_input("for hangout");
    click(cx, "room-1");
    assert_eq!(composer_text(&view, cx), "for general");
    drain(&mut rx);
    click(cx, "room-2");
    assert_eq!(composer_text(&view, cx), "for hangout");
    assert!(
        !drain(&mut rx)
            .iter()
            .any(|c| matches!(c, Cmd::Signal(ClientMsg::Typing { .. }))),
        "a draft put back is not typing"
    );
}

/// Settings covers the room: what comes in the room meanwhile is not marked read until it shows again.
#[gpui::test]
fn the_room_behind_settings_is_not_marked_read(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    view.update(cx, |v, _| v.model.focused = true);
    click(cx, "open-settings");
    drain(&mut rx);
    new_msg(&view, cx, 13);
    let cmds = drain(&mut rx);
    assert!(
        !cmds.iter().any(|c| matches!(c, Cmd::MarkRead { .. })),
        "{cmds:?}"
    );
    click(cx, "settings-close");
    assert!(
        drain(&mut rx)
            .iter()
            .any(|c| matches!(c, Cmd::MarkRead { room: 1, id: 13 }))
    );
}

/// A ring plays its sound every 2.5 s while it shows, like the web, minimised or not.
#[gpui::test]
fn a_ring_plays_until_it_ends(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    let ring = ServerMsg::RingStart {
        room_id: 3,
        user_id: "b".into(),
    };
    apply(&view, cx, Event::Server(Box::new(ring)));
    view.read_with(cx, |v, _| {
        assert_eq!(v.ring_sound.as_ref().map(|r| r.0), Some(3));
    });
    apply(
        &view,
        cx,
        Event::Server(Box::new(ServerMsg::RingStop { room_id: 3 })),
    );
    view.read_with(cx, |v, _| assert!(v.ring_sound.is_none()));
    drain(&mut rx);
}

/// Late answers after a sign out change nothing: a picture is not cached, a download is not opened.
#[gpui::test]
fn late_pictures_after_sign_out_are_dropped(cx: &mut TestAppContext) {
    let (view, cx, _rx) = open(cx);
    signed_in(&view, cx);
    view.update_in(cx, |v, window, cx| v.sign_out(window, cx));
    let picture = crate::files::Picture {
        width: 2,
        height: 2,
        bgra: vec![255; 16],
        delays: vec![],
    };
    apply(
        &view,
        cx,
        Event::Image {
            id: IMAGE_ID.into(),
            picture: Some(picture),
        },
    );
    view.read_with(cx, |v, _| assert!(v.images.is_empty()));
}

/// Enter while an input method is composing ends the composition; it does not send.
#[gpui::test]
fn enter_while_composing_does_not_send(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler as _;
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    focus_composer(&view, cx);
    view.update_in(cx, |v, window, cx| {
        v.composer.update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(None, "ka", None, window, cx);
        });
    });
    drain(&mut rx);
    cx.simulate_keystrokes("enter");
    assert!(
        !drain(&mut rx).iter().any(|c| matches!(c, Cmd::Send { .. })),
        "nothing sent"
    );
    assert_eq!(composer_text(&view, cx), "ka");
}

/// A lost session's sign in screen and the next session start clean: no card, menu or cached pictures carry over.
#[gpui::test]
fn a_lost_session_resets_the_view(cx: &mut TestAppContext) {
    let (view, cx, _rx) = open(cx);
    signed_in(&view, cx);
    click(cx, "person-2-b");
    click(cx, "account");
    focus_composer(&view, cx);
    cx.simulate_input("draft");
    apply(&view, cx, Event::SessionEnded);
    view.read_with(cx, |v, cx| {
        assert!(v.person.is_none());
        assert!(!v.side.account_open);
        assert!(v.images.is_empty() && v.drafts.is_empty());
        assert_eq!(v.composer.read(cx).value(), "");
    });
}

/// The device lists drop ALSA's plugins and the same card listed under several ids, and keep the order.
#[test]
fn device_lists_keep_only_real_devices_once() {
    let pairs = [
        (
            "null",
            "Discard all samples (playback) or generate zero samples (capture)",
        ),
        (
            "lavrate",
            "Rate Converter Plugin Using Libav/FFmpeg Library",
        ),
        ("jack", "JACK Audio Connection Kit"),
        ("pipewire", "PipeWire Sound Server"),
        (
            "default",
            "Default ALSA Output (currently PipeWire Media Server)",
        ),
        ("sysdefault:CARD=PCH", "HDA Intel PCH, ALC3234 Analog"),
        ("front:CARD=PCH,DEV=0", "HDA Intel PCH, ALC3234 Analog"),
        ("dmix:CARD=PCH,DEV=0", "HDA Intel PCH, ALC3234 Analog"),
        ("hdmi:CARD=PCH,DEV=0", "HDA Intel PCH, HDMI 0"),
        ("hw:CARD=PCH,DEV=0", "HDA Intel PCH, ALC3234 Analog"),
        (
            "sysdefault:CARD=Microphone",
            "Yeti Stereo Microphone, USB Audio",
        ),
        ("usbstream:CARD=Microphone", "Yeti Stereo Microphone"),
        ("{0.0.1.00000000}.{abc}", "Speakers (Realtek Audio)"),
    ];
    let names =
        crate::voice::useful_names(pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())));
    assert_eq!(
        names,
        [
            "PipeWire Sound Server",
            "HDA Intel PCH, ALC3234 Analog",
            "HDA Intel PCH, HDMI 0",
            "Yeti Stereo Microphone, USB Audio",
            "Speakers (Realtek Audio)"
        ]
    );
}

/// Admin is in the account menu for staff only; a moderator gets Invites, Members and Emoji, the owner every section, and
/// a moderator sent to an owner page is told so.
#[gpui::test]
fn admin_opens_by_role(cx: &mut TestAppContext) {
    use super::admin::{Section, sections_for};
    use super::settings::At;
    use vesper_protocol::Role;

    assert!(sections_for(Role::Member).is_empty());
    assert_eq!(
        sections_for(Role::Moderator),
        [
            Section::Invites,
            Section::Members,
            Section::Emoji,
            Section::Sounds
        ]
    );
    assert_eq!(sections_for(Role::Owner).len(), 7);

    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    click(cx, "account");
    assert!(
        cx.debug_bounds("menu-admin").is_none(),
        "a member has no Admin"
    );

    view.update(cx, |v, cx| {
        v.side.account_open = false;
        let id = v.model.state.my_id().to_string();
        v.model.state.users.get_mut(&id).unwrap().role = Role::Moderator;
        cx.notify();
    });
    cx.run_until_parked();
    drain(&mut rx);
    click(cx, "account");
    click(cx, "menu-admin");
    assert!(cx.debug_bounds("nav-invites").is_some() && cx.debug_bounds("nav-members").is_some());
    assert!(
        cx.debug_bounds("nav-rooms").is_none(),
        "Rooms is the owner's"
    );
    let paths: Vec<String> = drain(&mut rx)
        .into_iter()
        .filter_map(|c| match c {
            Cmd::Http { path, .. } => Some(path),
            _ => None,
        })
        .collect();
    assert_eq!(paths, ["/api/invites", "/api/users"]);

    view.update_in(cx, |v, window, cx| {
        v.open_page(At::Admin(Section::Server), window, cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("admin-denied").is_some());
    assert!(
        drain(&mut rx).is_empty(),
        "nothing asked for a page it cannot open"
    );
}

/// An invite link comes back once: shown with Copy link, never kept past Done.
#[gpui::test]
fn a_new_invite_link_shows_once(cx: &mut TestAppContext) {
    use super::admin::Section;
    use super::settings::At;
    use vesper_protocol::Role;

    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    view.update_in(cx, |v, window, cx| {
        let id = v.model.state.my_id().to_string();
        v.model.state.users.get_mut(&id).unwrap().role = Role::Owner;
        v.open_page(At::Admin(Section::Invites), window, cx);
    });
    cx.run_until_parked();
    apply(
        &view,
        cx,
        Event::Http {
            tag: "admin:invites".into(),
            result: Ok(crate::net::Json(json!([]))),
        },
    );
    drain(&mut rx);
    click(cx, "invite-create");
    let sent = drain(&mut rx);
    assert_matches!(
        sent.as_slice(), [Cmd::Http { path, body: Some(b), .. }]
            if path == "/api/invites" && b.0 == json!({ "role": "member", "max_uses": 1, "expires_hours": 168 }),
        "{sent:?}"
    );
    let info = json!({ "id": 9, "role": "member", "uses": 0, "max_uses": 1, "expires_at": 4_000_000_000_000_i64,
                       "created_by": "a", "revoked": false });
    let created = json!({ "info": info, "url": "https://v.example/invite#test-code" });
    apply(
        &view,
        cx,
        Event::Http {
            tag: "admin:create".into(),
            result: Ok(crate::net::Json(created)),
        },
    );
    assert!(cx.debug_bounds("admin-link").is_some());
    let shown = format!("{sent:?}");
    assert!(!shown.contains("test-code"));
    click(cx, "link-done");
    view.read_with(cx, |v, _| assert!(v.page.admin_link_gone()));
}

/// Settings > Account starts from your profile and saves only what changed.
#[gpui::test]
fn the_account_form_starts_from_the_profile(cx: &mut TestAppContext) {
    use super::settings::{At, Section};
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    view.update_in(cx, |v, window, cx| {
        v.open_page(At::Settings(Section::Account), window, cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |v, cx| {
        assert_eq!(v.input_text("account-name", cx), "Ann");
    });
    drain(&mut rx);
    click(cx, "swatch-3");
    click(cx, "account-save");
    let sent = drain(&mut rx);
    assert_matches!(
        sent.as_slice(), [Cmd::Http { path, body: Some(b), .. }]
            if path == "/api/me" && b.0 == json!({ "accent": "#99b860" }),
        "{sent:?}"
    );
}

/// Profile pictures: fetched once per version, a late answer for an old version is dropped, a new version shows the
/// letters until it comes, and a removed picture is let go.
#[gpui::test]
fn profile_pictures_follow_their_version(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    drain(&mut rx);
    let set = |v: Option<&str>| {
        let mut u = user("b", "Bob");
        u["avatar"] = json!(v);
        Event::Server(Box::new(
            serde_json::from_value(json!({ "type": "user_updated", "user": u })).unwrap(),
        ))
    };
    let fetches = |rx: &mut UnboundedReceiver<Cmd>| -> Vec<String> {
        drain(rx)
            .into_iter()
            .filter_map(|c| match c {
                Cmd::FetchAvatar { user_id, version } => Some(format!("{user_id}@{version}")),
                _ => None,
            })
            .collect()
    };
    let shown = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| cx.global::<super::c::Pictures>().ready("b").is_some())
    };
    let came = |version: &str| Event::Avatar {
        user_id: "b".into(),
        version: version.into(),
        picture: Some(crate::files::Picture {
            width: 1,
            height: 1,
            bgra: vec![255; 4],
            delays: vec![],
        }),
    };
    apply(&view, cx, set(Some("v1")));
    assert_eq!(fetches(&mut rx), ["b@v1"]);
    apply(&view, cx, set(Some("v1")));
    assert!(
        fetches(&mut rx).is_empty(),
        "the same version is not fetched again"
    );
    apply(&view, cx, came("v1"));
    assert!(shown(cx));
    apply(&view, cx, set(Some("v2")));
    assert_eq!(fetches(&mut rx), ["b@v2"]);
    assert!(!shown(cx), "the letters show until the new picture comes");
    apply(&view, cx, came("v1"));
    assert!(!shown(cx), "a late answer for the old picture is dropped");
    apply(&view, cx, came("v2"));
    assert!(shown(cx));
    apply(&view, cx, set(None));
    assert!(!shown(cx));
    assert!(fetches(&mut rx).is_empty());
}

/// A profile picture kept on disk (`media.rs`) comes before the hello: it waits for the users, shows with them, and is
/// not fetched again. One whose user has a newer version by then is dropped and the new one fetched.
#[gpui::test]
fn a_kept_profile_picture_shows_with_the_first_hello(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    let came = |user: &str, version: &str| Event::Avatar {
        user_id: user.into(),
        version: version.into(),
        picture: Some(crate::files::Picture {
            width: 1,
            height: 1,
            bgra: vec![255; 4],
            delays: vec![],
        }),
    };
    apply(&view, cx, came("b", "v1"));
    apply(&view, cx, came("c", "v1"));
    apply(
        &view,
        cx,
        Event::SignedIn {
            me: Box::new(me()),
            server: "https://v.example".into(),
        },
    );
    let mut b = user("b", "Bob");
    b["avatar"] = json!("v1");
    let mut c = user("c", "Cat");
    c["avatar"] = json!("v2");
    let hello: ServerMsg = serde_json::from_value(json!({ "type": "hello", "me": me(),
        "users": [user("a", "Ann"), b, c], "rooms": [], "voice": [], "unread": [] }))
    .unwrap();
    apply(&view, cx, Event::Server(Box::new(hello)));
    let ready = |cx: &mut VisualTestContext, id: &str| {
        cx.update(|_, cx| cx.global::<super::c::Pictures>().ready(id).is_some())
    };
    assert!(ready(cx, "b"), "shown with the first hello");
    assert!(!ready(cx, "c"), "an old version is not shown");
    let fetched: Vec<String> = drain(&mut rx)
        .into_iter()
        .filter_map(|c| match c {
            Cmd::FetchAvatar { user_id, version } => Some(format!("{user_id}@{version}")),
            _ => None,
        })
        .collect();
    assert_eq!(fetched, ["c@v2"], "only the one not kept is fetched");
}

/// Ctrl+K opens the switcher over a focused composer, the typed text ranks the rows, Enter opens the room; the `r `
/// chip scopes it and Backspace removes the chip; Esc closes.
#[gpui::test]
fn the_switcher_finds_and_opens_a_room(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    focus_composer(&view, cx);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-k"
    } else {
        "ctrl-k"
    });
    assert!(cx.debug_bounds("switcher").is_some());
    cx.simulate_input("hang");
    view.read_with(cx, |v, cx| {
        let r = v.switcher_results(cx);
        assert_eq!(r[0].label, "hangout", "{r:?}");
    });
    drain(&mut rx);
    cx.simulate_keystrokes("enter");
    view.read_with(cx, |v, _| {
        assert_eq!(v.find.layer, None);
        assert_eq!(v.model.active, Some(2));
    });

    view.update_in(cx, |v, w, cx| {
        v.open_layer(super::find::Layer::Switcher, w, cx);
    });
    cx.simulate_input("p ");
    view.read_with(cx, |v, cx| {
        assert_eq!(v.find.scope_kind(), Some(crate::switcher::Kind::Person));
        let r = v.switcher_results(cx);
        assert!(r.iter().all(|i| i.kind == crate::switcher::Kind::Person) && !r.is_empty());
    });
    cx.simulate_keystrokes("backspace");
    view.read_with(cx, |v, _| assert_eq!(v.find.scope_kind(), None));
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |v, _| assert_eq!(v.find.layer, None));
}

/// Search waits 300 ms after typing, drops a late answer, shows the hits, and Enter jumps to the first: its room
/// opens and older pages load until the message is there.
#[gpui::test]
fn search_asks_after_a_pause_and_jumps(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    view.update_in(cx, |v, w, cx| {
        v.open_layer(super::find::Layer::Search, w, cx);
    });
    assert!(cx.debug_bounds("search").is_some());
    drain(&mut rx);
    cx.simulate_input("cable");
    assert!(
        !drain(&mut rx)
            .iter()
            .any(|c| matches!(c, Cmd::Search { .. })),
        "not before the pause"
    );
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(350));
    cx.run_until_parked();
    let seq = drain(&mut rx)
        .into_iter()
        .find_map(|c| match c {
            Cmd::Search { seq, q } => {
                assert_eq!(q.q, "cable");
                Some(seq)
            }
            _ => None,
        })
        .expect("a search");
    let page = |id: i64| -> vesper_protocol::SearchPage {
        let mut m = msg(id, "b", "the good cable");
        m["room_id"] = json!(2);
        serde_json::from_value(
            json!({ "hits": [{ "message": m, "snippet": "the good \u{2}cable\u{3}" }],
            "next_before": null }),
        )
        .unwrap()
    };
    apply(
        &view,
        cx,
        Event::Searched {
            seq: seq - 1,
            page: Ok(page(99)),
        },
    );
    view.read_with(cx, |v, _| {
        assert!(v.find.search.hits.is_empty(), "an older answer is dropped");
    });
    apply(
        &view,
        cx,
        Event::Searched {
            seq,
            page: Ok(page(5)),
        },
    );
    assert!(cx.debug_bounds("search-hit-0").is_some());
    cx.simulate_keystrokes("enter");
    view.read_with(cx, |v, _| assert_eq!(v.find.layer, None));
    let cmds = drain(&mut rx);
    assert!(
        cmds.iter().any(|c| matches!(c, Cmd::LoadLatest(2, _))),
        "{cmds:?}"
    );
    let older: MessagePage = serde_json::from_value(json!({ "messages": [msg(20, "b", "x")],
        "more_before": true, "more_after": false }))
    .unwrap();
    apply(
        &view,
        cx,
        Event::Latest {
            room: 2,
            page: older,
            socket: 1,
        },
    );
    assert!(drain(&mut rx).iter().any(|c| matches!(
        c,
        Cmd::LoadOlder {
            room: 2,
            before: 20,
            ..
        }
    )));
    let mut found = msg(5, "b", "the good cable");
    found["room_id"] = json!(2);
    let page: MessagePage =
        serde_json::from_value(json!({ "messages": [found], "more_before": false,
        "more_after": false }))
        .unwrap();
    view.update_in(cx, |v, window, cx| {
        v.apply(
            Event::Older {
                room: 2,
                page,
                before: 20,
                socket: 1,
            },
            window,
            cx,
        );
        assert_eq!(v.model.jump, Some(5));
    });
}

/// A picture whose size the server sent takes that shape before it comes (nothing moves when it does); one without
/// takes the largest box.
#[gpui::test]
fn a_picture_with_a_size_keeps_its_box_while_it_loads(cx: &mut TestAppContext) {
    let (view, cx, _rx) = open(cx);
    signed_in(&view, cx);
    let (wide, plain) = ("ab".repeat(16), "cd".repeat(16));
    let mut a = msg(30, "b", "");
    a["attachments"] = json!([{ "id": wide, "name": "w.png", "mime": "image/png", "size": 100, "kind": "image",
        "width": 1200, "height": 600 }]);
    let mut b = msg(31, "b", "");
    b["attachments"] = json!([{ "id": plain, "name": "p.png", "mime": "image/png", "size": 100, "kind": "image" }]);
    let page: MessagePage = serde_json::from_value(
        json!({ "messages": [a, b], "more_before": false, "more_after": false }),
    )
    .unwrap();
    apply(
        &view,
        cx,
        Event::Latest {
            room: 1,
            page,
            socket: 1,
        },
    );
    // The tagged row is as wide as the list; its height is the box's plus the 4 px above it.
    let mut height = |id: &str| {
        let b = cx.debug_bounds(tagged(format!("image-{id}"))).unwrap();
        f32::from(b.size.height).round() - 4.
    };
    // 1200 x 600 scaled into 360 x 280 is 360 x 180.
    assert_eq!(height(&wide), 180.);
    assert_eq!(height(&plain), 280.);
}

/// A click on a picture opens the viewer in the app (not the system's), which fetches the full size once; Esc closes
/// it and lets the picture go.
#[gpui::test]
fn a_picture_opens_in_the_viewer(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    chat_room(&view, cx);
    apply(
        &view,
        cx,
        Event::Image {
            id: IMAGE_ID.into(),
            picture: Some(crate::files::Picture {
                width: 2,
                height: 2,
                bgra: vec![255; 16],
                delays: vec![],
            }),
        },
    );
    drain(&mut rx);
    let b = cx
        .debug_bounds(tagged(format!("image-{IMAGE_ID}")))
        .unwrap();
    cx.simulate_click(b.center(), Modifiers::none());
    cx.run_until_parked();
    let cmds = drain(&mut rx);
    assert!(
        cmds.iter()
            .any(|c| matches!(c, Cmd::FetchFull(id) if id == IMAGE_ID)),
        "{cmds:?}"
    );
    assert!(
        !cmds.iter().any(|c| matches!(c, Cmd::Download { .. })),
        "not the system's viewer"
    );
    assert!(
        cx.debug_bounds("viewer-stand-in").is_some(),
        "the timeline's copy shows while the full size comes"
    );
    apply(
        &view,
        cx,
        Event::Full {
            id: IMAGE_ID.into(),
            picture: Some(crate::files::Picture {
                width: 4,
                height: 2,
                bgra: vec![255; 32],
                delays: vec![],
            }),
        },
    );
    assert!(cx.debug_bounds("viewer").is_some());
    assert!(
        cx.debug_bounds("viewer-stand-in").is_none(),
        "the full size took its place"
    );
    cx.simulate_keystrokes("escape");
    view.read_with(cx, |v, _| assert!(v.viewer.is_none()));

    // A click in the box keeps it; a click on the backdrop closes it, as the web's. Before, the backdrop took the
    // click and did nothing, so the app looked frozen.
    cx.simulate_click(b.center(), Modifiers::none());
    cx.run_until_parked();
    let screen = cx.debug_bounds("viewer").unwrap();
    cx.simulate_click(screen.center(), Modifiers::none());
    view.read_with(cx, |v, _| assert!(v.viewer.is_some()));
    cx.simulate_click(
        screen.origin + gpui::point(gpui::px(4.), gpui::px(4.)),
        Modifiers::none(),
    );
    view.read_with(cx, |v, _| assert!(v.viewer.is_none()));
}

/// The switcher's footer fits its panel: the hint line wraps "actions, then" (as on the web), so the Space key cap is
/// not cut off at the panel's right edge.
#[gpui::test]
fn the_switcher_footer_keeps_space_inside(cx: &mut TestAppContext) {
    let (view, cx, _rx) = open(cx);
    signed_in(&view, cx);
    focus_composer(&view, cx);
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-k"
    } else {
        "ctrl-k"
    });
    settle(cx);
    let panel = cx.debug_bounds("switcher").expect("the switcher");
    let space = cx
        .debug_bounds("switcher-space")
        .expect("the Space key cap");
    assert!(
        inside(space, panel),
        "Space is inside the panel: {space:?} {panel:?}"
    );
}

/// The switcher's Settings rows open their section; Admin rows are there for staff only, a moderator's without the
/// owner's sections, and open theirs.
#[gpui::test]
fn the_switcher_opens_settings_and_admin_sections(cx: &mut TestAppContext) {
    use super::admin::Section as Admin;
    use super::find::Layer;
    use super::settings::{At, Section};
    use vesper_protocol::Role;

    let (view, cx, _rx) = open(cx);
    signed_in(&view, cx);
    let labels = |view: &Entity<Vesper>, cx: &mut VisualTestContext, q: &str| {
        view.update_in(cx, |v, w, cx| v.open_layer(Layer::Switcher, w, cx));
        cx.simulate_input(q);
        let r: Vec<String> = view.read_with(cx, |v, cx| {
            v.switcher_results(cx)
                .into_iter()
                .map(|i| i.label)
                .collect()
        });
        r
    };
    let as_role = |view: &Entity<Vesper>, cx: &mut VisualTestContext, role: Role| {
        view.update(cx, |v, cx| {
            let id = v.model.state.my_id().to_string();
            v.model.state.users.get_mut(&id).unwrap().role = role;
            cx.notify();
        });
    };

    assert_eq!(
        labels(&view, cx, "settings: appea")[0],
        "Settings: Appearance"
    );
    cx.simulate_keystrokes("enter");
    view.read_with(cx, |v, _| {
        assert!(v.settings_open);
        assert_eq!(v.page.at, At::Settings(Section::Appearance));
    });
    assert!(
        !labels(&view, cx, "> ")
            .iter()
            .any(|l| l.starts_with("Admin: ")),
        "a member has no Admin rows"
    );
    cx.simulate_keystrokes("escape");

    as_role(&view, cx, Role::Moderator);
    let mut admin: Vec<String> = labels(&view, cx, "> admin")
        .into_iter()
        .filter(|l| l.starts_with("Admin: "))
        .collect();
    admin.sort();
    assert_eq!(
        admin,
        [
            "Admin: Emoji",
            "Admin: Invites",
            "Admin: Members",
            "Admin: Sounds"
        ]
    );
    cx.simulate_keystrokes("escape");

    as_role(&view, cx, Role::Owner);
    assert_eq!(labels(&view, cx, "admin: disk")[0], "Admin: Disk use");
    cx.simulate_keystrokes("enter");
    view.read_with(cx, |v, _| assert_eq!(v.page.at, At::Admin(Admin::Disk)));
}

/// Admin > Disk use draws each bar at its share of the track (84 % of the disk here), like `Disk.svelte`.
#[gpui::test]
fn disk_bars_fill_to_their_share(cx: &mut TestAppContext) {
    use super::admin::Section;
    use super::settings::At;
    use vesper_protocol::Role;

    let (view, cx, _rx) = open(cx);
    signed_in(&view, cx);
    view.update_in(cx, |v, window, cx| {
        let id = v.model.state.my_id().to_string();
        v.model.state.users.get_mut(&id).unwrap().role = Role::Owner;
        v.open_page(At::Admin(Section::Disk), window, cx);
    });
    cx.run_until_parked();
    let gb = 1_000_000_000_i64;
    let disk = json!({ "db_bytes": 1_000_000, "upload_bytes": gb, "quota_bytes": 4 * gb,
                       "fs_total": 62 * gb, "fs_free": 10 * gb, "warn": true });
    apply(
        &view,
        cx,
        Event::Http {
            tag: "admin:disk".into(),
            result: Ok(crate::net::Json(disk)),
        },
    );
    for (label, share) in [("Uploads", 0.25), ("Disk", 0.84)] {
        let track = cx
            .debug_bounds(format!("disk-track-{label}").leak())
            .unwrap();
        let bar = cx.debug_bounds(format!("disk-bar-{label}").leak()).unwrap();
        let got = f32::from(bar.size.width) / f32::from(track.size.width);
        assert!(
            (got - share).abs() < 0.02,
            "{label}: {got} of the track, want {share}"
        );
        assert!(
            f32::from(bar.size.height) > 4.,
            "{label}: the bar has height"
        );
    }
    assert!(
        cx.debug_bounds("disk-bar-Database").is_none(),
        "the database has no bar"
    );
}

/// Settings > Voice: the input level fills its share of the meter, and the mic test starts and stops through the
/// network thread (no call: a test of its own).
#[gpui::test]
fn the_meter_and_the_mic_test(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    click(cx, "open-settings");
    drain(&mut rx);
    click(cx, "settings-mic-test");
    let sent = drain(&mut rx);
    assert_matches!(sent.as_slice(), [Cmd::MicTest(Some(_))], "{sent:?}");
    apply(&view, cx, Event::MicTest(VoiceEvent::Level(-25.0)));
    let track = cx.debug_bounds("settings-meter").unwrap();
    let bar = cx.debug_bounds("settings-meter-bar").unwrap();
    let got = f32::from(bar.size.width) / f32::from(track.size.width);
    assert!((got - 0.75).abs() < 0.02, "{got}");
    apply(
        &view,
        cx,
        Event::MicTest(VoiceEvent::Failed("No microphone was found.".into())),
    );
    assert!(cx.debug_bounds("settings-mic-error").is_some());
    click(cx, "settings-mic-test");
    drain(&mut rx);
    click(cx, "settings-close");
    view.read_with(cx, |v, _| {
        assert!(!v.model.mic.testing && !v.model.mic.open);
    });
    let sent = drain(&mut rx);
    assert_matches!(
        sent.as_slice(),
        [Cmd::MicTest(None)],
        "closing the page stops the test: {sent:?}"
    );
}

/// Signed in and in a call alone, with the engine faked.
fn in_voice(
    view: &Entity<Vesper>,
    cx: &mut VisualTestContext,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<Cmd>,
) {
    signed_in(view, cx);
    click(cx, "join-voice");
    let ev = VoiceEvent::Offer("offer".into());
    apply(view, cx, Event::Voice { call: 1, ev });
    let joined = ServerMsg::Joined {
        user_id: "a".into(),
        answer: "answer".into(),
        peers: vec![],
        session: 0,
        ice_restart: false,
    };
    apply(view, cx, Event::Server(Box::new(joined)));
    drain(rx);
}

/// Share screen from the call bar: the dialog's choices go to the engine, share_start goes once the screen is open, and the
/// card's Stop ends it. The engine is faked.
#[gpui::test]
fn the_call_bar_shares_my_screen(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    click(cx, "join-voice");
    let voice = |ev| Event::Voice { call: 1, ev };
    apply(&view, cx, voice(VoiceEvent::Offer("offer".into())));
    let joined = ServerMsg::Joined {
        user_id: "a".into(),
        answer: "answer".into(),
        peers: vec![],
        session: 0,
        ice_restart: false,
    };
    apply(&view, cx, Event::Server(Box::new(joined)));
    apply(&view, cx, voice(VoiceEvent::Connected));
    drain(&mut rx);

    click(cx, "call-share");
    assert!(cx.debug_bounds("share-dialog").is_some());
    // Sharp to start: 15 fps, up to 1440p, 4 Mbps.
    let chosen = |cx: &mut VisualTestContext| {
        view.read_with(cx, |v, cx| {
            let d = v.send.as_ref().unwrap();
            (d.fps, d.sharp, d.size, d.kbps.read(cx).value().start())
        })
    };
    assert_eq!(chosen(cx), (15, true, Size::P1440, 4_000.));
    // Smooth: 60 fps, up to 1080p, 4 Mbps; 30 fps keeps the bitrate.
    click(cx, "share-prefer");
    click(cx, "share-prefer-1");
    assert_eq!(chosen(cx), (60, false, Size::P1080, 4_000.));
    click(cx, "share-fps");
    click(cx, "share-fps-2");
    assert_eq!(chosen(cx), (30, false, Size::P1080, 4_000.));
    click(cx, "share-size");
    click(cx, "share-size-2");
    click(cx, "share-go");
    // (debug_bounds keeps what a frame drew once, so what went away is read from the view.)
    view.read_with(cx, |v, _| assert!(v.send.is_none(), "the dialog closes"));
    let cmds = drain(&mut rx);
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            Cmd::Voice(VoiceCmd::Share(Some(s))) if s.fps == 30 && s.kbps == 4_000 && s.size == Size::Full && !s.active
        )),
        "{cmds:?}"
    );
    view.read_with(cx, |v, _| {
        let s = &v.model.settings;
        assert_eq!(
            (s.share_fps, s.share_kbps, s.share_sharp, s.share_size),
            (30, None, false, Size::Full),
            "kept for next time; the bitrate stays the preset's, as the slider was not moved"
        );
    });
    assert!(
        !cmds.iter().any(|c| matches!(c, Cmd::Signal(_))),
        "nothing before the screen is open"
    );
    apply(&view, cx, voice(VoiceEvent::ShareOpen));
    assert_matches!(
        drain(&mut rx).as_slice(),
        [Cmd::Signal(ClientMsg::ShareStart {
            fps: 30,
            bitrate_kbps: 4_000,
            sound: _
        })]
    );
    assert!(cx.debug_bounds("share-card").is_some());
    click(cx, "share-stop");
    assert_matches!(
        drain(&mut rx).as_slice(),
        [
            Cmd::Signal(ClientMsg::ShareStop),
            Cmd::Voice(VoiceCmd::Share(None))
        ]
    );
    view.read_with(cx, |v, _| assert!(v.model.call.mine.is_none()));
}

/// "Share sound" in the dialog, and in its place why there is none: here first the server's age, then what the system says.
#[gpui::test]
fn the_share_dialog_offers_sound_or_says_why_not(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    in_voice(&view, cx, &mut rx);
    click(cx, "call-share");
    assert!(cx.debug_bounds("share-no-sound").is_some());
    view.read_with(cx, |v, _| {
        let sound = v.send.as_ref().unwrap().sound;
        assert_eq!(sound, Err(crate::model::NO_SHARE_SOUND));
        assert!(v.model.settings.share_sound, "on until switched off");
    });
    assert!(cx.debug_bounds("share-sound").is_none());
    // A server and a system that can (this machine may have no PipeWire, so it is set by hand).
    view.update(cx, |v, cx| {
        v.model.call.can_sound = true;
        v.model.sound_support = Ok(());
        v.send.as_mut().unwrap().sound = Ok(true);
        cx.notify();
    });
    cx.run_until_parked();
    let at = cx.debug_bounds("share-sound").expect("the switch");
    let knob = gpui::point(at.right() - gpui::px(14.), at.top() + gpui::px(16.));
    cx.simulate_click(knob, Modifiers::none());
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        assert_eq!(v.send.as_ref().unwrap().sound, Ok(false));
    });
    click(cx, "share-go");
    view.read_with(cx, |v, _| {
        assert!(!v.model.settings.share_sound, "kept for next time");
        assert!(v.model.call.mine.is_some_and(|m| !m.sound));
    });
}

/// A share with sound has a mute and a volume of its own in its tile; one without has neither.
#[gpui::test]
fn a_share_with_sound_has_a_mute_and_a_volume(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    watching_bob(&view, cx, &mut rx);
    assert!(cx.debug_bounds("share-mute-b").is_none());
    let user_id = "b".to_string();
    view.update(cx, |v, _| v.model.call.can_sound = true);
    let share = Some(vesper_protocol::ShareInfo {
        fps: 30,
        bitrate_kbps: 4_000,
        sound: true,
    });
    let msg = ServerMsg::PeerShare { user_id, share };
    apply(&view, cx, Event::Server(Box::new(msg)));
    drain(&mut rx);
    let set = |cmds: &[Cmd]| {
        cmds.iter().find_map(|c| match c {
            Cmd::Voice(VoiceCmd::Volume { user_id, percent }) if user_id == "share:b" => {
                Some(*percent)
            }
            _ => None,
        })
    };
    let slider = cx.debug_bounds("share-volume-b").expect("the volume");
    let tile = cx.debug_bounds("share-tile-b").expect("the tile");
    assert!(inside(slider, tile));
    click(cx, "share-mute-b");
    assert_eq!(set(&drain(&mut rx)), Some(0.));
    // The slider unmutes, at about the middle.
    cx.simulate_click(slider.center(), Modifiers::none());
    cx.run_until_parked();
    let v = set(&drain(&mut rx)).expect("a new volume");
    assert!((30. ..=70.).contains(&v), "{v}");
    view.read_with(cx, |m, _| {
        assert!(m.model.call.quiet.is_empty());
        assert_eq!(m.model.volume("b"), 100., "bob's voice is left alone");
    });
}

/// On Windows and X11 the share dialog lists the screens and windows (`capture::sources`, set here by hand): the
/// one chosen goes with the share and is kept for the next.
#[gpui::test]
fn the_share_dialog_picks_a_screen_or_window(cx: &mut TestAppContext) {
    use crate::voice::capture::{Choice, Source};
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    click(cx, "join-voice");
    let voice = |ev| Event::Voice { call: 1, ev };
    apply(&view, cx, voice(VoiceEvent::Offer("offer".into())));
    let joined = ServerMsg::Joined {
        user_id: "a".into(),
        answer: "answer".into(),
        peers: vec![],
        session: 0,
        ice_restart: false,
    };
    apply(&view, cx, Event::Server(Box::new(joined)));
    drain(&mut rx);

    click(cx, "call-share");
    view.update(cx, |v, cx| {
        let d = v.send.as_mut().unwrap();
        d.sources = vec![
            Choice {
                source: Source::Monitor(0),
                name: "Screen 1 (DP-1)".into(),
            },
            Choice {
                source: Source::Window(9),
                name: "Editor".into(),
            },
        ];
        d.pick = Some(Source::Monitor(0));
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("share-sources").is_some());
    click(cx, "share-source-1");
    view.read_with(cx, |v, _| {
        assert_eq!(v.send.as_ref().unwrap().pick, Some(Source::Window(9)));
    });
    click(cx, "share-go");
    let cmds = drain(&mut rx);
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            Cmd::Voice(VoiceCmd::Share(Some(s))) if s.source == Some(Source::Window(9))
        )),
        "{cmds:?}"
    );
    view.read_with(cx, |v, _| {
        assert_eq!(v.share_source, Some(Source::Window(9)));
    });
}

/// Files dragged from the file manager onto the chat show "Drop to attach", and dropped there they go to the tray
/// (`attach_paths`, tested with the tray) and the composer takes focus; dropped outside the chat (the sidebar), they
/// are left alone, as on the web. (GPUI gives tests no way to make `ExternalPaths` with paths in it.)
#[gpui::test]
fn files_dropped_on_the_chat_go_to_the_tray(cx: &mut TestAppContext) {
    use gpui::{ExternalPaths, FileDropEvent, Focusable};
    let (view, cx, _rx) = open(cx);
    chat_room(&view, cx);
    let focused = |cx: &mut VisualTestContext| {
        view.update_in(cx, |v, window, cx| {
            v.composer.read(cx).focus_handle(cx).is_focused(window)
        })
    };
    let drop_at = |cx: &mut VisualTestContext, at| {
        cx.simulate_event(FileDropEvent::Entered {
            position: at,
            paths: ExternalPaths::default(),
        });
        cx.simulate_event(FileDropEvent::Submit { position: at });
        cx.run_until_parked();
    };
    cx.update(|window, _| window.blur());

    let sidebar = cx.debug_bounds("room-2").unwrap().center();
    drop_at(cx, sidebar);
    assert!(!focused(cx), "not on the chat");

    let over = cx.debug_bounds("md-10-1").unwrap().center();
    cx.simulate_event(FileDropEvent::Entered {
        position: over,
        paths: ExternalPaths::default(),
    });
    let overlay = cx
        .debug_bounds("chat-drop")
        .expect("the drop overlay is drawn");
    assert!(overlay.contains(&over));
    cx.simulate_event(FileDropEvent::Exited);
    drop_at(cx, over);
    assert!(focused(cx), "dropped on the chat");
}

#[gpui::test]
fn message_text_and_names_select_and_copy(cx: &mut TestAppContext) {
    use gpui::{Focusable, MouseButton, MouseDownEvent, point, px};
    let (view, cx, _rx) = open(cx);
    signed_in(&view, cx);
    view.update_in(cx, |v, window, cx| {
        v.composer.update(cx, |i, cx| i.focus(window, cx));
    });
    // A drag across "first\nsecond line" (message 10's text) selects all of it; Ctrl+C copies it.
    let b = cx.debug_bounds("md-10-1").expect("the text is drawn");
    let none = Modifiers::none();
    cx.simulate_mouse_down(b.origin + point(px(1.), px(2.)), MouseButton::Left, none);
    cx.simulate_mouse_move(
        b.bottom_right() + point(px(40.), px(-2.)),
        MouseButton::Left,
        none,
    );
    cx.simulate_mouse_up(b.bottom_right(), MouseButton::Left, none);
    view.read_with(cx, |v, cx| {
        assert_eq!(v.selected_text(cx).as_deref(), Some("first\nsecond line"));
    });
    view.update_in(cx, |v, window, cx| {
        assert!(
            !v.composer.read(cx).focus_handle(cx).is_focused(window),
            "the composer let go of the keys"
        );
    });
    cx.simulate_keystrokes("ctrl-c");
    assert_eq!(
        cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("first\nsecond line")
    );

    // A double click takes the word; a click elsewhere lets it go.
    let at = b.origin + point(px(4.), px(2.));
    cx.simulate_event(MouseDownEvent {
        position: at,
        button: MouseButton::Left,
        modifiers: none,
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_mouse_up(at, MouseButton::Left, none);
    view.read_with(cx, |v, cx| {
        assert_eq!(v.selected_text(cx).as_deref(), Some("first"));
    });
    let room = cx.debug_bounds("composer").unwrap();
    cx.simulate_mouse_down(room.center(), MouseButton::Left, none);
    view.read_with(cx, |v, cx| assert_eq!(v.selected_text(cx), None));
    cx.simulate_mouse_up(room.center(), MouseButton::Left, none);

    // A drag over a name selects it and does not open the card (a click does: a_name_in_the_timeline_opens_the_card).
    cx.update(|w, _| w.refresh());
    cx.run_until_parked();
    let n = cx.debug_bounds("name-10").unwrap();
    cx.simulate_mouse_down(n.origin + point(px(1.), px(4.)), MouseButton::Left, none);
    cx.simulate_mouse_move(
        n.top_right() + point(px(2.), px(4.)),
        MouseButton::Left,
        none,
    );
    cx.simulate_mouse_up(
        n.top_right() + point(px(2.), px(4.)),
        MouseButton::Left,
        none,
    );
    view.read_with(cx, |v, cx| {
        assert_eq!(v.selected_text(cx).as_deref(), Some("Bob"));
    });
    view.read_with(cx, |v, _| assert!(v.person.is_none()));
}

/// A drag from one message's text into the next selects both in order, with the reply's quote, name and time between,
/// and Ctrl+C copies that.
#[gpui::test]
fn a_drag_across_messages_selects_and_copies_both(cx: &mut TestAppContext) {
    use gpui::{MouseButton, point, px};
    let (view, cx, _rx) = open(cx);
    signed_in(&view, cx);
    cx.update(|w, _| w.refresh());
    cx.run_until_parked();
    let (a, b) = (
        cx.debug_bounds("md-10-1").unwrap(),
        cx.debug_bounds("md-11-1").unwrap(),
    );
    let none = Modifiers::none();
    cx.simulate_mouse_down(a.origin + point(px(1.), px(2.)), MouseButton::Left, none);
    // Over the gap between the two (no text there) and on past the end of message 11's text.
    let gap = point(a.center().x, a.bottom() + px(2.));
    cx.simulate_mouse_move(gap, MouseButton::Left, none);
    let end = b.bottom_right() + point(px(40.), px(-2.));
    cx.simulate_mouse_move(end, MouseButton::Left, none);
    cx.simulate_mouse_up(end, MouseButton::Left, none);
    let time = crate::timeline::clock(1_700_000_000_011, crate::timeline::Locale::system(), false);
    let want = format!("first\nsecond line\nReply to Bob: first\nAnn\n{time}\na reply");
    view.read_with(cx, |v, cx| {
        assert_eq!(v.selected_text(cx).as_deref(), Some(want.as_str()));
    });
    cx.simulate_keystrokes("ctrl-c");
    assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()), Some(want));
    // The quote is text now, and a plain click on it still jumps.
    click(cx, "quote-11");
    view.read_with(cx, |v, cx| {
        assert_eq!(v.selected_text(cx), None);
        assert_eq!(v.tl.flashing(), Some(10));
    });
}

/// Ctrl+A after a press in the list selects every loaded message, those scrolled out of the list too, and Ctrl+C copies
/// them in order. Each text drawn is the text the copy takes for it.
#[gpui::test]
fn ctrl_a_in_the_list_selects_every_message(cx: &mut TestAppContext) {
    use gpui::{MouseButton, px};
    let (view, cx, _rx) = open(cx);
    signed_in(&view, cx);
    let rich = "# Head\n\n> quoted\n\n- one\n- two\n\n```rust\nlet x = 1;\n```\n\nsee `code`, @bob and https://a.test/x";
    let mut list: Vec<serde_json::Value> = (100..140)
        .map(|i| msg(i, if i % 2 == 0 { "a" } else { "b" }, &format!("m-{i}")))
        .collect();
    list.push(msg(140, "a", rich));
    let page: MessagePage = serde_json::from_value(
        json!({ "messages": list, "more_before": false, "more_after": false }),
    )
    .unwrap();
    apply(
        &view,
        cx,
        Event::Latest {
            room: 1,
            page,
            socket: 1,
        },
    );
    cx.update(|w, _| w.refresh());
    cx.run_until_parked();
    let drawn = cx.read(super::select::Selection::drawn);
    assert!(
        drawn.iter().all(|(k, _)| k.1 != 100),
        "the first message is out of the list"
    );
    let model = view.read_with(cx, |v, cx| v.chat_texts(i64::MIN..=i64::MAX, cx));
    for (k, t) in drawn.iter().filter(|(k, _)| k.0 == super::select::CHAT) {
        let m = model.iter().find(|(mk, _)| mk == k).map(|(_, t)| t);
        assert_eq!(m, Some(t), "{k:?} is drawn as the copy takes it");
    }
    assert!(
        drawn
            .iter()
            .any(|(k, t)| k.1 == 140 && t.as_ref() == "let x = 1;"),
        "the code block is drawn: {drawn:?}"
    );

    let m = cx.debug_bounds("message-139").unwrap();
    cx.simulate_mouse_down(
        m.origin + gpui::point(px(4.), px(4.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_up(
        m.origin + gpui::point(px(4.), px(4.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_keystrokes("ctrl-a");
    view.read_with(cx, |v, cx| {
        assert!(v.composer.read(cx).value().is_empty());
        assert!(super::select::Selection::active(cx));
    });
    cx.simulate_keystrokes("ctrl-c");
    let got = cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
    let at = |s: &str| got.find(s).unwrap_or_else(|| panic!("{s:?} in {got:?}"));
    assert!(at("m-100") < at("m-101") && at("m-101") < at("m-139"));
    assert!(at("m-139") < at("Head") && at("Head") < at("quoted"));
    assert!(at("quoted") < at("one") && at("two") < at("rust\nlet x = 1;"));
    assert!(
        got.ends_with("see code, @bob and https://a.test/x"),
        "{got:?}"
    );
}

/// Ctrl+A in the composer selects the composer's text, not the messages.
#[gpui::test]
fn ctrl_a_in_the_composer_selects_only_the_composer(cx: &mut TestAppContext) {
    let (view, cx, _rx) = open(cx);
    signed_in(&view, cx);
    view.update_in(cx, |v, window, cx| {
        v.composer.update(cx, |i, cx| i.focus(window, cx));
    });
    cx.simulate_input("hello");
    cx.simulate_keystrokes("ctrl-a");
    view.read_with(cx, |v, cx| {
        assert!(!super::select::Selection::active(cx));
        assert_eq!(v.selected_text(cx), None);
    });
    cx.simulate_keystrokes("ctrl-c");
    assert_eq!(
        cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("hello")
    );
}

/// Settings > App: the close button's choice lands in the settings, and Copy diagnostics copies a report without the
/// signed in name. Settings > Voice: a mute key is taken from a key press and cleared again. Notifications: both
/// switches.
#[gpui::test]
fn the_app_section_and_the_mute_key(cx: &mut TestAppContext) {
    use super::settings::{At, Section};
    use crate::settings::OnClose;
    use crate::voice::ptt::KeyMsg;
    let (view, cx, _rx) = open(cx);
    cx.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(2400.)));
    signed_in(&view, cx);
    view.update_in(cx, |v, window, cx| {
        v.open_page(At::Settings(Section::Desktop), window, cx);
    });
    cx.run_until_parked();
    click(cx, "on-close-1");
    view.read_with(cx, |v, _| {
        assert_eq!(v.model.settings.on_close, OnClose::Tray);
    });
    click(cx, "copy-diagnostics");
    let report = cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
    assert!(report.starts_with("Vesper desktop "), "{report}");
    assert!(!report.contains("Ann"), "no names");

    view.update_in(cx, |v, window, cx| {
        v.open_page(At::Settings(Section::Notifications), window, cx);
    });
    cx.run_until_parked();
    // A switch without help is one line: its label is at the left, the middle of the row is empty.
    for s in ["settings-notify-mentions", "settings-notify-dms"] {
        let b = cx.debug_bounds(s).unwrap();
        cx.simulate_click(
            b.origin + gpui::point(gpui::px(20.), gpui::px(16.)),
            Modifiers::none(),
        );
        cx.run_until_parked();
    }
    view.read_with(cx, |v, _| {
        let s = &v.model.settings;
        assert!(!s.notify_mentions && !s.notify_dms);
    });

    let (keys, watched) = std::sync::mpsc::channel();
    view.update(cx, |v, _| v.ptt_tx = Some(keys));
    view.update_in(cx, |v, window, cx| {
        v.open_page(At::Settings(Section::Voice), window, cx);
    });
    cx.run_until_parked();
    click(cx, "settings-mute-key");
    cx.simulate_keystrokes("m");
    view.read_with(cx, |v, _| {
        assert_eq!(v.model.settings.mute_key.as_deref(), Some("M"));
        assert!(!v.capturing_key);
    });
    assert!(
        watched.try_iter().all(|m| !matches!(m, KeyMsg::Toggles(_))),
        "no call: no keys watched"
    );
    // Out of Settings, the window's M is the mute key.
    click(cx, "settings-close");
    cx.simulate_keystrokes("m");
    assert!(
        watched
            .try_iter()
            .any(|m| m == KeyMsg::WindowToggle(0, true)),
        "the window's press goes to the key thread"
    );
    view.update_in(cx, |v, window, cx| {
        v.open_page(At::Settings(Section::Voice), window, cx);
    });
    cx.run_until_parked();
    click(cx, "clear-key-1");
    view.read_with(cx, |v, _| assert_eq!(v.model.settings.mute_key, None));
}

/// A file drag that never ended (Wayland can lose its leave or drop, `client.rs`) left GPUI dragging: no click, window
/// move or resize worked again. The next real press ends it.
#[gpui::test]
fn a_press_ends_a_file_drag_that_never_ended(cx: &mut TestAppContext) {
    use gpui::{ExternalPaths, FileDropEvent};
    let (view, cx, _rx) = open(cx);
    chat_room(&view, cx);
    settle(cx);
    let b = cx.debug_bounds("pins-button").expect("drawn");
    cx.simulate_event(FileDropEvent::Entered {
        position: b.center(),
        paths: ExternalPaths::default(),
    });
    cx.run_until_parked();
    assert!(cx.update(|_, app| app.has_active_drag()));
    click(cx, "pins-button");
    assert!(!cx.update(|_, app| app.has_active_drag()));
    view.read_with(cx, |v, _| {
        assert!(v.model.pins.is_some(), "the click went through");
    });
}

/// Custom emoji (feature `custom_emoji`): the list loads after a hello that has the feature, each picture is fetched,
/// `:name:` draws the picture in a message and a reaction pill, the composer picker's Ours tab puts it in the text,
/// and once the emoji is deleted the name shows as text.
#[gpui::test]
fn the_composer_draws_custom_emoji_as_pictures(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    let room = |id: i64, name: &str| {
        json!({ "kind": "room", "id": id, "name": name, "position": id, "restricted": false, "members": [],
                "archived": false })
    };
    let hello: ServerMsg = serde_json::from_value(json!({ "type": "hello", "me": me(),
        "users": [user("a", "Ann"), user("b", "Bob")], "rooms": [room(1, "general"), room(2, "hangout")],
        "voice": [], "unread": [], "protocol": 3, "features": ["custom_emoji"] }))
    .unwrap();
    apply(&view, cx, Event::Server(Box::new(hello)));
    let list = json!({ "emoji": [{ "name": "sambruh", "version": "v1", "added_by": "b", "created_at": 1 }],
        "adders": "members", "max": 200 });
    apply(
        &view,
        cx,
        Event::Http {
            tag: "emoji:list".into(),
            result: Ok(crate::net::Json(list)),
        },
    );
    let picture = crate::files::Picture {
        width: 2,
        height: 2,
        bgra: vec![255; 16],
        delays: vec![],
    };
    apply(
        &view,
        cx,
        Event::EmojiPicture {
            name: "sambruh".into(),
            version: "v1".into(),
            picture: Some(picture),
        },
    );
    drain(&mut rx);
    let state = |cx: &mut VisualTestContext| {
        view.read_with(cx, |v, cx| {
            (v.composer.read(cx).value().to_string(), v.composer_text(cx))
        })
    };
    const PIC: &str = "\u{e000}";

    // The closing colon makes the picture: one char in the box, `:sambruh:` in the text. The caret stays after it.
    focus_composer(&view, cx);
    cx.simulate_input("hi :sambruh:");
    assert_eq!(state(cx), (format!("hi {PIC}"), "hi :sambruh:".into()));
    cx.simulate_input(" x :nope:");
    assert_eq!(
        state(cx),
        (format!("hi {PIC} x :nope:"), "hi :sambruh: x :nope:".into()),
        "an unknown name stays text"
    );
    view.read_with(cx, |v, _| {
        assert_eq!(v.composer_pics.len(), 1);
        assert_ne!(v.composer_pics[0].1, 0, "the box has the picture");
    });

    // Undo gives the text back and it stays text; redo gives the picture back.
    cx.simulate_keystrokes("ctrl-a backspace");
    cx.simulate_input("ok :sambruh:");
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(state(cx).0, "ok :sambruh:");
    cx.simulate_keystrokes("ctrl-y");
    assert_eq!(state(cx).0, format!("ok {PIC}"));
    // One Backspace takes the whole emoji. A copy writes the name.
    cx.simulate_keystrokes("backspace");
    assert_eq!(state(cx).0, "ok ");
    cx.simulate_input(":sambruh: copy");
    cx.simulate_keystrokes("ctrl-a ctrl-c");
    assert_eq!(
        cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("ok :sambruh: copy")
    );

    // A draft keeps the name when the room changes and comes back with the picture.
    click(cx, "room-2");
    view.read_with(cx, |v, cx| {
        assert_eq!(
            v.drafts.get(&1).map(String::as_str),
            Some("ok :sambruh: copy")
        );
        assert_eq!(v.composer.read(cx).value(), "");
    });
    click(cx, "room-1");
    assert_eq!(state(cx).0, format!("ok {PIC} copy"));

    // The message goes out as text.
    focus_composer(&view, cx);
    cx.simulate_keystrokes("enter");
    let cmds = drain(&mut rx);
    assert!(
        cmds.iter()
            .any(|c| matches!(c, Cmd::Send { room: 1, body, .. } if body == "ok :sambruh: copy")),
        "{cmds:?}"
    );

    // An emoji deleted from the group: the box shows its name again.
    cx.simulate_input("bye :sambruh:");
    assert_eq!(state(cx).0, format!("bye {PIC}"));
    let list = json!({ "emoji": [], "adders": "members", "max": 200 });
    apply(
        &view,
        cx,
        Event::Http {
            tag: "emoji:list".into(),
            result: Ok(crate::net::Json(list)),
        },
    );
    assert_eq!(state(cx).0, "bye :sambruh:");
}

#[gpui::test]
fn custom_emoji_show_in_messages_reactions_and_the_picker(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    drain(&mut rx);
    // A server before 3.0 has no Ours tab.
    click(cx, "emoji-button");
    assert!(cx.debug_bounds("emoji-picker").is_some());
    assert!(cx.debug_bounds("emoji-tab-Ours").is_none());
    assert!(cx.debug_bounds("emoji-tab-People").is_some());
    view.update_in(cx, |v, _, cx| {
        v.tl.emoji = false;
        cx.notify();
    });
    cx.run_until_parked();

    let hello: ServerMsg = serde_json::from_value(json!({ "type": "hello", "me": me(),
        "users": [user("a", "Ann"), user("b", "Bob")],
        "rooms": [{ "kind": "room", "id": 1, "name": "general", "position": 1, "restricted": false, "members": [],
                    "archived": false }],
        "voice": [], "unread": [], "protocol": 3, "features": ["custom_emoji"] }))
    .unwrap();
    apply(&view, cx, Event::Server(Box::new(hello)));
    let cmds = drain(&mut rx);
    assert!(
        cmds.iter().any(|c| matches!(c, Cmd::Http { tag, path, .. } if tag == "emoji:list" && path == "/api/emoji")),
        "{cmds:?}"
    );
    let list = json!({ "emoji": [{ "name": "sambruh", "version": "v1", "added_by": "b", "created_at": 1 }],
        "adders": "members", "max": 200 });
    apply(
        &view,
        cx,
        Event::Http {
            tag: "emoji:list".into(),
            result: Ok(crate::net::Json(list)),
        },
    );
    let cmds = drain(&mut rx);
    assert!(
        cmds.iter().any(|c| matches!(c, Cmd::FetchEmoji { name, version } if name == "sambruh" && version == "v1")),
        "{cmds:?}"
    );
    apply(
        &view,
        cx,
        Event::EmojiPicture {
            name: "sambruh".into(),
            version: "v1".into(),
            picture: Some(crate::files::Picture {
                width: 2,
                height: 2,
                bgra: vec![255; 16],
                delays: vec![],
            }),
        },
    );
    let mut m = msg(30, "b", "count me in :sambruh:");
    m["reactions"] = json!([{ "emoji": ":sambruh:", "user_ids": ["a"] }, { "emoji": ":gone:", "user_ids": ["b"] }]);
    let page: MessagePage = serde_json::from_value(
        json!({ "messages": [m], "more_before": false, "more_after": false }),
    )
    .unwrap();
    apply(
        &view,
        cx,
        Event::Latest {
            room: 1,
            page,
            socket: 2,
        },
    );
    let drawn = |cx: &mut VisualTestContext| {
        (0..6).any(|n| {
            cx.debug_bounds(tagged(format!("md-emoji-30-{n}")))
                .is_some()
        })
    };
    assert!(drawn(cx), "the picture sits in the line");
    assert!(cx.debug_bounds("reaction-30-0").is_some());

    // The reaction picker is the composer's in react mode: it opens on Ours, ours first. I gave it, so it comes off.
    click(cx, "react-30");
    assert!(cx.debug_bounds("picker-30").is_some());
    assert!(cx.debug_bounds("emoji-tab-Ours").is_some());
    click(cx, "pick-30-0");
    let cmds = drain(&mut rx);
    assert!(
        cmds.iter()
            .any(|c| matches!(c, Cmd::React { id: 30, on: false, emoji } if emoji == ":sambruh:")),
        "{cmds:?}"
    );

    // Ours comes first in the composer's picker; a pick goes into the text.
    focus_composer(&view, cx);
    cx.simulate_input("count me in");
    click(cx, "emoji-button");
    assert!(cx.debug_bounds("emoji-tab-Ours").is_some());
    assert!(cx.debug_bounds("emoji-add").is_some(), "members may add");
    click(cx, "emoji-cell-0");
    view.read_with(cx, |v, cx| {
        assert_eq!(v.composer_text(cx), "count me in :sambruh:");
        assert!(!v.tl.emoji, "a pick closes it");
    });

    // A search finds ours by name from any tab, as on the web (case and colons do not matter).
    click(cx, "emoji-button");
    assert!(cx.debug_bounds("emoji-search").is_some());
    click(cx, "emoji-tab-People");
    view.update_in(cx, |v, window, cx| {
        let q = v.tl.emoji_query.clone().expect("a search field");
        q.update(cx, |q, cx| q.set_value(":SAM", window, cx));
    });
    cx.run_until_parked();
    click(cx, "emoji-cell-0");
    view.read_with(cx, |v, cx| {
        assert_eq!(
            v.composer_text(cx).matches(":sambruh:").count(),
            2,
            "the result is ours, not the People tab's first"
        );
    });
    // Open again: the search starts empty.
    click(cx, "emoji-button");
    view.read_with(cx, |v, cx| {
        assert_eq!(v.tl.emoji_query.as_ref().unwrap().read(cx).value(), "");
    });
    view.update_in(cx, |v, _, cx| {
        v.tl.emoji = false;
        cx.notify();
    });
    cx.run_until_parked();

    // Deleted: the name shows as text again.
    apply(
        &view,
        cx,
        Event::Server(Box::new(ServerMsg::EmojiChanged { emoji: vec![] })),
    );
    // (`debug_bounds` keeps what earlier frames drew, so the check is on what the row is drawn from.)
    view.read_with(cx, |v, cx| {
        let pics = super::chat::emoji_pictures(cx);
        assert!(pics.is_empty(), "the picture is let go");
        let m = v.model.find(30).unwrap();
        assert_eq!(
            super::chat::emoji_shown(m, &pics),
            0,
            "the row is drawn again, with the name"
        );
    });
}

fn emoji_search(view: &Entity<Vesper>, cx: &mut VisualTestContext, text: &str) {
    view.update_in(cx, |v, window, cx| {
        let q = v.tl.emoji_query.clone().expect("a search field");
        q.update(cx, |q, cx| q.set_value(text.to_string(), window, cx));
    });
    cx.run_until_parked();
}

/// The emoji picker as on the web (`EmojiPicker.svelte`): Recent and the six tabs of `emoji-sets.ts`, 9 columns in
/// 352 px, a search over the words, a single symbol typed there used as is, and the same picker for a reaction. Each
/// pick goes first in Recent.
#[gpui::test]
fn the_emoji_picker_has_recent_tabs_search_and_a_typed_symbol(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    chat_room(&view, cx);
    drain(&mut rx);
    focus_composer(&view, cx);
    click(cx, "emoji-button");
    for tab in [
        "Recent",
        "People",
        "Nature",
        "Food",
        "Activities",
        "Things",
        "Symbols",
    ] {
        let sel = tagged(format!("emoji-tab-{tab}"));
        assert!(cx.debug_bounds(sel).is_some(), "{tab}");
    }
    assert!(
        cx.debug_bounds("emoji-tab-Ours").is_none(),
        "not before 3.0"
    );
    let frame = cx.debug_bounds("emoji-picker").unwrap();
    assert_eq!(frame.size.width, gpui::px(362.), "352 px and the popover's");
    // Recent before any pick: the quick six.
    assert!(cx.debug_bounds("emoji-cell-5").is_some());
    assert!(cx.debug_bounds("emoji-cell-6").is_none());
    // Nine to a row.
    click(cx, "emoji-tab-People");
    let cell = |cx: &mut VisualTestContext, i: usize| {
        cx.debug_bounds(tagged(format!("emoji-cell-{i}"))).unwrap()
    };
    let (c0, c8, c9) = (cell(cx, 0), cell(cx, 8), cell(cx, 9));
    assert_eq!(c8.origin.y, c0.origin.y);
    assert!(c9.origin.y > c0.origin.y);
    assert_eq!(c9.origin.x, c0.origin.x);

    // A word finds a standard emoji from any tab.
    emoji_search(&view, cx, "thumb");
    click(cx, "emoji-cell-0");
    assert_eq!(composer_text(&view, cx), "\u{1f44d}");
    // A single symbol typed is offered first, though no tab has it.
    click(cx, "emoji-button");
    emoji_search(&view, cx, "\u{1f9a9}");
    click(cx, "emoji-cell-0");
    assert_eq!(composer_text(&view, cx), "\u{1f44d} \u{1f9a9}");
    view.read_with(cx, |v, _| {
        assert_eq!(v.model.settings.recent_emoji, ["\u{1f9a9}", "\u{1f44d}"]);
    });
    // Recent shows the picks, the last first.
    click(cx, "emoji-button");
    click(cx, "emoji-tab-Recent");
    click(cx, "emoji-cell-1");
    assert!(composer_text(&view, cx).ends_with("\u{1f9a9} \u{1f44d}"));

    // A reaction: the same picker with its search; a pick sends the reaction and goes first in Recent.
    click(cx, "react-21");
    view.read_with(cx, |v, _| assert!(!v.tl.emoji, "one picker at a time"));
    emoji_search(&view, cx, "party");
    drain(&mut rx); // the composer's typing signal
    click(cx, "pick-21-0");
    assert_matches!(
        drain(&mut rx).as_slice(),
        [Cmd::React { id: 21, on: true, emoji }] if emoji == "\u{1f973}"
    );
    // One I gave already comes off: 👍 on message 20, second in Recent now.
    click(cx, "react-20");
    click(cx, "emoji-tab-Recent");
    click(cx, "pick-20-1");
    assert_matches!(
        drain(&mut rx).as_slice(),
        [Cmd::React { id: 20, on: false, emoji }] if emoji == "\u{1f44d}"
    );
    view.read_with(cx, |v, _| {
        assert_eq!(
            v.model.settings.recent_emoji,
            ["\u{1f44d}", "\u{1f973}", "\u{1f9a9}"]
        );
    });
}

/// Admin > Emoji lists the group's emoji with who added each, and Delete asks first, then sends the DELETE.
#[gpui::test]
fn admin_emoji_lists_and_deletes(cx: &mut TestAppContext) {
    use super::admin::Section;
    use super::settings::At;
    use vesper_protocol::{CustomEmoji, EmojiAdders, EmojiList, Feature, Role};

    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    view.update_in(cx, |v, window, cx| {
        let id = v.model.state.my_id().to_string();
        v.model.state.users.get_mut(&id).unwrap().role = Role::Moderator;
        v.model.features = [Feature::CustomEmoji].into_iter().collect();
        v.model.emoji_loaded(EmojiList {
            emoji: vec![CustomEmoji {
                name: "sambruh".into(),
                version: "v1".into(),
                added_by: "b".into(),
                created_at: 1,
            }],
            adders: EmojiAdders::Members,
            max: 200,
        });
        v.open_page(At::Admin(Section::Emoji), window, cx);
    });
    cx.run_until_parked();
    drain(&mut rx);
    assert!(cx.debug_bounds("emoji-pick").is_some(), "Add emoji");
    click(cx, "emoji-delete-sambruh");
    assert!(drain(&mut rx).is_empty(), "asks first");
    click(cx, "ask-confirm");
    let sent = drain(&mut rx);
    assert_matches!(
        sent.as_slice(), [Cmd::Http { tag, method, path, .. }]
            if tag == "admin:emoji-delete:sambruh" && *method == reqwest::Method::DELETE && path == "/api/emoji/sambruh",
        "{sent:?}"
    );
    apply(
        &view,
        cx,
        Event::Http {
            tag: "admin:emoji-delete:sambruh".into(),
            result: Ok(crate::net::Json(serde_json::Value::Null)),
        },
    );
    view.read_with(cx, |v, _| {
        assert!(v.model.emoji.is_empty());
        assert!(v.page.admin.ask.is_none(), "the dialog closes");
    });
}

/// The soundboard (ADR 0018): the Sounds button in the call tray opens the board, a clip's click asks the server to play
/// it, and Alt+1 does the same for the first clip. Nothing plays until the server says so.
#[gpui::test]
fn the_board_plays_a_clip_from_the_call_tray(cx: &mut TestAppContext) {
    use vesper_protocol::{Feature, Sound, SoundList};
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    view.update(cx, |v, _| {
        v.model.features = [Feature::Soundboard].into_iter().collect();
    });
    click(cx, "join-voice");
    let voice = |ev| Event::Voice { call: 1, ev };
    apply(&view, cx, voice(VoiceEvent::Offer("offer".into())));
    let joined = ServerMsg::Joined {
        user_id: "a".into(),
        answer: "answer".into(),
        peers: vec![],
        session: 0,
        ice_restart: false,
    };
    apply(&view, cx, Event::Server(Box::new(joined)));
    let clip = Sound {
        id: 7,
        name: "bruh".into(),
        duration_ms: 1000,
        added_by: "b".into(),
        version: "abc".into(),
    };
    let list = SoundList {
        sounds: vec![clip],
        can_add: true,
        can_manage: false,
        max_ms: 5000,
        max_bytes: 1 << 19,
    };
    apply(&view, cx, Event::SoundList(Ok(list)));
    drain(&mut rx);

    assert!(cx.debug_bounds("board").is_none(), "closed at first");
    click(cx, "call-sounds");
    settle(cx);
    assert!(cx.debug_bounds("board").is_some(), "the board opens");
    assert!(cx.debug_bounds("board-add").is_some(), "members may add");
    click(cx, "clip-7");
    assert_matches!(
        drain(&mut rx).as_slice(),
        [Cmd::Signal(ClientMsg::PlaySound { sound_id: 7 })]
    );
    view.read_with(cx, |v, _| assert!(v.model.sounds.to_play.is_empty()));
    assert!(
        cx.debug_bounds("clip-led-7-off").is_some(),
        "the LED is off"
    );
    cx.simulate_keystrokes("alt-1");
    assert_matches!(
        drain(&mut rx).as_slice(),
        [Cmd::Signal(ClientMsg::PlaySound { sound_id: 7 })]
    );
    // Motion B, idea 10: the key presses the pad for a moment, as a click does.
    view.read_with(cx, |v, _| {
        let (id, at) = v.board.key_down().expect("pressed from its key");
        assert_eq!(id, 7);
        assert!(v.board.down(7, at), "down for 120 ms");
        assert!(!v.board.down(7, at + std::time::Duration::from_millis(130)));
    });
    // The server plays it: the LED lights and the bar fills once.
    let at = cx.debug_bounds("clip-7").unwrap();
    apply(
        &view,
        cx,
        Event::Server(Box::new(ServerMsg::SoundPlay {
            sound_id: 7,
            user_id: "b".into(),
        })),
    );
    assert!(cx.debug_bounds("clip-led-7-on").is_some(), "the LED is lit");
    let bar = cx.debug_bounds("clip-bar-7").expect("the bar is drawn");
    assert!(
        bar.size.height == gpui::px(2.) && bar.size.width < at.size.width / 2.,
        "a 2 px bar at its start: {bar:?}"
    );
    assert!(
        bar.bottom() <= at.bottom() + gpui::px(5.),
        "along the pad's foot"
    );
}

/// A poll (feature `polls`) is a card: its options are rows, a click votes; the composer's poll button opens New poll,
/// which posts the question and the options that are filled in.
#[gpui::test]
fn a_poll_card_votes_and_new_poll_posts(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    assert!(
        cx.debug_bounds("poll-button").is_none(),
        "no polls feature, no button"
    );
    let hello: ServerMsg = serde_json::from_value(json!({ "type": "hello", "me": me(),
        "users": [user("a", "Ann"), user("b", "Bob")],
        "rooms": [{ "kind": "room", "id": 1, "name": "general", "position": 1, "restricted": false, "members": [],
                    "archived": false }],
        "voice": [], "unread": [], "protocol": 3, "features": ["polls"] }))
    .unwrap();
    apply(&view, cx, Event::Server(Box::new(hello)));
    let mut p = msg(30, "b", "Which game tonight?");
    p["poll"] = json!({ "question": "Which game tonight?", "options": [
        { "text": "The co-op one", "voters": ["a", "b"] }, { "text": "Racing", "voters": [] }] });
    let page: MessagePage = serde_json::from_value(
        json!({ "messages": [p], "more_before": false, "more_after": false }),
    )
    .unwrap();
    apply(
        &view,
        cx,
        Event::Latest {
            room: 1,
            page,
            socket: 2,
        },
    );
    drain(&mut rx);
    for s in ["poll-30", "poll-30-0", "poll-30-1"] {
        assert!(cx.debug_bounds(s).is_some(), "{s} is drawn");
    }
    click(cx, "poll-30-1");
    let cmds = drain(&mut rx);
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            Cmd::Vote {
                id: 30,
                option: Some(1)
            }
        )),
        "{cmds:?}"
    );
    click(cx, "poll-30-0");
    let cmds = drain(&mut rx);
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            Cmd::Vote {
                id: 30,
                option: None
            }
        )),
        "mine again takes it back: {cmds:?}"
    );

    // New poll: a question, two options, a third added; Post poll sends the filled ones.
    click(cx, "poll-button");
    assert!(cx.debug_bounds("new-poll").is_some());
    assert!(
        cx.debug_bounds("poll-remove-0").is_none(),
        "two options are the fewest"
    );
    click(cx, "poll-add");
    assert!(cx.debug_bounds("poll-option-2").is_some());
    view.update_in(cx, |v, window, cx| {
        for (i, text) in ["Which game?", "Co-op", "", "Racing"].iter().enumerate() {
            v.poll_inputs[i].update(cx, |s, cx| s.set_value(*text, window, cx));
        }
    });
    click(cx, "poll-post");
    let cmds = drain(&mut rx);
    assert!(
        cmds.iter()
            .any(|c| matches!(c, Cmd::SendPoll { room: 1, poll }
            if poll.question == "Which game?" && poll.options == ["Co-op", "Racing"])),
        "{cmds:?}"
    );
    view.read_with(cx, |v, _| assert!(v.model.new_poll.as_ref().unwrap().busy));
}

/// Enter in a New poll field posts the poll, as the web's form does; with the question empty it shows the error.
#[gpui::test]
fn new_poll_posts_on_enter(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    let hello: ServerMsg = serde_json::from_value(json!({ "type": "hello", "me": me(),
        "users": [user("a", "Ann"), user("b", "Bob")],
        "rooms": [{ "kind": "room", "id": 1, "name": "general", "position": 1, "restricted": false, "members": [],
                    "archived": false }],
        "voice": [], "unread": [], "protocol": 3, "features": ["polls"] }))
    .unwrap();
    apply(&view, cx, Event::Server(Box::new(hello)));
    drain(&mut rx);
    click(cx, "poll-button");
    // The question has focus: Enter with nothing filled in says what is missing and sends nothing.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(cx.debug_bounds("poll-error").is_some());
    assert!(
        !drain(&mut rx)
            .iter()
            .any(|c| matches!(c, Cmd::SendPoll { .. }))
    );
    view.update_in(cx, |v, window, cx| {
        for (i, text) in ["Lunch?", "Pizza", "Tacos"].iter().enumerate() {
            v.poll_inputs[i].update(cx, |s, cx| s.set_value(*text, window, cx));
        }
        v.poll_inputs[2].update(cx, |i, cx| i.focus(window, cx));
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let cmds = drain(&mut rx);
    assert!(
        cmds.iter()
            .any(|c| matches!(c, Cmd::SendPoll { room: 1, poll }
            if poll.question == "Lunch?" && poll.options == ["Pizza", "Tacos"])),
        "{cmds:?}"
    );
}

/// Standard emoji are Twemoji pictures (when this build bundles them): in a message's text, where the selection still
/// holds the character, in a reaction pill and in the quick reactions. Settings > Appearance credits Twemoji.
#[gpui::test]
fn twemoji_draws_standard_emoji_and_keeps_the_text(cx: &mut TestAppContext) {
    use super::settings::{At, Section};
    let (view, cx, _rx) = open(cx);
    signed_in(&view, cx);
    let mut m = msg(40, "b", "hi 👋 there");
    m["reactions"] = json!([{ "emoji": "👍", "user_ids": ["b"] }]);
    let page: MessagePage = serde_json::from_value(
        json!({ "messages": [m], "more_before": false, "more_after": false }),
    )
    .unwrap();
    apply(
        &view,
        cx,
        Event::Latest {
            room: 1,
            page,
            socket: 1,
        },
    );
    let bundled = crate::twemoji::count() > 0;
    let drawn = (0..6).any(|n| {
        cx.debug_bounds(tagged(format!("md-emoji-40-{n}")))
            .is_some()
    });
    assert_eq!(
        drawn, bundled,
        "a picture in the line exactly when the build has the pictures"
    );
    // What a selection copies: the text around the picture and the character itself.
    view.update_in(cx, |v, _, cx| {
        let mut ctx = v.md_ctx(
            40,
            super::theme::tokens(cx),
            std::rc::Rc::new(|_, _, _, _| {}),
        );
        ctx.twemoji = super::c::Twemoji::of(cx);
        let texts: Vec<String> = super::md::texts(&crate::markdown::parse("hi 👋 there"), &ctx)
            .into_iter()
            .map(|t| t.1)
            .collect();
        assert_eq!(texts.concat(), "hi 👋 there");
        assert_eq!(texts.len(), if bundled { 3 } else { 1 });
        assert_eq!(super::chat::twemoji("👋", cx).is_some(), bundled);
        assert!(super::chat::twemoji("hi", cx).is_none(), "not one emoji");
    });
    assert!(cx.debug_bounds("reaction-40-0").is_some());
    click(cx, "react-40");
    assert!(cx.debug_bounds("pick-40-0").is_some());

    view.update_in(cx, |v, window, cx| {
        v.open_page(At::Settings(Section::Appearance), window, cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("twemoji-credit").is_some());
    assert!(cx.debug_bounds("cc-by-link").is_some());
}

/// Motion B, ideas 4 and 8: an empty room shows the amber face over "No messages yet."; a switch's knob stretches toward
/// its way while held and springs across when let go.
#[gpui::test]
fn an_empty_room_shows_the_face_and_switches_spring(cx: &mut TestAppContext) {
    use super::settings::{At, Section};
    use gpui::{MouseButton, point, px};
    let (view, cx, mut rx) = open(cx);
    cx.simulate_resize(gpui::size(px(1280.), px(2400.)));
    signed_in(&view, cx);
    view.update_in(cx, |v, window, cx| v.open_room(2, window, cx));
    cx.run_until_parked();
    let empty: MessagePage = serde_json::from_value(
        json!({ "messages": [], "more_before": false, "more_after": false }),
    )
    .unwrap();
    apply(
        &view,
        cx,
        Event::Latest {
            room: 2,
            page: empty,
            socket: 1,
        },
    );
    let face = cx.debug_bounds("face-open").expect("the face, eyes open");
    assert_eq!(face.size.width, px(56.));
    // It turns toward the pointer (under reduced motion: at once, no spring).
    let rest = cx.debug_bounds("face-eye").unwrap();
    cx.update(|_, cx| {
        let mut t = super::theme::tokens(cx).clone();
        t.motion.reduced = true;
        cx.set_global(t);
    });
    cx.simulate_mouse_move(
        face.center() + point(px(900.), px(0.)),
        None,
        Modifiers::none(),
    );
    cx.update(|w, _| w.refresh());
    cx.run_until_parked();
    let turned = cx.debug_bounds("face-eye").unwrap();
    assert!(
        turned.left() > rest.left() + px(4.) && (turned.top() - rest.top()).abs() < px(1.),
        "the eyes look right: {turned:?} {rest:?}"
    );
    // In a call it holds still, facing you.
    click(cx, "join-voice");
    apply(
        &view,
        cx,
        Event::Voice {
            call: 1,
            ev: VoiceEvent::Offer("offer".into()),
        },
    );
    let joined = ServerMsg::Joined {
        user_id: "a".into(),
        answer: "answer".into(),
        peers: vec![],
        session: 0,
        ice_restart: false,
    };
    apply(&view, cx, Event::Server(Box::new(joined)));
    cx.update(|w, _| w.refresh());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("face-open-still").is_some(),
        "still in a call"
    );
    let still = cx.debug_bounds("face-eye").unwrap();
    assert!(
        (still.left() - rest.left()).abs() < px(0.5),
        "facing you: {still:?} {rest:?}"
    );
    view.update_in(cx, |v, _, cx| v.act(crate::model::Model::leave_voice, cx));
    cx.update(|_, cx| {
        let mut t = super::theme::tokens(cx).clone();
        t.motion.reduced = false;
        cx.set_global(t);
    });
    drain(&mut rx);

    view.update_in(cx, |v, window, cx| {
        v.open_page(At::Settings(Section::Notifications), window, cx);
    });
    cx.run_until_parked();
    let knob = |cx: &mut VisualTestContext| {
        cx.debug_bounds("settings-notify-mentions-knob")
            .expect("the knob")
    };
    let on = knob(cx);
    assert_eq!(on.size.width, px(12.));
    let row = cx.debug_bounds("settings-notify-mentions").unwrap();
    let at = row.origin + point(px(20.), px(16.));
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    settle(cx);
    let held = knob(cx);
    assert_eq!(held.size.width, px(15.), "it stretches while held");
    assert!(
        held.left() < on.left() && held.right() == on.right(),
        "toward its way (left, as it is on): {held:?} {on:?}"
    );
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    settle(cx);
    settle(cx);
    let off = knob(cx);
    assert_eq!(off.size.width, px(12.));
    assert!(
        (on.left() - off.left() - px(12.)).abs() < px(0.5),
        "it lands 12 px to the left: {off:?} {on:?}"
    );
    view.read_with(cx, |v, _| assert!(!v.model.settings.notify_mentions));
}

/// The TV of the call: what is on, a vote, the clock for a holder, and a refusal's own words.
#[gpui::test]
fn the_tvs_line_votes_and_gives_the_holder_the_clock(cx: &mut TestAppContext) {
    let (view, cx, mut rx) = open(cx);
    signed_in(&view, cx);
    let state = |holder: &str, now: serde_json::Value| -> ServerMsg {
        let show = json!({ "id": 7, "kind": "youtube", "target": "aqz-KE-bpKQ", "title": "Big Buck Bunny", "by": "b", "votes": ["b"] });
        serde_json::from_value(json!({ "type": "tv_state", "room_id": 1, "tv": { "holder": holder, "queue": [show], "now": now,
            "clock": { "playing": false, "position_ms": 5000, "count_in_ms": 0 }, "votes_needed": 2, "ends_in_ms": 1,
            "youtube": true, "browser": false, "files": [], "screen": null } }))
        .unwrap()
    };
    apply(&view, cx, Event::Server(Box::new(state("b", json!(null)))));
    assert!(cx.debug_bounds("tv-line").is_none(), "not in the call");
    click(cx, "join-voice");
    apply(
        &view,
        cx,
        Event::Voice {
            call: 1,
            ev: VoiceEvent::Offer("offer".into()),
        },
    );
    let joined = ServerMsg::Joined {
        user_id: "a".into(),
        answer: "answer".into(),
        peers: vec![],
        session: 0,
        ice_restart: false,
    };
    apply(&view, cx, Event::Server(Box::new(joined)));
    drain(&mut rx);
    assert!(cx.debug_bounds("tv-browser").is_some());
    assert!(cx.debug_bounds("tv-play").is_none(), "bob has the remote");
    click(cx, "tv-vote-7");
    assert_matches!(
        drain(&mut rx).as_slice(),
        [Cmd::Signal(ClientMsg::TvVote {
            item_id: 7,
            on: true
        })]
    );
    let refused = ServerMsg::Error {
        code: vesper_protocol::ErrorCode::RateLimited,
        message: "Wait a moment.".into(),
    };
    apply(&view, cx, Event::Server(Box::new(refused)));
    view.read_with(cx, |v, _| {
        assert_eq!(v.model.call.error, "", "not the call's error");
        assert_eq!(
            v.model.tv.notice(std::time::Instant::now()),
            Some("Wait a moment.")
        );
    });
    // Ann gets the remote, with the video on.
    let on = json!({ "id": 7, "kind": "youtube", "target": "aqz-KE-bpKQ", "title": "Big Buck Bunny", "by": "b", "votes": ["b"] });
    apply(&view, cx, Event::Server(Box::new(state("a", on))));
    click(cx, "tv-play");
    assert_matches!(
        drain(&mut rx).as_slice(),
        [Cmd::Signal(ClientMsg::TvSet {
            playing: true,
            position_ms: 5000
        })]
    );
    let line = cx.debug_bounds("tv-line").unwrap();
    let bar = cx.debug_bounds("call-bar").unwrap();
    assert!(line.bottom() <= bar.top(), "above the tray");
    let off: ServerMsg =
        serde_json::from_value(json!({ "type": "tv_state", "room_id": 1, "tv": null })).unwrap();
    apply(&view, cx, Event::Server(Box::new(off)));
    // `debug_bounds` keeps what was drawn once, so the model says that it is gone.
    view.read_with(cx, |v, _| {
        assert!(v.model.tv.of(Some(1), std::time::Instant::now()).is_none());
    });
}
