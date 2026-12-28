//! End-to-end SFU tests: real str0m clients (`vesper_sfu::testing::FakeClient`) over loopback UDP.

use std::assert_matches;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vesper_sfu::testing::FakeClient;
use vesper_sfu::{Sfu, SfuConfig, SfuEvent, SfuHandle};

/// Generous: CI machines can be slow and ICE/DTLS takes a few round trips.
const CONNECT: Duration = Duration::from_secs(10);
/// str0m declares a silent peer gone after ~19 s by default; leave plenty of headroom.
const ICE_TIMEOUT: Duration = Duration::from_secs(45);

fn spawn_sfu(advertised: Vec<SocketAddr>) -> SfuHandle {
    Sfu::spawn(SfuConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        advertised,
        ..Default::default()
    })
    .expect("sfu spawns")
}

#[derive(Debug, Clone)]
enum Logged {
    Offer(String),
    Closed,
    ShareCut,
}

struct Peer {
    client: Arc<FakeClient>,
    log: Arc<Mutex<Vec<Logged>>>,
}

impl Peer {
    fn closed(&self) -> bool {
        self.log
            .lock()
            .unwrap()
            .iter()
            .any(|l| matches!(l, Logged::Closed))
    }

    fn share_cuts(&self) -> usize {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|l| matches!(l, Logged::ShareCut))
            .count()
    }

    fn offers(&self) -> Vec<String> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter_map(|l| match l {
                Logged::Offer(s) => Some(s.clone()),
                Logged::Closed | Logged::ShareCut => None,
            })
            .collect()
    }
}

/// One test's SFU plus a sink for errors raised in background answer tasks, so a failure there
/// shows up as itself instead of as a later timeout.
struct Ctx {
    h: SfuHandle,
    errors: Arc<Mutex<Vec<String>>>,
}

impl Ctx {
    fn new(cfg: SfuConfig) -> Ctx {
        Ctx {
            h: Sfu::spawn(cfg).expect("sfu spawns"),
            errors: Arc::default(),
        }
    }

    /// An SFU reachable on loopback: its own socket address is the only candidate.
    fn loopback() -> Ctx {
        let t = Ctx::new(SfuConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        });
        t.h.set_advertised(vec![t.h.local_addr()]);
        t
    }

    /// Join like the server will: send the offer, apply the answer, then answer every SFU offer.
    async fn join(&self, room: &str, user: &str) -> Peer {
        self.join_with(room, user, true, FakeClient::new()).await
    }

    /// Like `join`, with a send-only VP8 video m-line next to the audio one.
    async fn join_video(&self, room: &str, user: &str) -> Peer {
        self.join_with(room, user, true, FakeClient::with_video())
            .await
    }

    /// Like `join_video`, with a second audio m-line for the share's sound.
    async fn join_sound(&self, room: &str, user: &str) -> Peer {
        self.join_with(room, user, true, FakeClient::with_share_sound())
            .await
    }

    /// Like `join`, but never answers SFU offers (they are still logged).
    async fn join_silent(&self, room: &str, user: &str) -> Peer {
        self.join_with(room, user, false, FakeClient::new()).await
    }

    async fn join_with(
        &self,
        room: &str,
        user: &str,
        answer: bool,
        client: std::io::Result<FakeClient>,
    ) -> Peer {
        let client = Arc::new(client.expect("fake client"));
        let ok = self
            .h
            .join(room.into(), user.into(), client.offer().to_string())
            .await
            .expect("join");
        client
            .accept_answer(&ok.answer_sdp)
            .expect("answer accepted");

        let log = Arc::new(Mutex::new(Vec::new()));
        let (c, l, h, user) = (
            client.clone(),
            log.clone(),
            self.h.clone(),
            user.to_string(),
        );
        let errors = self.errors.clone();
        let mut events = ok.events;
        tokio::spawn(async move {
            while let Some(ev) = events.recv().await {
                match ev {
                    SfuEvent::Offer(sdp) => {
                        if answer {
                            match c.accept_offer(&sdp) {
                                Ok(a) => h.answer(&user, a),
                                Err(e) => {
                                    errors
                                        .lock()
                                        .unwrap()
                                        .push(format!("{user} rejected sfu offer: {e}\n{sdp}"));
                                    return;
                                }
                            }
                        }
                        l.lock().unwrap().push(Logged::Offer(sdp));
                    }
                    SfuEvent::Closed => l.lock().unwrap().push(Logged::Closed),
                    SfuEvent::ShareCut => l.lock().unwrap().push(Logged::ShareCut),
                }
            }
        });
        Peer { client, log }
    }

    async fn wait_until(&self, what: &str, timeout: Duration, mut cond: impl FnMut() -> bool) {
        let deadline = Instant::now() + timeout;
        while !cond() {
            if let Some(e) = self.errors.lock().unwrap().first() {
                panic!("while waiting for {what}: {e}");
            }
            assert!(Instant::now() < deadline, "timed out waiting for: {what}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// Wait until `listener` is connected and has negotiated `tracks` incoming tracks.
    async fn ready(&self, listener: &Peer, tracks: usize) {
        self.wait_until("connected", CONNECT, || listener.client.is_connected())
            .await;
        self.wait_until("remote tracks", CONNECT, || {
            listener.client.remote_tracks() == tracks
        })
        .await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn forwards_audio_between_two_clients() {
    let t = Ctx::loopback();
    let a = t.join("r", "a").await;
    let b = t.join("r", "b").await;
    t.wait_until("a connected", CONNECT, || a.client.is_connected())
        .await;
    t.ready(&b, 1).await;

    a.client.send_audio(50);
    t.wait_until("a sent 50", CONNECT, || a.client.sent().len() == 50)
        .await;
    let sent = a.client.sent();
    t.wait_until("b received 45", CONNECT, || b.client.received().len() >= 45)
        .await;

    for p in b.client.received() {
        assert!(sent.contains(&p), "received bytes not sent verbatim: {p:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sender_does_not_hear_itself() {
    let t = Ctx::loopback();
    let a = t.join("r", "a").await;
    let b = t.join("r", "b").await;
    t.ready(&a, 1).await;
    t.ready(&b, 1).await;

    a.client.send_audio(50);
    t.wait_until("b received 45", CONNECT, || b.client.received().len() >= 45)
        .await;

    // A's only incoming track is B's (silent); its own track never comes back.
    assert_eq!(a.client.remote_tracks(), 1);
    assert!(a.client.received().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn rooms_are_isolated() {
    let t = Ctx::loopback();
    // x joins between y1 and y2: covers both the join-time and the propagated subscription path.
    let y1 = t.join("y", "y1").await;
    let x = t.join("x", "x1").await;
    let y2 = t.join("y", "y2").await;
    t.wait_until("x connected", CONNECT, || x.client.is_connected())
        .await;
    t.wait_until("y1 connected", CONNECT, || y1.client.is_connected())
        .await;
    t.ready(&y2, 1).await;

    y1.client.send_audio(50);
    t.wait_until("y2 received 45", CONNECT, || {
        y2.client.received().len() >= 45
    })
    .await;

    assert!(x.offers().is_empty(), "x was offered a track from room y");
    assert_eq!(x.client.remote_tracks(), 0);
    assert!(x.client.received().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn abrupt_disconnect_closes_client() {
    let t = Ctx::loopback();
    let a = t.join("r", "a").await;
    let b = t.join("r", "b").await;
    t.ready(&a, 1).await;
    t.ready(&b, 1).await;
    let offers_before = b.offers().len();

    // Vanish without a goodbye: no more UDP from A at all.
    a.client.stop();

    t.wait_until("a closed", ICE_TIMEOUT, || a.closed()).await;
    t.wait_until("b offered a's track stopped", CONNECT, || {
        b.offers()[offers_before..]
            .iter()
            .any(|sdp| sdp.contains("m=audio 0 "))
    })
    .await;
    assert!(!b.closed());
}

#[tokio::test(flavor = "multi_thread")]
async fn forwarded_track_msid_is_sender_user_id() {
    let t = Ctx::loopback();
    let _alice = t.join("r", "alice-42").await;
    let bob = t.join("r", "bob-7").await;
    t.ready(&bob, 1).await;

    let offers = bob.offers();
    let msid_streams: Vec<&str> = offers
        .iter()
        .flat_map(|sdp| sdp.lines())
        .filter_map(|l| l.strip_prefix("a=msid:"))
        .filter_map(|rest| rest.split_whitespace().next())
        .collect();
    assert!(
        msid_streams.contains(&"alice-42"),
        "no a=msid with alice's user id in bob's offers: {offers:#?}"
    );
    // The latest offer lists every m-line: alice's stream must be in exactly one.
    let latest = offers.last().unwrap();
    let alice_lines = latest
        .lines()
        .filter(|l| l.starts_with("a=msid:alice-42 "))
        .count();
    assert_eq!(alice_lines, 1, "duplicate m-lines for alice:\n{latest}");
    assert!(
        !msid_streams.contains(&"bob-7"),
        "bob was offered his own stream"
    );
}

fn has_candidate(sdp: &str, addr: SocketAddr) -> bool {
    sdp.lines().any(|l| {
        l.starts_with("a=candidate:")
            && l.contains(&format!(" {} {} typ host", addr.ip(), addr.port()))
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn advertised_addresses_appear_as_candidates() {
    let first: Vec<SocketAddr> = vec![
        "192.0.2.10:40000".parse().unwrap(),
        "[2001:db8::10]:40000".parse().unwrap(),
    ];
    let h = spawn_sfu(first.clone());

    let c1 = FakeClient::new().unwrap();
    let ok = h
        .join("r".into(), "u1".into(), c1.offer().to_string())
        .await
        .unwrap();
    for addr in &first {
        assert!(
            has_candidate(&ok.answer_sdp, *addr),
            "{addr} missing:\n{}",
            ok.answer_sdp
        );
    }

    let second: Vec<SocketAddr> = vec!["198.51.100.20:40001".parse().unwrap()];
    h.set_advertised(second.clone());
    let c2 = FakeClient::new().unwrap();
    let ok = h
        .join("r".into(), "u2".into(), c2.offer().to_string())
        .await
        .unwrap();
    assert!(
        has_candidate(&ok.answer_sdp, second[0]),
        "{}",
        ok.answer_sdp
    );
    for addr in &first {
        assert!(
            !has_candidate(&ok.answer_sdp, *addr),
            "stale {addr} still advertised"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_offer_is_rejected() {
    let t = Ctx::loopback();
    let err =
        t.h.join("r".into(), "u".into(), "not sdp".into())
            .await
            .unwrap_err();
    assert_matches!(err, vesper_sfu::JoinError::BadOffer(_), "{err:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn unanswered_offer_closes_client() {
    let t = Ctx::new(SfuConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        answer_timeout: Duration::from_millis(500),
        ..Default::default()
    });
    t.h.set_advertised(vec![t.h.local_addr()]);
    let a = t.join_silent("r", "a").await;
    let b = t.join("r", "b").await;

    // B's arrival makes the SFU offer A a track; A never answers.
    t.wait_until("a offered b's track", CONNECT, || !a.offers().is_empty())
        .await;
    t.wait_until("a closed", CONNECT, || a.closed()).await;
    assert!(!b.closed());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_session_outlives_an_unanswered_offer() {
    let t = Ctx::new(SfuConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        answer_timeout: Duration::from_millis(300),
        ..Default::default()
    });
    t.h.set_advertised(vec![t.h.local_addr()]);
    let a = t.join_silent("r", "a").await;
    t.h.hold("a", true);
    let _b = t.join("r", "b").await;
    t.wait_until("a offered b's track", CONNECT, || !a.offers().is_empty())
        .await;
    // Several answer timeouts go by while held.
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(!a.closed(), "a held session was closed");
    // The hold ends: the client gets the whole timeout again, then the offer is answered.
    t.h.hold("a", false);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!a.closed(), "ending the hold kept the old offer time");
    let answer = a.client.accept_offer(&a.offers()[0]).expect("answer");
    t.h.answer("a", answer);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(!a.closed(), "an answered offer closed the session");
}

#[tokio::test(flavor = "multi_thread")]
async fn leave_after_rejoin_closes_the_live_session() {
    let t = Ctx::loopback();
    let first = t.join("r", "u").await;

    // Re-join and leave back to back, so both usually land in one command drain while the
    // superseded session is still in the SFU's list.
    let c = FakeClient::new().unwrap();
    let (rejoin, ()) = tokio::join!(
        t.h.join("r".into(), "u".into(), c.offer().to_string()),
        async { t.h.leave("u") }
    );
    let mut events = rejoin.expect("rejoin").events;

    t.wait_until("first closed", CONNECT, || first.closed())
        .await;
    let ev = tokio::time::timeout(CONNECT, events.recv()).await;
    assert_eq!(
        ev,
        Ok(Some(SfuEvent::Closed)),
        "leave did not end the live session"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn hostile_offers_are_rejected() {
    use str0m::Rtc;
    use str0m::media::{Direction, MediaKind};

    let t = Ctx::loopback();
    let offer = |media: &[MediaKind], channel: bool| {
        let mut rtc = Rtc::builder().build(Instant::now());
        let mut change = rtc.sdp_api();
        for kind in media {
            change.add_media(*kind, Direction::RecvOnly, None, None, None);
        }
        if channel {
            change.add_channel("x".into());
        }
        change.apply().unwrap().0.to_sdp_string()
    };
    let (audio, video) = (MediaKind::Audio, MediaKind::Video);

    for (name, sdp) in [
        ("audio + video", offer(&[audio, video], false)),
        ("video + audio", offer(&[video, audio], false)),
        ("voice, screen, sound", offer(&[audio, video, audio], false)),
    ] {
        t.h.join("r".into(), "fine".into(), sdp)
            .await
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
    }
    for (name, sdp) in [
        ("50 audio m-lines", offer(&[audio; 50], false)),
        ("audio + two video", offer(&[audio, video, video], false)),
        ("video only", offer(&[video], false)),
        ("two audio, no video", offer(&[audio, audio], false)),
        (
            "three audio + video",
            offer(&[audio, video, audio, audio], false),
        ),
        ("two of each", offer(&[audio, video, audio, video], false)),
        ("sound + data channel", offer(&[audio, video, audio], true)),
        ("audio + data channel", offer(&[audio], true)),
    ] {
        let err = t.h.join("r".into(), "evil".into(), sdp).await.unwrap_err();
        assert_matches!(err, vesper_sfu::JoinError::BadOffer(_), "{name}: {err:?}");
    }
}

/// Media flows when the socket is bound to a wildcard address, so packets arrive "on" an
/// address that is not itself a candidate (the Docker / NAT case).
async fn forwards_with_bind(bind: &str) {
    let t = Ctx::new(SfuConfig {
        bind: bind.parse().unwrap(),
        ..Default::default()
    });
    t.h.set_advertised(vec![SocketAddr::new(
        "127.0.0.1".parse().unwrap(),
        t.h.local_addr().port(),
    )]);
    let a = t.join("r", "a").await;
    let b = t.join("r", "b").await;
    t.wait_until("a connected", CONNECT, || a.client.is_connected())
        .await;
    t.ready(&b, 1).await;
    a.client.send_audio(20);
    t.wait_until("b received 15", CONNECT, || b.client.received().len() >= 15)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn wildcard_ipv4_bind_uses_advertised_address() {
    forwards_with_bind("0.0.0.0:0").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn dual_stack_bind_serves_ipv4_clients() {
    if std::net::UdpSocket::bind("[::]:0").is_err() {
        eprintln!("skipping: no IPv6 on this host");
        return;
    }
    forwards_with_bind("[::]:0").await;
}

#[tokio::test]
async fn panic_in_the_loop_is_observable() {
    let sfu = spawn_sfu(vec![]);
    assert!(sfu.is_alive());
    sfu.crash_for_test();
    let deadline = Instant::now() + CONNECT;
    while sfu.is_alive() {
        assert!(Instant::now() < deadline, "SFU thread still alive");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let err = sfu.join("r".into(), "u".into(), "v=0".into()).await;
    assert_eq!(err.unwrap_err(), vesper_sfu::JoinError::Shutdown);
}

/// Packets in `got` that `from` sent.
fn heard(got: &[Vec<u8>], from: &FakeClient) -> usize {
    let sent = from.sent();
    got.iter().filter(|p| sent.contains(p)).count()
}

#[tokio::test(flavor = "multi_thread")]
async fn force_muted_audio_is_not_forwarded() {
    let t = Ctx::loopback();
    let a = t.join("r", "a").await;
    let b = t.join("r", "b").await;
    let c = t.join("r", "c").await;
    t.ready(&a, 2).await;
    t.ready(&b, 2).await;
    t.ready(&c, 2).await;

    // A is muted but keeps sending, like a client that ignores the mute. C is not muted.
    t.h.set_muted("a", true);
    a.client.send_audio(30);
    t.wait_until("a sent 30", CONNECT, || a.client.sent().len() == 30)
        .await;
    c.client.send_audio(30);
    t.wait_until("b heard c", CONNECT, || {
        heard(&b.client.received(), &c.client) >= 25
    })
    .await;
    // C's packets went out after A's, so A's would have arrived by now.
    assert_eq!(heard(&b.client.received(), &a.client), 0, "b heard muted a");
    assert_eq!(heard(&c.client.received(), &a.client), 0, "c heard muted a");
    assert!(
        heard(&a.client.received(), &c.client) >= 25,
        "a stops hearing c"
    );

    // Lifting it resumes A's audio.
    t.h.set_muted("a", false);
    a.client.send_audio(30);
    t.wait_until("b hears a again", CONNECT, || {
        heard(&b.client.received(), &a.client) >= 25
    })
    .await;

    // The mute is keyed by user, so it holds for A's next session.
    t.h.set_muted("a", true);
    let a2 = t.join("r", "a").await;
    t.wait_until("a closed", CONNECT, || a.closed()).await;
    t.wait_until("a2 connected", CONNECT, || a2.client.is_connected())
        .await;
    // B is offered A's new track, so the drop is what keeps B from hearing it.
    t.wait_until("b has a2's track", CONNECT, || {
        b.client.remote_tracks() == 3
    })
    .await;
    a2.client.send_audio(30);
    t.wait_until("a2 sent 30", CONNECT, || a2.client.sent().len() == 30)
        .await;
    let before = heard(&b.client.received(), &c.client);
    c.client.send_audio(30);
    t.wait_until("b heard c again", CONNECT, || {
        heard(&b.client.received(), &c.client) >= before + 25
    })
    .await;
    assert_eq!(
        heard(&b.client.received(), &a2.client),
        0,
        "b heard rejoined a"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn video_reaches_only_watchers() {
    let t = Ctx::loopback();
    let a = t.join_video("r", "a").await;
    let b = t.join_video("r", "b").await;
    let c = t.join_video("r", "c").await;
    for p in [&a, &b, &c] {
        t.ready(p, 4).await; // 2 audio + 2 video each
    }
    t.h.set_sharing("a", true);
    t.h.watch("b", "a", true);
    a.client.send_video(60, 1200);
    t.wait_until("b got video", CONNECT, || {
        b.client.received_video().len() >= 50
    })
    .await;
    assert!(c.client.received_video().is_empty());
    assert!(a.client.received_video().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn video_needs_a_share() {
    let t = Ctx::loopback();
    let a = t.join_video("r", "a").await;
    let b = t.join_video("r", "b").await;
    t.ready(&a, 2).await;
    t.ready(&b, 2).await;
    t.h.watch("b", "a", true);
    a.client.send_video(60, 1200);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(b.client.received_video().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn late_viewer_gets_video() {
    let t = Ctx::loopback();
    let a = t.join_video("r", "a").await;
    t.ready(&a, 0).await;
    t.h.set_sharing("a", true);
    a.client.send_video(500, 1200); // 10 s at 60 frames a second
    tokio::time::sleep(Duration::from_secs(1)).await;
    let c = t.join_video("r", "c").await;
    t.ready(&c, 2).await;
    t.h.watch("c", "a", true);
    t.wait_until("c got video", CONNECT, || {
        c.client.received_video().len() >= 20
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_only_client_gets_no_video() {
    use str0m::media::MediaKind;

    let t = Ctx::loopback();
    // Old builds with no video m-line, one joining before the sharer and one after.
    let before = t.join("r", "before").await;
    let a = t.join_video("r", "a").await;
    let after = t.join("r", "after").await;
    t.ready(&a, 2).await;
    t.ready(&before, 2).await;
    t.ready(&after, 2).await;
    t.h.set_sharing("a", true);
    t.h.watch("before", "a", true);
    t.h.watch("after", "a", true);
    a.client.send_video(30, 1200);
    a.client.send_audio(30);
    for p in [&before, &after] {
        t.wait_until("heard a", CONNECT, || {
            heard(&p.client.received(), &a.client) >= 25
        })
        .await;
        // A real browser would accept a VP8 m-line, so none may be offered.
        assert!(p.offers().iter().all(|sdp| !sdp.contains("m=video")));
        assert_eq!(p.client.remote_tracks(), 2);
        assert_eq!(p.client.remote_tracks_of(MediaKind::Video), 0);
        assert!(p.client.received_video().is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn force_mute_keeps_video() {
    let t = Ctx::loopback();
    let a = t.join_video("r", "a").await;
    let b = t.join_video("r", "b").await;
    t.ready(&a, 2).await;
    t.ready(&b, 2).await;
    t.h.set_sharing("a", true);
    t.h.watch("b", "a", true);
    t.h.set_muted("a", true);
    a.client.send_audio(30);
    a.client.send_video(30, 1200);
    t.wait_until("a sent 30", CONNECT, || a.client.sent().len() == 30)
        .await;
    t.wait_until("b got video", CONNECT, || {
        b.client.received_video().len() >= 25
    })
    .await;
    assert_eq!(heard(&b.client.received(), &a.client), 0, "b heard muted a");
}

#[tokio::test(flavor = "multi_thread")]
async fn watching_asks_the_sharer_for_a_keyframe() {
    let t = Ctx::loopback();
    let a = t.join_video("r", "a").await;
    let b = t.join_video("r", "b").await;
    t.ready(&a, 2).await;
    t.ready(&b, 2).await;
    t.h.set_sharing("a", true);
    assert_eq!(a.client.keyframe_requests(), 0);
    t.h.watch("b", "a", true);
    t.wait_until("a asked for a keyframe", CONNECT, || {
        a.client.keyframe_requests() >= 1
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn viewer_keyframe_request_reaches_the_sharer() {
    let t = Ctx::loopback();
    let a = t.join_video("r", "a").await;
    let b = t.join_video("r", "b").await;
    t.ready(&a, 2).await;
    t.ready(&b, 2).await;
    t.h.set_sharing("a", true);
    t.h.watch("b", "a", true);
    a.client.send_video(500, 1200); // 10 s at 60 frames a second
    t.wait_until("b got video", CONNECT, || {
        !b.client.received_video().is_empty()
    })
    .await;
    // The request the watch made comes first, so it is not counted as b's.
    t.wait_until("watch keyframe", CONNECT, || {
        a.client.keyframe_requests() >= 1
    })
    .await;
    let n = a.client.keyframe_requests();
    b.client.request_keyframes();
    t.wait_until("b's request reached a", CONNECT, || {
        a.client.keyframe_requests() > n
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn share_over_the_ceiling_is_cut() {
    let t = Ctx::new(SfuConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        share_ceiling_bps: 400_000,
        share_ceiling_secs: 1,
        ..Default::default()
    });
    t.h.set_advertised(vec![t.h.local_addr()]);
    let a = t.join_video("r", "a").await;
    let b = t.join_video("r", "b").await;
    t.ready(&a, 2).await;
    t.ready(&b, 2).await;
    t.h.set_sharing("a", true);
    t.h.watch("b", "a", true);
    a.client.send_video(150, 2_000); // 3 s at 60 frames a second: 800 kbit/s
    t.wait_until("a's share cut", CONNECT, || a.share_cuts() == 1)
        .await;
    assert!(
        !b.client.received_video().is_empty(),
        "b got nothing before the cut"
    );
    tokio::time::sleep(Duration::from_secs(1)).await;
    let got = b.client.received_video().len();
    // A sends for about 2 s more.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(
        b.client.received_video().len(),
        got,
        "b still gets video after the cut"
    );
    assert_eq!(a.share_cuts(), 1);
}

/// A share the server ends (the sharer's stop or a moderator's) stops the video to watchers.
#[tokio::test(flavor = "multi_thread")]
async fn sharing_off_stops_video() {
    let t = Ctx::loopback();
    let a = t.join_video("r", "a").await;
    let b = t.join_video("r", "b").await;
    t.ready(&a, 2).await;
    t.ready(&b, 2).await;
    t.h.set_sharing("a", true);
    t.h.watch("b", "a", true);
    a.client.send_video(30, 1200);
    t.wait_until("b got video", CONNECT, || {
        b.client.received_video().len() >= 25
    })
    .await;
    t.h.set_sharing("a", false);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let got = b.client.received_video().len();
    a.client.send_video(60, 1200); // 1 s at 60 frames a second
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(b.client.received_video().len(), got, "b still gets video");
}

#[tokio::test(flavor = "multi_thread")]
async fn stats_count_sessions_packets_and_drops() {
    use vesper_sfu::{MediaDrop, MediaKind, PacketKind};
    let t = Ctx::loopback();
    let a = t.join_video("r", "a").await;
    let b = t.join_video("r", "b").await;
    let c = t.join("q", "c").await;
    // Counted before `join` returns.
    let s = t.h.stats();
    assert_eq!((s.sessions, s.rooms), (3, 2));
    t.ready(&a, 2).await;
    t.ready(&b, 2).await;
    t.wait_until("c connected", CONNECT, || c.client.is_connected())
        .await;
    let s = t.h.stats();
    assert!(
        s.packets_in.get(PacketKind::Other) > 0,
        "no STUN or DTLS in: {s:?}"
    );
    assert!(
        s.packets_out.get(PacketKind::Other) > 0,
        "no STUN or DTLS out: {s:?}"
    );

    a.client.send_audio(50);
    t.wait_until("b received 45", CONNECT, || b.client.received().len() >= 45)
        .await;
    let s = t.h.stats();
    assert!(s.packets_in.get(PacketKind::Audio) >= 45, "{s:?}");
    assert!(s.packets_out.get(PacketKind::Audio) >= 45, "{s:?}");
    assert_eq!(s.packets_in.get(PacketKind::Video), 0, "{s:?}");

    // Video without a share is dropped, and counted as such.
    a.client.send_video(5, 1200);
    t.wait_until("video dropped", CONNECT, || {
        t.h.stats()
            .media_dropped(MediaKind::Video, MediaDrop::NotSharing)
            > 0
    })
    .await;
    assert!(t.h.stats().packets_in.get(PacketKind::Video) > 0);

    // A force-muted sender's audio is dropped at the forward point.
    t.h.set_muted("a", true);
    a.client.send_audio(10);
    t.wait_until("muted audio dropped", CONNECT, || {
        t.h.stats()
            .media_dropped(MediaKind::Audio, MediaDrop::Muted)
            > 0
    })
    .await;

    // Watching asks the sharer for a keyframe: a PLI, which is RTCP.
    t.h.set_sharing("a", true);
    t.h.watch("b", "a", true);
    t.wait_until("rtcp out", CONNECT, || {
        t.h.stats().packets_out.get(PacketKind::Rtcp) > 0
    })
    .await;

    t.h.leave("a");
    t.wait_until("a gone", CONNECT, || t.h.stats().sessions == 2)
        .await;
    assert_eq!(t.h.stats().rooms, 2);
    t.h.leave("b");
    t.wait_until("b gone", CONNECT, || t.h.stats().sessions == 1)
        .await;
    assert_eq!(t.h.stats().rooms, 1);
    let s = t.h.stats();
    assert_eq!(s.dropped_send_error.get(PacketKind::Audio), 0, "{s:?}");
}

/// Viewers who ask for keyframes all the time get the sharer at most one request per interval, and a viewer who
/// starts watching during the storm still gets one asked for within the interval.
#[tokio::test(flavor = "multi_thread")]
async fn keyframe_requests_are_rate_limited_per_sharer() {
    let interval = Duration::from_millis(500);
    let t = Ctx::new(SfuConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        keyframe_interval: interval,
        ..Default::default()
    });
    t.h.set_advertised(vec![t.h.local_addr()]);
    let a = t.join_video("r", "a").await;
    let mut viewers = vec![];
    for v in ["b", "c", "d", "e"] {
        viewers.push(t.join_video("r", v).await);
    }
    t.ready(&a, 8).await; // 4 audio + 4 video
    for v in &viewers {
        t.ready(v, 8).await;
    }
    t.h.set_sharing("a", true);
    let users = ["b", "c", "d", "e"];
    for v in users {
        t.h.watch(v, "a", true);
    }
    a.client.send_video(600, 1200); // 10 s at 60 frames a second
    for v in &viewers {
        t.wait_until("viewer got video", CONNECT, || {
            !v.client.received_video().is_empty()
        })
        .await;
    }
    let (before, stats_before) = (a.client.keyframe_requests(), t.h.keyframe_stats());

    // The viewers send a PLI each time wait_until polls (every 10 ms) while b gets 180 more frames: about 3 s,
    // paced by the video itself.
    let spam = || {
        for v in &viewers {
            v.client.request_keyframes();
        }
    };
    let frames = viewers[0].client.received_video().len() + 180;
    let start = Instant::now();
    t.wait_until("180 frames during the storm", CONNECT, || {
        spam();
        viewers[0].client.received_video().len() >= frames
    })
    .await;
    let storm = start.elapsed();
    let upstream = a.client.keyframe_requests() - before;
    let stats = t.h.keyframe_stats();
    // One at once, then one per interval: storm / 500 ms + 1, and one more for a request still on the wire.
    let bound = (storm.as_millis() / interval.as_millis()) as usize + 2;
    assert!(upstream >= 1, "no request reached the sharer");
    assert!(
        upstream <= bound,
        "{upstream} requests reached the sharer in {storm:?}, bound {bound}"
    );
    assert!(
        stats.suppressed - stats_before.suppressed >= 100,
        "few requests were merged: {stats:?} (before {stats_before:?})"
    );

    // A fresh viewer starts watching in the middle of a storm.
    let f = t.join_video("r", "f").await;
    t.ready(&f, 10).await;
    spam();
    let n = a.client.keyframe_requests();
    let watched = Instant::now();
    t.h.watch("f", "a", true);
    t.wait_until("the sharer asked for a keyframe for f", CONNECT, || {
        spam();
        a.client.keyframe_requests() > n
    })
    .await;
    let asked = watched.elapsed();
    // The interval plus slack for loopback round trips and a slow CI machine.
    assert!(
        asked <= interval + Duration::from_millis(400),
        "f's keyframe was asked for after {asked:?}"
    );
    t.wait_until("f got video", CONNECT, || {
        !f.client.received_video().is_empty()
    })
    .await;
}

fn ice_ufrag(sdp: &str) -> Option<&str> {
    sdp.lines()
        .find_map(|l| l.trim_end().strip_prefix("a=ice-ufrag:"))
}

/// A network change (the client's socket moves to a new address) followed by an ICE restart: the session, its
/// tracks and DTLS stay, and media flows both ways again on the new address.
#[tokio::test(flavor = "multi_thread")]
async fn ice_restart_brings_media_back_after_a_network_change() {
    let t = Ctx::loopback();
    let a = t.join("r", "a").await;
    let b = t.join("r", "b").await;
    t.ready(&a, 1).await;
    t.ready(&b, 1).await;
    let offers_before = b.offers().len();
    let connects = a.client.ice_connects();

    a.client.rebind().expect("rebind");
    t.h.restart_ice("a");
    t.wait_until("a offered new ice credentials", CONNECT, || {
        a.offers()
            .last()
            .is_some_and(|o| a.offers().len() > 1 && ice_ufrag(o) != ice_ufrag(&a.offers()[0]))
    })
    .await;
    // Not `is_connected`: it is still true from before the restart until a's driver starts it, and
    // b's audio sent before the SFU moves to a's new address is lost.
    t.wait_until("a connected again", CONNECT, || {
        a.client.ice_connects() > connects && a.client.is_connected()
    })
    .await;

    a.client.send_audio(50);
    b.client.send_audio(50);
    t.wait_until("b hears a", CONNECT, || {
        heard(&b.client.received(), &a.client) >= 45
    })
    .await;
    t.wait_until("a hears b", CONNECT, || {
        heard(&a.client.received(), &b.client) >= 45
    })
    .await;
    assert!(!a.closed() && !b.closed());
    // Same session: b was never offered a's track stopped and added again.
    assert_eq!(b.offers().len(), offers_before);
    assert_eq!(b.client.remote_tracks(), 1);
}

/// The same network change without a restart: the media is gone and the SFU ends the session (the old behaviour,
/// and the fallback when the client does not ask).
#[tokio::test(flavor = "multi_thread")]
async fn a_network_change_without_a_restart_ends_the_session() {
    let t = Ctx::loopback();
    let a = t.join("r", "a").await;
    t.wait_until("a connected", CONNECT, || a.client.is_connected())
        .await;
    a.client.rebind().expect("rebind");
    t.wait_until("a closed", ICE_TIMEOUT, || a.closed()).await;
}

/// A restart that never connects (the client is gone) ends the session after `ice_restart_timeout`, well before the
/// ~19 s of a plain ICE timeout.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_that_does_not_connect_ends_the_session() {
    let t = Ctx::new(SfuConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        ice_restart_timeout: Duration::from_secs(1),
        ..Default::default()
    });
    t.h.set_advertised(vec![t.h.local_addr()]);
    let a = t.join("r", "a").await;
    t.wait_until("a connected", CONNECT, || a.client.is_connected())
        .await;
    a.client.stop();
    t.h.restart_ice("a");
    let start = Instant::now();
    t.wait_until("a closed", Duration::from_secs(8), || a.closed())
        .await;
    assert!(start.elapsed() < Duration::from_secs(8));
}

/// The SFU makes one offer at a time: a restart asked for while an offer is outstanding goes in the next one.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_waits_for_the_outstanding_offer() {
    let t = Ctx::loopback();
    let a = t.join_silent("r", "a").await;
    let _b = t.join("r", "b").await;
    t.wait_until("a offered b's track", CONNECT, || a.offers().len() == 1)
        .await;
    t.h.restart_ice("a");

    let first = a.offers()[0].clone();
    let answer = a.client.accept_offer(&first).expect("answer");
    t.h.answer("a", answer);
    t.wait_until("the restart offer", CONNECT, || a.offers().len() == 2)
        .await;
    let restart = a.offers()[1].clone();
    assert_ne!(ice_ufrag(&restart), ice_ufrag(&first));
    assert!(ice_ufrag(&restart).is_some());
    // Answered, the session connects again.
    let answer = a.client.accept_offer(&restart).expect("answer");
    t.h.answer("a", answer);
    t.wait_until("a connected", CONNECT, || a.client.is_connected())
        .await;
    assert!(!a.closed());
}

/// Frames from `from` that `viewer` got at or after `since`, their gaps sorted, and the frames a second.
fn frames_since(viewer: &FakeClient, from: &FakeClient, since: Instant) -> (usize, Vec<Duration>) {
    let tag = from_tag(from);
    let at: Vec<Instant> = viewer
        .received_video_timed()
        .into_iter()
        .filter(|(t, p)| *t >= since && p.get(1..9) == Some(&tag[..]))
        .map(|(t, _)| t)
        .collect();
    let mut gaps: Vec<Duration> = at.windows(2).map(|w| w[1] - w[0]).collect();
    gaps.sort();
    (at.len(), gaps)
}

/// The 8-byte tag of `c`'s payloads (bytes 1..9 of each).
fn from_tag(c: &FakeClient) -> Vec<u8> {
    c.sent_timed()
        .first()
        .map(|(_, p)| p[1..9].to_vec())
        .or_else(|| c.received_video().first().map(|p| p[1..9].to_vec()))
        .expect("a sent packet")
}

/// Temporal layers per viewer (ADR 0016). A sharer sends 6 Mbps of L1T3; c's download takes 4 Mbps. Its loss makes
/// the SFU stop sending c the top layer, so c gets about half the frames, evenly, and its link stops dropping; b, on a
/// free link, keeps every frame. Without layers (before) the same link dropped about 390 datagrams a second and c got
/// about 5 frames a second, in bursts (the load test, `--squeeze-kbps`).
#[tokio::test(flavor = "multi_thread")]
async fn a_squeezed_viewer_gets_fewer_layers_and_the_others_every_frame() {
    let t = Ctx::loopback();
    let a = t.join_video("r", "a").await;
    let b = t.join_video("r", "b").await;
    let c = t.join_video("r", "c").await;
    for p in [&a, &b, &c] {
        t.ready(p, 4).await;
    }
    t.h.set_sharing("a", true);
    t.h.watch("b", "a", true);
    t.h.watch("c", "a", true);
    // 6 Mbps at 60 frames a second: 1.5 Mbps for layer 0, 1.5 for layer 1, 3 for layer 2.
    a.client.set_video_layers();
    c.client.set_download_kbps(4_000);
    a.client.send_audio(1);
    a.client.send_video(30 * 60, 6_000_000 / 8 / 60);
    // Settle: c loses packets until the SFU takes the top layer away. Then measure over the next 400 frames (about 8 s).
    let sent = || a.client.video_sent();
    t.wait_until("8 s of video", Duration::from_secs(30), || sent() >= 8 * 50)
        .await;
    let (since, from, dropped) = (Instant::now(), sent(), c.client.download_dropped());
    t.wait_until("400 more frames", Duration::from_secs(30), || {
        sent() >= from + 400
    })
    .await;
    let secs = since.elapsed().as_secs_f64();
    let frames = (sent() - from) as f64;
    let (b_frames, b_gaps) = frames_since(&b.client, &a.client, since);
    let (c_frames, c_gaps) = frames_since(&c.client, &a.client, since);
    let c_dropped = c.client.download_dropped() - dropped;
    let at = |g: &[Duration], q: usize| g.get(g.len() * q / 100).copied().unwrap_or_default();
    let (b_fps, c_fps) = (b_frames as f64 / secs, c_frames as f64 / secs);
    println!(
        "free viewer: {b_fps:.1} fps, gaps p95 {:?}; squeezed (4 Mbps) viewer: {c_fps:.1} fps, gaps p50 {:?} \
         p95 {:?} max {:?}, {c_dropped} datagrams dropped on its link",
        at(&b_gaps, 95),
        at(&c_gaps, 50),
        at(&c_gaps, 95),
        c_gaps.last(),
    );
    // The free viewer gets every frame sent (some of the last may still be on their way); the squeezed one a half or a
    // quarter of them.
    assert!(
        b_frames as f64 >= frames * 0.9,
        "the free viewer got {b_frames} of {frames} frames"
    );
    assert!(
        (frames * 0.2..=frames * 0.8).contains(&(c_frames as f64)),
        "the squeezed viewer got {c_frames} of {frames} frames"
    );
    // Evenly: layer 0 alone is a frame every 67 ms. Without layers the gaps' 95th percentile was about 750 ms.
    assert!(
        at(&c_gaps, 95) < Duration::from_millis(300),
        "the squeezed viewer's frames come in bursts: {c_gaps:?}"
    );
    // A step up to the top layer is tried now and then, and costs some loss until it is taken back.
    assert!(c_dropped <= 800, "the squeezed link dropped {c_dropped}");
}

/// Share sound packets in `viewer`'s that `from` sent.
fn share_heard(viewer: &Peer, from: &Peer) -> usize {
    let tag = from.client.tag();
    let got = viewer.client.received_share_sound();
    got.iter().filter(|p| p.payload[1..9] == tag[..]).count()
}

/// Waits until a voice packet `from` sends now has reached `to`: whatever was on its way between them before has arrived too.
async fn flushed(t: &Ctx, from: &Peer, to: &Peer) {
    let before = heard(&to.client.received(), &from.client);
    from.client.send_audio(5);
    t.wait_until("a voice packet after it", CONNECT, || {
        heard(&to.client.received(), &from.client) >= before + 3
    })
    .await;
}

/// Everyone gets the track, and only the people watching get what is on it. It is not part of anyone's voice.
#[tokio::test(flavor = "multi_thread")]
async fn share_sound_reaches_only_watchers() {
    let t = Ctx::loopback();
    let a = t.join_sound("r", "a").await;
    let b = t.join_sound("r", "b").await;
    let c = t.join_sound("r", "c").await;
    for p in [&a, &b, &c] {
        t.ready(p, 6).await; // two voices, two screens and their sound
    }
    t.h.watch("b", "a", true);
    // Not sharing, then a share without sound: nothing goes out.
    a.client.send_share_sound(10, 320);
    t.wait_until("sent 10", CONNECT, || a.client.share_sound_sent() == 10)
        .await;
    t.h.set_sharing("a", true);
    a.client.send_share_sound(10, 320);
    a.client.send_video(20, 1200);
    t.wait_until("b got video", CONNECT, || {
        b.client.received_video().len() >= 15
    })
    .await;
    t.wait_until("sent 20", CONNECT, || a.client.share_sound_sent() == 20)
        .await;
    assert!(b.client.received_share_sound().is_empty());

    t.h.set_share_sound("a", true);
    a.client.send_share_sound(50, 320);
    t.wait_until("b got sound", CONNECT, || share_heard(&b, &a) >= 45)
        .await;
    assert!(
        c.client.received_share_sound().is_empty(),
        "c does not watch"
    );
    assert!(a.client.received_share_sound().is_empty(), "a got its own");
    let voice = b.client.received();
    assert!(voice.is_empty(), "share sound on the voice track");

    // The share ends: so does its sound.
    t.h.set_sharing("a", false);
    t.h.set_share_sound("a", false);
    flushed(&t, &a, &b).await;
    let got = share_heard(&b, &a);
    a.client.send_share_sound(20, 320);
    t.wait_until("sent 90", CONNECT, || a.client.share_sound_sent() == 90)
        .await;
    flushed(&t, &a, &b).await;
    assert_eq!(share_heard(&b, &a), got);
}

/// A rejoin starts without a share, and a new share has its sound again.
#[tokio::test(flavor = "multi_thread")]
async fn share_sound_comes_back_after_a_rejoin() {
    let t = Ctx::loopback();
    let a = t.join_sound("r", "a").await;
    let b = t.join_sound("r", "b").await;
    t.ready(&a, 3).await;
    t.ready(&b, 3).await;
    t.h.watch("b", "a", true);
    let share = |on| {
        t.h.set_sharing("a", on);
        t.h.set_share_sound("a", on);
    };
    share(true);
    a.client.send_share_sound(30, 320);
    t.wait_until("b got sound", CONNECT, || share_heard(&b, &a) >= 25)
        .await;

    let a2 = t.join_sound("r", "a").await;
    t.wait_until("a closed", CONNECT, || a.closed()).await;
    t.wait_until("a2 connected", CONNECT, || a2.client.is_connected())
        .await;
    t.wait_until("b has a2's tracks", CONNECT, || {
        b.client.remote_tracks() == 6
    })
    .await;
    a2.client.send_share_sound(10, 320);
    t.wait_until("sent 10", CONNECT, || a2.client.share_sound_sent() == 10)
        .await;
    flushed(&t, &a2, &b).await;
    assert_eq!(
        share_heard(&b, &a2),
        0,
        "the old share's state carried over"
    );
    share(true);
    a2.client.send_share_sound(30, 320);
    t.wait_until("b got a2's sound", CONNECT, || share_heard(&b, &a2) >= 25)
        .await;
}

/// An older client (voice and screen) and an audio-only one talk, share and watch as before beside a client that shares
/// with sound, and are offered no second audio track of it.
#[tokio::test(flavor = "multi_thread")]
async fn older_clients_are_offered_no_share_sound() {
    use str0m::media::MediaKind;

    let t = Ctx::loopback();
    let voice = t.join("r", "voice").await;
    let a = t.join_sound("r", "a").await;
    let old = t.join_video("r", "old").await;
    t.ready(&a, 3).await; // two voices and old's screen
    t.ready(&voice, 2).await;
    t.ready(&old, 3).await;
    assert_eq!(voice.client.remote_tracks_of(MediaKind::Video), 0);
    assert_eq!(old.client.remote_tracks_of(MediaKind::Audio), 2);
    for sdp in voice.offers().iter().chain(&old.offers()) {
        assert!(
            !sdp.contains("-share"),
            "an older client knows no such id:\n{sdp}"
        );
    }
    t.h.set_sharing("a", true);
    t.h.set_share_sound("a", true);
    t.h.watch("old", "a", true);
    t.h.watch("voice", "a", true);
    a.client.send_audio(40);
    a.client.send_share_sound(40, 320);
    a.client.send_video(60, 1200);
    for p in [&voice, &old] {
        t.wait_until("heard a", CONNECT, || {
            heard(&p.client.received(), &a.client) >= 35
        })
        .await;
        let got = p.client.received();
        assert_eq!(heard(&got, &a.client), got.len(), "more than a's voice");
        assert!(p.client.received_share_sound().is_empty());
    }
    t.wait_until("old got video", CONNECT, || {
        old.client.received_video().len() >= 50
    })
    .await;
    // And the other way: a watches old's share.
    t.h.set_sharing("old", true);
    t.h.watch("a", "old", true);
    old.client.send_video(60, 1200);
    t.wait_until("a got video", CONNECT, || {
        a.client.received_video().len() >= 50
    })
    .await;
}

/// A participant with no microphone (its voice m-line is inactive) shares a screen with sound. The others are offered no
/// voice of it.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_without_a_voice_shares_with_sound() {
    use str0m::media::MediaKind;

    let t = Ctx::loopback();
    let tv = t
        .join_with("r", "tv", true, FakeClient::with_share_sound_and_no_voice())
        .await;
    let b = t.join_sound("r", "b").await;
    t.ready(&tv, 3).await;
    t.ready(&b, 2).await;
    assert_eq!(b.client.remote_tracks_of(MediaKind::Audio), 1);
    t.h.set_sharing("tv", true);
    t.h.set_share_sound("tv", true);
    t.h.watch("b", "tv", true);
    tv.client.send_share_sound(50, 320);
    tv.client.send_video(60, 1200);
    t.wait_until("b got both", CONNECT, || {
        b.client.received_share_sound().len() >= 45 && b.client.received_video().len() >= 50
    })
    .await;
    b.client.send_audio(30);
    t.wait_until("tv hears b", CONNECT, || {
        heard(&tv.client.received(), &b.client) >= 25
    })
    .await;
}

/// Otherwise a muted person could talk through their share.
#[tokio::test(flavor = "multi_thread")]
async fn force_mute_silences_share_sound() {
    let t = Ctx::loopback();
    let a = t.join_sound("r", "a").await;
    let b = t.join_sound("r", "b").await;
    t.ready(&a, 3).await;
    t.ready(&b, 3).await;
    t.h.set_sharing("a", true);
    t.h.set_share_sound("a", true);
    t.h.watch("b", "a", true);
    t.h.set_muted("a", true);
    a.client.send_share_sound(30, 320);
    a.client.send_video(60, 1200);
    t.wait_until("b got video", CONNECT, || {
        b.client.received_video().len() >= 50
    })
    .await;
    t.wait_until("sent 30", CONNECT, || a.client.share_sound_sent() == 30)
        .await;
    // The video went out beside it, so the sound would be there by now.
    assert!(b.client.received_share_sound().is_empty());
}

/// Sound sent past the share ceiling cuts the share, as video does.
#[tokio::test(flavor = "multi_thread")]
async fn share_sound_counts_toward_the_ceiling() {
    let t = Ctx::new(SfuConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        share_ceiling_bps: 200_000,
        share_ceiling_secs: 1,
        ..Default::default()
    });
    t.h.set_advertised(vec![t.h.local_addr()]);
    let a = t.join_sound("r", "a").await;
    let b = t.join_sound("r", "b").await;
    t.ready(&a, 3).await;
    t.ready(&b, 3).await;
    t.h.set_sharing("a", true);
    t.h.set_share_sound("a", true);
    t.h.watch("b", "a", true);
    a.client.send_share_sound(150, 1_000); // 400 kbit/s
    t.wait_until("a's share cut", CONNECT, || a.share_cuts() == 1)
        .await;
    flushed(&t, &a, &b).await;
    let (sent, got) = (
        a.client.share_sound_sent(),
        b.client.received_share_sound().len(),
    );
    assert!(got > 0, "b got nothing before the cut");
    t.wait_until("a sends on", CONNECT, || {
        a.client.share_sound_sent() >= sent + 20
    })
    .await;
    flushed(&t, &a, &b).await;
    assert_eq!(b.client.received_share_sound().len(), got);
}

/// Lip sync. A picture is 80 ms under way (capture, encoding) before it goes out, sound none. A browser shows the two by the
/// capture times in the SFU's sender reports, so those must agree with the sharer's. With the arrival times in their place
/// the picture would be placed 80 ms late.
#[tokio::test(flavor = "multi_thread")]
async fn picture_and_sound_keep_the_sharers_timing() {
    let t = Ctx::loopback();
    let a = t.join_sound("r", "a").await;
    let b = t.join_sound("r", "b").await;
    t.ready(&a, 3).await;
    t.ready(&b, 3).await;
    t.h.set_sharing("a", true);
    t.h.set_share_sound("a", true);
    t.h.watch("b", "a", true);
    a.client.set_video_delay(Duration::from_millis(80));
    // Both ends report about once a second: long enough for the sharer's first reports to reach the SFU and its next to
    // reach the viewer.
    a.client.send_video(480, 1_200);
    a.client.send_share_sound(400, 320);
    t.wait_until("b got both", Duration::from_secs(20), || {
        b.client.received_share_sound().len() >= 390 && b.client.received_video().len() >= 470
    })
    .await;
    // How far each frame's time at the viewer is from its capture, on one arbitrary zero for both tracks.
    let (now, wall) = (Instant::now(), std::time::SystemTime::now());
    let (video_at, sound_at) = a.client.captured();
    let off = |shown: &[vesper_sfu::testing::Shown], at: &[Instant]| {
        let last = &shown[shown.len() - 50..];
        let mut ms: Vec<f64> = last
            .iter()
            .map(|s| {
                let captured = wall - (now - at[s.seq]);
                let got = s.captured.expect("a sender report by now");
                match got.duration_since(captured) {
                    Ok(d) => d.as_secs_f64() * 1e3,
                    Err(e) => -e.duration().as_secs_f64() * 1e3,
                }
            })
            .collect();
        ms.sort_by(f64::total_cmp);
        ms[ms.len() / 2]
    };
    // The sharer's RTP times start near 0, as the desktop app's do. str0m reports RTP time 0 to a viewer before the first frame,
    // and a browser that believes that report plays the picture seconds late. Over 2^25 ticks away it does not.
    for s in [
        b.client.received_video_shown(),
        b.client.received_share_sound(),
    ]
    .concat()
    {
        assert!(
            s.rtp > 1 << 25 && s.rtp < u32::MAX - (1 << 25),
            "RTP time {} is near 0",
            s.rtp
        );
    }
    let video = off(&b.client.received_video_shown(), &video_at);
    let sound = off(&b.client.received_share_sound(), &sound_at);
    println!("picture {video:.1} ms, sound {sound:.1} ms from the capture");
    assert!(
        (video - sound).abs() < 15.0,
        "picture {video:.1} ms, sound {sound:.1} ms from the capture"
    );
}
