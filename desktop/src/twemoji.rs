//! Standard emoji drawn as Twemoji pictures (`web/src/lib/twemoji.ts`): jdecked/twemoji, CC-BY 4.0, the 72 px PNGs that
//! `scripts/fetch-twemoji.sh --desktop` puts in `desktop/assets/twemoji` and `build.rs` bundles. The text stays the
//! Unicode character, so copying, search and notifications see the emoji itself. An emoji with no picture (a newer
//! one, or a build without the folder) is drawn as text, as before.

use std::sync::LazyLock;

use regex::Regex;

include!(concat!(env!("OUT_DIR"), "/twemoji.rs"));

/// One emoji: a flag pair, a keycap, or a pictograph with its modifiers and ZWJ joins (the web's `EMOJI`).
static EMOJI: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\p{Regional_Indicator}\p{Regional_Indicator}|[#*0-9]\x{FE0F}?\x{20E3}|\p{Extended_Pictographic}(?:\x{FE0F}|\p{Emoji_Modifier})?(?:\x{200D}\p{Extended_Pictographic}(?:\x{FE0F}|\p{Emoji_Modifier})?)*",
    )
    .expect("emoji pattern")
});

/// A pictograph that is an emoji by default (✋ ☕ ⚡ ⭐), with no FE0F needed.
static PRESENTATION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\p{Emoji_Presentation}$").expect("presentation pattern"));

/// Twemoji's file name for an emoji: its code points in hex, joined by `-`; without a ZWJ the FE0F selectors go.
pub fn file_name(e: &str) -> String {
    let zwj = e.contains('\u{200d}');
    e.chars()
        .filter(|&c| zwj || c != '\u{fe0f}')
        .map(|c| format!("{:x}", c as u32))
        .collect::<Vec<_>>()
        .join("-")
}

/// A piece of text: plain (`Text`) or one emoji (`Emoji`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Piece<'a> {
    Text(&'a str),
    Emoji(&'a str),
}

/// Text cut into plain runs and emoji, in order. A text with no emoji is one run; an empty text is none.
pub fn split(text: &str) -> Vec<Piece<'_>> {
    let mut out = vec![];
    let mut at = 0;
    for m in EMOJI.find_iter(text) {
        // A bare pictograph in the old symbol range (©, ®, ‼ to ㊙) needs FE0F to be an emoji, unless it is one by
        // default (✋ ☕ ⚡ ⭐).
        let s = m.as_str();
        let mut cs = s.chars();
        if let (Some(c), None) = (cs.next(), cs.next())
            && ('\u{a9}'..='\u{3299}').contains(&c)
            && (c == '\u{a9}' || c == '\u{ae}' || c >= '\u{203c}')
            && !PRESENTATION.is_match(s)
        {
            continue;
        }
        if m.start() > at {
            out.push(Piece::Text(&text[at..m.start()]));
        }
        out.push(Piece::Emoji(s));
        at = m.end();
    }
    if at < text.len() {
        out.push(Piece::Text(&text[at..]));
    }
    out
}

/// Whether `s` is exactly one emoji (a reaction or a picker cell).
pub fn is_emoji(s: &str) -> bool {
    matches!(split(s).as_slice(), [Piece::Emoji(_)])
}

/// The bundled picture of an emoji, PNG bytes; `None` when this build has none for it.
pub fn png(e: &str) -> Option<&'static [u8]> {
    let name = file_name(e);
    TWEMOJI
        .binary_search_by(|(n, _)| (*n).cmp(name.as_str()))
        .ok()
        .map(|i| TWEMOJI[i].1)
}

/// How many pictures this build carries (0 without the folder).
pub fn count() -> usize {
    TWEMOJI.len()
}

#[cfg(test)]
mod tests {
    //! The cases of `web/src/lib/twemoji.test.ts`.
    use super::Piece::{Emoji, Text};
    use super::*;

    #[test]
    fn names_files_like_twemoji_does() {
        assert_eq!(file_name("👍"), "1f44d");
        assert_eq!(file_name("❤️"), "2764", "FE0F goes without a ZWJ");
        assert_eq!(file_name("👍🏽"), "1f44d-1f3fd");
        assert_eq!(file_name("👨‍👩‍👧"), "1f468-200d-1f469-200d-1f467");
        assert_eq!(file_name("❤️‍🔥"), "2764-fe0f-200d-1f525", "kept with a ZWJ");
        assert_eq!(file_name("🇫🇷"), "1f1eb-1f1f7");
        assert_eq!(file_name("1️⃣"), "31-20e3");
    }

    #[test]
    fn cuts_text_into_runs_and_emoji() {
        assert_eq!(
            split("hi 👋 there 👨‍👩‍👧!"),
            [
                Text("hi "),
                Emoji("👋"),
                Text(" there "),
                Emoji("👨‍👩‍👧"),
                Text("!")
            ]
        );
        assert_eq!(split("plain text 123 #1"), [Text("plain text 123 #1")]);
        assert_eq!(split("🇫🇷🇩🇪"), [Emoji("🇫🇷"), Emoji("🇩🇪")]);
        assert_eq!(split("a 1️⃣ b"), [Text("a "), Emoji("1️⃣"), Text(" b")]);
        // © and ® without FE0F are text.
        assert_eq!(split("© 2026 ®"), [Text("© 2026 ®")]);
        assert_eq!(split("©️"), [Emoji("©️")]);
        // Emoji by default in that range need no FE0F; ↔ and ✔ do.
        assert_eq!(
            split("✋☕⚡⭐"),
            [Emoji("✋"), Emoji("☕"), Emoji("⚡"), Emoji("⭐")]
        );
        assert_eq!(split("↔ ✔"), [Text("↔ ✔")]);
        assert_eq!(split(""), []);
        assert!(is_emoji("👍🏽") && !is_emoji("👍 ") && !is_emoji("a"));
    }

    #[test]
    fn every_emoji_in_a_long_hostile_text_is_linear() {
        // Twice the text takes about twice the time (the pattern is built first, outside the timing). A ratio, not a
        // bound, so a debug build on a busy machine still tells linear from quadratic.
        assert_eq!(split("👍"), [Emoji("👍")]);
        let time = |n: usize| {
            let s = "👍a".repeat(n);
            let t = std::time::Instant::now();
            assert_eq!(split(&s).len(), 2 * n);
            t.elapsed().as_secs_f64()
        };
        let (one, two) = (time(25_000), time(50_000));
        assert!(two < one * 4., "{one} s for 25k, {two} s for 50k");
    }

    /// With the folder (CI fetches it), the pictures are bundled, sorted and found; without it, none are.
    #[test]
    fn the_bundle_is_sorted_and_found_by_name() {
        assert!(TWEMOJI.windows(2).all(|w| w[0].0 < w[1].0));
        if count() > 0 {
            assert_eq!(png("👍").map(|b| &b[1..4]), Some(&b"PNG"[..]));
            assert_eq!(png("❤️").map(|b| &b[1..4]), Some(&b"PNG"[..]));
        } else {
            assert_eq!(png("👍"), None);
        }
    }
}
