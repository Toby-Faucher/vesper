import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Sound } from './gen/Sound';

// session.svelte reads location and history when it loads.
vi.stubGlobal('location', { pathname: '/', search: '', hash: '', protocol: 'http:', host: 'x' });
vi.stubGlobal('history', { pushState: () => {}, replaceState: () => {}, state: null });
let session: typeof import('./session.svelte').session;
let S: typeof import('./sounds.svelte');
beforeAll(async () => {
  ({ session } = await import('./session.svelte'));
  S = await import('./sounds.svelte');
});

const clip = (id: number, name = `clip ${id}`): Sound => ({ id, name, duration_ms: 1000, added_by: 'a'.repeat(32), version: `v${id}` });

describe('the soundboard store', () => {
  let sent: unknown[];
  let clock = Date.now();
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime((clock += 600_000)); // the store's budget and its last play are per page: each test starts long after
    sent = [];
    session.sig = { send: (m: unknown) => sent.push(m) } as unknown as typeof session.sig;
    S.onSoundsMsg({ type: 'sounds_changed', sounds: [clip(1, 'bruh'), clip(2, 'nice')] });
    globalThis.fetch = vi.fn(async () => new Response(new Uint8Array([1, 2, 3])));
  });
  afterEach(() => {
    vi.useRealTimers();
    session.sig = null;
  });

  it('keeps the list from sounds_changed and ignores other messages', () => {
    expect(S.sounds.list.map((s) => s.name)).toEqual(['bruh', 'nice']);
    S.onSoundsMsg({ type: 'pong' });
    expect(S.sounds.list.length).toBe(2);
  });

  it('asks the server, and plays only when the server says so, at this browser\'s clip volume', async () => {
    S.playSound(2);
    expect(sent).toEqual([{ type: 'play_sound', sound_id: 2 }]);
    const played: [number, number][] = [];
    const player = { clip: async (data: ArrayBuffer, gain: number) => (played.push([data.byteLength, gain]), 1.5) };
    S.setClipVolume(50);
    await S.heard({ type: 'sound_play', sound_id: 2, user_id: 'b'.repeat(32) }, player);
    expect(played).toEqual([[3, 0.25]]);
    expect(S.sounds.playing).toBe(2);
    expect(S.sounds.playMs).toBe(1500); // the pad's bar fills over the clip's real length
    const n = S.sounds.playStart;
    vi.advanceTimersByTime(1500);
    expect(S.sounds.playing).toBeNull();
    await S.heard({ type: 'sound_play', sound_id: 2, user_id: 'b'.repeat(32) }, player);
    expect(S.sounds.playStart).toBe(n + 1); // a replay starts the bar again
  });

  it('stops at the budget without sending, and says how long to wait', () => {
    for (let i = 0; i < 4; i++) S.playSound(1);
    expect(sent.length).toBe(3);
    expect(S.sounds.notice).toMatch(/Too many clips\. Wait \d s\./);
  });

  it('takes a call error as its own only just after a play', () => {
    expect(S.claimSoundError('rate_limited')).toBe(false); // no play asked: a call error
    S.playSound(1);
    expect(S.claimSoundError('room_full')).toBe(false); // not a soundboard code
    expect(S.claimSoundError('rate_limited')).toBe(true);
    expect(S.sounds.notice).toBe('Too many clips. Wait a moment.');
    expect(S.claimSoundError('rate_limited')).toBe(false); // claimed once
    S.playSound(1);
    vi.advanceTimersByTime(3500);
    expect(S.claimSoundError('bad_message')).toBe(false); // too late: a call error
  });
});
