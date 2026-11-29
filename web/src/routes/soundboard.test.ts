import { expect, it } from 'vitest';
import src from './Soundboard.svelte?raw';
import tokens from '../styles/tokens.css?raw';

// The pads (3.0 motion, idea 10). No DOM in the tests, so the markup and the styles are checked.
const css = src.slice(src.indexOf('<style>'));
const rule = (sel: string) => css.split('\n').find((l) => l.trimStart().startsWith(sel)) ?? '';

it('a_pad_presses_down_4px_and_its_floor_shrinks', () => {
  expect(css).toMatch(/\.clip \{[^}]*box-shadow: 0 5px 0 var\(--pad-floor\)/);
  expect(rule('.clip:active, .clip.down')).toMatch(/transform: translateY\(4px\); box-shadow: 0 1px 0 var\(--pad-floor\)/);
  expect(css).toMatch(/transition: transform var\(--dur-press\)/);
  expect(src).toContain('class:down={down === s.id}'); // Alt+n presses it too
  expect(tokens).toMatch(/--dur-press: 70ms/);
});

it('the_led_is_lit_for_the_clip_and_the_bar_fills_once_over_its_length', () => {
  expect(rule('.on .led')).toContain('var(--accent)');
  expect(src).toMatch(/\{#if on\}\{#key sounds\.playStart\}<i class="bar" style:--clip="\{sounds\.playMs\}ms"/);
  expect(rule('.bar')).toMatch(/animation: fill var\(--clip\) linear 1 forwards/);
  // reduced motion keeps only the LED
  expect(css).toMatch(/prefers-reduced-motion: reduce\) \{ \.bar \{ display: none; \} \}/);
  // screen readers hear "playing" instead of seeing the LED
  expect(src).toContain('<span class="sr-only">, playing</span>');
});
