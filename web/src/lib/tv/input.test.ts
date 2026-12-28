import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { TvInput } from '../gen/TvInput';
import { Input } from './input';

describe('the remote', () => {
  let sent: TvInput[];
  let i: Input;
  beforeEach(() => {
    vi.useFakeTimers();
    sent = [];
    i = new Input((m) => sent.push(m));
  });
  afterEach(() => void vi.useRealTimers());

  it('sends at most 50 moves a second, and always the last one', () => {
    for (let ms = 0; ms < 1000; ms++) {
      vi.advanceTimersByTime(1);
      i.move({ x: ms / 1000, y: 0 });
    }
    vi.advanceTimersByTime(100);
    expect(sent.length).toBeGreaterThan(40);
    expect(sent.length).toBeLessThanOrEqual(52);
    expect(sent.at(-1)).toEqual({ type: 'move', x: 0.999, y: 0 });
  });

  it('presses where the pointer is, once', () => {
    vi.advanceTimersByTime(100);
    i.move({ x: 0, y: 0 });
    i.move({ x: 0.1, y: 0 });
    i.button({ x: 0.2, y: 0 }, 0, true);
    i.button({ x: 0.2, y: 0 }, 0, true);
    vi.advanceTimersByTime(100);
    expect(sent.slice(1)).toEqual([{ type: 'move', x: 0.2, y: 0 }, { type: 'button', button: 0, down: true }]);
    i.button({ x: 0, y: 0 }, 3, true); // the mouse's back button is the page's
    expect(sent.length).toBe(3);
  });

  it('adds small wheel moves up to a step', () => {
    for (let n = 0; n < 5; n++) i.scroll(0, 30, 0);
    expect(sent).toEqual([{ type: 'wheel', dx: 0, dy: 1 }]);
    i.scroll(0, -5, 1); // Firefox counts in lines: 50 left over, 167 up
    expect(sent.at(-1)).toEqual({ type: 'wheel', dx: 0, dy: -1 });
    i.scroll(0, 1e6, 0);
    expect(sent.at(-1)).toEqual({ type: 'wheel', dx: 0, dy: 10 });
  });

  it('takes characters and editing keys only', () => {
    for (const k of ['a', 'é', '€', '😀', 'Enter', 'Shift']) expect(i.key(k, true), k).toBe(true);
    for (const k of ['F5', 'Meta', 'Dead', 'AudioVolumeUp', 'Alt']) expect(i.key(k, true), k).toBe(false);
    expect(sent.length).toBe(6);
  });

  it('lets go of everything it holds', () => {
    i.key('Shift', true);
    i.button({ x: 0, y: 0 }, 0, true);
    i.key('b', true);
    i.key('b', false);
    sent.length = 0;
    i.release();
    expect(sent).toEqual([{ type: 'key', key: 'Shift', down: false }, { type: 'button', button: 0, down: false }]);
    expect(i.key('Shift', false)).toBe(true); // comes up later: nothing more to send
    i.release();
    expect(sent.length).toBe(2);
  });
});
