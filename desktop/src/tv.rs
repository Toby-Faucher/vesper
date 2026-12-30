//! The call's TV (ADR 0022) as far as this app takes part. It has no web view, so it cannot show YouTube's player: it says what
//! is on, votes, gives a holder the clock, and opens Vesper in the browser for the rest. A website or a video file on the TV is
//! an ordinary shared screen here. The web's `lib/tv/state.svelte.ts` and `clock.ts`.

use std::time::{Duration, Instant};

use vesper_protocol::{ClientMsg, ErrorCode, Tv, TvClock, TvItem, TvKind};

/// A server `error` this soon after a press here is the press's: it names no request.
const CLAIM_FOR: Duration = Duration::from_secs(3);
/// How long its words stay.
const NOTICE_FOR: Duration = Duration::from_secs(6);

#[derive(Debug, Default)]
pub struct TvLine {
    /// The last one the server sent, for which room, and when.
    last: Option<(i64, Tv, Instant)>,
    asked: Option<Instant>,
    notice: Option<(String, Instant)>,
}

impl TvLine {
    pub fn set(&mut self, room: i64, tv: Option<Tv>, now: Instant) {
        self.last = tv.map(|tv| (room, tv, now));
    }

    /// The TV of the call in `room`, and how long ago the server sent it.
    pub fn of(&self, room: Option<i64>, now: Instant) -> Option<(&Tv, Duration)> {
        let (id, tv, at) = self.last.as_ref()?;
        (Some(*id) == room).then(|| (tv, now.saturating_duration_since(*at)))
    }

    /// Remembers that `m` was sent, for [`Self::claim`].
    pub fn ask(&mut self, m: ClientMsg, now: Instant) -> ClientMsg {
        (self.asked, self.notice) = (Some(now), None);
        m
    }

    /// A server `error` in a call: true when it answers a press just made here. Its words then show on the TV's line.
    pub fn claim(&mut self, code: ErrorCode, message: &str, now: Instant) -> bool {
        let recent = self
            .asked
            .is_some_and(|at| now.saturating_duration_since(at) <= CLAIM_FOR);
        let ours = matches!(
            code,
            ErrorCode::RateLimited | ErrorCode::BadMessage | ErrorCode::Forbidden
        );
        if recent && ours {
            self.asked = None;
            self.notice = Some((message.to_string(), now + NOTICE_FOR));
        }
        recent && ours
    }

    pub fn notice(&self, now: Instant) -> Option<&str> {
        let (text, until) = self.notice.as_ref()?;
        (now < *until).then_some(text.as_str())
    }
}

/// Where the clock is `since` after it came: ms.
pub fn position(c: &TvClock, since: Duration) -> i64 {
    let since = since.as_millis() as i64 - i64::from(c.count_in_ms);
    c.position_ms + if c.playing { since.max(0) } else { 0 }
}

/// The seconds left of "3, 2, 1", or none.
pub fn count_in(c: &TvClock, since: Duration) -> Option<u64> {
    let left = Duration::from_millis(c.count_in_ms.into()).saturating_sub(since);
    (c.playing && !left.is_zero()).then(|| left.as_millis().div_ceil(1000) as u64)
}

/// What the clock says, in words. None for what has no clock here.
pub fn clock_text(i: &TvItem, c: &TvClock, since: Duration) -> Option<String> {
    let s = position(c, since) / 1000;
    let at = match (s / 3600, s / 60 % 60, s % 60) {
        (0, m, s) => format!("{m}:{s:02}"),
        (h, m, s) => format!("{h}:{m:02}:{s:02}"),
    };
    match i.kind {
        TvKind::Web | TvKind::File => None,
        TvKind::Countdown => Some(match count_in(c, since) {
            Some(n) => format!("Press play in {n}"),
            None if c.playing => format!("Playing, {at}"),
            None => format!("Paused at {at}"),
        }),
        TvKind::Youtube if c.playing => Some(format!("Playing, {at}")),
        TvKind::Youtube => Some(format!("Paused at {at}")),
    }
}

/// How to see it from here.
pub fn hint(kind: TvKind) -> &'static str {
    match kind {
        TvKind::Youtube => {
            "This app cannot show YouTube. To watch along, join this call in the browser instead."
        }
        TvKind::Countdown => "Everyone plays this one on their own account.",
        TvKind::Web | TvKind::File => "It is one of the shared screens in this call.",
    }
}

/// The link of a countdown card, when it is one that a browser should open.
pub fn link(i: &TvItem) -> Option<&str> {
    (i.kind == TvKind::Countdown && i.target.starts_with("https://")).then_some(i.target.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: TvKind, target: &str) -> TvItem {
        TvItem {
            id: 1,
            kind,
            target: target.into(),
            title: "A show".into(),
            by: "b".into(),
            votes: vec![],
        }
    }

    #[test]
    fn the_clock_counts_in_then_runs() {
        let c = TvClock {
            playing: true,
            position_ms: 60_000,
            count_in_ms: 3000,
        };
        let card = item(TvKind::Countdown, "");
        let at = |ms| clock_text(&card, &c, Duration::from_millis(ms)).unwrap();
        assert_eq!(at(0), "Press play in 3");
        assert_eq!(at(2001), "Press play in 1");
        assert_eq!(at(3000), "Playing, 1:00");
        assert_eq!(at(3_603_000 + 5000), "Playing, 1:01:05");
        let still = TvClock {
            playing: false,
            count_in_ms: 0,
            ..c
        };
        let later = Duration::from_secs(9);
        assert_eq!(
            clock_text(&card, &still, later).unwrap(),
            "Paused at 1:00",
            "a paused clock stands still"
        );
        assert_eq!(clock_text(&item(TvKind::Web, "x"), &c, later), None);
    }

    #[test]
    fn only_a_countdowns_https_link_opens() {
        let url = "https://example.com/a";
        assert_eq!(link(&item(TvKind::Countdown, url)), Some(url));
        assert_eq!(link(&item(TvKind::Countdown, "file:///etc/passwd")), None);
        assert_eq!(link(&item(TvKind::Web, url)), None);
    }

    #[test]
    fn an_error_just_after_a_press_is_the_tvs() {
        let mut l = TvLine::default();
        let t0 = Instant::now();
        assert!(!l.claim(ErrorCode::Forbidden, "x", t0), "nothing asked");
        l.ask(ClientMsg::TvOff, t0);
        assert!(!l.claim(ErrorCode::RoomFull, "x", t0), "not one of its");
        assert!(l.claim(ErrorCode::Forbidden, "Someone else has it.", t0));
        assert_eq!(l.notice(t0), Some("Someone else has it."));
        assert_eq!(l.notice(t0 + NOTICE_FOR), None);
        assert!(!l.claim(ErrorCode::Forbidden, "x", t0), "once");
    }
}
