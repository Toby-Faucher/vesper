//! Polls over HTTP and on sockets: making one, voting, changing and taking back a vote, what is refused, and that an
//! app without the feature (a 2.x app) reads the poll as text and gets no vote.

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{ORIGIN, Session, TestServer, get, request};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as WsMsg;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

const WAIT: Duration = Duration::from_secs(10);
const V3: &str = "3";

async fn general(t: &TestServer) -> i64 {
    let rooms = t.state.store.rooms().await.unwrap();
    rooms.iter().find(|r| r.name == "general").unwrap().id
}

/// A request as a 3.x app sends it (with `Vesper-Protocol`).
async fn call3(
    t: &TestServer,
    method: Method,
    path: &str,
    body: Option<Value>,
    s: &Session,
) -> (StatusCode, Value) {
    let mut req = request(method, path, body.as_ref(), Some(&s.cookie));
    req.headers_mut()
        .insert("vesper-protocol", V3.parse().unwrap());
    let (st, _, v) = t.call(req).await;
    (st, v)
}

async fn new_poll(
    t: &TestServer,
    room: i64,
    q: &str,
    opts: &[&str],
    s: &Session,
) -> (StatusCode, Value) {
    call3(
        t,
        Method::POST,
        &format!("/api/rooms/{room}/messages"),
        Some(json!({ "body": "", "poll": { "question": q, "options": opts } })),
        s,
    )
    .await
}

async fn vote(t: &TestServer, msg: i64, option: Option<u8>, s: &Session) -> (StatusCode, Value) {
    call3(
        t,
        Method::PUT,
        &format!("/api/messages/{msg}/vote"),
        Some(json!({ "option": option })),
        s,
    )
    .await
}

async fn say(t: &TestServer, room: i64, body: &str, s: &Session) {
    let (st, v) = call3(
        t,
        Method::POST,
        &format!("/api/rooms/{room}/messages"),
        Some(json!({ "body": body })),
        s,
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{v}");
}

/// Voter counts per option.
fn counts(poll: &Value) -> Vec<usize> {
    poll["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["voters"].as_array().unwrap().len())
        .collect()
}

#[tokio::test]
async fn make_vote_change_and_take_back() {
    let t = TestServer::new().await;
    let alice = t.member("alice").await;
    let bob = t.member("bob").await;
    let room = general(&t).await;
    let (st, m) = new_poll(
        &t,
        room,
        " Which game tonight? ",
        &["The co-op one", "Racing", "Something new"],
        &alice,
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{m}");
    assert_eq!(m["body"], "Which game tonight?");
    assert_eq!(m["poll"]["question"], "Which game tonight?");
    assert_eq!(counts(&m["poll"]), [0, 0, 0]);
    let id = m["id"].as_i64().unwrap();

    let (st, v) = vote(&t, id, Some(0), &alice).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    vote(&t, id, Some(0), &bob).await;
    assert_eq!(
        counts(&vote(&t, id, Some(1), &bob).await.1["poll"]),
        [1, 1, 0]
    );
    // One vote each: voting again for the same option changes nothing.
    assert_eq!(
        counts(&vote(&t, id, Some(1), &bob).await.1["poll"]),
        [1, 1, 0]
    );
    let (_, v) = vote(&t, id, None, &alice).await;
    assert_eq!(counts(&v["poll"]), [0, 1, 0]);
    assert_eq!(
        v["poll"]["options"][1]["voters"][0],
        bob.user.user_id.as_str()
    );

    // History carries the poll for a 3.x app.
    let (_, page) = call3(
        &t,
        Method::GET,
        &format!("/api/rooms/{room}/messages"),
        None,
        &bob,
    )
    .await;
    assert_eq!(counts(&page["messages"][0]["poll"]), [0, 1, 0]);
}

#[tokio::test]
async fn bad_polls_votes_and_edits_are_refused() {
    let t = TestServer::new().await;
    let alice = t.member("alice").await;
    let room = general(&t).await;
    for (q, opts) in [
        ("", &["a", "b"][..]),
        ("q", &["a"][..]),
        ("q", &["a", "b", "c", "d", "e", "f", "g"][..]),
        ("q", &["a", "A"][..]),
        ("two\nlines", &["a", "b"][..]),
    ] {
        let (st, v) = new_poll(&t, room, q, opts, &alice).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{q:?} {opts:?}: {v}");
    }
    let (_, m) = new_poll(&t, room, "q", &["a", "b"], &alice).await;
    let id = m["id"].as_i64().unwrap();
    assert_eq!(vote(&t, id, Some(2), &alice).await.0, StatusCode::NOT_FOUND);
    let (st, _) = call3(
        &t,
        Method::PATCH,
        &format!("/api/messages/{id}"),
        Some(json!({ "body": "changed" })),
        &alice,
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "a poll is not edited");

    // A plain message is not a poll.
    let (_, plain) = call3(
        &t,
        Method::POST,
        &format!("/api/rooms/{room}/messages"),
        Some(json!({ "body": "hi" })),
        &alice,
    )
    .await;
    assert!(plain.get("poll").is_none(), "{plain}");
    let plain = plain["id"].as_i64().unwrap();
    assert_eq!(
        vote(&t, plain, Some(0), &alice).await.0,
        StatusCode::NOT_FOUND
    );

    // Deleted: the poll goes with the text, and votes are refused.
    vote(&t, id, Some(0), &alice).await;
    let (st, _) = call3(
        &t,
        Method::DELETE,
        &format!("/api/messages/{id}"),
        None,
        &alice,
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert_eq!(vote(&t, id, Some(0), &alice).await.0, StatusCode::NOT_FOUND);
    let gone = t.state.store.message(id).await.unwrap();
    assert!(gone.deleted && gone.poll.is_none());
}

#[tokio::test]
async fn a_poll_in_a_room_you_cannot_see_is_not_found() {
    let t = TestServer::new().await;
    let owner = t.owner().await;
    let bob = t.member("bob").await;
    let (_, r) = call3(
        &t,
        Method::POST,
        "/api/rooms",
        Some(json!({ "name": "staff" })),
        &owner,
    )
    .await;
    let staff = r["id"].as_i64().unwrap();
    call3(
        &t,
        Method::PATCH,
        &format!("/api/rooms/{staff}"),
        Some(json!({ "restricted": true })),
        &owner,
    )
    .await;
    let (st, m) = new_poll(&t, staff, "q", &["a", "b"], &owner).await;
    assert_eq!(st, StatusCode::CREATED, "{m}");
    let id = m["id"].as_i64().unwrap();
    assert_eq!(vote(&t, id, Some(0), &bob).await.0, StatusCode::NOT_FOUND);
}

/// A socket that keeps each raw text frame, as a 2.x app would get it.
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
        assert_eq!(r.next().await["type"], "hello");
        r
    }

    async fn next(&mut self) -> Value {
        tokio::time::timeout(WAIT, self.frames.recv())
            .await
            .expect("a frame in time")
            .expect("socket open")
    }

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

/// N-1: a 2.x app (no protocol in the URL) beside a 3.0 app. Each vote is a `message_updated` with the stamp of the HTTP
/// answer, so an older copy of the message never replaces it. A socket without `polls` reads the poll as text, with no
/// votes, and chat still works both ways.
#[tokio::test]
async fn a_2x_app_in_the_same_room_reads_a_poll_as_text_and_still_works() {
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

    // A 3.x socket that did not ask for polls reads them as the 2.x app does.
    let mut bare = Raw::open(&t, &alice, "/ws?protocol=3&features=custom_emoji").await;

    let (_, m) = new_poll(&t, room, "Which game tonight?", &["Co-op", "Racing"], &bob).await;
    let id = m["id"].as_i64().unwrap();
    let (_, first) = vote(&t, id, Some(0), &bob).await;
    let (_, second) = vote(&t, id, Some(1), &bob).await;
    let stamps = [&m, &first, &second].map(|v| v["updated_at"].as_i64().unwrap());
    assert!(stamps[0] < stamps[1] && stamps[1] < stamps[2], "{stamps:?}");
    say(&t, room, "done", &bob).await;

    let got = new.until_said("done").await;
    let poll_new = got
        .iter()
        .find(|v| v["type"] == "message_new" && v["message"]["id"] == id)
        .unwrap();
    assert_eq!(
        poll_new["message"]["poll"]["question"],
        "Which game tonight?"
    );
    let updates: Vec<_> = got
        .iter()
        .filter(|v| v["type"] == "message_updated")
        .map(|v| &v["message"])
        .collect();
    assert_eq!(updates, [&first, &second], "{got:?}");
    assert_eq!(counts(&second["poll"]), [0, 1]);
    assert!(got.iter().all(|v| v["type"] != "poll_updated"), "{got:?}");

    // Without `polls`: the same two messages and stamps, the poll as text, nothing marked edited.
    let got = bare.until_said("done").await;
    let updates: Vec<_> = got
        .iter()
        .filter(|v| v["type"] == "message_updated")
        .map(|v| &v["message"])
        .collect();
    assert_eq!(updates.len(), 2, "{got:?}");
    for (v, stamp) in updates.iter().zip(&stamps[1..]) {
        assert_eq!(v["updated_at"], *stamp);
        assert_eq!(v["edited_at"], Value::Null);
        assert_eq!(v["body"], "Poll: Which game tonight?\n- Co-op\n- Racing");
        assert!(v.get("poll").is_none(), "{v}");
    }

    // The old app: the same conversation, with the poll as text and no votes.
    say(&t, room, "from the old app too?", &alice).await;
    let got = old.until_said("from the old app too?").await;
    for v in &got {
        let ty = v["type"].as_str().unwrap();
        assert!(
            vesper_protocol::compat::v2::SERVER_TYPES.contains(&ty),
            "{ty} is not a protocol 2 message"
        );
        assert!(v["message"].get("poll").is_none(), "{v}");
    }
    let poll_old = got
        .iter()
        .find(|v| v["type"] == "message_new" && v["message"]["id"] == id)
        .unwrap();
    assert_eq!(
        poll_old["message"]["body"],
        "Poll: Which game tonight?\n- Co-op\n- Racing"
    );
    assert!(got.iter().any(|v| v["message"]["body"] == "done"));
    // Its history (no Vesper-Protocol header) reads the same.
    let (_, _, page) = t
        .call(get(&format!("/api/rooms/{room}/messages"), &alice))
        .await;
    let msgs = page["messages"].as_array().unwrap();
    let p = msgs.iter().find(|m| m["id"] == id).unwrap();
    assert!(p.get("poll").is_none());
    assert!(p["body"].as_str().unwrap().starts_with("Poll: "));
    for v in got {
        serde_json::from_value::<vesper_protocol::ServerMsg>(v).unwrap();
    }
}
