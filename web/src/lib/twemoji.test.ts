import { describe, expect, it } from 'vitest';
import { splitEmoji, twemojiFile } from './twemoji';

describe('twemoji', () => {
  it('names files like Twemoji does', () => {
    expect(twemojiFile('👍')).toBe('1f44d');
    expect(twemojiFile('❤️')).toBe('2764'); // FE0F goes without a ZWJ
    expect(twemojiFile('👍🏽')).toBe('1f44d-1f3fd');
    expect(twemojiFile('👨‍👩‍👧')).toBe('1f468-200d-1f469-200d-1f467');
    expect(twemojiFile('❤️‍🔥')).toBe('2764-fe0f-200d-1f525'); // kept with a ZWJ
    expect(twemojiFile('🇫🇷')).toBe('1f1eb-1f1f7');
    expect(twemojiFile('1️⃣')).toBe('31-20e3');
  });

  it('cuts text into runs and emoji', () => {
    expect(splitEmoji('hi 👋 there 👨‍👩‍👧!')).toEqual(['hi ', { e: '👋' }, ' there ', { e: '👨‍👩‍👧' }, '!']);
    expect(splitEmoji('plain text 123 #1')).toEqual(['plain text 123 #1']);
    expect(splitEmoji('🇫🇷🇩🇪')).toEqual([{ e: '🇫🇷' }, { e: '🇩🇪' }]);
    expect(splitEmoji('a 1️⃣ b')).toEqual(['a ', { e: '1️⃣' }, ' b']);
    // © and ® without FE0F are text.
    expect(splitEmoji('© 2026 ®')).toEqual(['© 2026 ®']);
    expect(splitEmoji('©️')).toEqual([{ e: '©️' }]);
    // Emoji by default in that range need no FE0F; ↔ and ✔ do.
    expect(splitEmoji('✋☕⚡⭐')).toEqual([{ e: '✋' }, { e: '☕' }, { e: '⚡' }, { e: '⭐' }]);
    expect(splitEmoji('↔ ✔')).toEqual(['↔ ✔']);
    expect(splitEmoji('')).toEqual([]);
  });

  it('every emoji in a long hostile text is linear', () => {
    const s = '👍a'.repeat(50_000);
    const t = performance.now();
    expect(splitEmoji(s)).toHaveLength(100_000);
    expect(performance.now() - t).toBeLessThan(500);
  });
});
