//! Game night (ADR 0026), end to end: a game, people with pads and people without, over loopback UDP.

use std::sync::Arc;
use std::time::Duration;

use vesper_sfu::testing::{FakeClient, MediaKind, next_step};
use vesper_sfu::{JoinError, JoinOk, MediaDrop, Sfu, SfuConfig, SfuEvent, SfuHandle};

const WAIT: Duration = Duration::from_secs(10);
const GAME: &str = "g";
const A: u16 = 0x1000;
const GUIDE: u16 = 0x0400;

fn sfu(game: bool) -> SfuHandle {
    let h = Sfu::spawn(SfuConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        game,
        ..Default::default()
    })
    .expect("sfu spawns");
    h.set_advertised(vec![h.local_addr()]);
    h
}

async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let wait = async {
        loop {
            let mut next = std::pin::pin!(next_step());
            next.as_mut().enable();
            if ok() {
                return;
            }
            next.await;
        }
    };
    let late = |_| panic!("timed out waiting for: {what}");
    tokio::time::timeout(WAIT, wait).await.unwrap_or_else(late);
}

/// Whatever `from` sent before this is through the relay: `to` hears two packets of its voice, the second of them sent
/// 20 ms later on the same socket.
async fn through(from: &FakeClient, to: &FakeClient) {
    let heard = to.received().len();
    from.send_audio(2);
    until("the voice", || to.received().len() >= heard + 2).await;
}

/// A new session of `from` is heard by `to` only once the relay has `to`'s answer to the offer with its new track, and
/// what is sent before that goes nowhere. So `from` talks until `to` hears it, and then `to` hears the rest of what was
/// sent, so that `through` counts only what comes after. `to`'s count of tracks does not say when, as it keeps those of
/// the session before.
async fn hears_again(from: &FakeClient, to: &FakeClient) {
    let heard = to.received().len();
    let mut queued = from.sent().len();
    until("the voice of the new session", || {
        if to.received().len() > heard {
            return true;
        }
        // The next packet once the one before is sent: never more than one waits.
        if from.sent().len() == queued {
            from.send_audio(1);
            queued += 1;
        }
        false
    })
    .await;
    until("the last of it", || {
        from.sent().len() == queued && to.received().last() == from.sent().last()
    })
    .await;
}

/// Take the answer, and answer every later offer.
fn settle(h: &SfuHandle, user: &str, client: FakeClient, ok: JoinOk) -> Arc<FakeClient> {
    client.accept_answer(&ok.answer_sdp).expect("answer");
    let client = Arc::new(client);
    let (c, h, user, mut events) = (client.clone(), h.clone(), user.to_string(), ok.events);
    tokio::spawn(async move {
        while let Some(ev) = events.recv().await {
            if let SfuEvent::Offer(sdp) = ev {
                h.answer(&user, c.accept_offer(&sdp).expect("offer"));
            }
        }
    });
    client
}

async fn join(h: &SfuHandle, user: &str, client: std::io::Result<FakeClient>) -> Arc<FakeClient> {
    let client = client.unwrap();
    let offer = client.offer().to_string();
    let ok = h.join("r".into(), user.into(), offer).await.expect("join");
    settle(h, user, client, ok)
}

async fn game(h: &SfuHandle) -> Arc<FakeClient> {
    let client = FakeClient::game().unwrap();
    let offer = client.offer().to_string();
    let ok = h.join_game("r".into(), GAME.into(), offer).await;
    let g = settle(h, GAME, client, ok.expect("the game joins"));
    until("the game's channel", || g.channel_open()).await;
    g
}

/// A pad message, and what the game gets of it.
fn pad(seq: u32, buttons: u16) -> Vec<u8> {
    let mut m = seq.to_le_bytes().to_vec();
    m.extend(state(buttons));
    m
}

fn state(buttons: u16) -> Vec<u8> {
    let mut m = buttons.to_le_bytes().to_vec();
    m.extend([255, 0, 0xFF, 0x7F, 0, 0x80, 0, 0, 1, 0]);
    m
}

const GONE: [u8; 1] = [0];

#[tokio::test(flavor = "multi_thread")]
async fn the_pad_of_the_player_reaches_the_game_and_no_other() {
    let h = sfu(true);
    let g = game(&h).await;
    let a = join(&h, "a", FakeClient::with_pad()).await;
    let b = join(&h, "b", FakeClient::with_pad()).await;
    until("both channels", || a.channel_open() && b.channel_open()).await;
    until("the voices", || {
        a.remote_tracks() == 5 && b.remote_tracks() == 5
    })
    .await;

    // Nobody plays: nobody's pad gets through. The game gets its messages in order, so one would be before the next.
    assert!(a.send_message(&pad(1, A)) && b.send_message(&pad(1, A)));
    through(&a, &b).await;
    through(&b, &a).await;
    h.set_player(GAME, Some("a"));
    until("a message", || !g.messages().is_empty()).await;
    assert_eq!(g.messages(), [GONE]);

    assert!(b.send_message(&pad(2, A)));
    through(&b, &a).await;
    assert!(a.send_message(&pad(2, A | GUIDE)));
    until("a's press", || g.messages().len() == 2).await;
    assert_eq!(g.messages()[1], state(A), "without Guide");
    // What is not a pad stays here: a key press as Brisk's own page sends it, a pad with more on it, and nothing.
    for bad in [&[0x10, 0x5B, 1, 0][..], &[0; 17], &[]] {
        a.send_message(bad);
    }
    through(&a, &b).await;
    assert!(a.send_message(&pad(3, 0x2000)));
    until("a's next press", || g.messages().len() > 2).await;
    assert_eq!(g.messages()[2..], [state(0x2000)]);

    // Taken back in the middle of a press: the game lets go, and what a still sends is dropped.
    h.set_player(GAME, None);
    until("the game to let go", || {
        g.messages().last().unwrap() == &GONE
    })
    .await;
    assert!(a.send_message(&pad(4, A)));
    through(&a, &b).await;

    // Passed to b, from where b's numbers are.
    h.set_player(GAME, Some("b"));
    until("the game to start clean", || g.messages().len() > 4).await;
    assert!(a.send_message(&pad(5, A)));
    through(&a, &b).await;
    assert!(b.send_message(&pad(3, 0x4000)));
    until("b's press", || g.messages().last() == Some(&state(0x4000))).await;
    assert_eq!(g.messages()[3..], [&GONE[..], &GONE, &state(0x4000)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_player_who_goes_lets_go_and_does_not_come_back_as_the_player() {
    let h = sfu(true);
    let g = game(&h).await;
    let a = join(&h, "a", FakeClient::with_pad()).await;
    let b = join(&h, "b", FakeClient::with_pad()).await;
    until("the channel", || a.channel_open()).await;
    h.set_player(GAME, Some("a"));
    assert!(a.send_message(&pad(1, A)));
    until("a press", || g.messages().last() == Some(&state(A))).await;

    h.leave("a");
    until("the game to let go", || {
        g.messages().last().unwrap() == &GONE
    })
    .await;
    let before = g.messages().len();
    let a = join(&h, "a", FakeClient::with_pad()).await;
    until("the channel", || a.channel_open()).await;
    hears_again(&a, &b).await;
    assert!(a.send_message(&pad(9, A)));
    through(&a, &b).await;
    h.set_player(GAME, Some("a"));
    until("the game to start clean", || g.messages().len() > before).await;
    assert_eq!(g.messages()[before..], [GONE], "a new session is no player");

    // The channel alone can close too.
    assert!(a.send_message(&pad(10, A)));
    until("a press", || g.messages().last() == Some(&state(A))).await;
    a.close_channel();
    until("the game to let go", || {
        g.messages().last().unwrap() == &GONE
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_player_gets_the_picture_unbuffered_and_the_others_as_usual() {
    let h = sfu(true);
    let g = game(&h).await;
    let player = join(&h, "a", FakeClient::with_pad()).await;
    let other = join(&h, "b", FakeClient::with_pad()).await;
    let tracks = |c: &FakeClient| (c.remote_tracks_of(MediaKind::Video), c.remote_tracks());
    // Picture and sound of the game, and from each other a voice, a picture and its sound.
    until("tracks", || {
        tracks(&player) == (2, 5) && tracks(&other) == (2, 5)
    })
    .await;
    h.set_sharing(GAME, true);
    h.set_share_sound(GAME, true);
    h.watch("a", GAME, true);
    h.watch("b", GAME, true);
    h.set_player(GAME, Some("a"));
    g.send_video(20, 3000);
    g.send_share_sound(20, 100);
    let got =
        |c: &FakeClient, n| c.received_video().len() >= n && c.received_share_sound().len() >= 15;
    until("picture and sound", || got(&player, 15) && got(&other, 15)).await;
    assert!(player.received_video()[0].starts_with(&[0, 0, 0, 1, 0x65]));
    assert!(player.video_delays().iter().all(|d| *d == Some((0, 0))));
    assert!(other.video_delays().iter().all(Option::is_none));

    // The pad goes to b: a browser keeps the last delay it was told, so a is told the usual.
    h.set_player(GAME, Some("b"));
    let (a, b) = (player.video_delays().len(), other.video_delays().len());
    g.send_video(30, 3000);
    until("more picture", || {
        player.video_delays().len() > a + 20 && other.video_delays().len() > b + 20
    })
    .await;
    assert_eq!(player.video_delays().last(), Some(&Some((0, 10_000))));
    assert_eq!(other.video_delays().last(), Some(&Some((0, 0))));
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_game_may_send_h264() {
    let h = sfu(true);
    let a = join(&h, "a", FakeClient::with_pad()).await;
    let b = join(&h, "b", FakeClient::with_pad()).await;
    until("tracks", || b.remote_tracks() == 3).await;
    h.set_sharing("a", true);
    h.watch("b", "a", true);
    a.use_h264(true);
    a.send_video(10, 20_000);
    let dropped = || {
        h.stats()
            .media_dropped(MediaKind::Video, MediaDrop::NotSharing)
    };
    // More drops than frames: the packets stop at the socket. str0m keeps an H.264 frame that never ends, without a limit.
    until("the drops", || dropped() >= 100).await;
    assert_eq!(b.received_video().len(), 0);
}

/// With the setting off no answer, offer or join knows of games.
#[tokio::test(flavor = "multi_thread")]
async fn off_there_is_no_h264_no_delay_and_no_channel() {
    let (on, off) = (sfu(true), sfu(false));
    let answer = |h: SfuHandle| async move {
        let c = FakeClient::with_share_sound().unwrap();
        let ok = h.join("r".into(), "a".into(), c.offer().into()).await;
        ok.unwrap().answer_sdp
    };
    for sdp in [answer(off.clone()).await, answer(on.clone()).await] {
        // This client offers neither, so neither gets it.
        assert!(
            !sdp.contains(" H264/90000") && !sdp.contains("playout-delay"),
            "{sdp}"
        );
        assert!(!sdp.contains("m=application"), "{sdp}");
    }
    let bad = |c: FakeClient| {
        let h = off.clone();
        async move { h.join("r".into(), "x".into(), c.offer().into()).await }
    };
    for c in [FakeClient::with_pad(), FakeClient::game()] {
        let refused = bad(c.unwrap()).await;
        assert!(matches!(refused, Err(JoinError::BadOffer(_))));
    }

    // The offers the SFU makes: with it off, no word of a game.
    for (h, has) in [(off, false), (on, true)] {
        let first = FakeClient::with_share_sound().unwrap();
        let mut ok = h
            .join("s".into(), "b".into(), first.offer().into())
            .await
            .unwrap();
        first.accept_answer(&ok.answer_sdp).unwrap();
        let second = FakeClient::with_share_sound().unwrap();
        let offer = second.offer().to_string();
        let joined = h.join("s".into(), "c".into(), offer).await.unwrap();
        second.accept_answer(&joined.answer_sdp).unwrap();
        let offer = tokio::time::timeout(WAIT, ok.events.recv()).await;
        let Ok(Some(SfuEvent::Offer(sdp))) = offer else {
            panic!("no offer");
        };
        assert_eq!(sdp.contains(" H264/90000"), has, "{sdp}");
        assert_eq!(sdp.contains("playout-delay"), has, "{sdp}");
        assert!(sdp.contains(" VP8/90000") && !sdp.contains("m=application"));
    }
}
