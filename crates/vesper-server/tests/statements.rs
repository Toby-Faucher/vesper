//! How many SQL statements the hot message routes run. Its own test binary with one test: the
//! counter is the process's global subscriber, so nothing else may query beside it.

mod common;

use std::fmt::Debug;
use std::sync::{Arc, Mutex};

use axum::http::Method;
use common::{TestServer, request, spawn_sfu};
use serde_json::json;
use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use vesper_protocol::Role;
use vesper_store::{NewMessage, now_ms};

/// The summary of every statement sqlx logged.
#[derive(Clone, Default)]
struct Statements(Arc<Mutex<Vec<String>>>);

impl<S: tracing::Subscriber> Layer<S> for Statements {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        struct Summary(String);
        impl Visit for Summary {
            fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
                if field.name() == "summary" {
                    self.0 = format!("{value:?}");
                }
            }
        }
        if event.metadata().target() == "sqlx::query" {
            let mut s = Summary(String::new());
            event.record(&mut s);
            // A connection the pool opens mid-request sets itself up first.
            if !s.0.starts_with("\"PRAGMA") {
                self.0.lock().unwrap().push(s.0);
            }
        }
    }
}

#[tokio::test]
async fn message_routes_run_few_statements() {
    let seen = Statements::default();
    tracing::subscriber::set_global_default(tracing_subscriber::registry().with(seen.clone()))
        .unwrap();
    let t = TestServer::unserved(|_| {}, spawn_sfu()).await;
    let alice = t.account("alice", Role::Member).await;
    let store = &t.state.store;
    let room = store.rooms().await.unwrap()[0].id;
    let new = NewMessage {
        room_id: room,
        author_id: &alice.user.user_id,
        body: "q",
        reply_to: None,
        mentions: &[],
        attachments: &[],
        now: now_ms(),
    };
    let poll = store
        .post_poll(new, &["a".into(), "b".into()])
        .await
        .unwrap();

    let m = poll.id;
    let (mut counts, mut wanted) = (Vec::new(), Vec::new());
    // Each count starts with 1 for the session and 2 for the room.
    for (path, body, want) in [
        // The message's room, and the marker.
        (
            format!("/api/rooms/{room}/read"),
            json!({ "last_read_id": m }),
            5,
        ),
        // The message's room, then the change and the message as it is after (10).
        (
            format!("/api/messages/{m}/reaction"),
            json!({ "emoji": "👍", "on": true }),
            14,
        ),
        (
            format!("/api/messages/{m}/vote"),
            json!({ "option": 0 }),
            14,
        ),
        (format!("/api/messages/{m}/pin"), json!({ "on": true }), 14),
    ] {
        seen.0.lock().unwrap().clear();
        let req = request(Method::PUT, &path, Some(&body), Some(&alice.cookie));
        let (status, _, v) = t.call(req).await;
        assert!(status.is_success(), "{path}: {status} {v}");
        let ran = seen.0.lock().unwrap().clone();
        // Shown when the test fails.
        println!("{path}: {ran:#?}");
        counts.push((path.clone(), ran.len()));
        wanted.push((path, want));
    }
    assert_eq!(counts, wanted);
}
