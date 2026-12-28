//! Every open WebSocket, with its user, so the REST routes can push events and close sockets.
//!
//! Each socket has a bounded queue. Sends never wait: a send to a full queue closes that socket
//! instead (the client reconnects and gets a fresh `Hello`). The close signal does not go
//! through the queue, so it also reaches a socket whose writer is stuck on a client that stopped
//! reading.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::ws::Utf8Bytes;
use tokio::sync::{mpsc, watch};
use vesper_protocol::compat::Wire;
use vesper_protocol::{Feature, RoomInfo, ServerMsg, UserInfo};

use crate::api_rooms::{can_see, listed};

/// Messages one socket may have waiting to be written.
pub const QUEUE: usize = 256;

/// One message as JSON text, ready to write. Cloning it does not copy the text, so a broadcast encodes once and every
/// socket's queue shares that one copy.
pub type Frame = Utf8Bytes;

fn encode(msg: &ServerMsg) -> Frame {
    serde_json::to_string(msg)
        .expect("ServerMsg serialises")
        .into()
}

/// One message for many sockets: adapted to each [`Wire`] and encoded once per wire, not once per socket. A server
/// has a few wires at most (protocol and features), so the list stays short.
pub struct Broadcast {
    msg: ServerMsg,
    frames: Vec<(Wire, Option<Frame>)>,
}

impl Broadcast {
    pub fn new(msg: ServerMsg) -> Broadcast {
        Broadcast {
            msg,
            frames: Vec::new(),
        }
    }

    /// The message as `wire` reads it, or `None` if `wire` drops it.
    fn frame(&mut self, wire: Wire) -> Option<Frame> {
        if let Some((_, f)) = self.frames.iter().find(|(w, _)| *w == wire) {
            return f.clone();
        }
        let f = wire.adapt(self.msg.clone()).map(|m| encode(&m));
        self.frames.push((wire, f.clone()));
        f
    }
}
/// Close code for a socket whose queue filled up (1013, "try again later").
pub const CLOSE_TOO_SLOW: u16 = 1013;

/// The sending side of one socket. Cheap to clone; every clone feeds the same socket. It knows the socket's
/// [`Wire`], so every message is adapted to what the socket reads, or dropped, before it is queued (ADR 0017).
#[derive(Clone, Debug)]
pub struct Outbox {
    queue: mpsc::Sender<Frame>,
    close: Arc<watch::Sender<Option<u16>>>,
    wire: Wire,
}

/// The socket task's side of an [`Outbox`].
pub struct Inbox {
    pub queue: mpsc::Receiver<Frame>,
    /// Becomes `Some(code)` once the socket must close.
    pub close: watch::Receiver<Option<u16>>,
}

#[cfg(test)]
impl Inbox {
    /// The next queued message, decoded.
    pub(crate) fn try_next(&mut self) -> Result<ServerMsg, mpsc::error::TryRecvError> {
        self.queue
            .try_recv()
            .map(|f| serde_json::from_str(&f).expect("a queued frame is a ServerMsg"))
    }
}

/// An outbox for a socket that speaks the current protocol with every feature.
pub fn outbox() -> (Outbox, Inbox) {
    outbox_for(Wire::current())
}

pub fn outbox_for(wire: Wire) -> (Outbox, Inbox) {
    let (queue, queue_rx) = mpsc::channel(QUEUE);
    let (close, close_rx) = watch::channel(None);
    (
        Outbox {
            queue,
            close: Arc::new(close),
            wire,
        },
        Inbox {
            queue: queue_rx,
            close: close_rx,
        },
    )
}

impl Outbox {
    /// The app on this socket has `f`.
    pub fn has(&self, f: Feature) -> bool {
        self.wire.has(f)
    }

    /// Queue `msg` as this socket reads it, or close the socket if its queue is full. A message the socket must not
    /// get (a feature it does not have) is dropped.
    pub fn send(&self, msg: ServerMsg) {
        if let Some(msg) = self.wire.adapt(msg) {
            self.queue_frame(encode(&msg));
        }
    }

    /// [`Outbox::send`] for one of many sockets: the encoding is shared with the others of the same wire.
    pub fn send_broadcast(&self, b: &mut Broadcast) {
        if let Some(f) = b.frame(self.wire) {
            self.queue_frame(f);
        }
    }

    fn queue_frame(&self, f: Frame) {
        if let Err(mpsc::error::TrySendError::Full(_)) = self.queue.try_send(f) {
            self.close(CLOSE_TOO_SLOW);
        }
    }

    pub fn wire(&self) -> Wire {
        self.wire
    }

    /// Both feed the same socket.
    pub fn same(&self, other: &Outbox) -> bool {
        self.queue.same_channel(&other.queue)
    }

    /// Close the socket with `code`. The first code wins.
    pub fn close(&self, code: u16) {
        self.close.send_if_modified(|c| {
            let first = c.is_none();
            if first {
                *c = Some(code);
            }
            first
        });
    }
}

pub type ConnId = u64;

struct Conn {
    user: UserInfo,
    session_id: i64,
    tx: Outbox,
}

/// The open sockets, plus a gate that a test can hold to pause sockets before [`Hub::add`].
#[derive(Clone, Default)]
pub struct Hub(Arc<Mutex<Inner>>, Arc<tokio::sync::RwLock<()>>);

#[derive(Default)]
struct Inner {
    next: ConnId,
    conns: HashMap<ConnId, Conn>,
}

impl Hub {
    /// A poisoned hub is not served from: the caller's task panics, `/health` says 503 and an
    /// operator restart recovers (docs/deploy.md).
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|_| {
            tracing::error!("hub lock poisoned by an earlier panic; restart the server");
            panic!("hub lock poisoned")
        })
    }

    /// True once a task panicked while it held the hub lock. `/health` reports it.
    pub fn poisoned(&self) -> bool {
        self.0.is_poisoned()
    }

    /// Test seam: poison the hub lock, as a panic in a socket task would.
    #[doc(hidden)]
    pub fn poison_for_test(&self) {
        let hub = self.clone();
        let _ = std::thread::spawn(move || {
            let _g = hub.0.lock();
            panic!("poison_for_test");
        })
        .join();
    }

    /// Test seam: while the guard lives, upgraded sockets wait in [`Hub::wait_gate`], which is
    /// the gap between the upgrade's session check and `add`.
    #[doc(hidden)]
    pub async fn hold_adds(&self) -> tokio::sync::OwnedRwLockWriteGuard<()> {
        self.1.clone().write_owned().await
    }

    /// Returns at once unless a test holds [`Hub::hold_adds`].
    pub async fn wait_gate(&self) {
        drop(self.1.read().await);
    }

    pub fn add(&self, user: UserInfo, session_id: i64, tx: Outbox) -> ConnId {
        let mut h = self.lock();
        h.next += 1;
        let id = h.next;
        h.conns.insert(
            id,
            Conn {
                user,
                session_id,
                tx,
            },
        );
        id
    }

    pub fn remove(&self, id: ConnId) {
        self.lock().conns.remove(&id);
    }

    /// True while `user_id` has a socket open (a Vesper tab), so a push would only repeat it.
    pub fn online(&self, user_id: &str) -> bool {
        self.lock()
            .conns
            .values()
            .any(|c| c.user.user_id == user_id)
    }

    pub fn send_user(&self, user_id: &str, msg: ServerMsg) {
        let mut b = Broadcast::new(msg);
        for c in self.lock().conns.values() {
            if c.user.user_id == user_id {
                c.tx.send_broadcast(&mut b);
            }
        }
    }

    pub fn broadcast(&self, msg: ServerMsg) {
        let mut b = Broadcast::new(msg);
        for c in self.lock().conns.values() {
            c.tx.send_broadcast(&mut b);
        }
    }

    /// Only to sockets whose user can see `room`.
    pub fn broadcast_room(&self, room: &RoomInfo, msg: ServerMsg) {
        self.broadcast_room_except(room, msg, &[]);
    }

    /// [`Hub::broadcast_room`], but not to the sockets `skip` feeds.
    pub fn broadcast_room_except(&self, room: &RoomInfo, msg: ServerMsg, skip: &[&Outbox]) {
        let mut b = Broadcast::new(msg);
        for c in self.lock().conns.values() {
            if can_see(&c.user, room) && !skip.iter().any(|s| s.same(&c.tx)) {
                c.tx.send_broadcast(&mut b);
            }
        }
    }

    /// `RoomsChanged` to every socket, each with only the rooms in its user's list.
    pub fn rooms_changed(&self, rooms: &[RoomInfo]) {
        for c in self.lock().conns.values() {
            let rooms = rooms.iter().filter(|r| listed(&c.user, r)).cloned();
            c.tx.send(ServerMsg::RoomsChanged {
                rooms: rooms.collect(),
            });
        }
    }

    pub fn close_session(&self, session_id: i64, code: u16) {
        for c in self.lock().conns.values() {
            if c.session_id == session_id {
                c.tx.close(code);
            }
        }
    }

    pub fn close_user(&self, user_id: &str, code: u16) {
        self.close_user_except(user_id, None, code);
    }

    /// Like [`Hub::close_user`], but sockets of session `keep` stay open (password change).
    pub fn close_user_except(&self, user_id: &str, keep: Option<i64>, code: u16) {
        for c in self.lock().conns.values() {
            if c.user.user_id == user_id && Some(c.session_id) != keep {
                c.tx.close(code);
            }
        }
    }

    /// A role, ban or profile change: later room filtering uses the new role, and everyone
    /// gets `UserUpdated`.
    pub fn update_user(&self, user: UserInfo) {
        let mut h = self.lock();
        for c in h.conns.values_mut() {
            if c.user.user_id == user.user_id {
                c.user = user.clone();
            }
        }
        let mut b = Broadcast::new(ServerMsg::UserUpdated { user });
        for c in h.conns.values() {
            c.tx.send_broadcast(&mut b);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::assert_matches;
    use vesper_protocol::Role;

    fn user(id: char, role: Role) -> UserInfo {
        UserInfo {
            user_id: id.to_string().repeat(32),
            username: "u".into(),
            display_name: "u".into(),
            accent: String::new(),
            role,
            banned: false,
            bio: String::new(),
            avatar: None,
            ui_accent: None,
        }
    }

    #[test]
    fn full_queue_closes_only_that_socket() {
        let hub = Hub::default();
        let (slow, mut slow_rx) = outbox();
        let (fast, mut fast_rx) = outbox();
        hub.add(user('a', Role::Member), 1, slow);
        hub.add(user('b', Role::Member), 2, fast);
        for _ in 0..QUEUE {
            hub.broadcast(ServerMsg::ForceMuted {
                muted: true,
                until_ms: None,
            });
            assert!(fast_rx.queue.try_recv().is_ok());
        }
        assert_eq!(
            *slow_rx.close.borrow(),
            None,
            "full but nothing dropped yet"
        );
        hub.broadcast(ServerMsg::ForceMuted {
            muted: true,
            until_ms: None,
        });
        assert_eq!(*slow_rx.close.borrow_and_update(), Some(CLOSE_TOO_SLOW));
        assert_eq!(*fast_rx.close.borrow(), None);
        assert!(fast_rx.queue.try_recv().is_ok());
        // A later close keeps the first code.
        hub.close_session(1, vesper_protocol::CLOSE_SESSION_ENDED);
        assert_eq!(*slow_rx.close.borrow(), Some(CLOSE_TOO_SLOW));
    }

    #[test]
    fn a_broadcast_is_encoded_once_per_wire() {
        let hub = Hub::default();
        let old = Wire::negotiate(None, None).unwrap();
        let (a, mut a_rx) = outbox();
        let (b, mut b_rx) = outbox();
        let (c, mut c_rx) = outbox_for(old);
        hub.add(user('a', Role::Member), 1, a);
        hub.add(user('b', Role::Member), 2, b);
        hub.add(user('c', Role::Member), 3, c);
        hub.broadcast(ServerMsg::Pong);
        let (fa, fb, fc) = (
            a_rx.queue.try_recv().unwrap(),
            b_rx.queue.try_recv().unwrap(),
            c_rx.queue.try_recv().unwrap(),
        );
        assert_eq!(fa.as_str(), r#"{"type":"pong"}"#);
        assert_eq!(
            fa.as_str().as_ptr(),
            fb.as_str().as_ptr(),
            "one encoding per wire"
        );
        assert_eq!(fc.as_str(), fa.as_str());
        assert_ne!(
            fc.as_str().as_ptr(),
            fa.as_str().as_ptr(),
            "another wire, its own encoding"
        );
    }

    #[test]
    fn each_socket_gets_messages_as_its_protocol_reads_them() {
        let hub = Hub::default();
        let old = Wire::negotiate(None, None).unwrap();
        let (tx2, mut rx2) = outbox_for(old);
        let (tx3, mut rx3) = outbox();
        hub.add(user('a', Role::Member), 1, tx2);
        hub.add(user('b', Role::Member), 2, tx3);
        // `unsupported` is not a protocol 2 message: the adapter drops it for that socket only.
        hub.broadcast(ServerMsg::Unsupported {
            protocol: 1,
            min_protocol: 2,
            server: vesper_protocol::ServerBuild {
                version: "3.0.0".into(),
                build: "b".into(),
                protocol: 3,
                min_protocol: 2,
            },
        });
        hub.broadcast(ServerMsg::Pong);
        assert_eq!(rx2.try_next(), Ok(ServerMsg::Pong));
        assert_matches!(rx3.try_next(), Ok(ServerMsg::Unsupported { .. }));
        assert_eq!(rx3.try_next(), Ok(ServerMsg::Pong));
    }

    #[test]
    fn room_messages_follow_can_see_and_role_updates() {
        let hub = Hub::default();
        let (tx, mut rx) = outbox();
        let member = user('a', Role::Member);
        hub.add(member.clone(), 1, tx);
        let room = RoomInfo {
            id: 1,
            name: "r".into(),
            position: 0,
            restricted: true,
            members: vec![],
            ..RoomInfo::default()
        };
        hub.broadcast_room(
            &room,
            ServerMsg::ForceMuted {
                muted: true,
                until_ms: None,
            },
        );
        assert!(rx.queue.try_recv().is_err());
        hub.update_user(UserInfo {
            role: Role::Moderator,
            ..member
        });
        assert_matches!(rx.try_next(), Ok(ServerMsg::UserUpdated { .. }));
        hub.broadcast_room(
            &room,
            ServerMsg::ForceMuted {
                muted: true,
                until_ms: None,
            },
        );
        assert!(rx.queue.try_recv().is_ok());
    }
}
