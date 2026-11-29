import { expect, it } from 'vitest';
import { MAX_RECENT_EMOJI, RECENT_KEY, loadRecentEmoji, pushRecentEmoji } from './emoji-recent';

const mem = () => {
  const m = new Map<string, string>();
  return { getItem: (k: string) => m.get(k) ?? null, setItem: (k: string, v: string) => void m.set(k, v), m };
};

it('the_last_pick_comes_first_once_and_the_list_is_capped', () => {
  const s = mem();
  expect(loadRecentEmoji(s)).toEqual([]);
  pushRecentEmoji('👍', s);
  pushRecentEmoji(':fire:', s);
  expect(pushRecentEmoji('👍', s)).toEqual(['👍', ':fire:']);
  for (let i = 0; i < 40; i++) pushRecentEmoji(`:e${i}x:`, s);
  expect(loadRecentEmoji(s)).toHaveLength(MAX_RECENT_EMOJI);
  expect(loadRecentEmoji(s)[0]).toBe(':e39x:');
});

it('bad_or_missing_storage_gives_an_empty_list', () => {
  const s = mem();
  s.m.set(RECENT_KEY, '{not json');
  expect(loadRecentEmoji(s)).toEqual([]);
  s.m.set(RECENT_KEY, JSON.stringify([1, '', '🎉']));
  expect(loadRecentEmoji(s)).toEqual(['🎉']);
  expect(loadRecentEmoji(null)).toEqual([]);
  expect(pushRecentEmoji('🎉', null)).toEqual(['🎉']);
});
