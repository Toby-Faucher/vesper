//! Vesper TV (ADR 0022): a call's shared TV. People suggest things and vote, one person holds the remote, and the server
//! keeps the clock everyone follows. Every change goes out as the whole [`Tv`], so a client never has to patch one.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Most suggestions one TV holds.
pub const TV_QUEUE_MAX: usize = 20;
/// Longest title of a suggestion, in characters.
pub const TV_TITLE_MAX: usize = 120;
/// Longest target of a suggestion, in bytes.
pub const TV_TARGET_MAX: usize = 1000;

/// What a suggestion is, which decides how it is watched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TvKind {
    /// A YouTube video. `target` is its id. Each viewer has YouTube's own player; the server only shares the clock.
    Youtube,
    /// "3, 2, 1, play" for something each person starts on their own account. `target` is a link to it, or empty.
    Countdown,
    /// A website in the TV's browser. `target` is its address. Needs `Tv.browser`.
    Web,
    /// A video file in the TV's own folder. `target` is one of `Tv.files`. Needs `Tv.browser`.
    File,
}

/// One suggestion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TvItem {
    /// Unique within this TV.
    pub id: u32,
    pub kind: TvKind,
    pub target: String,
    /// What the person who suggested it called it.
    pub title: String,
    /// Who suggested it (`user_id`).
    pub by: String,
    /// Who voted for it (`user_id`s).
    pub votes: Vec<String>,
}

/// A tab of the TV's browser, as its machine last said.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TvTab {
    /// Unique while the browser runs.
    pub id: u32,
    /// The page's title. Empty until it has one.
    pub title: String,
    /// The page's address, or the plain name of a file in `Tv.files`.
    pub url: String,
    /// The one on the screen. The others are frozen and silent.
    pub active: bool,
}

/// What to do with a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TvTabTo {
    Show,
    /// Closing the last one closes what is on.
    Close,
}

/// Where playback is, as of the moment the server sent it. It holds relative times only, so a client never needs the
/// server's wall clock: it starts its own from here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TvClock {
    pub playing: bool,
    #[ts(type = "number")]
    pub position_ms: i64,
    /// While playing: how long until the position starts to move (the "3, 2, 1"). 0 once it moves.
    pub count_in_ms: u32,
}

/// A call's TV.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Tv {
    /// Who holds the remote (`user_id`). None: anyone in the call may take it.
    pub holder: Option<String>,
    /// Suggestions, oldest first.
    pub queue: Vec<TvItem>,
    /// What is on. Its votes are the ones it had when it opened.
    pub now: Option<TvItem>,
    pub clock: TvClock,
    /// Votes a suggestion needs to open on its own: more than half of the people in the call.
    pub votes_needed: u32,
    /// The TV turns itself off after this long.
    #[ts(type = "number")]
    pub ends_in_ms: i64,
    /// This server can look YouTube videos up, so `youtube` can be suggested.
    pub youtube: bool,
    /// The TV's browser is there, so `web` and `file` can be suggested.
    pub browser: bool,
    /// The video files the TV's browser can open.
    pub files: Vec<String>,
    /// While the TV's browser is in this call: its `user_id`, whose screen share is its picture and sound.
    pub screen: Option<String>,
    /// The browser's tabs while it is on, in the order they came. None: nothing is on in it, or its machine is from before tabs.
    #[serde(default)]
    pub tabs: Option<Vec<TvTab>>,
    /// Most tabs the browser takes. With this many a new one is not opened.
    #[serde(default)]
    pub tabs_max: u32,
}

/// The YouTube video id in `s`: the id itself, or a link to a video on youtube.com, youtu.be or youtube-nocookie.com.
pub fn youtube_id(s: &str) -> Option<&str> {
    let s = s.trim();
    let valid = |id: &str| {
        id.len() == 11
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    if valid(s) {
        return Some(s);
    }
    let rest = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
        .unwrap_or(s);
    let (host, path) = rest.split_once('/')?;
    let host = host.to_ascii_lowercase();
    let host = host
        .strip_prefix("www.")
        .or_else(|| host.strip_prefix("m."))
        .or_else(|| host.strip_prefix("music."))
        .unwrap_or(&host);
    let path = path.split('#').next().unwrap_or("");
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let id = match host {
        "youtu.be" => path.split('/').next(),
        "youtube.com" | "youtube-nocookie.com" => match path.split_once('/') {
            Some(("shorts" | "live" | "embed" | "v", id)) => id.split('/').next(),
            _ if path == "watch" => query.split('&').find_map(|p| p.strip_prefix("v=")),
            _ => None,
        },
        _ => None,
    };
    id.filter(|id| valid(id))
}

#[cfg(test)]
mod tests {
    use super::youtube_id;

    #[test]
    fn youtube_links_give_the_id() {
        for s in [
            "aqz-KE-bpKQ",
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
            "https://www.youtube.com/watch?list=PL1&v=aqz-KE-bpKQ&t=30s",
            "youtube.com/watch?v=aqz-KE-bpKQ#x",
            "https://youtu.be/aqz-KE-bpKQ?si=abc",
            "https://m.youtube.com/shorts/aqz-KE-bpKQ",
            "https://www.youtube.com/live/aqz-KE-bpKQ?feature=share",
            " https://www.youtube-nocookie.com/embed/aqz-KE-bpKQ ",
        ] {
            assert_eq!(youtube_id(s), Some("aqz-KE-bpKQ"), "{s}");
        }
    }

    #[test]
    fn other_text_is_not_a_video() {
        for s in [
            "",
            "https://www.youtube.com/",
            "https://www.youtube.com/watch?v=short",
            "https://www.youtube.com/watch?v=aqz-KE-bpK%22",
            "https://evil.example/watch?v=aqz-KE-bpKQ",
            "https://youtube.com.evil.example/watch?v=aqz-KE-bpKQ",
            "https://evil.example/youtube.com/watch?v=aqz-KE-bpKQ",
            "https://youtu.be/aqz-KE-bpKQextra",
        ] {
            assert_eq!(youtube_id(s), None, "{s}");
        }
    }
}
