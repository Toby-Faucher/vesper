import { afterEach, describe, expect, it, vi } from 'vitest';
import { applyShare, capture, degradationFor, encodingFor, hintFor } from './send';

afterEach(() => vi.unstubAllGlobals());

describe('encodingFor', () => {
  const hd = { width: 1920, height: 1080 };
  it('sets the bitrate, frame rate and size, low priority', () => {
    expect(encodingFor({ fps: 60, kbps: 8000, size: '1080' }, hd, false)).toEqual({
      active: false, maxBitrate: 8_000_000, maxFramerate: 60, scaleResolutionDownBy: 1, priority: 'low', networkPriority: 'low',
    });
    expect(encodingFor({ fps: 15, kbps: 500, size: '1440' }, hd, true)).toMatchObject({ active: true, maxBitrate: 500_000, maxFramerate: 15 });
  });
  it('scales a bigger picture down to the size, never up', () => {
    const k = (w: number, h: number, size: '1080' | '1440' | 'full') => encodingFor({ fps: 15, kbps: 4000, size }, { width: w, height: h }, true).scaleResolutionDownBy;
    expect(k(3840, 2160, '1440')).toBe(1.5);
    expect(k(3840, 2160, '1080')).toBe(2);
    expect(k(3840, 2160, 'full')).toBe(1);
    expect(k(2560, 1440, '1440')).toBe(1);
    expect(k(1280, 720, '1080')).toBe(1);
    expect(k(3440, 1440, '1440')).toBeCloseTo(Math.sqrt(3440 / 2560)); // an ultrawide: the same pixels as 1440p
    expect(encodingFor({ fps: 15, kbps: 4000, size: '1080' }, {}, true).scaleResolutionDownBy).toBe(1); // size unknown
  });
});

describe('sharp and smooth', () => {
  it('maps to a degradation preference and a content hint', () => {
    expect([degradationFor('sharp'), hintFor('sharp')]).toEqual(['maintain-resolution', 'detail']);
    expect([degradationFor('smooth'), hintFor('smooth')]).toEqual(['maintain-framerate', 'motion']);
  });
});

describe('applyShare', () => {
  const sender = (refuse: boolean) => {
    const set: RTCRtpSendParameters[] = [];
    const s = {
      set,
      track: { contentHint: '', getSettings: () => ({ width: 3840, height: 2160 }) },
      getParameters: () => ({ transactionId: 't', encodings: [{ rid: 'x' }] }),
      setParameters: vi.fn(async (p: RTCRtpSendParameters) => {
        if (refuse && p.degradationPreference) throw new DOMException('no', 'OperationError');
        set.push(p);
      }),
    };
    return s;
  };
  it('sets the encoding and the degradation preference', async () => {
    const s = sender(false);
    const track = s.track as unknown as MediaStreamTrack;
    await applyShare(s as unknown as RTCRtpSender, { track, fps: 15, kbps: 4000, prefer: 'sharp', size: '1440' }, true);
    const enc = encodingFor({ fps: 15, kbps: 4000, size: '1440' }, { width: 3840, height: 2160 }, true);
    expect(enc.scaleResolutionDownBy).toBe(1.5); // the captured 4K, sent at 1440p
    expect(s.set).toEqual([{ transactionId: 't', degradationPreference: 'maintain-resolution', encodings: [{ rid: 'x', ...enc }] }]);
    expect(s.track.contentHint).toBe('detail');
  });
  it('a browser that refuses the degradation preference still gets the encoding', async () => {
    const s = sender(true);
    const track = s.track as unknown as MediaStreamTrack;
    await expect(applyShare(s as unknown as RTCRtpSender, { track, fps: 60, kbps: 8000, prefer: 'smooth', size: '1080' }, false)).resolves.toBeUndefined();
    expect(s.setParameters).toHaveBeenCalledTimes(2);
    expect(s.set).toEqual([{ transactionId: 't', encodings: [{ rid: 'x', ...encodingFor({ fps: 60, kbps: 8000, size: '1080' }, { width: 3840, height: 2160 }, false) }] }]);
    expect(s.track.contentHint).toBe('motion');
  });
});

describe('capture', () => {
  const display = (impl: () => Promise<unknown>) => {
    const getDisplayMedia = vi.fn(impl);
    vi.stubGlobal('navigator', { mediaDevices: { getDisplayMedia } });
    return getDisplayMedia;
  };
  for (const name of ['NotAllowedError', 'AbortError']) {
    it(`returns null when the picker is cancelled (${name})`, async () => {
      display(async () => { throw new DOMException('x', name); });
      expect(await capture(60, 'sharp', false)).toBeNull();
    });
  }
  it('throws other errors', async () => {
    display(async () => { throw new DOMException('x', 'NotReadableError'); });
    await expect(capture(60, 'sharp', false)).rejects.toThrow('x');
  });
  it('takes the sound that came along only when the call cannot be in it', async () => {
    const pick = (surface: string) => {
      const sound = { stop: vi.fn(), contentHint: '', getSettings: () => ({}) };
      const gdm = display(async () => ({ getVideoTracks: () => [{ getSettings: () => ({ displaySurface: surface }) }], getAudioTracks: () => [sound] }));
      vi.stubGlobal('navigator', { mediaDevices: { getDisplayMedia: gdm, getSupportedConstraints: () => ({ suppressLocalAudioPlayback: true }) } });
      return { sound, gdm };
    };
    const tab = pick('browser');
    expect((await capture(30, 'smooth', true))?.sound).toBe(tab.sound);
    expect(tab.gdm).toHaveBeenCalledWith(expect.objectContaining({ audio: expect.objectContaining({ echoCancellation: false }) }));
    expect(tab.sound.contentHint).toBe('music');
    const screen = pick('monitor');
    expect((await capture(30, 'smooth', true))?.sound).toBeNull();
    expect(screen.sound.stop).toHaveBeenCalled();
  });
  it('asks for video only at the frame rate, and sets the content hint where the track has one', async () => {
    const hinted = { contentHint: '' };
    const gdm = display(async () => ({ getVideoTracks: () => [hinted] }));
    expect(await capture(30, 'smooth', false)).toEqual({ track: hinted, sound: null });
    expect(gdm).toHaveBeenCalledWith({ video: { frameRate: 30 }, audio: false });
    expect(hinted.contentHint).toBe('motion');
    const plain = {};
    display(async () => ({ getVideoTracks: () => [plain] }));
    expect(await capture(60, 'sharp', false)).toEqual({ track: plain, sound: null });
    expect('contentHint' in plain).toBe(false);
  });
});
