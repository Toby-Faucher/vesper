import { afterEach, beforeEach, expect, it, vi } from 'vitest';
vi.mock('animejs/waapi', () => ({ waapi: {} }));
import { spotlight } from './motion-late';

// The spotlight (motion-late.ts) in node: a stand-in list element, <html>'s dataset, matchMedia and requestAnimationFrame are stubbed.
let reduce = false;
const root = { dataset: {} as Record<string, string> };
let frames: (() => void)[] = [];
const flush = () => { const f = frames; frames = []; f.forEach((x) => x()); };

beforeEach(() => {
  frames = [];
  root.dataset = {};
  reduce = false;
  vi.stubGlobal('document', { documentElement: root });
  vi.stubGlobal('matchMedia', () => ({ matches: reduce }));
  vi.stubGlobal('requestAnimationFrame', (f: () => void) => frames.push(f));
  vi.stubGlobal('cancelAnimationFrame', () => (frames = []));
});
afterEach(() => vi.unstubAllGlobals());

const list = () => {
  const on: Record<string, (e: unknown) => void> = {};
  const props: Record<string, string> = {};
  const el = {
    dataset: {} as Record<string, string>,
    style: { setProperty: (k: string, v: string) => (props[k] = v) },
    addEventListener: (k: string, f: (e: unknown) => void) => (on[k] = f),
    removeEventListener: (k: string) => delete on[k],
  };
  const stop = spotlight(el as unknown as HTMLElement);
  const move = (x: number, y: number, pointerType = 'mouse') => on.pointermove?.({ clientX: x, clientY: y, pointerType });
  return { el, props, on, stop, move };
};

it('follows_the_pointer_once_a_frame_and_goes_out_when_it_leaves', () => {
  const l = list();
  l.move(10, 20);
  l.move(30, 40);
  expect(frames).toHaveLength(1); // one write per frame, the latest position
  flush();
  expect(l.props).toEqual({ '--spot-x': '30px', '--spot-y': '40px' });
  expect('spot' in l.el.dataset).toBe(true);
  l.on.pointerleave({});
  expect('spot' in l.el.dataset).toBe(false);
});

it('is_off_in_a_call_under_reduced_motion_and_for_touch', () => {
  const l = list();
  root.dataset.call = '';
  l.move(1, 1);
  delete root.dataset.call;
  reduce = true;
  l.move(1, 1);
  reduce = false;
  l.move(1, 1, 'touch');
  expect(frames).toHaveLength(0);
  expect(l.props).toEqual({});
});

it('a_call_starting_under_the_pointer_puts_it_out', () => {
  const l = list();
  l.move(5, 5);
  flush();
  root.dataset.call = '';
  l.move(6, 6);
  expect('spot' in l.el.dataset).toBe(false);
});

it('detaching_removes_the_listeners', () => {
  const l = list();
  l.stop();
  expect(Object.keys(l.on)).toEqual([]);
});
