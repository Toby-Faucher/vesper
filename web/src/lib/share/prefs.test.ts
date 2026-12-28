import { afterEach, describe, expect, it, vi } from 'vitest';

function fakeStorage(init: Record<string, string> = {}) {
  const m = new Map(Object.entries(init));
  return {
    getItem: (k: string) => m.get(k) ?? null,
    setItem: (k: string, v: string) => void m.set(k, v),
  };
}

async function load(storage: unknown) {
  vi.resetModules();
  vi.stubGlobal('localStorage', storage);
  return import('./prefs');
}

afterEach(() => vi.unstubAllGlobals());

const DEFAULT = { fps: 15, kbps: null, prefer: 'sharp', size: '1440', sound: true };

describe('share settings', () => {
  it('defaults when empty', async () => {
    const p = await load(fakeStorage());
    expect(p.loadShareSettings()).toEqual(DEFAULT);
    expect(p.loadLayout()).toBe('grid');
  });
  it('defaults on corrupt JSON', async () => {
    const p = await load(fakeStorage({ 'vesper.share': '{nope', 'vesper.shareLayout': 'wat' }));
    expect(p.loadShareSettings()).toEqual(DEFAULT);
    expect(p.loadLayout()).toBe('grid');
  });
  it('defaults out of range values', async () => {
    const p = await load(fakeStorage({ 'vesper.share': JSON.stringify({ fps: 45, kbps: 99, prefer: 'x' }) }));
    expect(p.loadShareSettings()).toEqual(DEFAULT);
  });
  it('moves a setting from before the presets to its preset', async () => {
    const old = (v: object) => load(fakeStorage({ 'vesper.share': JSON.stringify(v) })).then((p) => p.loadShareSettings());
    // Sharp at the old default of 60 fps and the old suggestion: the Sharp preset.
    expect(await old({ fps: 60, kbps: 10_000, prefer: 'sharp' })).toEqual(DEFAULT);
    expect(await old({ fps: 30, kbps: 4_000, prefer: 'sharp' })).toEqual(DEFAULT);
    // Smooth keeps its frame rate; the size and bitrate are the preset's.
    expect(await old({ fps: 30, kbps: 9_000, prefer: 'smooth' })).toEqual({ fps: 30, kbps: null, prefer: 'smooth', size: '1080', sound: true });
    expect(await old({ fps: 60, kbps: 9_000, prefer: 'smooth' })).toEqual({ fps: 60, kbps: null, prefer: 'smooth', size: '1080', sound: true });
  });
  it('fills a bad field of a new setting from its preset', async () => {
    const p = await load(fakeStorage({ 'vesper.share': JSON.stringify({ v: 2, fps: 45, kbps: 99, prefer: 'smooth', size: '4k' }) }));
    expect(p.loadShareSettings()).toEqual({ fps: 30, kbps: null, prefer: 'smooth', size: '1080', sound: true });
  });
  it('keeps a saved 60 fps for Smooth, which now starts at 30', async () => {
    const p = await load(fakeStorage({ 'vesper.share': JSON.stringify({ v: 2, fps: 60, kbps: null, prefer: 'smooth', size: '1080' }) }));
    expect(p.loadShareSettings()).toEqual({ fps: 60, kbps: null, prefer: 'smooth', size: '1080', sound: true });
  });
  it('round-trips', async () => {
    const p = await load(fakeStorage());
    p.saveShareSettings({ fps: 30, kbps: 4000, prefer: 'smooth', size: 'full', sound: true });
    expect(p.loadShareSettings()).toEqual({ fps: 30, kbps: 4000, prefer: 'smooth', size: 'full', sound: true });
    p.saveShareSettings({ fps: 5, kbps: null, prefer: 'sharp', size: '1080', sound: true });
    expect(p.loadShareSettings()).toEqual({ fps: 5, kbps: null, prefer: 'sharp', size: '1080', sound: true });
    p.saveShareSettings({ fps: 5, kbps: null, prefer: 'sharp', size: '1080', sound: false });
    expect(p.loadShareSettings()).toMatchObject({ sound: false });
    p.saveLayout('dock');
    expect(p.loadLayout()).toBe('dock');
  });
  it('survives storage that throws', async () => {
    const boom = () => { throw new Error('blocked'); };
    const p = await load({ getItem: boom, setItem: boom });
    expect(() => p.saveShareSettings(DEFAULT as never)).not.toThrow();
    expect(() => p.saveLayout('focus')).not.toThrow();
    expect(p.loadShareSettings()).toEqual(DEFAULT);
    expect(p.loadLayout()).toBe('grid');
  });
});
