//! A join by a user who already has sessions ends every one of them, not only the first in the list.

use std::time::Duration;

use tokio::sync::mpsc::UnboundedReceiver;
use vesper_sfu::testing::FakeClient;
use vesper_sfu::{Sfu, SfuConfig, SfuEvent};

/// Generous: CI machines can be slow.
const WAIT: Duration = Duration::from_secs(10);

/// True if the session reports `Closed` within `WAIT`.
async fn closes(events: &mut UnboundedReceiver<SfuEvent>) -> bool {
    tokio::time::timeout(WAIT, async {
        while let Some(ev) = events.recv().await {
            if ev == SfuEvent::Closed {
                return true;
            }
        }
        false
    })
    .await
    .unwrap_or(false)
}

#[tokio::test(flavor = "multi_thread")]
async fn three_joins_leave_one_live_session() {
    let h = Sfu::spawn(SfuConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        ..Default::default()
    })
    .expect("sfu spawns");
    h.set_advertised(vec![h.local_addr()]);

    let (a, b, c) = (
        FakeClient::new().unwrap(),
        FakeClient::new().unwrap(),
        FakeClient::new().unwrap(),
    );
    let mut first = h
        .join("r".into(), "u".into(), a.offer().to_string())
        .await
        .expect("first join")
        .events;
    // Two re-joins back to back, so both usually land in one command drain while the first
    // session, already ended by the second join, is still in the SFU's list.
    let (second, third) = tokio::join!(
        h.join("r".into(), "u".into(), b.offer().to_string()),
        h.join("r".into(), "u".into(), c.offer().to_string()),
    );
    let (mut second, mut third) = (second.expect("second").events, third.expect("third").events);

    assert!(closes(&mut first).await, "the first session did not end");
    // The joins race, so either may be the newest: one of them must end.
    let live = tokio::time::timeout(WAIT, async {
        tokio::select! {
            true = closes(&mut second) => &mut third,
            true = closes(&mut third) => &mut second,
            else => panic!("neither re-join ended the other: two live sessions"),
        }
    })
    .await
    .expect("neither re-join ended the other: two live sessions");
    // The other is the one live session, so a leave ends it.
    h.leave("u");
    assert!(closes(live).await, "leave did not end the newest session");
}
