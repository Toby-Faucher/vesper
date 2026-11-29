import { expect, it } from 'vitest';
import { SETS, TABS, searchStd } from './emoji-sets';
import { isEmoji } from './twemoji';

it('every_cell_is_one_emoji_with_a_word_and_none_twice', () => {
  const all = Object.values(SETS).flat();
  expect(TABS).toEqual(['People', 'Nature', 'Food', 'Activities', 'Things', 'Symbols']);
  expect(all.length).toBeGreaterThan(400);
  for (const e of all) {
    expect(isEmoji(e.ch), e.ch).toBe(true);
    expect(e.words.length, e.ch).toBeGreaterThan(0);
  }
  expect(new Set(all.map((e) => e.ch)).size).toBe(all.length);
});

it('search_finds_by_word_start_first_then_inside', () => {
  expect(searchStd('thumbs')).toEqual(['👍', '👎']);
  expect(searchStd('fire')[0]).toBe('🔥');
  expect(searchStd('heart').slice(0, 2)).toEqual(['🥰', '😍']);
  expect(searchStd('')).toEqual([]);
  expect(searchStd('zzzqq')).toEqual([]);
});
