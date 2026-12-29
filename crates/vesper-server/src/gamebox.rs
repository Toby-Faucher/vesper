//! `/ws/game`: the socket of the machine a game runs on (ADR 0026). It signs in with a token of its own that is good for
//! this route only, and it speaks [`FromGame`] and [`ToGame`]: it gets no chat, no users and no rooms, and it is in a call
//! only while that call has its game.

use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use tokio::sync::mpsc;
use tokio::time::Instant;
use vesper_protocol::compat::Wire;
use vesper_protocol::{ErrorCode, FromGame, MAX_MSG_BYTES, ServerMsg, ShareInfo, ToGame};

use crate::hub::outbox_for;
use crate::limits::Kind;
use crate::tvbox::allowed;
use crate::voice::{MAX_SHARE_FPS, MAX_SHARE_KBPS};
use crate::ws::WsState;

/// Orders waiting for the machine. There are few: a machine this far behind is gone.
const QUEUE: usize = 16;
/// The most a write to it may take.
const TAKES: Duration = Duration::from_secs(5);

pub async fn upgrade(ws: WebSocketUpgrade, State(st): State<WsState>, h: HeaderMap) -> Response {
    let Some(want) = &st.app.cfg.game_token_sha256 else {
        return (StatusCode::NOT_FOUND, "this server has no games").into_response();
    };
    if !allowed(&h, want) {
        tracing::warn!("a socket for the game with no token or a wrong one");
        return (StatusCode::UNAUTHORIZED, "not the game").into_response();
    }
    let limits = &st.app.limits;
    if limits.check(Kind::GameBox, "", limits.now()).is_err() {
        return (StatusCode::TOO_MANY_REQUESTS, "too many connections").into_response();
    }
    ws.max_message_size(MAX_MSG_BYTES)
        .max_frame_size(MAX_MSG_BYTES)
        .on_upgrade(move |socket| handle(socket, st))
}

/// What a message of the call means to the machine. Everything else a client would get is dropped here.
fn for_game(m: ServerMsg) -> Option<ToGame> {
    match m {
        ServerMsg::Joined { answer, .. } => Some(ToGame::Answer { sdp: answer }),
        ServerMsg::Watchers { count } => Some(ToGame::Watchers { count }),
        _ => None,
    }
}

/// Why a stream over the limits of a share is not shown.
fn too_much() -> String {
    let mbit = MAX_SHARE_KBPS / 1000;
    format!(
        "The game's stream is over the limit of {MAX_SHARE_FPS} fps and {mbit} Mbit/s. Lower it, then bring the game in again."
    )
}

async fn handle(mut socket: WebSocket, st: WsState) {
    let voice = &st.app.voice;
    let (orders, mut waiting) = mpsc::channel(QUEUE);
    let mut orders = Some(orders);
    // The call writes to it as to a client without features.
    let (tx, mut inbox) = outbox_for(Wire::negotiate(None, None).expect("protocol 2 is served"));
    let mut me: Option<u64> = None;
    let mut ping = tokio::time::interval(st.ping_interval);
    let mut last_seen = Instant::now();
    loop {
        let out = tokio::select! {
            // None: a newer socket of the machine took over.
            o = waiting.recv() => match o {
                Some(o) => o,
                None => break,
            },
            Some(frame) = inbox.queue.recv() => {
                let Some(id) = me else { continue };
                match serde_json::from_str::<ServerMsg>(&frame) {
                    // A moderator or the rate ceiling ended its share: that takes the game out.
                    Ok(ServerMsg::ShareStopped) => {
                        voice.gamebox_leave(id);
                        continue;
                    }
                    Ok(ServerMsg::Error { code, .. }) => {
                        voice.gamebox_failed(id, code, "The game sent too much and was stopped.");
                        continue;
                    }
                    Ok(m) => match for_game(m) {
                        Some(o) => o,
                        None => continue,
                    },
                    Err(_) => continue,
                }
            }
            _ = inbox.close.changed() => break,
            m = socket.recv() => {
                let Some(Ok(m)) = m else { break };
                last_seen = Instant::now();
                let text = match m {
                    Message::Text(t) => t,
                    Message::Close(_) => break,
                    _ => continue,
                };
                let limits = &st.app.limits;
                if limits.check(Kind::GameBox, "", limits.now()).is_err() {
                    tracing::warn!("the game's machine says too much: disconnected");
                    break;
                }
                match (serde_json::from_str::<FromGame>(&text), me) {
                    (Ok(FromGame::Ready), None) => {
                        let orders = orders.take().expect("taken once, with `me`");
                        me = Some(voice.gamebox_ready(orders).0);
                        tracing::info!("the game's machine is connected");
                    }
                    (Ok(FromGame::Join { offer }), Some(id)) => {
                        if let Err(e) = voice.gamebox_join(id, offer, tx.clone()).await {
                            tracing::warn!("the game could not join: {e:?}");
                            voice.gamebox_failed(id, e, "The game could not join the call.");
                        }
                    }
                    (Ok(FromGame::Share { fps, bitrate_kbps }), Some(id)) => {
                        let info = ShareInfo { fps, bitrate_kbps, sound: true };
                        if let Err(e) = voice.gamebox_share(id, info) {
                            tracing::warn!("the game could not be shown: {e:?}");
                            let why = match e {
                                ErrorCode::ShareCap => "There is no room for the game: too much is shared in this call.".into(),
                                ErrorCode::BadMessage => too_much(),
                                _ => "The game could not be shown.".to_string(),
                            };
                            voice.gamebox_failed(id, e, &why);
                        }
                    }
                    (bad, _) => {
                        tracing::warn!("unexpected message from the game's machine: {:?}", bad.err());
                        break;
                    }
                }
                continue;
            }
            _ = tokio::time::sleep_until(last_seen + st.ping_interval * 2) => break,
            _ = ping.tick() => {
                if socket.send(Message::Ping(Default::default())).await.is_err() {
                    break;
                }
                continue;
            }
        };
        // Its place in the call goes with the game.
        if let (ToGame::Close, Some(id)) = (&out, me) {
            voice.gamebox_out(id);
        }
        let text = serde_json::to_string(&out).expect("ToGame serialises");
        let sent = tokio::time::timeout(TAKES, socket.send(Message::text(text))).await;
        if !matches!(sent, Ok(Ok(()))) {
            break;
        }
    }
    if let Some(id) = me {
        voice.gamebox_gone(id);
        tracing::info!("the game's machine disconnected");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The machine reads nothing of the call but its own answer and audience.
    #[test]
    fn the_calls_people_do_not_reach_it() {
        let watchers = ServerMsg::Watchers { count: 2 };
        assert_eq!(for_game(watchers), Some(ToGame::Watchers { count: 2 }));
        let left = ServerMsg::PeerLeft {
            user_id: "b".into(),
        };
        assert_eq!(for_game(left), None);
        assert_eq!(for_game(ServerMsg::Offer { sdp: "v=0".into() }), None);
    }
}
