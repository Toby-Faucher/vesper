//! Game night ([ADR 0026](../../../docs/decisions/0026-game-night.md)): one person in the call plays a game that runs
//! somewhere else, with a gamepad. The game is a session of its own that only sends (its picture in H.264, and its sound).
//! The player's app sends the state of the pad on a data channel, and this is the one place that says which of it reaches
//! the game: the pad of the player and of nobody else, and nothing but a pad.

use std::time::{Duration, Instant};

use str0m::media::MediaTime;

use crate::client::ClientId;

/// The data channel for the pad, in the offer of the game and of the people who may play. Others are closed.
pub(crate) const CHANNEL: &str = "pad";
/// RTP header extension id of the playout delay. The browsers' own offers do not use it for anything else.
pub(crate) const PLAYOUT_DELAY_ID: u8 = 9;

/// A pad message to the SFU: `seq u32`, then the state.
const MESSAGE: usize = 4 + STATE;
/// The whole pad, little-endian: `buttons u16, lt u8, rt u8, lx i16, ly i16, rx i16, ry i16`.
const STATE: usize = 12;
/// XInput's buttons without Guide (0x0400), which would bring up Steam's own screen, and without 0x0800, which is none.
const BUTTONS: u16 = 0xF3FF;
/// The most pad messages taken in one second. The page sends at most 250.
const MAX_PER_SECOND: u32 = 500;

/// To the game: nobody holds the pad. It lets go of everything. The other message it gets is a state.
pub(crate) const GONE: &[u8] = &[0];

/// The one who plays.
#[derive(Debug)]
pub(crate) struct Player {
    pub id: ClientId,
    /// Number of the last message taken. The channel does not keep them in order.
    last: Option<u32>,
    second: Instant,
    taken: u32,
}

impl Player {
    pub fn new(id: ClientId, now: Instant) -> Player {
        Player {
            id,
            last: None,
            second: now,
            taken: 0,
        }
    }

    /// The state in `message` as the game may have it. None: not a pad message, older than one before it, or too many.
    pub fn take(&mut self, message: &[u8], now: Instant) -> Option<[u8; STATE]> {
        let message: &[u8; MESSAGE] = message.try_into().ok()?;
        let (seq, state) = message.split_at(4);
        let seq = u32::from_le_bytes(seq.try_into().ok()?);
        if self.last.is_some_and(|l| (seq.wrapping_sub(l) as i32) <= 0) {
            return None;
        }
        if now.saturating_duration_since(self.second) >= Duration::from_secs(1) {
            (self.second, self.taken) = (now, 0);
        }
        self.taken += 1;
        if self.taken > MAX_PER_SECOND {
            return None;
        }
        self.last = Some(seq);
        let mut state: [u8; STATE] = state.try_into().ok()?;
        let buttons = u16::from_le_bytes([state[0], state[1]]) & BUTTONS;
        state[..2].copy_from_slice(&buttons.to_le_bytes());
        Some(state)
    }
}

/// How long a viewer's browser may hold a game's picture back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Buffer {
    /// None: each picture is shown as it comes. The player's.
    None,
    /// As much as it wants, which is what it does unasked.
    Usual,
}

impl Buffer {
    /// What a viewer who plays or not is to be told, after `told`. A browser keeps what it was told last, so one who gave
    /// the pad back is told the usual.
    pub fn next(plays: bool, told: Option<Buffer>) -> Option<Buffer> {
        match (plays, told) {
            (true, _) => Some(Buffer::None),
            (false, None) => None,
            (false, Some(_)) => Some(Buffer::Usual),
        }
    }

    /// The least and the most it may wait. 10 s is WebRTC's own most.
    pub fn bounds(self) -> (MediaTime, MediaTime) {
        let max = match self {
            Buffer::None => 0,
            Buffer::Usual => 10_000,
        };
        (MediaTime::from_millis(0), MediaTime::from_millis(max))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(seq: u32, buttons: u16) -> Vec<u8> {
        let mut m = seq.to_le_bytes().to_vec();
        m.extend(buttons.to_le_bytes());
        m.extend([7, 8, 1, 2, 3, 4, 5, 6, 7, 8]);
        m
    }

    fn player() -> (Player, Instant) {
        let now = Instant::now();
        (Player::new(ClientId::for_test(), now), now)
    }

    #[test]
    fn the_guide_button_never_gets_through() {
        let (mut p, now) = player();
        let all = p.take(&message(1, 0xFFFF), now).unwrap();
        assert_eq!(u16::from_le_bytes([all[0], all[1]]), 0xF3FF);
        let guide = p.take(&message(2, 0x0400), now).unwrap();
        assert_eq!(guide[..2], [0, 0]);
        assert_eq!(guide[2..], message(2, 0)[6..], "the rest is as it was sent");
    }

    #[test]
    fn only_a_whole_pad_is_a_message() {
        let (mut p, now) = player();
        let good = message(1, 1);
        for bad in [
            &good[..15],
            &[&good[..], &[0]].concat(),
            &[],
            &[0x10, 0x5B, 1, 0],
        ] {
            assert_eq!(p.take(bad, now), None, "{} bytes", bad.len());
        }
        assert!(p.take(&good, now).is_some());
    }

    #[test]
    fn a_late_message_does_not_undo_a_newer_one() {
        let (mut p, now) = player();
        assert!(p.take(&message(5, 1), now).is_some());
        assert_eq!(p.take(&message(5, 0), now), None);
        assert_eq!(p.take(&message(4, 0), now), None);
        assert!(p.take(&message(6, 0), now).is_some());
        // The number starts again from 0 after the largest.
        let (mut p, now) = player();
        assert!(p.take(&message(u32::MAX, 1), now).is_some());
        assert!(p.take(&message(0, 0), now).is_some());
    }

    #[test]
    fn a_flood_is_cut_at_so_many_a_second() {
        let (mut p, now) = player();
        let took = |p: &mut Player, from: u32, at| {
            (from..from + 2000)
                .filter(|s| p.take(&message(*s, 0), at).is_some())
                .count()
        };
        assert_eq!(took(&mut p, 0, now), MAX_PER_SECOND as usize);
        let later = now + Duration::from_secs(1);
        assert_eq!(took(&mut p, 5000, later), MAX_PER_SECOND as usize);
    }

    #[test]
    fn a_viewer_who_never_played_is_told_nothing() {
        assert_eq!(Buffer::next(false, None), None);
        let told = Buffer::next(true, None);
        assert_eq!(told, Some(Buffer::None));
        assert_eq!(Buffer::next(false, told), Some(Buffer::Usual));
        assert_eq!(Buffer::next(true, Some(Buffer::Usual)), Some(Buffer::None));
    }
}
