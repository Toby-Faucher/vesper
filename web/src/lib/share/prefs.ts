import { FPS, PRESETS, SIZES, type Fps, type Prefer, type Size } from './presets';

export type { Prefer } from './presets';
export { LAYOUT_KEY, loadLayout, saveLayout, type Layout } from './layout';
/** kbps null means use the suggestion. `sound`: share the sound too, where the browser can. `v` 2: the presets (v2.4). */
export type ShareSettings = { fps: Fps; kbps: number | null; prefer: Prefer; size: Size; sound: boolean };

export const SHARE_KEY = 'vesper.share';

const storage = (() => { try { return localStorage; } catch { return null; } })();
const fresh = (prefer: Prefer): ShareSettings => ({ ...PRESETS[prefer], kbps: null, prefer, sound: true });

/** The saved choice. One saved before the presets keeps Sharp or Smooth, takes that preset's size, and drops the
 * bitrate (it was the old suggestion, made for 60 fps at the screen's own size); Sharp also drops its frame rate,
 * which was nearly always the old default of 60. */
export function loadShareSettings(): ShareSettings {
  try {
    const v = JSON.parse(storage?.getItem(SHARE_KEY) ?? 'null');
    if (v?.prefer !== 'sharp' && v?.prefer !== 'smooth') return fresh('sharp');
    const prefer: Prefer = v.prefer;
    if (v.v !== 2) return { ...fresh(prefer), fps: prefer === 'smooth' && (v.fps === 30 || v.fps === 60) ? v.fps : PRESETS[prefer].fps };
    const kbps = v.kbps;
    return {
      prefer,
      fps: FPS.includes(v.fps) ? v.fps : PRESETS[prefer].fps,
      size: SIZES.includes(v.size) ? v.size : PRESETS[prefer].size,
      kbps: typeof kbps === 'number' && kbps >= 500 && kbps <= 30_000 ? kbps : null,
      sound: v.sound !== false,
    };
  } catch {
    return fresh('sharp');
  }
}
export function saveShareSettings(s: ShareSettings): void {
  try { storage?.setItem(SHARE_KEY, JSON.stringify({ v: 2, ...s })); } catch { /* storage blocked: the setting lasts this page */ }
}
