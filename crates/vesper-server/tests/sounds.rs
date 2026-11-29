//! The soundboard's REST routes (ADR 0018): add (transcoded here), list, rename, remove, serve, and who may do what.

mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use common::{ORIGIN, Session, TestServer, get, request, spawn_sfu};
use serde_json::{Value, json};
use vesper_protocol::compat::Wire;
use vesper_protocol::{Role, SOUND_MAX_BYTES, ServerMsg, Sound};
use vesper_server::hub::outbox_for;

/// A 16-bit mono wav of a 440 Hz tone.
fn wav(secs: f32, rate: u32) -> Vec<u8> {
    let data: Vec<u8> = (0..(secs * rate as f32) as usize)
        .flat_map(|n| {
            let s = 0.2 * (n as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin();
            ((s * 32767.0) as i16).to_le_bytes()
        })
        .collect();
    let mut b = b"RIFF".to_vec();
    b.extend((36 + data.len() as u32).to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(rate.to_le_bytes());
    b.extend((rate * 2).to_le_bytes());
    b.extend(2u16.to_le_bytes());
    b.extend(16u16.to_le_bytes());
    b.extend(b"data");
    b.extend((data.len() as u32).to_le_bytes());
    b.extend(data);
    b
}

fn upload(name: &str, bytes: Vec<u8>, s: &Session) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri(format!("/api/sounds?name={name}"))
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, &s.cookie)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(bytes))
        .unwrap()
}

async fn add(t: &TestServer, name: &str, bytes: Vec<u8>, s: &Session) -> (StatusCode, Value) {
    let (st, _, v) = t.call(upload(name, bytes, s)).await;
    (st, v)
}

#[tokio::test]
async fn a_member_adds_a_clip_and_everyone_can_fetch_it() {
    let t = TestServer::unserved(|_| {}, spawn_sfu()).await;
    let alice = t.account("alice", Role::Member).await;
    let bob = t.account("bob", Role::Member).await;
    // Two sockets of bob's: a 3.0 app and a 2.x app.
    let (v3, mut v3_in) = outbox_for(Wire::negotiate(Some("3"), Some("soundboard")).unwrap());
    let (v2, mut v2_in) = outbox_for(Wire::negotiate(None, None).unwrap());
    t.state.hub.add(bob.user.clone(), 1, v3);
    t.state.hub.add(bob.user.clone(), 2, v2);

    let (st, v) = add(&t, "sad%20trombone", wav(1.2, 44_100), &alice).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let sound: Sound = serde_json::from_value(v).unwrap();
    assert_eq!(sound.name, "sad trombone");
    assert_eq!(sound.added_by, alice.user.user_id);
    assert!(
        (1_190..=1_210).contains(&sound.duration_ms),
        "{}",
        sound.duration_ms
    );

    let frame = v3_in.queue.try_recv().unwrap();
    let ServerMsg::SoundsChanged { sounds } = serde_json::from_str(&frame).unwrap() else {
        panic!("not sounds_changed")
    };
    assert_eq!(sounds, std::slice::from_ref(&sound));
    assert!(
        v2_in.queue.try_recv().is_err(),
        "a 2.x app got sounds_changed"
    );

    let (st, _, list) = t.call(get("/api/sounds", &bob)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list["sounds"][0]["id"], sound.id);
    assert_eq!(list["can_add"], true);
    assert_eq!(list["can_manage"], false);
    assert_eq!(list["max_bytes"], SOUND_MAX_BYTES);

    let url = format!("/api/sounds/{}/audio?v={}", sound.id, sound.version);
    let res = tower::ServiceExt::oneshot(vesper_server::router(t.state.clone()), get(&url, &bob))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let h = res.headers();
    assert_eq!(h[header::CONTENT_TYPE], "audio/ogg");
    assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert!(
        h[header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("immutable")
    );
    let body = http_body_util::BodyExt::collect(res.into_body())
        .await
        .unwrap()
        .to_bytes();
    let clip = vesper_clip::ogg::read(&body).expect("an Ogg Opus file");
    assert_eq!(clip.channels, 1);
    assert_eq!(clip.samples, 1_200 * 48);
    assert!(body.len() < 20_000, "{} bytes", body.len());

    // Signed out: nothing.
    let (st, _, _) = t.call(request(Method::GET, &url, None, None)).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn bad_uploads_are_refused_with_a_reason() {
    let t = TestServer::unserved(|_| {}, spawn_sfu()).await;
    let alice = t.account("alice", Role::Member).await;
    let (st, v) = add(&t, "long", wav(6.0, 8_000), &alice).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(
        v["message"].as_str().unwrap().contains("at most 5 s"),
        "{v}"
    );
    let (st, v) = add(&t, "junk", b"<html>not audio</html>".to_vec(), &alice).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(
        v["message"].as_str().unwrap().contains("not an audio file"),
        "{v}"
    );
    let (st, _) = add(&t, "big", vec![0; SOUND_MAX_BYTES as usize + 1], &alice).await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
    let (st, _) = add(&t, "%20%20", wav(0.5, 8_000), &alice).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = add(&t, &"a".repeat(33), wav(0.5, 8_000), &alice).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = add(&t, "ok", wav(0.5, 8_000), &alice).await;
    assert_eq!(st, StatusCode::OK);
    let (st, v) = add(&t, "OK", wav(0.5, 8_000), &alice).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    // From another origin: refused before anything is read.
    let mut req = upload("x", wav(0.5, 8_000), &alice);
    req.headers_mut()
        .insert(header::ORIGIN, "https://evil.example".parse().unwrap());
    let (st, _, _) = t.call(req).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn moderators_rename_and_remove_members_do_not() {
    let t = TestServer::unserved(|_| {}, spawn_sfu()).await;
    let alice = t.account("alice", Role::Member).await;
    let mo = t.account("mo", Role::Moderator).await;
    let (_, v) = add(&t, "bruh", wav(0.5, 8_000), &alice).await;
    let id = v["id"].as_i64().unwrap();
    let path = format!("/api/sounds/{id}");
    let rename = |s: &Session, name: &str| {
        request(
            Method::PATCH,
            &path,
            Some(&json!({ "name": name })),
            Some(&s.cookie),
        )
    };
    let (st, _, _) = t.call(rename(&alice, "mine")).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _, _) = t
        .call(request(Method::DELETE, &path, None, Some(&alice.cookie)))
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, _, v) = t.call(rename(&mo, "  ba  dum tss ")).await;
    assert_eq!(
        (st, v["name"].as_str()),
        (StatusCode::OK, Some("ba dum tss"))
    );
    let (st, _, list) = t.call(get("/api/sounds", &mo)).await;
    assert_eq!((st, &list["can_manage"]), (StatusCode::OK, &json!(true)));
    let (st, _, _) = t
        .call(request(Method::DELETE, &path, None, Some(&mo.cookie)))
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _, _) = t
        .call(request(Method::DELETE, &path, None, Some(&mo.cookie)))
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = t.call(get(&format!("{path}/audio"), &alice)).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_server_can_keep_adding_to_moderators() {
    let t = TestServer::unserved(|c| c.sounds_add = Role::Moderator, spawn_sfu()).await;
    let alice = t.account("alice", Role::Member).await;
    let mo = t.account("mo", Role::Moderator).await;
    let (st, v) = add(&t, "bruh", wav(0.5, 8_000), &alice).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{v}");
    let (_, _, list) = t.call(get("/api/sounds", &alice)).await;
    assert_eq!(list["can_add"], false);
    let (st, _) = add(&t, "bruh", wav(0.5, 8_000), &mo).await;
    assert_eq!(st, StatusCode::OK);
}
