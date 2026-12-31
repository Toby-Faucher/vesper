// Fails when the built app passes its gzip budgets. Five numbers count (Rulings of 2026-11-01):
// - first load JS: the entry chunk in dist/index.html, its modulepreloads and every chunk they import statically;
// - the largest lazy chunk: any other JS file (dynamic import() chunks and the workers);
// - the sum of all JS in dist/assets;
// - first load CSS: the stylesheets dist/index.html links (Vite puts the CSS of the entry's static chunks there; a lazy
//   chunk's CSS loads with that chunk), and the sum of all CSS.
// The wasm and the model live in dist/dsp, not dist/assets, so they are not counted.
// Raise a budget on purpose, in the same commit as the change that needs it.
import { readdirSync, readFileSync } from 'node:fs';
import { gzipSync } from 'node:zlib';
import { posix } from 'node:path';
import { pathToFileURL } from 'node:url';

// History: the budget was one summed JS number (29.5 kB on 2026-10-30, 73.7 kB at Task 6) against an estimated 80 kB
// ceiling. On 2026-11-01 (Task 6 fix round) it became first load / lazy chunk / sum / CSS, because with lazy chunks
// the sum is not what a user waits for. Measured then: first load 52.9, largest lazy 6.0, sum 73.7, css 8.1 kB.
// Ruling #2 (2026-11-01, UI Task 9 fix round): CSS is judged like JS, first load 12 and sum 20 (measured 11.1 then).
// 2026-11-14 (v1.8.0, Toby): all JS 170 to 200 and all CSS 20 to 24. Both sums began as estimates, not measurements; only
// lazy code adds to them and the first-load ratchet guards what people wait for. Measured 170.2 kB JS and 20.0 kB CSS
// with inline media and prefetch on intent. The sums stay as a backstop against a large library landing by accident.
// 2026-11-29 (3.0 rc feedback, Toby via the master agent): all JS 200 to 220, for lazy code only (the emoji picker's search
// words took it to 199.0); the first-load budget and its ratchet stay.
// 2026-12-28: all JS 220 to 224, for lazy code only, the TV's panel (theater mode and its menu): main measured 219.7, this 220.3.
// The first-load budget and its ratchet stay.
// 2026-12-31: all CSS 24 to 38 for the Ink theme, which only someone who turns it on loads (styles/ink, about 14 kB, most of it
// shape outlines); the first-load CSS stays at 10.6. All JS 224 to 225 for its setting and loader: 223.2 to 224.2.
export const BUDGET_GZIP_KB = { first: 70, lazy: 35, sum: 225, cssFirst: 12, css: 38 };
// The ratchet: first load may not grow back. Trimmed on 2026-11-01 (#88) from 68.8 to 55.9 kB; the limit is that plus
// 1 kB. Lower it when the first load shrinks; raise it only on purpose, in the commit that needs it, and say why.
// 2026-11-03: 56.9 to 57.5 for direct messages (the DM list in state.ts, the sidebar section and row, findRoom); measured
// 57.0 on the dev machine and 57.2 in CI, whose gzip output is a little larger.
// 2026-11-03: 57.5 to 57.9 for v1.6.0 (the DM sort, the ring state and its small shell hook, the DM switch); measured 57.6 on
// the dev machine, so CI is expected near 57.8.
// 2026-11-03: 57.9 to 58.9 for the color scheme and styles (scheme.ts, the style loader, the light accent roles); measured 58.4
// on the dev machine, so CI is expected near 58.6. The light block adds 0.3 kB to the first load CSS (8.3 to 8.6).
// 2026-11-09: 58.9 to 59.8 for screen share (the shares state, which the shell reads, and the share messages in the call
// subscription); measured 59.3 on the dev machine. The sending code stays in the lazy call-stack chunk.
// 2026-11-09: 59.8 to 60.4 for the sharer UI (the share cue and its two tones, the cut notice, the sidebar share icon and the
// two new icons the first chunk keeps); measured 60.0 on the dev machine against 59.3 before,
// so CI is expected near 60.2. The dialog and card are lazy.
// 2026-11-10: 58.9 to 59.3 on main for staying in a call after a dropped socket (the rejoin in voice.svelte.ts and its
// notice in RoomView); measured 58.8 on the dev machine and 59.0 in CI. Merged here, 60.4 to 60.8: measured 60.4 on the
// dev machine, so CI is expected near 60.6.
// 2026-11-14: 60.8 to 61.4 for v1.8.0 prefetch on intent (intent.ts with its pointer velocity listener, and the hooks on
// the sidebar rows, the cog and the account button, which are in the first chunk); measured 61.1 on the dev machine and
// just over 61.2 in CI.
// 2026-11-14: 61.4 to 61.6 for v1.8.1, the intent cue (the data-intent mark in intent.ts, for the sidebar rows) and
// roomOrder in keys.ts (the shell and the neighbour prefetch share the sidebar order); measured 61.28 on the dev machine
// against 61.11 before, so CI is expected near 61.45. The viewer's video code and its icon stay in the lazy chat chunk.
// 2026-11-14: 61.6 to 61.9 for v1.8.2 "What's new" (the version check in whats-new.ts and its effect in the shell); measured
// 61.60 on the dev machine against 61.32 before, so CI is expected near 61.75. The notes and the dialog are a lazy chunk.
// 2026-11-15: 61.9 to 62.4 for v2.2.0 (@everyone and @here in the mention list, upload retries, the lowered-share
// notice and the selection token); measured 62.0 on the dev machine, so CI is expected near 62.2.
// 2026-11-16: 62.4 to 62.9 for v2.4 resume (the heartbeat in signaling.ts, the resume path in voice.svelte.ts and the
// banner's call check, all in the shell's socket and call store); measured 62.4 on the dev machine and 62.6 in CI.
// 2026-11-28: 62.9 to 63.1 for the timed force-mute (its end time in the call flags and the call store); measured 62.8 on
// the dev machine and 63.0 in CI. The person card's lengths and the notice text are in a lazy chunk (force-mute.ts).
// 2026-11-29: 63.1 to 63.9 for the 3.0 glow colour (glow() in accent.ts: sRGB to Oklab and back, so the glow follows the
// accent from the first paint, and its matrices do not compress); measured 63.5 on the dev machine and 63.7 in CI.
// 2026-11-29: 63.9 to 64.3 for the soundboard (sound-claim.ts, the sound_play hand-off in voice.svelte.ts, the
// sounds_changed hand-off in the shell's socket and the Sounds icon); measured 63.92 on the dev machine against 63.57
// before, so CI is expected near 64.1. The board, its store and Admin > Sounds are lazy chunks.
// 2026-11-29: 64.3 to 64.5 for polls (3.0): `poll_updated` in the chat state, which the session applies to every socket
// message; the poll card, the vote and the dialog stay in the chat chunk. Measured 64.06 on the dev machine on top of the
// soundboard, and CI reads about 0.25 kB more, so 64.3 left no room.
// 2026-11-29: 64.5 to 65.0 for the 3.0 motion work, raised once for both motion sets (the master agent's limit for it).
// What grew in first load, measured on the dev machine (CI reads about 0.2 kB more): motion A, the selection pill's
// marker (#290, about +0.06), the voice rows' join and leave stub (#291, +0.04), the room list spotlight's attach (#294,
// +0.06) and the typing state (#304, +0.04); motion B, the call's sunrise mount and the speaking name bar (#292, +0.08)
// and the pointer light on buttons (#295, +0.06); #297 moved the missing-page strings out (-0.01). The motion code itself
// is in motion-late.ts, which loads with anime.js after the first load; the reactions, the switcher, the room switch,
// the sun, the slash, the face, the doorway and the welcome steps are lazy. Lower it again if a trim lands.
// 2026-12-28: 65.0 to 65.5 for a share's sound (ADR 0021): 64.7 to 65.1. The call's own state holds the sender, the switch
// and each share's volume and mute; the capture, the texts and the controls are in the call chunk.
// 2026-12-31: 65.5 to 66.0 for the theme slot (theme.ts, read before the first paint): 65.3 to 65.6. A theme itself is lazy.
export const RATCHET_GZIP_KB = { first: 66.0 };

// Static imports and re-exports in a built chunk: `import{a as b}from"./x.js"`, `import"./x.js"`, `export*from"./x.js"`.
// import("./x.js") is dynamic and left out: the `(` cannot follow `import` here.
const STATIC = /\b(?:import|export)\s*(?:[\w$*{}\s,]*?\bfrom\s*)?["']([^"']+\.js)["']/g;

/** Paths (relative to dist, like "assets/index.js") of the JS a first visit loads before anything is clicked. */
export function firstLoad(dist) {
  const html = readFileSync(posix.join(dist, 'index.html'), 'utf8');
  const roots = [...html.matchAll(/<(?:script[^>]*\bsrc|link[^>]*rel="modulepreload"[^>]*\bhref)="\/?([^"]+\.js)"/g)];
  const seen = new Set();
  const todo = roots.map((m) => m[1]);
  while (todo.length) {
    const f = todo.pop();
    if (seen.has(f)) continue;
    seen.add(f);
    for (const m of readFileSync(posix.join(dist, f), 'utf8').matchAll(STATIC)) {
      if (m[1].startsWith('.')) todo.push(posix.join(posix.dirname(f), m[1]));
    }
  }
  return seen;
}

/** Paths of the stylesheets a first visit loads: the ones dist/index.html links. */
export function firstCss(dist) {
  const html = readFileSync(posix.join(dist, 'index.html'), 'utf8');
  return new Set([...html.matchAll(/<link[^>]*rel="stylesheet"[^>]*\bhref="\/?([^"]+\.css)"/g)].map((m) => m[1]));
}

/** Gzip sizes in bytes: { first, lazy (largest), lazyName, sum, cssFirst, css }. */
export function measure(dist) {
  const first = firstLoad(dist);
  const css = firstCss(dist);
  const r = { first: 0, lazy: 0, lazyName: '', sum: 0, cssFirst: 0, css: 0 };
  for (const name of readdirSync(posix.join(dist, 'assets'))) {
    const f = `assets/${name}`;
    const n = gzipSync(readFileSync(posix.join(dist, f))).length;
    if (name.endsWith('.css')) r.css += n;
    if (css.has(f)) r.cssFirst += n;
    if (!name.endsWith('.js')) continue;
    r.sum += n;
    if (first.has(f)) r.first += n;
    else if (n > r.lazy) Object.assign(r, { lazy: n, lazyName: name });
  }
  return r;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const r = measure(new URL('../dist/', import.meta.url).pathname);
  let bad = false;
  for (const [k, max] of Object.entries(BUDGET_GZIP_KB)) {
    const kb = r[k] / 1024;
    const cap = Math.min(max, RATCHET_GZIP_KB[k] ?? Infinity);
    const label = { first: 'first load js', lazy: `largest lazy js (${r.lazyName})`, sum: 'all js', cssFirst: 'first load css', css: 'all css' }[k];
    console.log(`${label}: ${kb.toFixed(1)} kB gzip (budget ${max}${cap < max ? `, ratchet ${cap}` : ''})`);
    if (kb > cap) bad = true;
  }
  if (bad) console.error('size-check: over budget');
  process.exit(bad ? 1 : 0);
}
