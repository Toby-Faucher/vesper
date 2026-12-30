import { expect, it } from 'vitest';
import { tvRecentKey } from '../ui/recent';
import { isKept, loadTvRecent, MAX_TV_RECENT, saveTvRecent, withRecent } from './recent';

const store = () => {
  const m = new Map<string, string>();
  return { getItem: (k: string) => m.get(k) ?? null, setItem: (k: string, v: string) => void m.set(k, v), removeItem: (k: string) => void m.delete(k), m };
};

it('keeps addresses and file names, not words to search for', () => {
  expect(['example.com', 'https://example.com/a?b=1', 'bunny.webm'].every(isKept)).toBe(true);
  expect(['how tides work', 'netflix', 'a b.com', `${'x'.repeat(200)}.com`].some(isKept)).toBe(false);
});

it('keeps the newest first, without repeats, per account', () => {
  const s = store();
  let list: string[] = [];
  for (let i = 0; i < MAX_TV_RECENT + 2; i++) list = withRecent(list, `${i}.example`);
  list = withRecent(list, '3.example');
  saveTvRecent(s, 'u1', list);
  expect(loadTvRecent(s, 'u1')).toEqual(['3.example', '7.example', '6.example', '5.example', '4.example', '2.example']);
  expect(loadTvRecent(s, 'u2')).toEqual([]);
  saveTvRecent(s, 'u1', []);
  expect(s.m.has(tvRecentKey('u1'))).toBe(false);
});

it('survives junk and blocked storage', () => {
  const s = store();
  s.m.set(tvRecentKey('u'), 'not json');
  expect(loadTvRecent(s, 'u')).toEqual([]);
  s.m.set(tvRecentKey('u'), '["a.example",1,"two words"]');
  expect(loadTvRecent(s, 'u')).toEqual(['a.example']);
  expect(() => saveTvRecent({ ...s, setItem: () => { throw new Error('full'); } }, 'u', ['a.example'])).not.toThrow();
  expect(loadTvRecent(null, 'u')).toEqual([]);
});
