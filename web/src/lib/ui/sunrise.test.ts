import { expect, it } from 'vitest';
import src from '../../routes/Sun.svelte?raw';
import shell from '../../routes/Shell.svelte?raw';
import tokens from '../../styles/tokens.css?raw';
import { sun } from './sunrise';

it('the_band_breathes_while_connecting_and_rises_once_on_connect', () => {
  let s = sun(null, { connecting: true, joined: false });
  expect(s).toBe('breathe');
  s = sun(s, { connecting: false, joined: true });
  expect(s).toBe('rise');
  expect(sun(s, { connecting: false, joined: true })).toBe('rise'); // until the animation ends
  expect(sun(null, { connecting: false, joined: true })).toBeNull(); // then still: no second rise in the call
});

it('under_reduced_motion_the_call_comes_up_with_no_rise_and_nothing_animates', () => {
  expect(sun('breathe', { connecting: false, joined: true, reduced: true })).toBeNull();
  expect(sun(null, { connecting: true, joined: false, reduced: true })).toBe('breathe'); // a still band
  expect(src).toMatch(/prefers-reduced-motion: reduce\) \{ \.sun \{ animation: none; \} \}/);
  expect(src).toContain('reduced: reduced()');
});

it('a_failed_join_or_a_leave_just_stops', () => {
  expect(sun('breathe', { connecting: false, joined: false })).toBeNull();
  expect(sun('rise', { connecting: false, joined: false })).toBeNull();
});

it('a_reconnect_breathes_again_and_rises_when_back', () => {
  let s = sun(null, { connecting: true, joined: true }); // reconnecting: still joined
  expect(s).toBe('breathe');
  s = sun(s, { connecting: false, joined: true });
  expect(s).toBe('rise');
});

it('only_opacity_and_transform_move_and_the_rise_plays_once', () => {
  const css = src.slice(src.indexOf('<style>'));
  const frames = css.split('\n').filter((l) => l.trim().startsWith('@keyframes'));
  expect(frames).toHaveLength(2);
  for (const l of frames) for (const m of l.matchAll(/([a-z-]+):/g)) expect(['opacity', 'transform']).toContain(m[1]);
  expect(css).toMatch(/\[data-sun='rise'\][^}]*animation:[^;]*var\(--dur-sunrise\)[^;]*1 /);
  expect(shell).toMatch(/class="panel relative isolate/); // the sun's z-index -1 stays inside the pane
  expect(shell).toContain('<m.Sun />');
  expect(tokens).toContain('--sun-band:');
  expect(tokens).toContain('--sun-rise:');
});
