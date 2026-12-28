import { describe, expect, it } from 'vitest';
import { countIn, parseTime, position, timeText } from './clock';

describe('the TV clock', () => {
  it('counts in, then runs', () => {
    const c = { playing: true, position_ms: 60_000, count_in_ms: 3000 };
    expect([0, 1, 2500, 3000, 9000].map((t) => countIn(c, t))).toEqual([3, 3, 1, 0, 0]);
    expect([0, 3000, 4500].map((t) => position(c, t))).toEqual([60_000, 60_000, 61_500]);
  });
  it('stands still while paused', () => {
    const c = { playing: false, position_ms: 5000, count_in_ms: 0 };
    expect([position(c, 99_000), countIn(c, 0)]).toEqual([5000, 0]);
  });
  it('writes and reads times', () => {
    expect([0, 65_900, 3_665_000].map(timeText)).toEqual(['0:00', '1:05', '1:01:05']);
    expect(['1:05', '65', '1:01:05', ' 90:00 '].map(parseTime)).toEqual([65_000, 65_000, 3_665_000, 5_400_000]);
    for (const bad of ['', 'x', '1:99', '1:70:00', '-5', '1:']) expect(parseTime(bad), bad).toBeNull();
  });
});
