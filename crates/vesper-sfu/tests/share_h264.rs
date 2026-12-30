//! Shares in H.264 (`SfuConfig::share_h264`), end to end over loopback UDP: who gets them, who does not, and what a sender
//! who means harm can do.

use std::sync::Arc;
use std::time::Duration;

use vesper_sfu::testing::{FakeClient, MediaKind, next_step};
use vesper_sfu::{JoinOk, MediaDrop, Sfu, SfuConfig, SfuEvent, SfuHandle};

const WAIT: Duration = Duration::from_secs(10);
/// How H.264 frames of the fake client start: a start code, then a keyframe's header or another frame's.
const KEY: [u8; 5] = [0, 0, 0, 1, 0x65];
const DELTA: [u8; 5] = [0, 0, 0, 1, 0x41];

fn sfu(share_h264: bool) -> SfuHandle {
    let h = Sfu::spawn(SfuConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        share_h264,
        ..Default::default()
    })
    .expect("sfu spawns");
    h.set_advertised(vec![h.local_addr()]);
    h
}

async fn until_in(wait: Duration, what: &str, mut ok: impl FnMut() -> bool) {
    let done = async {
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
    tokio::time::timeout(wait, done).await.unwrap_or_else(late);
}

async fn until(what: &str, ok: impl FnMut() -> bool) {
    until_in(WAIT, what, ok).await;
}

/// `user` is in the call, and answers every later offer.
async fn join(h: &SfuHandle, user: &str, client: std::io::Result<FakeClient>) -> Arc<FakeClient> {
    let client = client.unwrap();
    let offer = client.offer().to_string();
    let joined = h.join("r".into(), user.into(), offer).await.expect("join");
    let JoinOk {
        answer_sdp,
        mut events,
    } = joined;
    client.accept_answer(&answer_sdp).expect("answer");
    let client = Arc::new(client);
    let (c, h, user) = (client.clone(), h.clone(), user.to_string());
    tokio::spawn(async move {
        while let Some(ev) = events.recv().await {
            if let SfuEvent::Offer(sdp) = ev {
                h.answer(&user, c.accept_offer(&sdp).expect("offer"));
            }
        }
    });
    client
}

/// Everyone has the screens of the `others`.
async fn screens(clients: &[&FakeClient], others: usize) {
    until("the tracks", || {
        clients
            .iter()
            .all(|c| c.is_connected() && c.remote_tracks_of(MediaKind::Video) == others)
    })
    .await;
}

fn is_h264(frame: &[u8]) -> bool {
    frame.starts_with(&KEY) || frame.starts_with(&DELTA)
}

fn count(c: &FakeClient, h264: bool) -> usize {
    let got = c.received_video();
    got.iter().filter(|f| is_h264(f) == h264).count()
}

/// The video codecs of an SDP's last video m-line in order, repeats (RTX) left out.
fn codecs(sdp: &str) -> Vec<&str> {
    let video = sdp.split("\nm=").filter(|m| m.starts_with("video"));
    let video = video.last().expect("video");
    let maps = video.lines().filter_map(|l| l.strip_prefix("a=rtpmap:"));
    maps.filter_map(|l| l.split([' ', '/']).nth(1))
        .filter(|c| ["VP8", "H264"].contains(c))
        .collect()
}

/// A sharer sends the first codec of the answer unless told otherwise, and a viewer's order is the offer's.
#[tokio::test(flavor = "multi_thread")]
async fn vp8_stays_first_and_h264_is_there_only_where_shares_may_be() {
    for (on, want) in [(false, &["VP8"][..]), (true, &["VP8", "H264"])] {
        let h = sfu(on);
        let a = FakeClient::with_h264().unwrap();
        let mut a_ok = h
            .join("r".into(), "a".into(), a.offer().into())
            .await
            .unwrap();
        a.accept_answer(&a_ok.answer_sdp).unwrap();
        assert_eq!(codecs(&a_ok.answer_sdp), want);
        // An app that offers VP8 alone is answered with VP8 alone.
        let b = FakeClient::with_share_sound().unwrap();
        let b_ok = h
            .join("r".into(), "b".into(), b.offer().into())
            .await
            .unwrap();
        b.accept_answer(&b_ok.answer_sdp).unwrap();
        assert_eq!(codecs(&b_ok.answer_sdp), ["VP8"]);
        let offer = tokio::time::timeout(WAIT, a_ok.events.recv()).await;
        let Ok(Some(SfuEvent::Offer(sdp))) = offer else {
            panic!("no offer");
        };
        assert_eq!(codecs(&sdp), want);
        assert!(!sdp.contains("m=application") && !sdp.contains("playout-delay"));
    }
}

/// Nobody has to ask for VP8: a client that has both sends it, and it gets through as before.
#[tokio::test(flavor = "multi_thread")]
async fn a_share_is_vp8_until_the_sharer_changes_it() {
    let h = sfu(true);
    let a = join(&h, "a", FakeClient::with_h264()).await;
    let b = join(&h, "b", FakeClient::with_h264()).await;
    screens(&[&a, &b], 1).await;
    h.set_sharing("a", true);
    h.watch("b", "a", true);
    // Here and below: the first frames can be at the relay before the share and the watch are.
    a.send_video(20, 3000);
    until("the picture", || {
        a.video_sent() == 20 && count(&b, false) >= 15
    })
    .await;
    assert_eq!(count(&b, true), 0);

    // Both ways in the middle of the share, on the same track.
    a.use_h264(true);
    a.send_video(20, 3000);
    until("H.264", || a.video_sent() == 40 && count(&b, true) >= 15).await;
    let before = count(&b, false);
    a.use_h264(false);
    a.send_video(20, 3000);
    until("VP8 again", || count(&b, false) >= before + 15).await;
    assert_eq!(b.remote_tracks_of(MediaKind::Video), 1, "no new track");
}

/// A viewer whose app has no H.264 gets none of it: not a picture it cannot show. The others get all of it, and it gets
/// the picture again as soon as that is VP8.
#[tokio::test(flavor = "multi_thread")]
async fn a_viewer_without_h264_is_not_sent_it() {
    let h = sfu(true);
    let a = join(&h, "a", FakeClient::with_h264()).await;
    let both = join(&h, "b", FakeClient::with_h264()).await;
    let vp8 = join(&h, "c", FakeClient::with_share_sound()).await;
    screens(&[&a, &both, &vp8], 2).await;
    h.set_sharing("a", true);
    h.watch("b", "a", true);
    h.watch("c", "a", true);
    a.use_h264(true);
    a.send_video(30, 3000);
    until("H.264 for one", || {
        a.video_sent() == 30 && count(&both, true) >= 25
    })
    .await;
    let dropped = || h.stats().media_dropped(MediaKind::Video, MediaDrop::Codec);
    until("the other's drops", || dropped() >= 25).await;
    a.use_h264(false);
    a.send_video(30, 3000);
    until("VP8 for both", || {
        count(&vp8, false) >= 25 && count(&both, false) >= 25
    })
    .await;
    assert_eq!(count(&vp8, true), 0);
    assert!(dropped() <= 30, "VP8 is dropped for nobody");
}

/// Someone who comes in the middle of an H.264 share asks the sharer for a keyframe and gets the picture.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_viewer_gets_h264() {
    let h = sfu(true);
    let a = join(&h, "a", FakeClient::with_h264()).await;
    let b = join(&h, "b", FakeClient::with_h264()).await;
    screens(&[&a, &b], 1).await;
    h.set_sharing("a", true);
    h.watch("b", "a", true);
    a.use_h264(true);
    a.send_video(600, 3000);
    until("the picture", || count(&b, true) >= 20).await;
    let asked = a.keyframe_requests();
    let late = join(&h, "c", FakeClient::with_h264()).await;
    screens(&[&late], 2).await;
    h.watch("c", "a", true);
    until("the late one's picture", || count(&late, true) >= 20).await;
    assert!(a.keyframe_requests() > asked, "asked for no keyframe");
}

/// The layers of an H.264 share are in its dependency descriptor as VP8's are, so the relay thins it for a viewer on a slow
/// link, and the others get every frame. How evenly the slow one's come is the same code for both codecs, and
/// `a_squeezed_viewer_gets_fewer_layers_and_the_others_every_frame` looks at that.
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_viewer_gets_fewer_layers_of_h264() {
    let h = sfu(true);
    let a = join(&h, "a", FakeClient::with_h264()).await;
    let b = join(&h, "b", FakeClient::with_h264()).await;
    let slow = join(&h, "c", FakeClient::with_h264()).await;
    screens(&[&a, &b, &slow], 2).await;
    h.set_sharing("a", true);
    h.watch("b", "a", true);
    h.watch("c", "a", true);
    a.use_h264(true);
    a.set_video_layers();
    // The layers' structure is on the first frame alone here (a browser repeats it on each keyframe), so that frame must not
    // come before the share: the relay would stop it. The watches are behind the share, and ask for a keyframe.
    until("the share", || a.keyframe_requests() > 0).await;
    // 6 Mbps of three layers on a link that takes 4.
    slow.set_download_kbps(4_000);
    a.send_video(30 * 60, 6_000_000 / 8 / 60);
    let thinned = || h.stats().media_dropped(MediaKind::Video, MediaDrop::Layer);
    let long = Duration::from_secs(30);
    until_in(long, "the relay to thin it", || thinned() >= 100).await;
    let (all, part) = (count(&b, true), count(&slow, true));
    until_in(long, "both to go on", || {
        count(&b, true) >= all + 100 && count(&slow, true) >= part + 20
    })
    .await;
    // Nothing is thinned for the free link: what is missing there was still on its way.
    let (sent, got) = (a.video_sent() as usize, count(&b, true));
    assert!(got + 40 >= sent, "the free viewer got {got} of {sent}");
    assert!(
        count(&slow, true) + 100 <= got,
        "the slow viewer got as many"
    );
}

/// H.264 stops at the socket from someone who does not share, and from everyone while the setting is off.
#[tokio::test(flavor = "multi_thread")]
async fn h264_needs_a_share() {
    let h = sfu(true);
    let a = join(&h, "a", FakeClient::with_h264()).await;
    let b = join(&h, "b", FakeClient::with_h264()).await;
    screens(&[&a, &b], 1).await;
    h.watch("b", "a", true);
    a.use_h264(true);
    a.send_video(10, 20_000);
    let dropped = || {
        h.stats()
            .media_dropped(MediaKind::Video, MediaDrop::NotSharing)
    };
    // More drops than frames: packets, before str0m puts them together.
    until("the drops", || dropped() >= 100).await;
    until("all sent", || a.video_sent() == 10).await;
    assert_eq!(b.received_video().len(), 0);
}

/// A fragment of one H.264 NAL unit (RFC 6184, FU-A): the first, the last, or one between.
fn fragment(first: bool, last: bool, fill: u8) -> Vec<u8> {
    let mut p = vec![0x7C, u8::from(first) << 7 | u8::from(last) << 6 | 5];
    p.resize(1000, fill);
    p
}

/// str0m kept the fragments of a NAL unit that never ends, in frame after frame, without a limit, and put them all into the
/// next one that did (`vendor/str0m/PATCHED.txt`). A frame after many of those is that frame alone.
#[tokio::test(flavor = "multi_thread")]
async fn an_h264_frame_that_never_ends_is_not_kept() {
    let h = sfu(true);
    let a = join(&h, "a", FakeClient::with_h264()).await;
    let b = join(&h, "b", FakeClient::with_h264()).await;
    screens(&[&a, &b], 1).await;
    h.set_sharing("a", true);
    h.watch("b", "a", true);
    until("a keyframe request", || a.keyframe_requests() > 0).await;
    for _ in 0..200 {
        a.send_h264_frame(&[fragment(true, false, 0xAA), fragment(false, false, 0xAA)]);
        next_step().await;
    }
    // A unit in one piece, then more fragments without a first one: not kept either.
    for _ in 0..200 {
        a.send_h264_frame(&[vec![0x41; 20], fragment(false, false, 0xBB)]);
        next_step().await;
    }
    a.send_h264_frame(&[fragment(true, false, 0xCC), fragment(false, true, 0xCC)]);
    let whole = || b.received_video().into_iter().find(|f| f.contains(&0xCC));
    until("the frame that ends", || whole().is_some()).await;
    let mut want = KEY.to_vec();
    want.resize(5 + 2 * 998, 0xCC);
    assert_eq!(whole().unwrap(), want);
}

/// Many NAL units in one packet (RFC 6184, STAP-A).
fn packed(units: &[&[u8]]) -> Vec<u8> {
    let mut p = vec![0x78];
    for u in units {
        p.extend((u.len() as u16).to_be_bytes());
        p.extend(*u);
    }
    p
}

/// Each unit of a frame goes out as a packet of its own, so 366 of a byte in one packet would be 366 to each viewer. Such a frame
/// stops, also with the start codes hidden inside a unit, and also from a game. A picture in slices goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_frame_of_hundreds_of_pieces_goes_nowhere() {
    for game in [false, true] {
        let h = Sfu::spawn(SfuConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            share_h264: !game,
            game,
            ..Default::default()
        })
        .unwrap();
        h.set_advertised(vec![h.local_addr()]);
        let a = if game {
            let a = FakeClient::game().unwrap();
            let offer = a.offer().to_string();
            let ok = h.join_game("r".into(), "a".into(), offer).await.unwrap();
            a.accept_answer(&ok.answer_sdp).unwrap();
            Arc::new(a)
        } else {
            join(&h, "a", FakeClient::with_h264()).await
        };
        let b = join(&h, "b", FakeClient::with_h264()).await;
        screens(&[&b], 1).await;
        until("the sharer", || a.is_connected()).await;
        h.set_sharing("a", true);
        h.watch("b", "a", true);
        until("a keyframe request", || a.keyframe_requests() > 0).await;

        let tiny = packed(&[&[0x41][..]; 366]);
        let hidden = [&[0x41, 9][..], &[0, 0, 1, 0x41].repeat(270)].concat();
        // The viewers do not see what is missing, so the relay asks for a keyframe itself: one lost frame is one more request
        // after the watch's.
        let asked = a.keyframe_requests();
        a.send_h264_frame(std::slice::from_ref(&tiny));
        until("a keyframe request", || a.keyframe_requests() > asked).await;
        for _ in 0..20 {
            a.send_h264_frame(std::slice::from_ref(&tiny));
            next_step().await;
            a.send_h264_frame(std::slice::from_ref(&hidden));
            next_step().await;
        }
        let dropped = || h.stats().media_dropped(MediaKind::Video, MediaDrop::Pieces);
        until("the drops", || dropped() == 41).await;

        // What a hardware encoder makes: parameter sets, then slices, small ones packed and big ones in fragments.
        let slice = [0x65, 0x99, 0x99];
        let small = packed(&[&[0x67, 1, 2], &[0x68, 3], &slice, &slice, &slice, &slice]);
        a.send_h264_frame(&[small]);
        until("the slices", || b.received_video().len() == 1).await;
        a.send_h264_frame(&[
            fragment(true, false, 0xCC),
            fragment(false, true, 0xCC),
            fragment(true, false, 0xCC),
            fragment(false, true, 0xCC),
        ]);
        until("the big slices", || b.received_video().len() == 2).await;
        assert_eq!(b.received_video()[1].len(), 2 * (5 + 2 * 998));
        assert_eq!(dropped(), 41, "game: {game}");
    }
}
