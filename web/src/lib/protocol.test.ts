import { afterEach, describe, expect, it, vi } from 'vitest';
import { isShareH264, wireQuery } from './protocol';

afterEach(() => vi.unstubAllGlobals());

const h264 = (fmtp: string) => ({ mimeType: 'video/H264', clockRate: 90000, sdpFmtpLine: fmtp });
const CBP = h264('level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f');

describe('share_h264', () => {
  const asks = (codecs?: unknown[]) => {
    if (codecs) vi.stubGlobal('RTCRtpReceiver', { getCapabilities: () => ({ codecs }) });
    return wireQuery().includes('share_h264');
  };
  it('is asked for only where the browser shows the H.264 a share may be in', () => {
    expect(asks()).toBe(false); // no WebRTC at all
    expect(asks([{ mimeType: 'video/VP8' }])).toBe(false);
    expect(asks([{ mimeType: 'video/VP8' }, CBP])).toBe(true);
  });
  it('means Constrained Baseline with packetization mode 1, in any order', () => {
    expect(isShareH264(h264('profile-level-id=42E034;packetization-mode=1'))).toBe(true);
    for (const other of ['packetization-mode=0;profile-level-id=42e01f', 'packetization-mode=1;profile-level-id=42001f', 'packetization-mode=1;profile-level-id=64001f', ''])
      expect(isShareH264(h264(other)), other).toBe(false);
    expect(isShareH264({ mimeType: 'video/VP8' })).toBe(false);
  });
});
