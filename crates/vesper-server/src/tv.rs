//! Vesper TV (ADR 0022): the rules of one call's TV. Who holds the remote, what is suggested, who voted, what is on and
//! the clock. Pure state with the time passed in; `voice.rs` keeps one per room, checks who is in the call and sends
//! the result.

use std::time::{Duration, Instant};

use vesper_protocol::{
    ClientMsg, ErrorCode, TV_QUEUE_MAX, TV_TARGET_MAX, TV_TITLE_MAX, Tv, TvClock, TvItem, TvKind,
    youtube_id,
};

/// A TV turns itself off after this long, whatever is on.
pub const TV_LIMIT: Duration = Duration::from_secs(4 * 60 * 60);
/// The "3, 2, 1" before a countdown card starts or goes on.
const COUNTDOWN: Duration = Duration::from_secs(3);
/// The head start a YouTube video gets when it opens, for the players to load.
const LOAD: Duration = Duration::from_secs(2);
/// The longest position the clock takes (a day).
const POSITION_MAX_MS: i64 = 24 * 60 * 60 * 1000;

/// Why something was refused: the code and the words for the person.
pub type Refused = (ErrorCode, &'static str);

const NOT_HOLDER: Refused = (ErrorCode::Forbidden, "Someone else has the remote.");
const GONE: Refused = (ErrorCode::BadMessage, "That suggestion is gone.");

const AWAY: Refused = (
    ErrorCode::BadMessage,
    "They are not in the call, or their app has no TV.",
);
const OUTVOTED: Refused = (ErrorCode::Forbidden, "Another suggestion has more votes.");
const BAD_POSITION: Refused = (ErrorCode::BadMessage, "Bad position.");
const NOT_YOUTUBE: Refused = (
    ErrorCode::BadMessage,
    "That is not a link to a YouTube video.",
);
const NO_TITLE: Refused = (ErrorCode::BadMessage, "Say what to watch.");
const NOT_HTTPS: Refused = (ErrorCode::BadMessage, "The link must start with https://.");
const LONG_LINK: Refused = (ErrorCode::BadMessage, "That link is too long.");
const NO_BROWSER: Refused = (ErrorCode::BadMessage, "The TV's browser is not running.");
const FULL: Refused = (
    ErrorCode::BadMessage,
    "The list is full. Remove something first.",
);
const NOT_A_SITE: Refused = (
    ErrorCode::BadMessage,
    "That is not the address of a website.",
);
const NO_FILE: Refused = (
    ErrorCode::BadMessage,
    "That video is not in the TV's folder.",
);
const USE_YOUTUBE: Refused = (
    ErrorCode::BadMessage,
    "YouTube does not play in the TV's browser. Suggest it as a YouTube video.",
);
const USE_COUNTDOWN: Refused = (
    ErrorCode::BadMessage,
    "That service does not play here. Suggest a countdown, and everyone watches on their own account.",
);
const YOUTUBE_OFF: Refused = (
    ErrorCode::BadMessage,
    "YouTube is switched off on this server.",
);

/// The position while paused, or the moment and position it runs from.
#[derive(Debug, Clone, Copy)]
struct Clock {
    playing: bool,
    position_ms: i64,
    /// When the position starts to move: in the future during a count in.
    from: Instant,
}

impl Clock {
    fn paused(now: Instant) -> Clock {
        Clock {
            playing: false,
            position_ms: 0,
            from: now,
        }
    }

    fn at(&self, now: Instant) -> TvClock {
        if !self.playing {
            return TvClock {
                playing: false,
                position_ms: self.position_ms,
                count_in_ms: 0,
            };
        }
        let ms = |d: Duration| u32::try_from(d.as_millis()).unwrap_or(u32::MAX);
        TvClock {
            playing: true,
            position_ms: self.position_ms + i64::from(ms(now.saturating_duration_since(self.from))),
            count_in_ms: ms(self.from.saturating_duration_since(now)),
        }
    }
}

/// Who asks: a person in the TV's call.
#[derive(Debug, Clone, Copy)]
pub struct Asker<'a> {
    pub user_id: &'a str,
    pub moderator: bool,
}

/// What this TV can play besides a countdown card.
#[derive(Debug, Clone, Default)]
pub struct Services {
    /// YouTube videos.
    pub youtube: bool,
    /// The TV's browser, free or already in this call.
    pub browser: bool,
    pub files: Vec<String>,
    /// The browser's `user_id` while it is in this call.
    pub screen: Option<String>,
}

/// One call's TV.
pub struct TvSet {
    /// Tells this TV from a later one in the same room, for the time limit's timer.
    pub token: u64,
    /// What can be suggested, as `voice.rs` last said.
    pub services: Services,
    holder: Option<String>,
    queue: Vec<TvItem>,
    now: Option<TvItem>,
    clock: Clock,
    next_id: u32,
    ends: Instant,
}

/// What a message did to the TV.
#[derive(Debug, PartialEq, Eq)]
pub enum Did {
    /// Tell the call.
    Changed,
    Nothing,
    /// Turn the TV off.
    Off,
}

impl TvSet {
    /// A TV that `by` just turned on: they hold the remote.
    pub fn new(by: &str, token: u64, services: Services, now: Instant) -> TvSet {
        TvSet {
            token,
            services,
            holder: Some(by.into()),
            queue: vec![],
            now: None,
            clock: Clock::paused(now),
            next_id: 1,
            ends: now + TV_LIMIT,
        }
    }

    /// The TV as everyone in a call of `people` sees it at `now`.
    pub fn state(&self, people: usize, now: Instant) -> Tv {
        Tv {
            holder: self.holder.clone(),
            queue: self.queue.clone(),
            now: self.now.clone(),
            clock: self.clock.at(now),
            votes_needed: votes_needed(people),
            ends_in_ms: self.ends.saturating_duration_since(now).as_millis() as i64,
            youtube: self.services.youtube,
            browser: self.services.browser,
            files: self.services.files.clone(),
            screen: self.services.screen.clone(),
        }
    }

    fn holds(&self, who: Asker) -> Result<(), Refused> {
        match &self.holder {
            Some(h) if h == who.user_id => Ok(()),
            _ => Err(NOT_HOLDER),
        }
    }

    /// One message from `who`, in a call with `people` (their ids, `who` included).
    pub fn handle(
        &mut self,
        who: Asker,
        msg: ClientMsg,
        people: &[&str],
        now: Instant,
    ) -> Result<Did, Refused> {
        let me = who.user_id;
        match msg {
            // On already: whoever pressed second sees the TV that is there.
            ClientMsg::TvOn => return Ok(Did::Changed),
            ClientMsg::TvOff => {
                if self.holder.is_some() && !who.moderator {
                    self.holds(who)?;
                }
                return Ok(Did::Off);
            }
            ClientMsg::TvSuggest {
                kind,
                target,
                title,
            } => {
                let (target, title) = self.check_item(kind, &target, &title)?;
                // The same thing twice is one suggestion with one more vote.
                let same = |i: &TvItem| {
                    i.kind == kind
                        && i.target == target
                        && (kind != TvKind::Countdown || i.title == title)
                };
                let id = match self.queue.iter().find(|i| same(i)) {
                    Some(i) => i.id,
                    None if self.queue.len() >= TV_QUEUE_MAX => {
                        return Err(FULL);
                    }
                    None => {
                        let id = self.next_id;
                        self.next_id += 1;
                        self.queue.push(TvItem {
                            id,
                            kind,
                            target,
                            title,
                            by: me.into(),
                            votes: vec![],
                        });
                        id
                    }
                };
                self.vote(me, id, true, people, now)?;
            }
            ClientMsg::TvVote { item_id, on } => return self.vote(me, item_id, on, people, now),
            ClientMsg::TvRemove { item_id } => {
                let i = self.index(item_id)?;
                if self.queue[i].by != me && !who.moderator {
                    self.holds(who)?;
                }
                self.queue.remove(i);
            }
            ClientMsg::TvOpen { item_id } => {
                self.holds(who)?;
                let i = self.index(item_id)?;
                let most = self.queue.iter().map(|i| i.votes.len()).max().unwrap_or(0);
                if self.queue[i].votes.len() < most {
                    return Err(OUTVOTED);
                }
                if self.needs_browser(i) {
                    return Err(NO_BROWSER);
                }
                self.open(i, now);
            }
            ClientMsg::TvClose => {
                self.holds(who)?;
                if self.now.take().is_none() {
                    return Ok(Did::Nothing);
                }
                self.clock = Clock::paused(now);
            }
            ClientMsg::TvPass { user_id } => {
                self.holds(who)?;
                if !people.contains(&user_id.as_str()) {
                    return Err(AWAY);
                }
                self.holder = Some(user_id);
            }
            ClientMsg::TvTake => {
                if self.holder.as_deref() == Some(me) {
                    return Ok(Did::Nothing);
                }
                if self.holder.is_some() && !who.moderator {
                    return Err(NOT_HOLDER);
                }
                self.holder = Some(me.into());
            }
            ClientMsg::TvSet {
                playing,
                position_ms,
            } => {
                self.holds(who)?;
                let Some(on) = &self.now else {
                    return Err((ErrorCode::BadMessage, "Nothing is on."));
                };
                if !(0..=POSITION_MAX_MS).contains(&position_ms) {
                    return Err(BAD_POSITION);
                }
                // A countdown card counts in every time, so that everyone presses play together again.
                let wait = match on.kind {
                    TvKind::Countdown => COUNTDOWN,
                    _ => Duration::ZERO,
                };
                self.clock = Clock {
                    playing,
                    position_ms,
                    from: now + wait,
                };
            }
            // `voice.rs` passes `tv_*` messages only.
            _ => return Err((ErrorCode::BadMessage, "Not a TV message.")),
        }
        Ok(Did::Changed)
    }

    fn index(&self, id: u32) -> Result<usize, Refused> {
        self.queue.iter().position(|i| i.id == id).ok_or(GONE)
    }

    fn vote(
        &mut self,
        me: &str,
        id: u32,
        on: bool,
        people: &[&str],
        now: Instant,
    ) -> Result<Did, Refused> {
        let i = self.index(id)?;
        let votes = &mut self.queue[i].votes;
        match votes.iter().position(|v| v == me) {
            None if on => votes.push(me.into()),
            Some(v) if !on => {
                votes.remove(v);
            }
            _ => return Ok(Did::Nothing),
        }
        // Counted against who is in the call now: a vote of someone who left went with them (`left`).
        let enough = votes.len() >= votes_needed(people.len()) as usize;
        // Without its browser it waits in the list; the holder can open it once the browser is back.
        if enough && !self.needs_browser(i) {
            self.open(i, now);
        }
        Ok(Did::Changed)
    }

    /// Suggestion `i` plays in the TV's browser, which is gone or in another call.
    fn needs_browser(&self, i: usize) -> bool {
        in_browser(self.queue[i].kind) && !self.services.browser
    }

    pub fn holder(&self) -> Option<&str> {
        self.holder.as_deref()
    }

    /// What the TV's browser should show now.
    pub fn in_browser(&self) -> Option<&TvItem> {
        self.now.as_ref().filter(|i| in_browser(i.kind))
    }

    /// The TV's browser went away: what it showed is off.
    pub fn browser_gone(&mut self, now: Instant) {
        if self.in_browser().is_some() {
            self.now = None;
            self.clock = Clock::paused(now);
        }
    }

    /// Open suggestion `i`, in place of what is on.
    fn open(&mut self, i: usize, now: Instant) {
        let item = self.queue.remove(i);
        self.clock = match item.kind {
            // Loads in every player at once, then runs.
            TvKind::Youtube => Clock {
                playing: true,
                position_ms: 0,
                from: now + LOAD,
            },
            // The holder starts it once everyone is ready. The browser has no clock.
            TvKind::Countdown | TvKind::Web | TvKind::File => Clock::paused(now),
        };
        // Opened with the remote lying around: whoever suggested it gets it.
        if self.holder.is_none() {
            self.holder = Some(item.by.clone());
        }
        self.now = Some(item);
    }

    /// `user_id` left the call: their votes and the remote go. Nothing opens because someone left, though fewer
    /// votes are needed then.
    pub fn left(&mut self, user_id: &str) {
        if self.holder.as_deref() == Some(user_id) {
            self.holder = None;
        }
        for i in &mut self.queue {
            i.votes.retain(|v| v != user_id);
        }
    }

    /// A suggestion's target and title as they are kept, or why it is refused.
    fn check_item(
        &self,
        kind: TvKind,
        target: &str,
        title: &str,
    ) -> Result<(String, String), Refused> {
        if target.len() > TV_TARGET_MAX {
            return Err(LONG_LINK);
        }
        let target = target.trim();
        // One line: line breaks and other control characters become spaces.
        let title: String = title
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(TV_TITLE_MAX)
            .collect();
        let title = title.trim();
        match kind {
            TvKind::Youtube if !self.services.youtube => Err(YOUTUBE_OFF),
            TvKind::Youtube => {
                let id = youtube_id(target).ok_or(NOT_YOUTUBE)?;
                let title = if title.is_empty() {
                    "YouTube video"
                } else {
                    title
                };
                Ok((id.into(), title.into()))
            }
            TvKind::Countdown => {
                if title.is_empty() {
                    return Err(NO_TITLE);
                }
                // It becomes a link on everyone's page: https only, never `javascript:` or a file.
                let link = target.starts_with("https://") && !target.contains(char::is_whitespace);
                if !target.is_empty() && !link {
                    return Err(NOT_HTTPS);
                }
                Ok((target.into(), title.into()))
            }
            TvKind::Web | TvKind::File if !self.services.browser => Err(NO_BROWSER),
            TvKind::Web => {
                let target = web_target(target)?;
                let title = if title.is_empty() { &target } else { title };
                let title = title.chars().take(TV_TITLE_MAX).collect();
                Ok((target, title))
            }
            TvKind::File => {
                if !self.services.files.iter().any(|f| f == target) {
                    return Err(NO_FILE);
                }
                let title = if title.is_empty() { target } else { title };
                Ok((target.into(), title.chars().take(TV_TITLE_MAX).collect()))
            }
        }
    }
}

/// More than half of the call.
fn votes_needed(people: usize) -> u32 {
    people as u32 / 2 + 1
}

/// Played by the TV's own browser.
fn in_browser(kind: TvKind) -> bool {
    matches!(kind, TvKind::Web | TvKind::File)
}

/// Sites the TV's browser does not open, with every name under them. YouTube has its own player for each viewer; the
/// others have copy protection, which the browser cannot play and we do not work around. The browser's own policy blocks
/// them too: this is for the words.
const NOT_IN_BROWSER: [(&str, Refused); 14] = [
    ("youtube.com", USE_YOUTUBE),
    ("youtu.be", USE_YOUTUBE),
    ("youtube-nocookie.com", USE_YOUTUBE),
    ("crunchyroll.com", USE_COUNTDOWN),
    ("netflix.com", USE_COUNTDOWN),
    ("disneyplus.com", USE_COUNTDOWN),
    ("hulu.com", USE_COUNTDOWN),
    ("max.com", USE_COUNTDOWN),
    ("hbomax.com", USE_COUNTDOWN),
    ("primevideo.com", USE_COUNTDOWN),
    ("paramountplus.com", USE_COUNTDOWN),
    ("peacocktv.com", USE_COUNTDOWN),
    ("tv.apple.com", USE_COUNTDOWN),
    ("hidive.com", USE_COUNTDOWN),
];

/// A website's address as the TV's browser gets it. Whether the address is on a private network is not checked here: the
/// browser's machine has no route there (ADR 0023), and a name can point anywhere.
fn web_target(target: &str) -> Result<String, Refused> {
    let target = if target.contains("://") {
        target.to_string()
    } else {
        format!("https://{target}")
    };
    let uri: axum::http::Uri = target.parse().map_err(|_| NOT_A_SITE)?;
    let authority = uri.authority().ok_or(NOT_A_SITE)?;
    let host = authority.host().to_ascii_lowercase();
    let host = host.trim_end_matches('.');
    let http = matches!(uri.scheme_str(), Some("http" | "https"));
    // A name before `@` makes one site look like another.
    if !http || authority.as_str().contains('@') || !host.contains('.') {
        return Err(NOT_A_SITE);
    }
    let within = |site: &str| {
        host.strip_suffix(site)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    };
    match NOT_IN_BROWSER.iter().find(|(site, _)| within(site)) {
        Some((_, why)) => Err(*why),
        None => Ok(target),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "aqz-KE-bpKQ";

    /// A link on a page also gets nowhere the vote would not: the browser's own policy has the same sites.
    #[test]
    fn the_browsers_policy_blocks_the_same_sites() {
        let policy: serde_json::Value =
            serde_json::from_str(include_str!("../../../tv/policy.json")).unwrap();
        let blocked = policy["URLBlocklist"].as_array().unwrap();
        for (site, _) in NOT_IN_BROWSER {
            assert!(blocked.iter().any(|b| b == site), "{site}");
        }
    }

    fn who(user_id: &str) -> Asker<'_> {
        Asker {
            user_id,
            moderator: false,
        }
    }

    fn all() -> Services {
        Services {
            youtube: true,
            browser: true,
            files: vec!["bunny.webm".into()],
            screen: None,
        }
    }

    fn suggest(kind: TvKind, target: &str) -> ClientMsg {
        ClientMsg::TvSuggest {
            kind,
            target: target.into(),
            title: String::new(),
        }
    }

    fn youtube(id: &str) -> ClientMsg {
        ClientMsg::TvSuggest {
            kind: TvKind::Youtube,
            target: id.into(),
            title: String::new(),
        }
    }

    fn card(title: &str) -> ClientMsg {
        ClientMsg::TvSuggest {
            kind: TvKind::Countdown,
            target: String::new(),
            title: title.into(),
        }
    }

    fn vote(item_id: u32, on: bool) -> ClientMsg {
        ClientMsg::TvVote { item_id, on }
    }

    fn set(playing: bool, position_ms: i64) -> ClientMsg {
        ClientMsg::TvSet {
            playing,
            position_ms,
        }
    }

    const FOUR: [&str; 4] = ["a", "b", "c", "d"];

    #[test]
    fn more_than_half_opens_it() {
        let t = Instant::now();
        let mut tv = TvSet::new("a", 1, all(), t);
        tv.handle(who("b"), youtube(ID), &FOUR, t).unwrap();
        let s = tv.state(4, t);
        assert_eq!((s.queue.len(), s.votes_needed), (1, 3));
        assert_eq!(s.queue[0].votes, ["b"], "a suggestion is a vote");
        tv.handle(who("c"), vote(1, true), &FOUR, t).unwrap();
        assert!(tv.state(4, t).now.is_none(), "half is not more than half");
        assert_eq!(
            tv.handle(who("c"), vote(1, true), &FOUR, t),
            Ok(Did::Nothing),
            "a second vote by the same person"
        );
        tv.handle(who("d"), vote(1, true), &FOUR, t).unwrap();
        let s = tv.state(4, t);
        assert_eq!(s.now.unwrap().target, ID);
        assert!(s.queue.is_empty());
        assert_eq!(s.holder.as_deref(), Some("a"), "the remote stays");
    }

    #[test]
    fn a_vote_can_be_taken_back_and_leaves_with_its_person() {
        let t = Instant::now();
        let mut tv = TvSet::new("a", 1, all(), t);
        tv.handle(who("b"), card("x"), &FOUR, t).unwrap();
        tv.handle(who("c"), vote(1, true), &FOUR, t).unwrap();
        tv.handle(who("c"), vote(1, false), &FOUR, t).unwrap();
        assert_eq!(tv.state(4, t).queue[0].votes, ["b"]);
        tv.left("b");
        let s = tv.state(3, t);
        assert!(s.queue[0].votes.is_empty() && s.now.is_none());
    }

    #[test]
    fn the_same_link_again_is_a_vote() {
        let t = Instant::now();
        let mut tv = TvSet::new("a", 1, all(), t);
        tv.handle(who("a"), youtube(ID), &FOUR, t).unwrap();
        let link = format!("https://youtu.be/{ID}?si=x");
        tv.handle(who("b"), youtube(&link), &FOUR, t).unwrap();
        let q = tv.state(4, t).queue;
        assert_eq!((q.len(), q[0].votes.len()), (1, 2));
        // Two cards with no link are two things.
        tv.handle(who("a"), card("x"), &FOUR, t).unwrap();
        tv.handle(who("a"), card("y"), &FOUR, t).unwrap();
        assert_eq!(tv.state(4, t).queue.len(), 3);
    }

    #[test]
    fn only_the_holder_controls() {
        let t = Instant::now();
        let mut tv = TvSet::new("a", 1, all(), t);
        tv.handle(who("a"), youtube(ID), &["a"], t).unwrap(); // alone: opens at once
        tv.handle(who("b"), card("x"), &FOUR, t).unwrap();
        for m in [
            set(false, 5),
            ClientMsg::TvClose,
            ClientMsg::TvOpen { item_id: 2 },
            ClientMsg::TvPass {
                user_id: "b".into(),
            },
            ClientMsg::TvTake,
            ClientMsg::TvOff,
        ] {
            assert_eq!(
                tv.handle(who("b"), m.clone(), &FOUR, t),
                Err(NOT_HOLDER),
                "{m:?}"
            );
        }
        let pass = ClientMsg::TvPass {
            user_id: "b".into(),
        };
        tv.handle(who("a"), pass, &FOUR, t).unwrap();
        assert_eq!(
            tv.handle(who("a"), set(false, 5), &FOUR, t),
            Err(NOT_HOLDER)
        );
        tv.handle(who("b"), set(false, 5), &FOUR, t).unwrap();
        assert_eq!(tv.state(4, t).clock.position_ms, 5);
        let away = ClientMsg::TvPass {
            user_id: "zed".into(),
        };
        assert_eq!(tv.handle(who("b"), away, &FOUR, t), Err(AWAY));
    }

    #[test]
    fn a_free_remote_is_taken_and_a_moderator_takes_a_held_one() {
        let t = Instant::now();
        let mut tv = TvSet::new("a", 1, all(), t);
        tv.left("a");
        assert_eq!(tv.state(3, t).holder, None);
        tv.handle(who("b"), ClientMsg::TvTake, &FOUR, t).unwrap();
        let moderator = Asker {
            user_id: "c",
            moderator: true,
        };
        tv.handle(moderator, ClientMsg::TvTake, &FOUR, t).unwrap();
        assert_eq!(tv.state(3, t).holder.as_deref(), Some("c"));
        tv.left("c");
        assert_eq!(
            tv.handle(who("d"), ClientMsg::TvOff, &FOUR, t),
            Ok(Did::Off),
            "anyone, while nobody holds it"
        );
    }

    #[test]
    fn the_holder_opens_only_what_leads() {
        let t = Instant::now();
        let mut tv = TvSet::new("a", 1, all(), t);
        tv.handle(who("a"), card("x"), &FOUR, t).unwrap();
        tv.handle(who("b"), card("y"), &FOUR, t).unwrap();
        tv.handle(who("c"), vote(2, true), &FOUR, t).unwrap();
        let open = |item_id| ClientMsg::TvOpen { item_id };
        assert_eq!(tv.handle(who("a"), open(1), &FOUR, t), Err(OUTVOTED));
        tv.handle(who("a"), open(2), &FOUR, t).unwrap();
        assert_eq!(tv.state(4, t).now.unwrap().title, "y");
        assert_eq!(tv.handle(who("a"), open(2), &FOUR, t), Err(GONE));
    }

    #[test]
    fn a_suggestion_is_removed_by_its_owner_or_the_holder() {
        let t = Instant::now();
        let mut tv = TvSet::new("a", 1, all(), t);
        tv.handle(who("b"), card("x"), &FOUR, t).unwrap();
        tv.handle(who("b"), card("y"), &FOUR, t).unwrap();
        let remove = |item_id| ClientMsg::TvRemove { item_id };
        assert_eq!(tv.handle(who("c"), remove(1), &FOUR, t), Err(NOT_HOLDER));
        tv.handle(who("b"), remove(1), &FOUR, t).unwrap();
        tv.handle(who("a"), remove(2), &FOUR, t).unwrap();
        assert!(tv.state(4, t).queue.is_empty());
    }

    #[test]
    fn the_clock_runs_from_its_count_in() {
        let t = Instant::now();
        let s = Duration::from_secs;
        let mut tv = TvSet::new("a", 1, all(), t);
        tv.handle(who("a"), card("x"), &["a"], t).unwrap();
        assert_eq!(tv.state(1, t + s(9)).clock, TvClock::default());
        tv.handle(who("a"), set(true, 60_000), &["a"], t).unwrap();
        let c = tv.state(1, t + s(1)).clock;
        assert_eq!((c.position_ms, c.count_in_ms), (60_000, 2_000));
        let c = tv.state(1, t + s(13)).clock;
        assert_eq!((c.position_ms, c.count_in_ms), (70_000, 0));
        tv.handle(who("a"), set(false, 70_000), &["a"], t + s(13))
            .unwrap();
        assert_eq!(tv.state(1, t + s(99)).clock.position_ms, 70_000);
        for bad in [-1, POSITION_MAX_MS + 1, i64::MIN] {
            let refused = tv.handle(who("a"), set(true, bad), &["a"], t);
            assert_eq!(refused, Err(BAD_POSITION));
        }
    }

    #[test]
    fn a_youtube_video_skips_without_a_count_in() {
        let t = Instant::now();
        let mut tv = TvSet::new("a", 1, all(), t);
        tv.handle(who("a"), youtube(ID), &["a"], t).unwrap();
        assert_eq!(tv.state(1, t).clock.count_in_ms, 2_000, "time to load");
        tv.handle(who("a"), set(true, 90_000), &["a"], t).unwrap();
        assert_eq!(
            tv.state(1, t).clock,
            TvClock {
                playing: true,
                position_ms: 90_000,
                count_in_ms: 0
            }
        );
    }

    #[test]
    fn youtube_can_be_switched_off() {
        let t = Instant::now();
        let mut tv = TvSet::new("a", 1, Services::default(), t);
        assert!(!tv.state(1, t).youtube);
        assert_eq!(
            tv.handle(who("a"), youtube(ID), &["a"], t),
            Err(YOUTUBE_OFF)
        );
    }

    #[test]
    fn the_browser_opens_websites_and_its_own_files() {
        let t = Instant::now();
        let mut tv = TvSet::new("a", 1, all(), t);
        let mut ask = |kind, target: &str| tv.handle(who("a"), suggest(kind, target), &FOUR, t);
        ask(TvKind::Web, "example.com/a?b=c").unwrap();
        ask(TvKind::File, "bunny.webm").unwrap();
        for bad in [
            "",
            "ftp://example.com",
            "file:///etc/passwd",
            "chrome://policy",
            "https://bank.example@evil.example",
            "https://router/",
            "a b",
        ] {
            assert_eq!(ask(TvKind::Web, bad), Err(NOT_A_SITE), "{bad}");
        }
        for yt in [
            "https://www.youtube.com/watch?v=x",
            "youtu.be/x",
            "https://YouTube.com./",
        ] {
            assert_eq!(ask(TvKind::Web, yt), Err(USE_YOUTUBE), "{yt}");
        }
        assert_eq!(
            ask(TvKind::Web, "https://www.netflix.com"),
            Err(USE_COUNTDOWN)
        );
        ask(TvKind::Web, "https://notnetflix.com").unwrap();
        assert_eq!(ask(TvKind::File, "../etc/passwd"), Err(NO_FILE));
        let q = tv.state(4, t).queue;
        assert_eq!(q[0].target, "https://example.com/a?b=c");
        assert_eq!(q[0].title, q[0].target, "no name: the address");
    }

    #[test]
    fn without_its_browser_a_website_waits() {
        let t = Instant::now();
        let mut tv = TvSet::new("a", 1, all(), t);
        tv.handle(who("a"), suggest(TvKind::Web, "example.com"), &FOUR, t)
            .unwrap();
        tv.services.browser = false;
        for p in ["b", "c"] {
            tv.handle(who(p), vote(1, true), &FOUR, t).unwrap();
        }
        assert!(tv.in_browser().is_none());
        let open = ClientMsg::TvOpen { item_id: 1 };
        assert_eq!(tv.handle(who("a"), open.clone(), &FOUR, t), Err(NO_BROWSER));
        assert_eq!(
            tv.handle(who("a"), suggest(TvKind::Web, "example.org"), &FOUR, t),
            Err(NO_BROWSER)
        );
        tv.services.browser = true;
        tv.handle(who("a"), open, &FOUR, t).unwrap();
        assert_eq!(tv.in_browser().unwrap().target, "https://example.com");
        tv.browser_gone(t);
        assert!(tv.state(4, t).now.is_none());
    }

    #[test]
    fn bad_suggestions_are_refused() {
        let t = Instant::now();
        let mut tv = TvSet::new("a", 1, all(), t);
        let mut ask = |kind, target: &str, title: &str| {
            tv.handle(
                who("a"),
                ClientMsg::TvSuggest {
                    kind,
                    target: target.into(),
                    title: title.into(),
                },
                &FOUR,
                t,
            )
        };
        assert_eq!(
            ask(
                TvKind::Youtube,
                "https://evil.example/watch?v=aqz-KE-bpKQ",
                ""
            ),
            Err(NOT_YOUTUBE)
        );
        assert_eq!(ask(TvKind::Countdown, "", " \n "), Err(NO_TITLE));
        for link in ["javascript:alert(1)", "http://x.example", "https://x y"] {
            assert_eq!(ask(TvKind::Countdown, link, "x"), Err(NOT_HTTPS), "{link}");
        }
        let long = format!("https://{}", "x".repeat(1000));
        assert_eq!(ask(TvKind::Countdown, &long, "x"), Err(LONG_LINK));
        ask(TvKind::Countdown, "", &format!("a\nb{}", "x".repeat(500))).unwrap();
        for i in 1..TV_QUEUE_MAX {
            ask(TvKind::Countdown, "", &i.to_string()).unwrap();
        }
        assert_eq!(ask(TvKind::Countdown, "", "one more"), Err(FULL));
        let q = tv.state(4, t).queue;
        assert_eq!(q[0].title.chars().count(), TV_TITLE_MAX);
        assert!(q[0].title.starts_with("a bx"));
    }
}
