//! The emoji picker's standard emoji and its Recent list, read at build time from the web app's
//! `web/src/lib/emoji-sets.ts` (each tab's emoji with the words search matches) and `web/src/lib/emoji-recent.ts`
//! (QUICK and the cap), so the two apps never drift. The Recent list itself lives in the desktop settings.

use std::sync::OnceLock;

use unicode_segmentation::UnicodeSegmentation;

const SETS_TS: &str = include_str!("../../web/src/lib/emoji-sets.ts");
const RECENT_TS: &str = include_str!("../../web/src/lib/emoji-recent.ts");

/// One standard emoji and its search words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Std {
    pub ch: &'static str,
    pub words: Vec<&'static str>,
}

/// Each tab's emoji, in order: (tab, emoji), as the web's `SETS`.
pub fn sets() -> &'static [(&'static str, Vec<Std>)] {
    static SETS: OnceLock<Vec<(&str, Vec<Std>)>> = OnceLock::new();
    SETS.get_or_init(|| parse_sets(SETS_TS))
}

/// The tab names, in order (`TABS`).
pub fn tabs() -> impl Iterator<Item = &'static str> {
    sets().iter().map(|(t, _)| *t)
}

/// One tab's emoji; none for an unknown tab.
pub fn set(tab: &str) -> &'static [Std] {
    sets()
        .iter()
        .find(|(t, _)| *t == tab)
        .map_or(&[], |(_, s)| s.as_slice())
}

/// `RAW`'s entries: a line `  Name: \`` opens a tab, its emoji follow split by `|` and newlines, and `\`,` closes it.
fn parse_sets(ts: &'static str) -> Vec<(&'static str, Vec<Std>)> {
    let Some((_, raw)) = ts.split_once("const RAW") else {
        return vec![];
    };
    let raw = raw.split_once("\n};").map_or(raw, |r| r.0);
    let mut out: Vec<(&str, Vec<Std>)> = vec![];
    for line in raw.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_suffix(": `") {
            out.push((name, vec![]));
            continue;
        }
        let Some((_, list)) = out.last_mut() else {
            continue;
        };
        let line = line.strip_suffix("`,").unwrap_or(line);
        for item in line.split('|').map(str::trim).filter(|i| !i.is_empty()) {
            let mut parts = item.split(' ');
            if let Some(ch) = parts.next() {
                list.push(Std {
                    ch,
                    words: parts.filter(|w| !w.is_empty()).collect(),
                });
            }
        }
    }
    out
}

/// The first word of a standard emoji, for the picker's foot ("👍 thumbs").
pub fn word_of(e: &str) -> Option<&'static str> {
    sets()
        .iter()
        .flat_map(|(_, s)| s)
        .find(|s| s.ch == e)
        .and_then(|s| s.words.first().copied())
}

/// Every standard emoji whose words match `query` (lower case, no colons): a word that starts with it, then the rest
/// that contain it (`searchStd`).
pub fn search(query: &str) -> Vec<&'static str> {
    if query.is_empty() {
        return vec![];
    }
    let all = || sets().iter().flat_map(|(_, s)| s);
    let starts: Vec<&Std> = all()
        .filter(|e| e.words.iter().any(|w| w.starts_with(query)))
        .collect();
    let has = all().filter(|e| !starts.contains(e) && e.words.iter().any(|w| w.contains(query)));
    starts.iter().copied().chain(has).map(|e| e.ch).collect()
}

/// A single symbol typed in the search (one grapheme, not a letter, a digit, `_` or `:`): the picker offers it first,
/// so any emoji can be used.
pub fn typed(v: &str) -> Option<&str> {
    let s = v.trim();
    let mut g = s.graphemes(true);
    let one = g.next()?;
    if g.next().is_some() {
        return None;
    }
    let mut cs = one.chars();
    let single = cs.next().filter(|_| cs.next().is_none());
    match single {
        Some(c) if c.is_alphanumeric() || c == '_' || c == ':' => None,
        _ => Some(s),
    }
}

/// The Recent tab before any pick (`QUICK`).
pub fn quick() -> &'static [&'static str] {
    static QUICK: OnceLock<Vec<&str>> = OnceLock::new();
    QUICK.get_or_init(|| {
        RECENT_TS
            .lines()
            .find_map(|l| l.strip_prefix("export const QUICK = ["))
            .and_then(|l| l.split_once(']'))
            .map(|(list, _)| {
                list.split(',')
                    .map(|s| s.trim().trim_matches('\''))
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// How many picks Recent keeps (`MAX_RECENT_EMOJI`).
pub fn max_recent() -> usize {
    static MAX: OnceLock<usize> = OnceLock::new();
    *MAX.get_or_init(|| {
        RECENT_TS
            .lines()
            .find_map(|l| l.strip_prefix("export const MAX_RECENT_EMOJI = "))
            .and_then(|n| n.trim_end_matches(';').parse().ok())
            .unwrap_or(24)
    })
}

/// A stored Recent list made safe: no empty or overlong entries (40 bytes, as the web), no repeats, at most
/// [`max_recent`].
pub fn clean_recent(list: &mut Vec<String>) {
    let mut seen = std::collections::HashSet::new();
    list.retain(|e| !e.is_empty() && e.len() <= 40 && seen.insert(e.clone()));
    list.truncate(max_recent());
}

/// Puts `e` (a symbol or a `:name:`) first in `list` and keeps [`max_recent`] (`pushRecentEmoji`).
pub fn push_recent(list: &mut Vec<String>, e: &str) {
    list.retain(|x| x != e);
    list.insert(0, e.to_string());
    clean_recent(list);
}

/// What the Recent tab shows: the picks, else QUICK.
pub fn recent_or_quick(list: &[String]) -> Vec<String> {
    if list.is_empty() {
        quick().iter().map(|s| s.to_string()).collect()
    } else {
        list.to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_web_sets_parse_whole() {
        let names: Vec<_> = tabs().collect();
        assert_eq!(
            names,
            [
                "People",
                "Nature",
                "Food",
                "Activities",
                "Things",
                "Symbols"
            ]
        );
        let n: usize = sets().iter().map(|(_, s)| s.len()).sum();
        // Every item of RAW: count the `|` and line breaks between them in the source.
        let raw = SETS_TS.split_once("const RAW").unwrap().1;
        let raw = raw.split_once("\n};").unwrap().0;
        let items: usize = raw
            .lines()
            .map(str::trim)
            .skip(1) // the rest of `const RAW ... = {`
            .filter(|l| !l.is_empty() && !l.ends_with(": `"))
            .map(|l| l.matches('|').count() + 1)
            .sum();
        assert_eq!(n, items, "a line of emoji-sets.ts did not parse");
        assert!(n >= 400, "{n}");
        for (_, s) in sets() {
            for e in s {
                assert!(!e.words.is_empty(), "{} has words", e.ch);
                assert!(!e.ch.contains('`') && !e.ch.is_empty());
            }
        }
        let first = &set("People")[0];
        assert_eq!(first.ch, "😀");
        assert_eq!(first.words, ["grinning", "smile", "happy"]);
        assert_eq!(set("Symbols").last().unwrap().ch, "🚩");
        assert!(set("Nope").is_empty());
        assert_eq!(word_of("👍"), Some("thumbs"));
    }

    #[test]
    fn search_puts_word_starts_first() {
        let r = search("heart");
        assert!(r.contains(&"❤️") && r.contains(&"😍"));
        let thumbs = search("thumb");
        assert_eq!(&thumbs[..2], ["👍", "👎"]);
        // 🧊 "ice" starts with it; 🍚 "rice" only contains it, so it comes later.
        let pos = |q: &str, e: &str| search(q).iter().position(|x| *x == e);
        assert!(pos("ice", "🧊").unwrap() < pos("ice", "🍚").unwrap());
        assert!(search("").is_empty());
        assert!(search("zzzqqq").is_empty());
    }

    #[test]
    fn one_symbol_typed_is_offered() {
        assert_eq!(typed(" 🦩 "), Some("🦩"));
        assert_eq!(typed("👍🏽"), Some("👍🏽"));
        assert_eq!(typed("🏳️‍🌈"), Some("🏳️‍🌈"));
        assert_eq!(typed("→"), Some("→"));
        assert_eq!(typed("a"), None);
        assert_eq!(typed("7"), None);
        assert_eq!(typed(":"), None);
        assert_eq!(typed("🦩🦩"), None);
        assert_eq!(typed(""), None);
    }

    #[test]
    fn recent_keeps_the_last_picks_first() {
        assert_eq!(quick(), ["👍", "😂", "❤️", "🎉", "😮", "😢"]);
        assert_eq!(max_recent(), 24);
        assert_eq!(recent_or_quick(&[]).len(), 6);
        let mut l = vec![];
        push_recent(&mut l, "👍");
        push_recent(&mut l, ":sambruh:");
        push_recent(&mut l, "👍");
        assert_eq!(l, ["👍", ":sambruh:"]);
        for i in 0..30 {
            push_recent(&mut l, &format!(":e{i}:"));
        }
        assert_eq!(l.len(), 24);
        assert_eq!(l[0], ":e29:");
        let mut bad = vec![String::new(), "x".repeat(41), "🙂".into(), "🙂".into()];
        clean_recent(&mut bad);
        assert_eq!(bad, ["🙂"]);
    }
}
