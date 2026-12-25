import { describe, expect, it } from 'vitest';
import { MOVING, QUIET_MS, SMALL_BYTES, SHARP_QP, captureFps, pollMs, sampleOf, slowFps, step, type Sample, type Still } from './capture-rate';

/** Runs `polls` samples `ms` apart, each with `fps` frames a second of `bytes` each at `qp`. */
function run(s: Still, polls: number, { ms = 1000, fps = 60, bytes = 500, qp = 10 } = {}): Still {
  const from: Sample = s.last ?? { at: 0, bytes: 0, frames: 0, qp: 0 };
  let at = s;
  if (!at.last) at = step(at, from);
  for (let i = 0; i < polls; i++) {
    const last = at.last!;
    const frames = Math.max(1, Math.round((fps * ms) / 1000));
    at = step(at, { at: last.at + ms, bytes: last.bytes + frames * bytes, frames: last.frames + frames, qp: last.qp + frames * qp });
  }
  return at;
}

describe('a screen that does not change', () => {
  it('is slowed after QUIET_MS of small, sharp frames, not before', () => {
    expect(run(MOVING, QUIET_MS / 1000 - 1).slow).toBe(false);
    expect(run(MOVING, QUIET_MS / 1000).slow).toBe(true);
  });

  it('is not slowed while the picture is still being sharpened', () => {
    expect(run(MOVING, 10, { qp: SHARP_QP }).slow).toBe(false);
  });

  it('is not slowed while frames are large: something moves', () => {
    expect(run(MOVING, 10, { bytes: SMALL_BYTES + 1 }).slow).toBe(false);
  });

  it('a busy sample starts the quiet run again', () => {
    const busy = run(run(MOVING, 1), 1, { bytes: 9000 });
    expect(busy.slow).toBe(false);
    expect(run(busy, 1).slow).toBe(false);
    expect(run(busy, 2).slow).toBe(true);
  });

  it('a browser that already sends few frames of it is left alone', () => {
    expect(run(MOVING, 20, { fps: 1 }).slow).toBe(false);
  });
});

describe('a slowed screen', () => {
  const slow = run(MOVING, 3);
  const slowed = { ms: 250, fps: slowFps(60) };

  it('stays slow while frames stay small', () => {
    expect(run(slow, 20, slowed).slow).toBe(true);
  });

  it('is at full rate again at the first large frame', () => {
    expect(run(slow, 1, { ...slowed, bytes: SMALL_BYTES + 1 }).slow).toBe(false);
  });

  it('a lone large frame: slow again at the next quiet sample', () => {
    const woke = run(slow, 1, { ...slowed, bytes: 9000 });
    expect(pollMs(woke)).toBe(250);
    expect(run(woke, 1, { ms: 250 }).slow).toBe(true);
  });

  it('two large samples are a change: the full QUIET_MS again', () => {
    const changing = run(slow, 2, { ms: 250, bytes: 9000 });
    expect(run(changing, 1).slow).toBe(false);
    expect(run(changing, 2).slow).toBe(true);
  });

  it('is at full rate again when the encoder has to sharpen it', () => {
    expect(run(slow, 1, { ...slowed, qp: SHARP_QP }).slow).toBe(false);
  });

  it('a poll with no new frame changes nothing', () => {
    expect(step(slow, { ...slow.last!, at: slow.last!.at + 250 })).toBe(slow);
  });
});

describe('captureFps', () => {
  const slow: Still = { ...MOVING, slow: true };
  it('half the rate while nobody watches', () => {
    expect(captureFps(60, 0, MOVING)).toBe(30);
    expect(captureFps(15, 0, slow)).toBe(8);
  });
  it('the share rate while it moves, half of it while it does not', () => {
    expect(captureFps(60, 1, MOVING)).toBe(60);
    expect(captureFps(60, 1, slow)).toBe(30);
    expect(captureFps(15, 2, slow)).toBe(8);
  });
  it('samples more often while slowed', () => {
    expect(pollMs(MOVING)).toBe(1000);
    expect(pollMs(slow)).toBe(250);
  });
});

describe('sampleOf', () => {
  const report = (o: object) => new Map([['a', { type: 'codec' }], ['b', { type: 'outbound-rtp', timestamp: 7, ...o }]]) as unknown as RTCStatsReport;
  it('reads the video sender totals', () => {
    expect(sampleOf(report({ bytesSent: 1, framesEncoded: 2, qpSum: 3 }))).toEqual({ at: 7, bytes: 1, frames: 2, qp: 3 });
  });
  it('is null without them, so the rate is never lowered', () => {
    expect(sampleOf(report({ bytesSent: 1, framesEncoded: 2 }))).toBeNull();
  });
});
