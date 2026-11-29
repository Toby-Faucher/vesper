import { describe, expect, it } from 'vitest';
import { clipGain, clipKey, clipLength, clipUrl, findClips, loadClipKeys, loadClipVolume, PlayBudget, uploadError } from './sounds';
import type { Sound } from './gen/Sound';

const s = (id: number, name: string): Sound => ({ id, name, duration_ms: 1200, added_by: 'a'.repeat(32), version: 'v' + id });
const key = (code: string, mods: Partial<KeyboardEvent> = {}) => ({ altKey: true, ctrlKey: false, metaKey: false, shiftKey: false, repeat: false, code, ...mods });

describe('soundboard helpers', () => {
  it('maps Alt+1..9 by key position and nothing else', () => {
    expect(clipKey(key('Digit1'))).toBe(0);
    expect(clipKey(key('Digit9'))).toBe(8);
    expect(clipKey(key('Numpad3'))).toBe(2);
    expect(clipKey(key('Digit0'))).toBeNull();
    expect(clipKey(key('KeyA'))).toBeNull();
    expect(clipKey(key('Digit1', { altKey: false }))).toBeNull();
    expect(clipKey(key('Digit1', { ctrlKey: true }))).toBeNull();
    expect(clipKey(key('Digit1', { shiftKey: true }))).toBeNull();
    expect(clipKey(key('Digit1', { repeat: true }))).toBeNull();
  });

  it('finds clips by name, ignoring case', () => {
    const list = [s(1, 'bruh'), s(2, 'Sad trombone'), s(3, 'ba dum tss')];
    expect(findClips(list, '').map((x) => x.id)).toEqual([1, 2, 3]);
    expect(findClips(list, ' TROM ').map((x) => x.id)).toEqual([2]);
    expect(findClips(list, 'b').map((x) => x.id)).toEqual([1, 2, 3]);
    expect(findClips(list, 'zzz')).toEqual([]);
  });

  it('says lengths and URLs as the mockup shows', () => {
    expect(clipLength(1)).toBe('0:01');
    expect(clipLength(1200)).toBe('0:02');
    expect(clipLength(5000)).toBe('0:05');
    expect(clipUrl(s(7, 'x'))).toBe('/api/sounds/7/audio?v=v7');
  });

  it('takes Alt+1 to 9 only when turned on', () => {
    const st = (v: string | null) => ({ getItem: () => v });
    expect(loadClipKeys(null)).toBe(false);
    expect(loadClipKeys(st(null))).toBe(false);
    expect(loadClipKeys(st('off'))).toBe(false);
    expect(loadClipKeys(st('on'))).toBe(true);
  });

  it('keeps the clip volume between 0 and 100', () => {
    const st = (v: string | null) => ({ getItem: () => v });
    expect(loadClipVolume(null)).toBe(60);
    expect(loadClipVolume(st('35'))).toBe(35);
    expect(loadClipVolume(st('400'))).toBe(100);
    expect(loadClipVolume(st('junk'))).toBe(60);
    expect(clipGain(100)).toBe(1);
    expect(clipGain(50)).toBe(0.25);
    expect(clipGain(0)).toBe(0);
  });

  it('counts plays as the server does: 3 in a row, then one every 4 s', () => {
    const b = new PlayBudget();
    expect([b.take(1000), b.take(1000), b.take(1000)]).toEqual([0, 0, 0]);
    expect(b.take(1000)).toBe(4000);
    expect(b.take(3000)).toBe(2000);
    expect(b.take(5000)).toBe(0);
    expect(b.take(5000)).toBe(4000);
  });

  it('turns an upload refusal into a sentence', () => {
    expect(uploadError(400, 'the clip is 6.0 s long: clips are at most 5 s')).toBe('The clip is 6.0 s long: clips are at most 5 s.');
    expect(uploadError(413, '')).toContain('512 KB');
    expect(uploadError(409, 'the soundboard is full: remove a clip first')).toContain('full');
    expect(uploadError(409, 'a clip with that name exists')).toBe('A clip with that name exists.');
    expect(uploadError(500, '')).toContain('Try again');
  });
});
