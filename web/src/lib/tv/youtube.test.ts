import { describe, expect, it } from 'vitest';
import { errorText, Follower, hear, playerUrl } from './youtube';

const paused = (position_ms = 0) => ({ playing: false, position_ms, count_in_ms: 0 });
const playing = (position_ms = 0, count_in_ms = 0) => ({ playing: true, position_ms, count_in_ms });

/** A player that has played `clock` in step for a while, at `now` = 10 s. */
function inStep(clock = playing()) {
  const f = new Follower();
  f.step(clock, 0, true, 0);
  f.report({ playerState: 1, currentTime: 0, duration: 600 }, 100);
  f.report({ currentTime: 9.9 }, 10_000);
  expect(f.step(clock, 10_000, true, 10_000)).toEqual({ commands: [], hint: '' });
  return { f, clock };
}

describe('following the clock', () => {
  it('starts when the count in is over, from where the clock is', () => {
    const f = new Follower();
    const c = playing(0, 2000);
    expect(f.step(c, 500, true, 500).commands).toEqual([]);
    expect(f.step(c, 2100, true, 2100).commands).toEqual([['playVideo']]);
    const late = new Follower();
    const l = playing(60_000);
    expect(late.step(l, 0, true, 0).commands).toEqual([['seekTo', 60], ['playVideo']]);
  });

  it('does not start out of sight, and goes on once it is seen', () => {
    const f = new Follower();
    const c = playing();
    expect(f.step(c, 0, false, 0)).toEqual({ commands: [], hint: 'hidden' });
    expect(f.step(c, 5000, true, 5000).commands).toEqual([['seekTo', 5], ['playVideo']]);
    // What already plays is not stopped by another tab.
    const { f: g, clock } = inStep();
    expect(g.step(clock, 10_100, false, 10_100)).toEqual({ commands: [], hint: '' });
  });

  it('pauses with the others, and moves a paused player without starting it', () => {
    const { f } = inStep();
    const p = paused(10_000);
    expect(f.step(p, 0, true, 10_100).commands).toEqual([['pauseVideo']]);
    f.report({ playerState: 2, currentTime: 10 }, 10_200);
    expect(f.step(p, 200, true, 10_300)).toEqual({ commands: [], hint: '' });
    expect(f.step(paused(90_000), 0, true, 10_400).commands).toEqual([['seekTo', 90], ['pauseVideo']]);
  });

  it('can be paused, moved and started again while it loads', () => {
    const { f } = inStep();
    f.report({ playerState: 3 }, 10_050);
    const p = paused(10_000);
    expect(f.step(p, 0, true, 10_100).commands).toEqual([['pauseVideo']]);
    expect(f.step(p, 250, true, 10_350).commands).toEqual([]); // it goes on saying "buffering"
    const q = paused(90_000);
    expect(f.step(q, 0, true, 11_000).commands).toEqual([['seekTo', 90], ['pauseVideo']]);
    f.report({ currentTime: 90 }, 11_100);
    expect(f.step(q, 250, true, 11_250).commands).toEqual([]);
    expect(f.step(playing(90_000), 0, true, 12_000).commands).toEqual([['playVideo']]);
  });

  it('seeks only when it is more than 1.5 s off, and less often while that does not help', () => {
    const { f, clock } = inStep();
    f.report({ currentTime: 11 }, 12_000); // 1 s behind
    expect(f.step(clock, 12_000, true, 12_000).commands).toEqual([]);
    const seeks: number[] = [];
    for (let t = 13_000; t < 60_000; t += 500) {
      f.report({ currentTime: t / 1000 - 3 }, t); // a slow line: always 3 s behind
      if (f.step(clock, t, true, t).commands.length) seeks.push(t);
    }
    expect(seeks).toEqual([13_000, 21_500, 38_000]);
  });

  it('jumps at once when the holder skips', () => {
    const { f } = inStep();
    expect(f.step(playing(300_000), 0, true, 10_500).commands).toEqual([['seekTo', 300]]);
  });

  it('does not seek while the video stands still, as in an advert', () => {
    const { f, clock } = inStep();
    for (let t = 12_000; t < 40_000; t += 500) {
      f.report({ currentTime: 9.9 }, t);
      expect(f.step(clock, t, true, t).commands).toEqual([]);
    }
    f.report({ currentTime: 10.4 }, 40_500);
    expect(f.step(clock, 40_500, true, 40_500).commands).toEqual([['seekTo', 40.5]]);
  });

  it("leaves a person's own pause alone until they rejoin", () => {
    const { f, clock } = inStep();
    f.report({ playerState: 2 }, 10_500);
    expect(f.step(clock, 20_000, true, 20_000)).toEqual({ commands: [], hint: 'own' });
    f.rejoin();
    expect(f.step(clock, 20_500, true, 20_500).commands).toEqual([['seekTo', 20.5], ['playVideo']]);
  });

  it('says so when the browser does not let it start', () => {
    const f = new Follower();
    const c = playing();
    let hint = '';
    for (let t = 0; t < 8000; t += 500) hint = f.step(c, t, true, t).hint;
    expect(hint).toBe('stuck');
    f.report({ playerState: 1, currentTime: 8 }, 8000);
    expect(f.step(c, 8000, true, 8000).hint).toBe('');
  });

  it('does not start again after the end', () => {
    const f = new Follower();
    const c = playing(598_500);
    f.report({ playerState: 1, currentTime: 598.5, duration: 600 }, 0);
    f.step(c, 0, true, 0);
    f.report({ playerState: 2, currentTime: 600 }, 1600); // it says paused on the way to ended
    f.report({ playerState: 0 }, 1650);
    expect(f.step(c, 2000, true, 2000)).toEqual({ commands: [], hint: '' });
  });
});

describe("the player's messages", () => {
  it('reads theirs and nothing else', () => {
    expect(hear('{"event":"infoDelivery","info":{"playerState":1,"currentTime":2.5}}')).toEqual({ info: { playerState: 1, currentTime: 2.5 } });
    expect(hear('{"event":"onReady","info":null}')).toEqual({ info: {} });
    expect(hear('{"event":"onError","info":150}')).toEqual({ error: 150 });
    for (const x of ['', 'null', '7', '{}', { event: 'onReady' }, undefined]) expect(hear(x)).toBeNull();
  });
  it('says what went wrong', () => {
    expect(errorText(150)).toContain('on YouTube only');
    expect(errorText(153)).toContain('which site it is on');
    expect(errorText(5)).toContain('error 5');
  });
  it('asks for the player of one video', () => {
    expect(playerUrl('aqz-KE-bpKQ', 'https://v.example')).toBe('https://www.youtube-nocookie.com/embed/aqz-KE-bpKQ?enablejsapi=1&playsinline=1&rel=0&origin=https%3A%2F%2Fv.example');
  });
});
