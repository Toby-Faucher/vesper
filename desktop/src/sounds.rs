//! The soundboard (ADR 0018, the web's `sounds.svelte.ts`): the clip list, the clips' files, and what to play. A clip plays
//! on this computer from its own copy when the server says `sound_play`, on the call's speakers and apart from the call's
//! audio; nothing goes near the mic path. Everything here needs the `soundboard` feature in `hello`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use vesper_protocol::{ClientMsg, ErrorCode, Sound, SoundList};

use crate::net::Cmd;

/// The server's Sound limit (`limits.rs`): 3 in a row, then one every 4 s. Kept here too, so a press past it says so
/// at once instead of sending a play the server refuses.
const BURST: f64 = 3.;
const PER: Duration = Duration::from_secs(4);
/// A server `error` this soon after a play is the play's: it names no request.
const CLAIM_FOR: Duration = Duration::from_secs(3);
/// How long the board's notice stays.
const NOTICE_FOR: Duration = Duration::from_secs(4);

pub const TOO_BIG: &str = "That file is over 512 KB. Clips are short: up to 5 seconds.";

/// An Add clip refusal in plain words, from the server's message when it gave one (the web's `uploadError`).
pub fn refusal(status: u16, detail: &str) -> String {
    match status {
        413 => TOO_BIG.into(),
        403 => "Only moderators add clips on this server.".into(),
        409 if detail.contains("full") => "The soundboard is full. Remove a clip first.".into(),
        409 => "A clip with that name exists.".into(),
        429 => "Too many uploads. Wait a minute and try again.".into(),
        400 if !detail.is_empty() => {
            let mut c = detail.chars();
            let first = c
                .next()
                .map(|f| f.to_uppercase().collect::<String>())
                .unwrap_or_default();
            format!("{first}{}.", c.as_str())
        }
        _ => "The clip could not be added. Try again.".into(),
    }
}

/// The clip's audio. With its version it never changes, so a file is fetched once.
pub fn url(s: &Sound) -> String {
    format!("/api/sounds/{}/audio?v={}", s.id, s.version)
}

/// "0:02": a clip's length, rounded up to whole seconds.
pub fn length(ms: u32) -> String {
    format!("0:{:02}", ms.div_ceil(1000).min(59))
}

/// The gain of a clip at a volume of 0 to 100, squared like the web's.
pub fn gain(volume: u32) -> f32 {
    (volume.min(100) as f32 / 100.).powi(2)
}

/// Clips whose name holds `query`, ignoring case, in board order.
pub fn find<'a>(list: &'a [Sound], query: &str) -> Vec<&'a Sound> {
    let q = query.trim().to_lowercase();
    list.iter()
        .filter(|s| q.is_empty() || s.name.to_lowercase().contains(&q))
        .collect()
}

/// A clip to play now, as an Ogg Opus file.
#[derive(Clone)]
pub struct Play {
    pub file: Arc<Vec<u8>>,
}

impl std::fmt::Debug for Play {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Play({} bytes)", self.file.len())
    }
}

#[derive(Debug, Default)]
pub struct Sounds {
    pub list: Vec<Sound>,
    pub loaded: bool,
    pub can_add: bool,
    pub can_manage: bool,
    /// The clip playing now, and until when: the board's "Playing" mark.
    pub playing: Option<(i64, Instant)>,
    /// A refused play or a clip that could not be fetched, and until when it shows.
    pub notice: Option<(String, Instant)>,
    /// An Add clip runs, and why the last one failed.
    pub adding: bool,
    pub add_error: String,
    /// Clips for the view to play, oldest first. It takes them after each event.
    pub to_play: Vec<Play>,
    tokens: f64,
    at: Option<Instant>,
    asked: Option<Instant>,
    files: HashMap<String, Arc<Vec<u8>>>,
    fetching: HashSet<String>,
    /// Plays that wait for their file.
    waiting: Vec<String>,
}

impl Sounds {
    /// The list from `GET /api/sounds`: fetch every clip's file now, so a play starts at once.
    pub fn listed(&mut self, l: SoundList) -> Vec<Cmd> {
        (self.can_add, self.can_manage, self.loaded) = (l.can_add, l.can_manage, true);
        self.changed(l.sounds)
    }

    /// A new list (`sounds_changed`): drop the files of clips that went, fetch the new ones.
    pub fn changed(&mut self, list: Vec<Sound>) -> Vec<Cmd> {
        let keep: HashSet<String> = list.iter().map(url).collect();
        self.files.retain(|k, _| keep.contains(k));
        self.list = list;
        if !self.loaded {
            return vec![];
        }
        let want: Vec<String> = self
            .list
            .iter()
            .map(url)
            .filter(|u| !self.files.contains_key(u) && !self.fetching.contains(u))
            .collect();
        self.fetching.extend(want.iter().cloned());
        want.into_iter().map(Cmd::FetchClip).collect()
    }

    /// A clip's file arrived (or did not): play it if a play waited for it.
    pub fn fetched(&mut self, url: String, file: Result<Vec<u8>, String>, now: Instant) {
        self.fetching.remove(&url);
        let Ok(file) = file else {
            if self.waiting.contains(&url) {
                self.waiting.retain(|u| *u != url);
                self.say("A clip could not be fetched.", now);
            }
            return;
        };
        let file = Arc::new(file);
        self.files.insert(url.clone(), file.clone());
        let n = self.waiting.len();
        self.waiting.retain(|u| *u != url);
        for _ in self.waiting.len()..n {
            self.to_play.push(Play { file: file.clone() });
        }
    }

    /// The Play button or Alt+1 to Alt+9: ask the server. Everyone hears it when `sound_play` comes back, me too.
    pub fn play(&mut self, id: i64, now: Instant) -> Vec<Cmd> {
        let tokens = match self.at {
            Some(at) => (self.tokens
                + now.saturating_duration_since(at).as_secs_f64() / PER.as_secs_f64())
            .min(BURST),
            None => BURST,
        };
        self.at = Some(now);
        if tokens < 1. {
            self.tokens = tokens;
            let wait = PER.mul_f64(1. - tokens).as_secs_f64().ceil();
            self.say(&format!("Too many clips. Wait {wait} s."), now);
            return vec![];
        }
        self.tokens = tokens - 1.;
        self.asked = Some(now);
        vec![Cmd::Signal(ClientMsg::PlaySound { sound_id: id })]
    }

    /// The server said play. `listening`: in the call and not deafened.
    pub fn heard(&mut self, id: i64, listening: bool, now: Instant) -> Vec<Cmd> {
        let Some(s) = self.list.iter().find(|s| s.id == id) else {
            return vec![];
        };
        if !listening {
            return vec![];
        }
        self.playing = Some((id, now + Duration::from_millis(u64::from(s.duration_ms))));
        let u = url(s);
        if let Some(file) = self.files.get(&u) {
            self.to_play.push(Play { file: file.clone() });
            return vec![];
        }
        self.waiting.push(u.clone());
        if self.fetching.insert(u.clone()) {
            return vec![Cmd::FetchClip(u)];
        }
        vec![]
    }

    /// A server `error` in a call: true when it is the answer to a play just asked, shown on the board instead.
    pub fn claim(&mut self, code: ErrorCode, now: Instant) -> bool {
        let recent = self
            .asked
            .is_some_and(|at| now.saturating_duration_since(at) <= CLAIM_FOR);
        let ours = matches!(
            code,
            ErrorCode::RateLimited | ErrorCode::BadMessage | ErrorCode::Forbidden
        );
        if !(recent && ours) {
            return false;
        }
        self.asked = None;
        let text = match code {
            ErrorCode::RateLimited => "Too many clips. Wait a moment.",
            ErrorCode::Forbidden => "A moderator muted you, so you cannot play clips.",
            _ => "That clip was removed.",
        };
        self.say(text, now);
        true
    }

    pub fn say(&mut self, text: &str, now: Instant) {
        self.notice = Some((text.into(), now + NOTICE_FOR));
    }

    /// The notice while it shows.
    pub fn notice(&self, now: Instant) -> Option<&str> {
        self.notice
            .as_ref()
            .filter(|(_, until)| now < *until)
            .map(|(t, _)| t.as_str())
    }

    /// The clip playing now.
    pub fn playing(&self, now: Instant) -> Option<i64> {
        self.playing.filter(|(_, until)| now < *until).map(|p| p.0)
    }

    /// The clip playing now and how far through it is, 0 to 1: the pad's bar (motion B, idea 10). A replay starts it
    /// again, since `heard` sets a new end.
    pub fn progress(&self, now: Instant) -> Option<(i64, f32)> {
        let (id, until) = self.playing.filter(|(_, until)| now < *until)?;
        let ms = self.list.iter().find(|s| s.id == id)?.duration_ms;
        let len = Duration::from_millis(u64::from(ms)).as_secs_f32().max(1e-3);
        let left = until.saturating_duration_since(now).as_secs_f32();
        Some((id, (1. - left / len).clamp(0., 1.)))
    }

    /// Signed out, or a socket without the feature: start over.
    pub fn clear(&mut self) {
        *self = Sounds::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::assert_matches;

    fn clip(id: i64, name: &str) -> Sound {
        Sound {
            id,
            name: name.into(),
            duration_ms: 1200,
            added_by: "a".repeat(32),
            version: format!("v{id}"),
        }
    }

    fn list() -> SoundList {
        SoundList {
            sounds: vec![clip(1, "bruh"), clip(2, "Sad trombone")],
            can_add: true,
            can_manage: false,
            max_ms: 5000,
            max_bytes: 512 * 1024,
        }
    }

    #[test]
    fn the_list_fetches_every_file_once_and_drops_the_ones_that_go() {
        let mut s = Sounds::default();
        assert!(s.changed(vec![clip(1, "x")]).is_empty(), "not loaded yet");
        let cmds = s.listed(list());
        assert_matches!(
            cmds.as_slice(), [Cmd::FetchClip(a), Cmd::FetchClip(b)]
            if a == "/api/sounds/1/audio?v=v1" && b == "/api/sounds/2/audio?v=v2"
        );
        let now = Instant::now();
        s.fetched(
            "/api/sounds/1/audio?v=v1".into(),
            Ok(b"OggS1".to_vec()),
            now,
        );
        // Clip 2 is in flight, clip 1 is here: a new list asks only for clip 3.
        let cmds = s.changed(vec![clip(1, "bruh"), clip(2, "x"), clip(3, "gg")]);
        assert_matches!(cmds.as_slice(), [Cmd::FetchClip(u)] if u.ends_with("/3/audio?v=v3"));
        let cmds = s.changed(vec![clip(2, "x")]);
        assert!(cmds.is_empty());
        assert!(s.files.is_empty(), "clip 1's file went with it");
    }

    #[test]
    fn a_play_is_asked_of_the_server_and_heard_from_it() {
        let mut s = Sounds::default();
        s.listed(list());
        let now = Instant::now();
        let cmds = s.play(2, now);
        assert_matches!(
            cmds.as_slice(),
            [Cmd::Signal(ClientMsg::PlaySound { sound_id: 2 })]
        );
        assert!(
            s.to_play.is_empty(),
            "nothing plays before the server says so"
        );
        // The file is not here yet: the play waits for it.
        assert!(s.heard(2, true, now).is_empty(), "already being fetched");
        assert!(s.to_play.is_empty());
        s.fetched("/api/sounds/2/audio?v=v2".into(), Ok(vec![7; 10]), now);
        assert_eq!(s.to_play.len(), 1);
        assert_eq!(s.playing(now), Some(2));
        assert_eq!(s.playing(now + Duration::from_millis(1300)), None);
        let len = Duration::from_millis(u64::from(
            s.list.iter().find(|c| c.id == 2).unwrap().duration_ms,
        ));
        assert_eq!(s.progress(now), Some((2, 0.)));
        let (_, half) = s.progress(now + len / 2).unwrap();
        assert!((half - 0.5).abs() < 0.01, "{half}");
        assert_eq!(s.progress(now + len), None);
        // Cached now: the next play goes at once. Deafened or out of the call: nothing.
        s.heard(2, true, now);
        assert_eq!(s.to_play.len(), 2);
        s.heard(2, false, now);
        s.heard(99, true, now);
        assert_eq!(s.to_play.len(), 2);
    }

    #[test]
    fn plays_keep_the_servers_budget() {
        let mut s = Sounds::default();
        let t0 = Instant::now();
        for _ in 0..3 {
            assert_eq!(s.play(1, t0).len(), 1);
        }
        assert!(s.play(1, t0).is_empty());
        assert_eq!(s.notice(t0), Some("Too many clips. Wait 4 s."));
        assert!(s.play(1, t0 + Duration::from_secs(2)).is_empty());
        assert_eq!(s.play(1, t0 + Duration::from_secs(4)).len(), 1);
        assert_eq!(s.notice(t0 + Duration::from_secs(10)), None);
    }

    #[test]
    fn an_error_just_after_a_play_is_the_boards() {
        let mut s = Sounds::default();
        let t0 = Instant::now();
        assert!(!s.claim(ErrorCode::RateLimited, t0), "no play asked");
        s.play(1, t0);
        assert!(!s.claim(ErrorCode::RoomFull, t0), "not a soundboard code");
        assert!(s.claim(ErrorCode::RateLimited, t0));
        assert_eq!(s.notice(t0), Some("Too many clips. Wait a moment."));
        assert!(!s.claim(ErrorCode::RateLimited, t0), "once");
        s.play(1, t0);
        assert!(
            !s.claim(ErrorCode::BadMessage, t0 + Duration::from_secs(4)),
            "too late"
        );
    }

    #[test]
    fn refusals_read_like_the_web() {
        assert_eq!(
            refusal(400, "the clip is 6.0 s long: clips are at most 5 s"),
            "The clip is 6.0 s long: clips are at most 5 s."
        );
        assert_eq!(
            refusal(409, "a clip with that name exists"),
            "A clip with that name exists."
        );
        assert!(refusal(413, "").contains("512 KB"));
        assert!(refusal(500, "").contains("Try again"));
    }

    #[test]
    fn helpers_read_like_the_web() {
        assert_eq!(length(1200), "0:02");
        assert_eq!(length(5000), "0:05");
        assert_eq!(gain(50), 0.25);
        let l = list().sounds;
        assert_eq!(find(&l, " TROM ").len(), 1);
        assert_eq!(find(&l, "").len(), 2);
    }
}
