import { beforeEach, describe, expect, it, vi } from 'vitest';

const VP8 = { mimeType: 'video/VP8', clockRate: 90000 };
const H264 = { mimeType: 'video/H264', clockRate: 90000, sdpFmtpLine: 'level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f' };
type Enc = { codec?: unknown; scalabilityMode?: string; active?: boolean };

/** A sender that keeps what it is given, and refuses the modes in `refuse`. */
function fake(refuse: string[] = [], codecs: unknown[] = [VP8, H264]) {
  let enc: Enc = { scalabilityMode: 'L1T3' };
  const s = {
    track: { contentHint: '', getSettings: () => ({ width: 1920, height: 1080 }) },
    getParameters: () => ({ codecs, encodings: [{ ...enc }] }),
    setParameters: vi.fn(async (p: { encodings: Enc[] }) => {
      const e = p.encodings[0];
      if (e.codec === H264 && refuse.includes(e.scalabilityMode!)) throw new DOMException('no', 'OperationError');
      enc = { ...e, codec: e.codec ?? enc.codec }; // Chromium 159 keeps the codec it has when none is given
    }),
    getStats: vi.fn(async () => new Map<string, unknown>()),
    now: () => [enc.codec === H264 ? 'h264' : 'vp8', enc.scalabilityMode, enc.active],
  };
  return s;
}
type Ask = { video: { scalabilityMode?: string } };
const yes = { supported: true, smooth: true, powerEfficient: true };
const no = { ...yes, powerEfficient: false };
const info = vi.fn(async (_: Ask) => yes);
/** A card that makes only these numbers of layers. */
const card = (...modes: string[]) => info.mockImplementation(async (a) => (modes.includes(a.video.scalabilityMode ?? 'L1T1') ? yes : no));
let send: typeof import('./send');

beforeEach(async () => {
  vi.resetModules(); // a page that failed once stays with VP8
  info.mockReset().mockResolvedValue(yes);
  vi.stubGlobal('navigator', { userAgent: 'Chrome/159', mediaCapabilities: { encodingInfo: info } });
  send = await import('./send');
});
const apply = (s: ReturnType<typeof fake>, h264: boolean, active = true) =>
  send.applyShare(s as unknown as RTCRtpSender, { track: s.track as unknown as MediaStreamTrack, fps: 30, kbps: 4000, prefer: 'smooth', size: '1080', h264 }, active);
const works = (s: ReturnType<typeof fake>) => send.h264Works(s as unknown as RTCRtpSender);

describe('a share in H.264', () => {
  it('follows the server both ways, and asks about the picture it sends', async () => {
    const s = fake();
    await apply(s, false);
    expect(s.now()).toEqual(['vp8', 'L1T3', true]);
    expect(info).not.toHaveBeenCalled();
    await apply(s, true);
    expect(s.now()).toEqual(['h264', 'L1T3', true]);
    const video = { contentType: `video/H264;${H264.sdpFmtpLine}`, width: 1920, height: 1080, bitrate: 4_000_000, framerate: 30 };
    expect(info.mock.calls.map(([a]) => a)).toEqual([{ ...video, scalabilityMode: 'L1T3' }, { ...video, scalabilityMode: 'L1T2' }, video].map((video) => ({ type: 'webrtc', video })));
    await apply(s, false);
    expect(s.now()).toEqual(['vp8', 'L1T3', true]);
  });
  it('stays with VP8 without an encoder in hardware, in Firefox, without an answer, and where the relay has no H.264', async () => {
    const s = fake();
    card();
    await apply(s, true);
    expect(s.now()[0]).toBe('vp8');
    info.mockRejectedValue(new TypeError('webrtc'));
    await apply(s, true);
    expect(s.now()[0]).toBe('vp8');
    info.mockReset().mockResolvedValue(yes);
    const old = fake([], [VP8]);
    await apply(old, true);
    expect(old.now()[0]).toBe('vp8');
    vi.stubGlobal('navigator', { userAgent: 'Firefox/160.0', mediaCapabilities: { encodingInfo: info } });
    await apply(s, true);
    expect(s.now()[0]).toBe('vp8');
  });
  it('takes the layers the card makes, though the browser would take three, and VP8 has its three again', async () => {
    const two = fake();
    card('L1T2', 'L1T1');
    await apply(two, true);
    expect(two.now()).toEqual(['h264', 'L1T2', true]);
    const one = fake();
    card('L1T1');
    await apply(one, true);
    expect(one.now()).toEqual(['h264', 'L1T1', true]);
    await apply(one, false);
    expect(one.now()).toEqual(['vp8', 'L1T3', true]);
  });
  it('takes fewer layers where the browser itself refuses three', async () => {
    const s = fake(['L1T3']);
    await apply(s, true);
    expect(s.now()).toEqual(['h264', 'L1T2', true]);
  });
  it('goes on in VP8 when the encoder takes none, and does not try again', async () => {
    const s = fake(['L1T3', 'L1T2', 'L1T1']);
    await apply(s, true);
    expect(s.now()).toEqual(['vp8', 'L1T3', true]);
    info.mockClear();
    await apply(s, true);
    expect(info).not.toHaveBeenCalled();
  });
  it('goes back to VP8 when software took over, and asks for that once', async () => {
    const s = fake();
    await apply(s, true);
    const stats = (mimeType: string, powerEfficientEncoder?: boolean) =>
      s.getStats.mockResolvedValue(new Map<string, unknown>([['c', { mimeType }], ['o', { type: 'outbound-rtp', codecId: 'c', powerEfficientEncoder }]]));
    for (const [mime, hw] of [['video/H264', true], ['video/H264', undefined], ['video/VP8', false]] as const) {
      stats(mime, hw);
      expect(await works(s)).toBe(true);
    }
    stats('video/H264', false);
    expect(await works(s)).toBe(false);
    await apply(s, true);
    expect(s.now()[0]).toBe('vp8');
    expect(await works(s)).toBe(true); // else the two would call each other for good
  });
  it('goes back to VP8 when the encoder stops in the middle, but not for a still screen', async () => {
    const s = fake();
    await apply(s, true);
    const at = (framesEncoded: number, frames: number) =>
      s.getStats.mockResolvedValue(new Map<string, unknown>([['c', { mimeType: 'video/H264' }], ['m', { type: 'media-source', frames }], ['o', { type: 'outbound-rtp', codecId: 'c', powerEfficientEncoder: true, framesEncoded }]]));
    for (const [made, came] of [[100, 100], [250, 251], [250, 253]]) {
      at(made, came);
      expect(await works(s), `${made} of ${came}`).toBe(true);
    }
    at(250, 400);
    expect(await works(s)).toBe(false);
    await apply(s, true);
    expect(s.now()[0]).toBe('vp8');
  });
  it('sees at the first check that the encoder never started', async () => {
    const s = fake();
    await apply(s, true);
    s.getStats.mockResolvedValue(new Map<string, unknown>([['c', { mimeType: 'video/H264' }], ['m', { type: 'media-source', frames: 150 }], ['o', { type: 'outbound-rtp', codecId: 'c', framesEncoded: 0 }]]));
    expect(await works(s)).toBe(false);
  });
  it('does not take a lost connection for a broken encoder', async () => {
    const s = Object.assign(fake(), { transport: { iceTransport: { state: 'connected' } } });
    await apply(s, true);
    const at = (state: string, framesEncoded: number, frames: number) => {
      s.transport.iceTransport.state = state;
      s.getStats.mockResolvedValue(new Map<string, unknown>([['c', { mimeType: 'video/H264' }], ['m', { type: 'media-source', frames }], ['o', { type: 'outbound-rtp', codecId: 'c', powerEfficientEncoder: true, framesEncoded }]]));
      return works(s);
    };
    expect(await at('connected', 100, 100)).toBe(true);
    expect(await at('disconnected', 100, 250)).toBe(true);
    expect(await at('connected', 100, 400)).toBe(true); // just back
    expect(await at('completed', 200, 550)).toBe(true);
    expect(await at('connected', 200, 700)).toBe(false);
  });
  it('is off while nobody watches', async () => {
    const s = fake();
    await apply(s, true);
    await apply(s, true, false);
    expect(s.now()).toEqual(['vp8', 'L1T3', false]);
  });
});
