//! Custom emoji in the composer. Each known `:name:` in the text box becomes one private use char, which the box draws
//! as the emoji's picture, one emoji wide (the vendored gpui-component's `InputState::set_pictures`). The text sent,
//! kept as a draft or copied has `:name:` again. A name gets its char the first time it is needed and keeps it for
//! the run of the app, so undo and redo, which put chars back, always mean the same emoji.
use std::collections::HashMap;
use std::ops::Range;

use crate::markdown::emoji_spans;

/// The first char handed out. The private use area runs to U+F8FF: 6400 names, and a group has at most 200.
const FIRST: u32 = 0xE000;
const LAST: u32 = 0xF8FF;

#[derive(Default)]
pub struct EmojiChars {
    by_name: HashMap<String, char>,
    names: Vec<String>,
}

impl EmojiChars {
    /// The char of `name`, handed out on first use. None once the area is used up.
    pub fn char_for(&mut self, name: &str) -> Option<char> {
        if let Some(&c) = self.by_name.get(name) {
            return Some(c);
        }
        let c = char::from_u32(FIRST + self.names.len() as u32).filter(|c| *c as u32 <= LAST)?;
        self.by_name.insert(name.to_string(), c);
        self.names.push(name.to_string());
        Some(c)
    }

    /// The name a char stands for.
    pub fn name_of(&self, c: char) -> Option<&str> {
        let i = (c as u32).checked_sub(FIRST)? as usize;
        self.names.get(i).map(String::as_str)
    }

    /// The chars handed out, with their names.
    pub fn all(&self) -> impl Iterator<Item = (char, &str)> {
        self.by_name.iter().map(|(n, c)| (*c, n.as_str()))
    }

    /// `text` with each emoji char written as its `:name:`: what is sent, kept or copied.
    pub fn expand(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for c in text.chars() {
            match self.name_of(c) {
                Some(n) => {
                    out.push(':');
                    out.push_str(n);
                    out.push(':');
                }
                None => out.push(c),
            }
        }
        out
    }

    /// `text` with every `:name:` that `known` has turned into its char: a draft put back in the box.
    pub fn compress(&mut self, text: &str, known: impl Fn(&str) -> bool) -> String {
        let mut out = text.to_string();
        for (r, c) in self.spots(text, &known).into_iter().rev() {
            out.replace_range(r, c.encode_utf8(&mut [0; 4]));
        }
        out
    }

    /// The `:name:`s to turn into chars after an edit: known ones that touch the caret (byte offset), so a name just
    /// closed or just completed. An edit away from a `:name:` left as text (an undo) leaves it as text.
    pub fn to_convert(
        &mut self,
        text: &str,
        caret: usize,
        known: impl Fn(&str) -> bool,
    ) -> Vec<(Range<usize>, char)> {
        self.spots(text, &known)
            .into_iter()
            .filter(|(r, _)| r.start <= caret && caret <= r.end)
            .collect()
    }

    fn spots(&mut self, text: &str, known: &impl Fn(&str) -> bool) -> Vec<(Range<usize>, char)> {
        emoji_spans(text)
            .into_iter()
            .filter(|(_, n)| known(n))
            .filter_map(|(r, n)| Some((r, self.char_for(&n)?)))
            .collect()
    }
}

/// `r` (byte offsets in `text`) in UTF-16 units, as the input handler counts.
pub fn utf16_range(text: &str, r: &Range<usize>) -> Range<usize> {
    let u = |b: usize| text[..b].encode_utf16().count();
    u(r.start)..u(r.end)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KNOWN: [&str; 2] = ["fire", "pog"];
    fn known(n: &str) -> bool {
        KNOWN.contains(&n)
    }

    #[test]
    fn names_keep_their_char_and_read_back() {
        let mut e = EmojiChars::default();
        assert_eq!(e.char_for("fire"), Some('\u{e000}'));
        assert_eq!(e.char_for("pog"), Some('\u{e001}'));
        assert_eq!(e.char_for("fire"), Some('\u{e000}'));
        assert_eq!(e.name_of('\u{e001}'), Some("pog"));
        assert_eq!(e.name_of('\u{e002}'), None);
        assert_eq!(e.name_of('a'), None);
        // Every char is 3 bytes, as the box needs.
        assert_eq!('\u{e000}'.len_utf8(), 3);
        assert_eq!(char::from_u32(LAST).unwrap().len_utf8(), 3);
        assert_eq!(e.expand("hi \u{e000}\u{e001}!"), "hi :fire::pog:!");
        assert_eq!(
            e.expand("\u{e005} stays"),
            "\u{e005} stays",
            "a char never handed out is kept"
        );
    }

    #[test]
    fn a_draft_goes_in_with_its_pictures_and_comes_back_the_same() {
        let mut e = EmojiChars::default();
        let draft = "a :fire: `:pog:` :nope: **:pog:**\nb:fire: 10:30:45";
        let boxed = e.compress(draft, known);
        assert_eq!(
            boxed,
            "a \u{e000} `:pog:` :nope: **\u{e001}**\nb:fire: 10:30:45"
        );
        assert_eq!(e.expand(&boxed), draft);
    }

    #[test]
    fn only_a_name_at_the_caret_turns() {
        let mut e = EmojiChars::default();
        let t = "x :fire: and :pog:";
        assert_eq!(
            e.to_convert(t, t.len(), known),
            [(13..18, '\u{e001}')],
            "the colon just typed"
        );
        assert_eq!(
            e.to_convert(t, 5, known),
            [(2..8, '\u{e000}')],
            "a name completed inside"
        );
        assert!(
            e.to_convert(t, 10, known).is_empty(),
            "away from both: an undone picture stays text"
        );
        assert!(e.to_convert("a :nope:", 8, known).is_empty());
    }

    #[test]
    fn utf16_counts_as_the_input_does() {
        let t = "é😀 :fire:";
        assert_eq!(utf16_range(t, &(7..13)), 4..10);
    }
}
