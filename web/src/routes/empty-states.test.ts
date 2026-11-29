import { expect, it } from 'vitest';
import face from '../lib/ui/c/Face.svelte?raw';
import gone from './Gone.svelte?raw';
import shell from './Shell.svelte?raw';
import timeline from './Timeline.svelte?raw';
import search from './SearchDialog.svelte?raw';
import signup from './Signup.svelte?raw';

// 3.0 motion, ideas 4 and 15. No DOM in the tests, so the markup and the script are checked.
it('the_face_keeps_the_tuned_math_of_the_mockup', () => {
  for (const line of [
    'const MAX_YAW = 0.62, MAX_PITCH = 0.42;',
    'const K = 90; // spring stiffness; damping 2*sqrt(K) = critical',
    's.vy += (-K * (s.yaw - s.ty) - d * s.vy) * dt; s.yaw += s.vy * dt;',
    's.ty = MAX_YAW * Math.tanh(dx / k);',
    "e.setAttribute('rx', f(rx * (0.55 + 0.45 * face * Math.cos(yaw) / Math.max(0.3, Math.cos(yaw)))));",
    "grad.setAttribute('cx', f(40 + 22 * Math.sin(yaw)) + '%');",
    'raf = still ? 0 : requestAnimationFrame(step);', // the loop stops when the face is still
  ]) expect(face).toContain(line);
});

it('the_face_holds_still_in_a_call_and_under_reduced_motion', () => {
  expect(face).toContain('const still = $derived(voice.joined);');
  expect(face).toContain("if (!svg || still) return;"); // no pointer listener, no loop
  expect(face).toMatch(/\.still \.eye \{ animation: none; \}/); // no blink
  expect(face).toMatch(/prefers-reduced-motion: reduce\) \{ \.eye \{ animation: none; \} \}/);
  expect(face).toContain('if (reduce) { s.yaw = s.ty; s.pitch = s.tp; draw(s.yaw, s.pitch); return; }'); // it looks, without moving
});

it('the_face_is_on_the_empty_room_no_search_results_and_the_dead_invite', () => {
  expect(timeline).toMatch(/<Face size=\{56\} \/><\/span><p class="text-base font-medium text-fg">No messages yet\.<\/p>/);
  expect(search).toMatch(/<Face size=\{56\} \/><\/span>\s*<p>No messages found\.<\/p>/);
  expect(signup).toContain('{#if badLink}<div class="mb-3"><Face size={64} /></div>{/if}');
});

it('a_bad_link_shows_the_doorway_lazily_and_its_sign_swings_but_not_in_a_call', () => {
  expect(shell).toContain("{#await import('./Gone.svelte') then m}<m.default room />{/await}");
  expect(shell).toContain("{#await import('./Gone.svelte') then m}<m.default />{/await}");
  expect(shell).not.toMatch(/^\s*import Gone/m);
  expect(gone).toContain('if (!art || voice.joined) return;');
  expect(gone).toContain('tilt = -Math.max(-14, Math.min(14, (e.clientX - (r.left + r.width / 2)) / 20));');
  expect(gone).toMatch(/\.sign \{ transform-origin: 75px 60px; transition: transform var\(--dur-swing\) var\(--ease-swing\); \}/);
});
