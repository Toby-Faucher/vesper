import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { CASCADE, onScreen, roomSwitch } from './room-switch';

// room-switch.ts in node: the list, its rows and the pane are stand-ins; <html>'s dataset, matchMedia and the tokens are stubbed.
let reduce = false;
const root = { dataset: {} as Record<string, string> };
const TOKENS: Record<string, string> = { '--dur-2': '160ms', '--ease-out': 'cubic-bezier(0.2, 0, 0, 1)' };
beforeEach(() => {
  reduce = false;
  root.dataset = {};
  vi.stubGlobal('document', { documentElement: root });
  vi.stubGlobal('matchMedia', () => ({ matches: reduce }));
  vi.stubGlobal('getComputedStyle', () => ({ getPropertyValue: (n: string) => TOKENS[n] ?? '' }));
});
afterEach(() => vi.unstubAllGlobals());

type Call = [unknown, KeyframeAnimationOptions];
const el = (top = 0, h = 40) => { const calls: Call[] = []; return { calls, getBoundingClientRect: () => ({ top, bottom: top + h }), animate: (k: unknown, o: KeyframeAnimationOptions) => calls.push([k, o]) }; };
// A 400 px list with rows 40 px apart from y = -80 (two above the fold) down to 880 (twelve below the first on screen).
const scene = (n = 25) => {
  const rows = Array.from({ length: n }, (_, i) => el(-80 + i * 40));
  const header = el(), composer = el();
  const pane = { querySelector: (q: string) => (q === 'header' ? header : q === '[data-composer]' ? composer : null) };
  const list = { ...el(0, 400), closest: () => pane, querySelectorAll: () => rows };
  return { rows, header, composer, list: list as unknown as HTMLElement & { calls: Call[] } };
};

it('the_header_and_composer_fade_and_the_rows_on_screen_rise_newest_first_24ms_apart', () => {
  const { rows, header, composer, list } = scene();
  roomSwitch(list);
  expect(header.calls[0]).toEqual([{ opacity: [0, 1] }, { duration: 160, easing: TOKENS['--ease-out'] }]);
  expect(composer.calls).toHaveLength(1);
  const moved = rows.map((r, i) => [i, r.calls[0]?.[1].delay] as const).filter(([, d]) => d !== undefined);
  // On screen: rows 2 to 11 (y 0 to 360); nine move, the newest (11) first.
  expect(moved.map(([i]) => i)).toEqual([3, 4, 5, 6, 7, 8, 9, 10, 11]);
  expect(rows[11].calls[0][1]).toMatchObject({ delay: 48, fill: 'backwards' });
  expect(rows[10].calls[0][1].delay).toBe(72);
  expect(rows[11].calls[0][1].duration).toBeCloseTo(176);
  expect(list.calls).toHaveLength(0);
});

it('in_a_call_nothing_moves_and_under_reduced_motion_the_pane_fades_in_100ms', () => {
  root.dataset.call = '';
  let s = scene();
  roomSwitch(s.list);
  expect([...s.rows, s.header, s.list].every((x) => x.calls.length === 0)).toBe(true);
  delete root.dataset.call;
  reduce = true;
  s = scene();
  roomSwitch(s.list);
  expect(s.list.calls).toEqual([[{ opacity: [0, 1] }, { duration: 100, easing: TOKENS['--ease-out'] }]]);
  expect(s.rows.every((r) => r.calls.length === 0)).toBe(true);
});

it('on_screen_keeps_at_most_nine_newest_first', () => {
  const rows = Array.from({ length: 20 }, (_, i) => el(i * 10, 10));
  const got = onScreen(rows, { top: 0, bottom: 1000 });
  expect(got).toHaveLength(CASCADE);
  expect(got[0]).toBe(rows[19]);
});
