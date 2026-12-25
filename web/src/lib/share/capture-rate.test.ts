import { describe, expect, it } from 'vitest';
import { captureFps } from './capture-rate';

describe('captureFps', () => {
  it('nobody watching: half the share rate, else the share rate', () => {
    expect(captureFps(60, 0)).toBe(30);
    expect(captureFps(15, 0)).toBe(8);
    expect(captureFps(60, 1)).toBe(60);
    expect(captureFps(5, 3)).toBe(5);
  });
});
