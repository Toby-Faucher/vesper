//! Custom emoji over HTTP and on sockets: who may add and delete, what pictures are refused, the
//! cap, reactions with `:name:`, and that an app without the feature (a 2.x app) never sees them.

mod common;

use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use common::{ORIGIN, Session, TestServer, get, post, request, spawn_sfu};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as WsMsg;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use vesper_protocol::{EMOJI_MAX, EmojiAdders, Role};

const WAIT: Duration = Duration::from_secs(10);

/// A png of `w` x `h` with `extra` as its image data.
fn png(w: u32, h: u32, extra: &[u8]) -> Vec<u8> {
    let mut ihdr = [0u8; 13];
    ihdr[..4].copy_from_slice(&w.to_be_bytes());
    ihdr[4..8].copy_from_slice(&h.to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = 6;
    let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, data) in [(&b"IHDR"[..], &ihdr[..]), (b"IDAT", extra), (b"IEND", b"")] {
        b.extend((data.len() as u32).to_be_bytes());
        b.extend(kind);
        b.extend(data);
        b.extend([0; 4]);
    }
    b
}

fn put_req(name: &str, bytes: Vec<u8>, s: &Session) -> Request<Body> {
    Request::builder()
        .method(Method::PUT)
        .uri(format!("/api/emoji/{name}"))
        .header(header::ORIGIN, ORIGIN)
        .header(header::COOKIE, &s.cookie)
        .header(header::CONTENT_TYPE, "image/png")
        .body(Body::from(bytes))
        .unwrap()
}

async fn add(t: &TestServer, name: &str, bytes: Vec<u8>, s: &Session) -> (StatusCode, Value) {
    let (st, _, v) = t.call(put_req(name, bytes, s)).await;
    (st, v)
}

async fn delete(t: &TestServer, name: &str, s: &Session) -> StatusCode {
    let req = request(
        Method::DELETE,
        &format!("/api/emoji/{name}"),
        None,
        Some(&s.cookie),
    );
    t.call(req).await.0
}

async fn names(t: &TestServer, s: &Session) -> Vec<String> {
    let (st, _, v) = t.call(get("/api/emoji", s)).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    v["emoji"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap().to_string())
        .collect()
}

async fn general(t: &TestServer) -> i64 {
    let rooms = t.state.store.rooms().await.unwrap();
    rooms.iter().find(|r| r.name == "general").unwrap().id
}

async fn say(t: &TestServer, room: i64, body: &str, s: &Session) -> i64 {
    let (st, _, v) = t
        .call(post(
            &format!("/api/rooms/{room}/messages"),
            json!({ "body": body, "reply_to": null, "attachments": [] }),
            s,
        ))
        .await;
    assert_eq!(st, StatusCode::CREATED, "{v}");
    v["id"].as_i64().unwrap()
}

async fn react(
    t: &TestServer,
    msg: i64,
    emoji: &str,
    on: bool,
    s: &Session,
) -> (StatusCode, Value) {
    // As a 3.x app sends it.
    let mut req = request(
        Method::PUT,
        &format!("/api/messages/{msg}/reaction"),
        Some(&json!({ "emoji": emoji, "on": on })),
        Some(&s.cookie),
    );
    req.headers_mut()
        .insert("vesper-protocol", "3".parse().unwrap());
    let (st, _, v) = t.call(req).await;
    (st, v)
}

fn reactions(v: &Value) -> Vec<String> {
    v["reactions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["emoji"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn a_member_adds_and_everyone_sees_and_uses_it() {
    let t = TestServer::new().await;
    let alice = t.member("alice").await;
    let bob = t.member("bob").await;
    let (st, v) = add(&t, "sambruh", png(128, 128, b"one"), &alice).await;
    assert_eq!(st, StatusCode::CREATED, "{v}");
    assert_eq!(v["added_by"], alice.user.user_id.as_str());
    let ver = v["version"].as_str().unwrap().to_string();

    let (st, _, list) = t.call(get("/api/emoji", &bob)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list["adders"], "members");
    assert_eq!(list["max"], EMOJI_MAX);
    assert_eq!(names(&t, &bob).await, ["sambruh"]);

    // Served like a profile picture.
    let (st, h, _) = t
        .call(get(&format!("/api/emoji/sambruh?v={ver}"), &bob))
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(h[header::CONTENT_TYPE], "image/png");
    assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(
        h[header::CONTENT_SECURITY_POLICY],
        "default-src 'none'; sandbox"
    );
    assert!(
        h[header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("immutable")
    );

    // A taken name is a conflict.
    let (st, _) = add(&t, "sambruh", png(64, 64, b"two"), &bob).await;
    assert_eq!(st, StatusCode::CONFLICT);
    // Not signed in: nothing.
    let anon = request(Method::GET, "/api/emoji", None, None);
    assert_eq!(t.call(anon).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn bad_names_and_pictures_are_refused() {
    let t = TestServer::new().await;
    let alice = t.member("alice").await;
    for name in ["A", "x", "sam-bruh", "Sam", &"z".repeat(33)] {
        let (st, v) = add(&t, name, png(64, 64, b"x"), &alice).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{name}: {v}");
    }
    let mut apng = png(64, 64, b"x");
    apng.splice(33..33, *b"\0\0\0\x08acTL\0\0\0\x02\0\0\0\0\0\0\0\0");
    for (bytes, why) in [
        (png(129, 128, b"x"), "too wide"),
        (png(256, 256, b"x"), "an avatar's size"),
        (apng, "APNG"),
        (b"GIF89a\0\0\0\0".to_vec(), "gif"),
        (b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec(), "svg"),
    ] {
        let (st, v) = add(&t, "nope", bytes, &alice).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{why}: {v}");
    }
    let (st, _) = add(&t, "big", png(64, 64, &vec![0; 300 * 1024]), &alice).await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(names(&t, &alice).await.is_empty());
}

#[tokio::test]
async fn the_owner_of_an_emoji_or_a_moderator_deletes_it() {
    let t = TestServer::new().await;
    let alice = t.member("alice").await;
    let bob = t.member("bob").await;
    let modo = t.account("modo", Role::Moderator).await;
    add(&t, "one", png(64, 64, b"1"), &alice).await;
    add(&t, "two", png(64, 64, b"2"), &alice).await;
    assert_eq!(delete(&t, "one", &bob).await, StatusCode::FORBIDDEN);
    assert_eq!(delete(&t, "one", &alice).await, StatusCode::NO_CONTENT);
    assert_eq!(delete(&t, "two", &modo).await, StatusCode::NO_CONTENT);
    assert_eq!(delete(&t, "two", &modo).await, StatusCode::NOT_FOUND);
    assert!(names(&t, &bob).await.is_empty());
    let (st, _, _) = t.call(get("/api/emoji/one", &bob)).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn with_moderators_only_a_member_cannot_add() {
    let t = TestServer::with(|c| c.emoji_adders = EmojiAdders::Moderators, spawn_sfu()).await;
    let alice = t.member("alice").await;
    let modo = t.account("modo", Role::Moderator).await;
    let (st, _) = add(&t, "nope", png(64, 64, b"x"), &alice).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, v) = add(&t, "ok", png(64, 64, b"x"), &modo).await;
    assert_eq!(st, StatusCode::CREATED, "{v}");
    let (_, _, list) = t.call(get("/api/emoji", &alice)).await;
    assert_eq!(list["adders"], "moderators");
}

#[tokio::test]
async fn the_server_holds_at_most_200() {
    let t = TestServer::new().await;
    let owner = t.owner().await;
    // Straight into the store: the upload limit would stop 200 requests in a row.
    for i in 0..EMOJI_MAX {
        t.state
            .store
            .add_emoji(&vesper_store::NewEmoji {
                name: &format!("e{i:03}"),
                mime: "image/png",
                data: b"x",
                version: "v",
                added_by: &owner.user.user_id,
                now: 1,
            })
            .await
            .unwrap();
    }
    let (st, v) = add(&t, "onemore", png(64, 64, b"x"), &owner).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
}

#[tokio::test]
async fn reactions_take_a_known_name_and_keep_it_after_a_delete() {
    let t = TestServer::new().await;
    let alice = t.member("alice").await;
    let room = general(&t).await;
    let msg = say(&t, room, "count me in :sambruh:", &alice).await;
    let (st, _) = react(&t, msg, ":sambruh:", true, &alice).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "no such emoji yet");
    for bad in ["sambruh", ":Sam:", ":a:"] {
        assert_eq!(
            react(&t, msg, bad, true, &alice).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    add(&t, "sambruh", png(64, 64, b"x"), &alice).await;
    let (st, v) = react(&t, msg, ":sambruh:", true, &alice).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(reactions(&v), [":sambruh:"]);
    // Deleted: the reaction stays (clients show the name), and can still be taken off.
    delete(&t, "sambruh", &alice).await;
    let mut req = get(&format!("/api/rooms/{room}/messages"), &alice);
    req.headers_mut()
        .insert("vesper-protocol", "3".parse().unwrap());
    let (_, _, page) = t.call(req).await;
    assert_eq!(reactions(&page["messages"][0]), [":sambruh:"]);
    let (st, v) = react(&t, msg, ":sambruh:", false, &alice).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert!(reactions(&v).is_empty());
}

/// REST answers in the shape the request's `Vesper-Protocol` reads: a 2.x app sends none.
#[tokio::test]
async fn a_rest_request_without_the_protocol_gets_no_emoji_reactions() {
    let t = TestServer::new().await;
    let alice = t.member("alice").await;
    let room = general(&t).await;
    let msg = say(&t, room, "hi", &alice).await;
    add(&t, "sambruh", png(64, 64, b"x"), &alice).await;
    react(&t, msg, "👍", true, &alice).await;
    react(&t, msg, ":sambruh:", true, &alice).await;
    let url = format!("/api/rooms/{room}/messages");
    let (_, _, old) = t.call(get(&url, &alice)).await;
    assert_eq!(reactions(&old["messages"][0]), ["👍"]);
    let mut req = get(&url, &alice);
    req.headers_mut()
        .insert("vesper-protocol", "3".parse().unwrap());
    let (_, _, new) = t.call(req).await;
    assert_eq!(reactions(&new["messages"][0]), ["👍", ":sambruh:"]);
}

/// A socket that keeps each raw text frame, so the test sees what a 2.x app would parse.
struct Raw {
    frames: mpsc::UnboundedReceiver<Value>,
}

impl Raw {
    async fn open(t: &TestServer, s: &Session, path: &str) -> Raw {
        let mut req = format!("ws://{}{path}", t.addr)
            .into_client_request()
            .unwrap();
        req.headers_mut()
            .insert("cookie", s.cookie.parse().unwrap());
        req.headers_mut().insert("origin", ORIGIN.parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        let (mut sink, mut stream) = ws.split();
        let (tx, frames) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(Ok(m)) = stream.next().await {
                if let WsMsg::Text(t) = m {
                    let _ = tx.send(serde_json::from_str::<Value>(&t).unwrap());
                }
            }
            let _ = sink.close().await;
        });
        let mut r = Raw { frames };
        let hello = r.next().await;
        assert_eq!(hello["type"], "hello");
        r
    }

    async fn next(&mut self) -> Value {
        tokio::time::timeout(WAIT, self.frames.recv())
            .await
            .expect("a frame in time")
            .expect("socket open")
    }

    /// Frames up to and including the first new message with `body`.
    async fn until_said(&mut self, body: &str) -> Vec<Value> {
        let mut seen = Vec::new();
        loop {
            let v = self.next().await;
            let done = v["type"] == "message_new" && v["message"]["body"] == body;
            seen.push(v);
            if done {
                return seen;
            }
        }
    }
}

/// N-1: a 2.x app (no protocol in the URL) beside a 3.0 app. The 3.0 app gets the emoji list and
/// `:name:` reactions; the 2.x app gets neither, only messages it knows, and chat still works.
#[tokio::test]
async fn a_2x_app_in_the_same_room_gets_no_emoji_and_still_works() {
    let t = TestServer::new().await;
    let alice = t.member("alice").await;
    let bob = t.member("bob").await;
    let room = general(&t).await;
    let mut old = Raw::open(&t, &alice, "/ws").await;
    let mut new = Raw::open(
        &t,
        &bob,
        "/ws?protocol=3&features=custom_emoji,polls,soundboard",
    )
    .await;

    let msg = say(&t, room, "count me in :sambruh:", &bob).await;
    add(&t, "sambruh", png(64, 64, b"x"), &bob).await;
    react(&t, msg, ":sambruh:", true, &bob).await;
    react(&t, msg, "👍", true, &bob).await;
    say(&t, room, "done", &bob).await;

    let got_new = new.until_said("done").await;
    assert!(
        got_new
            .iter()
            .any(|v| v["type"] == "emoji_changed" && v["emoji"][0]["name"] == "sambruh"),
        "{got_new:?}"
    );
    let last_new = got_new
        .iter()
        .rfind(|v| v["type"] == "message_updated")
        .unwrap();
    assert_eq!(reactions(&last_new["message"]), [":sambruh:", "👍"]);

    // The old app hears the same conversation, minus the emoji.
    say(&t, room, "from the old app too?", &alice).await;
    let got_old = old.until_said("from the old app too?").await;
    for v in &got_old {
        let ty = v["type"].as_str().unwrap();
        assert!(
            vesper_protocol::compat::v2::SERVER_TYPES.contains(&ty),
            "{ty} is not a protocol 2 message"
        );
    }
    assert!(
        got_old
            .iter()
            .any(|v| v["type"] == "message_new" && v["message"]["body"] == "count me in :sambruh:")
    );
    let updates: Vec<_> = got_old
        .iter()
        .filter(|v| v["type"] == "message_updated")
        .collect();
    assert!(!updates.is_empty());
    for u in &updates {
        assert!(
            reactions(&u["message"]).iter().all(|r| !r.starts_with(':')),
            "{u}"
        );
    }
    assert_eq!(reactions(&updates.last().unwrap()["message"]), ["👍"]);
    // Both parse the frames they got as messages they know.
    for v in got_old {
        serde_json::from_value::<vesper_protocol::ServerMsg>(v).unwrap();
    }
}
