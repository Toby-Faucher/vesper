//! Game night (ADR 0026): the game of a call, who brought it in and who has the pad. The relay carries the pad and lets
//! only the player's through (`vesper-sfu`'s `game.rs`); this decides who the player is.
//!
//! The rule: a moderator brings the game in, and hands the pad to one person at a time. The game is theirs: when they leave
//! the call it leaves too, so nobody plays on that machine while they are away. The pad comes back at once when they, any
//! moderator or the player says so, when the player leaves, and when the socket of the host or the player drops: a host
//! without one could not take it back.

use tokio::sync::mpsc;
use vesper_protocol::{
    ClientMsg, ErrorCode, Feature, Game, Role, RoomKind, ServerMsg, ShareInfo, ToGame, UserInfo,
};
use vesper_store::random_hex;

use super::{As, State, Voice};
use crate::hub::{Broadcast, Outbox};
use crate::tv::Refused;

const NONE: Refused = (ErrorCode::BadMessage, "No game is on in this call.");
const NOT_HOST: Refused = (
    ErrorCode::Forbidden,
    "Only the person who brought the game in can do that.",
);

/// The connected machine with a game. One, so it is in one call at a time.
pub(super) struct GameBox {
    /// Tells this connection from a later one.
    id: u64,
    /// Who it is in a call: a new id for each connection, never an account's.
    pub(super) user_id: String,
    orders: mpsc::Sender<ToGame>,
    on: Option<OnGame>,
}

struct OnGame {
    room: i64,
    host: String,
    player: Option<String>,
}

impl super::Member {
    /// Whether they can have the pad: their app sends one, and their socket is there.
    fn plays(&self) -> bool {
        self.can_play && self.away.is_none()
    }
}

impl State {
    fn on_in(&self, room: i64) -> Option<(&GameBox, &OnGame)> {
        let b = self.game.as_ref()?;
        let on = b.on.as_ref().filter(|on| on.room == room)?;
        Some((b, on))
    }

    /// `room`'s game as it is now.
    pub(super) fn game_msg(&self, room_id: i64) -> ServerMsg {
        let game = self.on_in(room_id).map(|(b, on)| {
            let mut able: Vec<String> = self
                .members
                .iter()
                .filter(|(_, m)| m.room == room_id && m.plays())
                .map(|(id, _)| id.clone())
                .collect();
            able.sort_unstable();
            Game {
                host: on.host.clone(),
                screen: self
                    .members
                    .get(&b.user_id)
                    .filter(|m| m.share.is_some())
                    .map(|_| b.user_id.clone()),
                player: on.player.clone(),
                able,
            }
        });
        ServerMsg::GameState { room_id, game }
    }

    /// Whether `room` has a game.
    pub(super) fn has_game(&self, room: i64) -> bool {
        self.on_in(room).is_some()
    }

    /// Tell everyone in the call what its game is now.
    pub(super) fn send_game(&self, room: i64) {
        let mut b = Broadcast::new(self.game_msg(room));
        for m in self.members.values().filter(|m| m.room == room) {
            m.tx.send_broadcast(&mut b);
        }
    }

    /// The game's machine is no account.
    pub(super) fn is_game(&self, user_id: &str) -> bool {
        self.game.as_ref().is_some_and(|b| b.user_id == user_id)
    }
}

impl Voice {
    /// The pad goes to `player`, or to nobody. The relay is told under the lock, so it follows this at once and in order.
    fn give_pad(&self, st: &mut State, player: Option<String>) {
        let Some(b) = &mut st.game else { return };
        self.0.sfu.set_player(&b.user_id, player.as_deref());
        if let Some(on) = &mut b.on {
            on.player = player;
        }
    }

    /// The game goes out of its call: the pad first, then the machine is told, which leaves.
    fn end_game(&self, st: &mut State) {
        self.give_pad(st, None);
        let Some(b) = &mut st.game else { return };
        let Some(on) = b.on.take() else { return };
        // A machine that does not take it has a dead socket, whose end takes it out of the call.
        let _ = b.orders.try_send(ToGame::Close);
        st.send_game(on.room);
    }

    /// `user_id` left `room`'s call.
    pub(super) fn left_game(&self, st: &mut State, room: i64, user_id: &str) {
        let Some((b, on)) = st.on_in(room) else {
            return;
        };
        let over = on.host == user_id || b.user_id == user_id;
        let played = on.player.as_deref() == Some(user_id);
        if over {
            return self.end_game(st);
        }
        if played {
            self.give_pad(st, None);
        }
        st.send_game(room);
    }

    /// The socket of `user_id` in `room`'s call dropped, and the call waits for a new one. If they play or are the host,
    /// nobody has the pad until the host hands it out again.
    pub(super) fn away_from_game(&self, st: &mut State, room: i64, user_id: &str) {
        let Some((_, on)) = st.on_in(room) else {
            return;
        };
        if on.host == user_id || on.player.as_deref() == Some(user_id) {
            self.give_pad(st, None);
        }
        st.send_game(room);
    }

    /// A `game_*` message from `user_id`, for their call. Group rooms only. Nothing when `session` was replaced.
    pub fn game(
        &self,
        user_id: &str,
        session: u64,
        moderator: bool,
        msg: ClientMsg,
    ) -> Result<(), Refused> {
        let mut st = self.lock();
        let Some(room) = st.current_mut(user_id, session).map(|m| m.room) else {
            return Ok(());
        };
        if st.rooms.get(&room).is_none_or(|r| r.kind == RoomKind::Dm) {
            return Err((ErrorCode::Forbidden, "A game is only in group rooms."));
        }
        if msg == ClientMsg::GameOn {
            if !moderator {
                return Err((
                    ErrorCode::Forbidden,
                    "Only a moderator can bring a game in.",
                ));
            }
            let busy = |b: &GameBox| st.members.contains_key(&b.user_id);
            let leaving = st.game.as_ref().is_some_and(busy);
            let Some(b) = &mut st.game else {
                return Err((
                    ErrorCode::BadMessage,
                    "The machine with the game is not connected.",
                ));
            };
            match &b.on {
                Some(on) if on.room == room => return Ok(()),
                Some(_) => return Err((ErrorCode::BadMessage, "The game is in another call.")),
                None if leaving => {
                    let why = "The game is still leaving a call. Try again.";
                    return Err((ErrorCode::BadMessage, why));
                }
                None => {}
            }
            if b.orders.try_send(ToGame::Open).is_err() {
                return Err((
                    ErrorCode::BadMessage,
                    "The machine with the game does not answer.",
                ));
            }
            b.on = Some(OnGame {
                room,
                host: user_id.into(),
                player: None,
            });
            st.send_game(room);
            return Ok(());
        }
        let (b, on) = st.on_in(room).ok_or(NONE)?;
        let host = on.host == user_id;
        let plays = on.player.as_deref() == Some(user_id);
        let shown = st
            .members
            .get(&b.user_id)
            .is_some_and(|m| m.share.is_some());
        match msg {
            ClientMsg::GameOff if host || moderator => self.end_game(&mut st),
            ClientMsg::GamePad { user_id: None } if host || moderator || plays => {
                self.give_pad(&mut st, None);
                st.send_game(room);
            }
            ClientMsg::GamePad {
                user_id: Some(player),
            } if host => {
                if !shown {
                    return Err((ErrorCode::BadMessage, "The game has no picture yet."));
                }
                let able = |m: &super::Member| m.room == room && m.plays();
                if !st.members.get(&player).is_some_and(able) {
                    return Err((ErrorCode::BadMessage, "Their app cannot send a gamepad."));
                }
                self.give_pad(&mut st, Some(player));
                st.send_game(room);
            }
            _ => return Err(NOT_HOST),
        }
        Ok(())
    }

    /// The game's machine connected, in place of an earlier connection. Its number, and who it is in a call.
    pub fn gamebox_ready(&self, orders: mpsc::Sender<ToGame>) -> (u64, String) {
        let old = self.lock().game.as_ref().map(|b| b.id);
        if let Some(old) = old {
            self.gamebox_gone(old);
        }
        let id = self
            .0
            .next_session
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let user_id = random_hex(16);
        self.lock().game = Some(GameBox {
            id,
            user_id: user_id.clone(),
            orders,
            on: None,
        });
        (id, user_id)
    }

    fn gamebox_user(&self, id: u64) -> Option<String> {
        let st = self.lock();
        let b = st.game.as_ref().filter(|b| b.id == id);
        b.map(|b| b.user_id.clone())
    }

    /// The machine leaves the call it may be in.
    pub fn gamebox_out(&self, id: u64) {
        if let Some(user) = self.gamebox_user(id) {
            self.remove(&user, |_| true, None);
        }
    }

    /// It cannot go on: it leaves, and the call that wanted it has no game.
    pub fn gamebox_leave(&self, id: u64) {
        self.gamebox_out(id);
        let mut st = self.lock();
        if st
            .game
            .as_ref()
            .is_some_and(|b| b.id == id && b.on.is_some())
        {
            self.end_game(&mut st);
        }
    }

    /// The connection `id` of the machine ended.
    pub fn gamebox_gone(&self, id: u64) {
        self.gamebox_leave(id);
        let mut st = self.lock();
        if st.game.as_ref().is_some_and(|b| b.id == id) {
            st.game = None;
        }
    }

    /// The machine joins the call that wants it, as "Game". It is no account: it can only send, and it is offered nobody's
    /// voice or screen. `Joined` is queued on `tx`.
    pub async fn gamebox_join(&self, id: u64, offer: String, tx: Outbox) -> Result<(), ErrorCode> {
        let (user_id, room) = {
            let st = self.lock();
            let b = st.game.as_ref().filter(|b| b.id == id);
            let b = b.ok_or(ErrorCode::Forbidden)?;
            let room = b.on.as_ref().and_then(|on| st.rooms.get(&on.room));
            (b.user_id.clone(), room.ok_or(ErrorCode::Forbidden)?.clone())
        };
        let user = UserInfo {
            user_id,
            username: "vesper-game".into(),
            display_name: "Game".into(),
            accent: String::new(),
            role: Role::Member,
            banned: false,
            bio: String::new(),
            avatar: None,
            ui_accent: None,
        };
        self.enter(&user, &room, offer, 0, tx, As::Game).await?;
        // The game may have been turned off while it joined.
        if !self.lock().has_game(room.id) {
            self.remove(&user.user_id, |_| true, None);
        }
        Ok(())
    }

    /// The machine's picture and sound run: everyone in the call can watch them, as any share. It gets the rate it asks for or
    /// none: a game is no still page, and it cannot send less in the middle of a stream.
    pub fn gamebox_share(&self, id: u64, info: ShareInfo) -> Result<(), ErrorCode> {
        let user_id = self.gamebox_user(id).ok_or(ErrorCode::Forbidden)?;
        let session = self.lock().members.get(&user_id).map(|m| m.session);
        self.share_start(&user_id, session.ok_or(ErrorCode::Forbidden)?, info)?;
        let st = self.lock();
        let m = st.members.get(&user_id).ok_or(ErrorCode::Forbidden)?;
        if m.share.is_some_and(|s| s.bitrate_kbps < info.bitrate_kbps) {
            return Err(ErrorCode::ShareCap);
        }
        st.send_game(m.room);
        Ok(())
    }

    /// The machine could not come in or stay: whoever brought the game in reads why, and it is out of the call.
    pub fn gamebox_failed(&self, id: u64, code: ErrorCode, message: &str) {
        {
            let st = self.lock();
            let b = st.game.as_ref().filter(|b| b.id == id);
            let host = b.and_then(|b| b.on.as_ref()).map(|on| &on.host);
            if let Some(m) = host.and_then(|h| st.members.get(h)) {
                m.tx.send(ServerMsg::Error {
                    code,
                    message: message.into(),
                });
            }
        }
        self.gamebox_leave(id);
    }

    /// Whether `tx`'s app and its offer can send a gamepad.
    pub(super) fn can_play(tx: &Outbox, channel: bool) -> bool {
        channel && tx.has(Feature::Game)
    }
}
