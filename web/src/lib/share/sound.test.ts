import { describe, expect, it, vi } from 'vitest';
import { applySound, soundAllowed, soundFrom, withSound } from './sound';

describe('soundFrom', () => {
  it('follows what the browser says it can do', () => {
    expect(soundFrom({ echoCancellation: true } as MediaTrackSupportedConstraints)).toBe('none'); // Firefox, Safari
    expect(soundFrom({ suppressLocalAudioPlayback: true } as MediaTrackSupportedConstraints)).toBe('tab');
    expect(soundFrom({ suppressLocalAudioPlayback: true, restrictOwnAudio: true } as MediaTrackSupportedConstraints)).toBe('all');
  });
});

describe('withSound', () => {
  const video = { frameRate: 30 };
  it('asks for untouched sound, never our own tab or a window', () => {
    for (const from of ['tab', 'all'] as const) {
      expect(withSound(video, from)).toMatchObject({
        video, selfBrowserSurface: 'exclude', windowAudio: 'exclude',
        audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false, channelCount: 2 },
      });
    }
  });
  it("offers a screen's sound only where our own can be left out", () => {
    expect(withSound(video, 'all')).toMatchObject({ systemAudio: 'include', audio: { restrictOwnAudio: true } });
    expect(withSound(video, 'tab')).toMatchObject({ systemAudio: 'exclude' });
    expect(withSound(video, 'none')).toEqual({ video, audio: false });
  });
});

describe('soundAllowed', () => {
  it('never takes sound the call may be in', () => {
    expect(soundAllowed('browser', {})).toBe(true);
    expect(soundAllowed('monitor', { restrictOwnAudio: true } as MediaTrackSettings)).toBe(true);
    expect(soundAllowed('monitor', { restrictOwnAudio: false } as MediaTrackSettings)).toBe(false);
    expect(soundAllowed('monitor', {})).toBe(false);
    expect(soundAllowed('window', { restrictOwnAudio: true } as MediaTrackSettings)).toBe(false);
    expect(soundAllowed(undefined, {})).toBe(false);
  });
});

describe('applySound', () => {
  it('sends at 128 kbps between voice and picture, and only while active', async () => {
    const sender = {
      track: null as unknown, params: { encodings: [{}] } as RTCRtpSendParameters,
      getParameters() { return this.params; },
      setParameters: vi.fn(async function (this: { params: unknown }, p: unknown) { this.params = p; }),
      replaceTrack: vi.fn(async function (this: { track: unknown }, t: unknown) { this.track = t; }),
    };
    const t = {} as MediaStreamTrack;
    await applySound(sender as unknown as RTCRtpSender, t, false);
    expect(sender.params.encodings[0]).toMatchObject({ active: false, maxBitrate: 128_000, priority: 'medium' });
    expect(sender.track).toBe(t);
    await applySound(sender as unknown as RTCRtpSender, t, true);
    expect(sender.params.encodings[0].active).toBe(true);
    expect(sender.replaceTrack).toHaveBeenCalledOnce();
  });
});
