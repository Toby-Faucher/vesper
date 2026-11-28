import { describe, expect, it } from 'vitest';
import { PRESETS, fitted, presetKbps, scaleFor } from './presets';

describe('presets', () => {
  it('Sharp is 1440p at 15 fps in 4 Mbps; Smooth is 1080p at 60 fps in 8 Mbps, 5 Mbps at 30 fps', () => {
    expect(PRESETS).toEqual({ sharp: { fps: 15, size: '1440' }, smooth: { fps: 60, size: '1080' } });
    expect([presetKbps('sharp', 15), presetKbps('sharp', 60)]).toEqual([4_000, 4_000]);
    expect([presetKbps('smooth', 60), presetKbps('smooth', 30), presetKbps('smooth', 15)]).toEqual([8_000, 5_000, 5_000]);
  });
  it('fits a picture into the size by pixels, keeping its shape', () => {
    expect(fitted(3840, 2160, '1440')).toEqual({ w: 2560, h: 1440 });
    expect(fitted(3840, 2160, '1080')).toEqual({ w: 1920, h: 1080 });
    expect(fitted(3840, 2160, 'full')).toEqual({ w: 3840, h: 2160 });
    expect(fitted(1366, 768, '1080')).toEqual({ w: 1366, h: 768 });
    expect(fitted(1440, 2560, '1080')).toEqual({ w: 1080, h: 1920 }); // portrait
    expect(scaleFor(0, 0, '1080')).toBe(1);
  });
});
