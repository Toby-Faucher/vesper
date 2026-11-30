import { expect, it } from 'vitest';
import { parse } from 'svelte/compiler';
import src from './CallBar.svelte?raw';
import card from './ShareCard.svelte?raw';
import { shareLine } from "../lib/share/line";

// The bar's live regions may only hold words that change on a state change. The connection figure (changes every 2 s
// poll) and the push-to-talk pill (changes on every key press) would be read out over and over.
type Node = { type: string; name?: string; attributes?: { name: string; value: unknown }[]; [k: string]: unknown };
const attr = (n: Node, name: string) => n.attributes?.find((a) => a.name === name)?.value;
const isStatic = (v: unknown, text: string) => Array.isArray(v) && v.length === 1 && v[0].type === 'Text' && v[0].data === text;
function walk(n: unknown, out: Node[]) {
  if (!n || typeof n !== 'object') return;
  if (Array.isArray(n)) return n.forEach((c) => walk(c, out));
  const node = n as Node;
  if (node.type === 'RegularElement') out.push(node);
  for (const [k, v] of Object.entries(node)) if (k !== 'attributes') walk(v, out);
}
const elements: Node[] = [];
walk(parse(src, { modern: true }).fragment, elements);
const used = (n: Node) => JSON.stringify(n.fragment).match(/"name":"(\w+)"/g)?.map((m) => m.slice(8, -1)) ?? [];

it('live_regions_hold_words_only', () => {
  const live = elements.filter((n) => isStatic(attr(n, 'role'), 'status'));
  expect(live.length).toBeGreaterThan(0);
  for (const n of live) {
    expect(used(n)).not.toContain('qFigure');
    expect(used(n)).not.toContain('qText');
  }
  expect(live.some((n) => used(n).includes('qWords'))).toBe(true);
  const ptt = elements.filter((n) => JSON.stringify(attr(n, 'class') ?? '').includes('ptt '));
  expect(ptt).toHaveLength(1);
  // Neither the pill nor anything inside it is live.
  const inside: Node[] = [];
  walk(ptt[0].fragment, inside);
  for (const n of [ptt[0], ...inside]) expect(attr(n, 'role')).toBeUndefined();
});

// No DOM in the tests, so the share controls are checked in the markup.
it('share_button_is_in_group_calls_only_and_the_card_replaces_it_while_sharing', () => {
  expect(src).toMatch(/\{#if room\?\.kind !== 'dm'\}\s*\{#if shares\.mine\}\s*<ShareCard/);
  expect(src).toMatch(/<IconButton icon=\{monitorUp\} label="Share screen" tip="up"/);
  expect(src).toContain('<ShareDialog');
});
it('share_card_shows_stop_and_the_watchers_outside_any_live_region', () => {
  const parts: Node[] = [];
  walk(parse(card, { modern: true }).fragment, parts);
  expect(card).toContain('>Stop<');
  expect(card).toContain('shareLine(');
  for (const n of parts) expect(attr(n, 'role')).toBeUndefined();
  expect(shareLine({ width: 1920, height: 1080, fps: 60, kbps: 8000, watchers: 2 })).toBe('1920x1080 · 60 fps · 8 Mbps · 2 watching');
});

import ib from '../lib/ui/c/IconButton.svelte?raw';
import app from '../app.css?raw';
import tile from './ShareTile.svelte?raw';
import presence from './PresenceList.svelte?raw';

it('mute_and_deafen_keep_their_icon_and_draw_a_slash', () => {
  // deafen mutes too, so its slash draws on both icons (shownMuted)
  expect(src).toContain('const mutedNow = $derived(shownMuted(voice));');
  expect(src).toContain('{@render slashed(I.mic, mutedNow)}</IconButton>');
  expect(src).toContain('{@render slashed(I.headphones, voice.deafened)}</IconButton>');
  expect(ib).toContain('{#if children}{@render children()}');
  // the slash is a dash drawn over --dur-slash; app.css's reduced-motion rule makes it instant
  expect(src).toMatch(/\.slash \{[^}]*stroke-dashoffset: 1;[^}]*transition: stroke-dashoffset var\(--dur-slash\)/);
});

it('talking_while_muted_shakes_the_mic_once_and_shows_the_hint_over_it', () => {
  expect(src).toMatch(/class:shake=\{shaking\}/);
  expect(src).toMatch(/\.shake \{ animation: shake var\(--dur-shake\) var\(--ease-out\) 1; \}/);
  // the hint lives over the button now, not in the status line (one message, not two)
  expect(src).not.toMatch(/notice = \$derived\([^\n]*MUTED_SPEECH/);
  expect(src).toMatch(/<span class="bub" class:on=\{voice\.mutedSpeech\} role="status">/);
  // a folded bar opens for it, so the hint is never hidden in the pill
  expect(src).toContain('!notice && !voice.mutedSpeech');
});

it('speaking_marks_are_state_with_no_motion', () => {
  const bar = app.split('\n').filter((l) => l.includes('.name-bar'));
  expect(bar.length).toBeGreaterThan(0);
  for (const l of bar) expect(l).not.toMatch(/transition|animation/);
  expect(presence).toContain('class="name-bar');
  expect(tile).toContain('<span class="name-bar">{u.display_name}</span>');
  const edge = tile.split('\n').find((l) => l.includes(".tile[data-speaking='true']"))!;
  expect(edge).toContain('var(--accent)');
  expect(tile).not.toMatch(/\.tile \{[^}]*transition/);
});
