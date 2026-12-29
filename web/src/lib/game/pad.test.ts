import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { AGAIN_MS, padName, pick, playPad, POLL_MS, Sender, state, type PadLike } from './pad';

const pad = (pressed: number[] = [], axes = [0, 0, 0, 0], over: Partial<PadLike> = {}): PadLike => ({
  id: 'Pad One (STANDARD GAMEPAD Vendor: 045e Product: 02ea)', connected: true, mapping: 'standard', axes,
  buttons: Array.from({ length: 17 }, (_, i) => ({ pressed: pressed.includes(i), value: pressed.includes(i) ? 1 : 0 })), ...over,
});
const read = (m: Uint8Array) => {
  const v = new DataView(m.buffer);
  return { seq: v.getUint32(0, true), buttons: v.getUint16(4, true), lt: m[6], rt: m[7], sticks: [8, 10, 12, 14].map((i) => v.getInt16(i, true)) };
};

function channel() {
  const sent: Uint8Array[] = [];
  return { sent, readyState: 'open' as RTCDataChannelState, bufferedAmount: 0, send: (m: unknown) => void sent.push(m as Uint8Array) };
}

describe('the pad on the wire', () => {
  it('has the buttons, the triggers and the sticks, up as positive', () => {
    const c = channel();
    new Sender(c).look(pad([0, 7, 12], [0.5, -1, 0, 1]), 0);
    expect(c.sent[0]).toHaveLength(16);
    expect(read(c.sent[0])).toEqual({ seq: 1, buttons: 0x1001, lt: 0, rt: 255, sticks: [16384, 32767, 0, -32767] });
  });

  it('never has the Guide button, and takes odd values as they can be', () => {
    expect([...state(pad([16]))]).toEqual(Array(12).fill(0));
    expect([...state(pad([], [NaN]))]).toEqual(Array(12).fill(0));
  });

  it('goes out on a change at once, else ten times a second, and not into a full or a closed channel', () => {
    const c = channel();
    const s = new Sender(c);
    s.look(pad(), 0);
    s.look(pad(), AGAIN_MS - 1);
    expect(c.sent).toHaveLength(1);
    s.look(pad([0]), AGAIN_MS - 1);
    expect(c.sent).toHaveLength(2);
    s.look(pad([0]), 2 * AGAIN_MS);
    expect(c.sent).toHaveLength(3);
    c.bufferedAmount = 1000;
    s.look(pad(), 2 * AGAIN_MS + 1);
    c.bufferedAmount = 0;
    c.readyState = 'closing';
    s.look(pad(), 2 * AGAIN_MS + 2);
    expect(c.sent).toHaveLength(3);
    // What could not go is not taken as sent.
    c.readyState = 'open';
    s.look(pad(), 2 * AGAIN_MS + 3);
    expect(read(c.sent[3])).toMatchObject({ seq: 4, buttons: 0 });
  });
});

it('plays with the first pad whose buttons the browser knows', () => {
  const odd = pad([], [], { mapping: '' });
  const two = pad([], [], { id: 'two' });
  expect(pick([null, odd, two, pad()])).toBe(two);
  expect(pick([null, odd])).toBeUndefined();
  expect(padName(pad().id)).toBe('Pad One');
  expect(padName('')).toBe('Gamepad');
});

describe('while I play', () => {
  let focus = true;
  let on: Record<string, () => void>;
  beforeEach(() => {
    vi.useFakeTimers();
    focus = true;
    on = {};
    const target = { addEventListener: (t: string, f: () => void) => (on[t] = f), removeEventListener: (t: string) => delete on[t] };
    vi.stubGlobal('document', { ...target, hasFocus: () => focus, visibilityState: 'visible' });
    vi.stubGlobal('window', target);
    vi.stubGlobal('navigator', { getGamepads: () => [pad([0])] });
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it('lets go when the window loses the focus, and at the end', () => {
    const c = channel();
    const names: (string | null)[] = [];
    const stop = playPad(c, (n) => names.push(n));
    expect(names).toEqual(['Pad One']);
    const buttons = () => read(c.sent.at(-1)!).buttons;
    expect(buttons()).toBe(0x1000);
    focus = false;
    on.blur();
    expect(buttons()).toBe(0);
    focus = true;
    vi.advanceTimersByTime(POLL_MS);
    expect(buttons()).toBe(0x1000);
    stop();
    expect(buttons()).toBe(0);
    expect(Object.keys(on)).toEqual([]);
    const n = c.sent.length;
    vi.advanceTimersByTime(1000);
    expect(c.sent).toHaveLength(n);
  });
});
