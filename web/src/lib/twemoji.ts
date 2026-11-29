// Standard emoji drawn as Twemoji pictures (jdecked/twemoji, CC-BY 4.0, fetched by scripts/fetch-twemoji.sh into
// /twemoji/). Each picture loads when it is first shown, so the app's own size does not grow. The text stays the Unicode
// character (the picture's alt), so copy and paste, search and notifications see the emoji itself. A picture that does
// not load (a new emoji, or a build without the pictures) shows the character instead.

/** One emoji: a flag pair, a keycap, or a pictograph with its modifiers and ZWJ joins. */
const EMOJI =
  /\p{RI}\p{RI}|[#*0-9]️?⃣|\p{Extended_Pictographic}(?:️|\p{EMod})?(?:‍\p{Extended_Pictographic}(?:️|\p{EMod})?)*/gu;

/** Twemoji's file name for an emoji: its code points in hex, joined by `-`; without a ZWJ the FE0F selectors go. */
export function twemojiFile(ch: string): string {
  const s = ch.includes('‍') ? ch : ch.replace(/️/g, '');
  return [...s].map((c) => c.codePointAt(0)!.toString(16)).join('-');
}

export const twemojiUrl = (ch: string) => `/twemoji/${twemojiFile(ch)}.svg`;

/** Text cut into plain runs (strings) and emoji ({ e }). A text with no emoji is one run, the string itself. */
export function splitEmoji(text: string): (string | { e: string })[] {
  const out: (string | { e: string })[] = [];
  let at = 0;
  for (const m of text.matchAll(EMOJI)) {
    // A digit, # or * alone matches only as part of a keycap; a bare pictograph like © needs FE0F to be an emoji. One
    // that is an emoji by default (✋ ☕ ⚡ ⭐) does not.
    if (/^[©®‼-㊙]$/u.test(m[0]) && !/^\p{Emoji_Presentation}$/u.test(m[0])) continue;
    if (m.index > at) out.push(text.slice(at, m.index));
    out.push({ e: m[0] });
    at = m.index + m[0].length;
  }
  if (at < text.length) out.push(text.slice(at));
  return out;
}

/** Pictures that failed to load: shown as text from then on (one failure per page load, not one per row). */
export const failed = new Set<string>();

/** Whether `s` is exactly one emoji (a reaction or a picker cell), so it can be drawn as a picture. */
export function isEmoji(s: string): boolean {
  const p = splitEmoji(s);
  return p.length === 1 && typeof p[0] !== 'string';
}
