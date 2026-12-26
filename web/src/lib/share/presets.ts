// What Sharp and Smooth mean: the frame rate, picture size and bitrate each starts at. The desktop app has the same
// table (desktop/src/voice/share.rs), but its Smooth starts at 60 fps. The numbers follow other apps' screen presets
// (docs/decisions/0013-share-presets.md): LiveKit sends 1080p at 15 fps in 2.5 Mbps and 1080p at 30 fps in 5 Mbps; Jitsi
// sends screens at 5 fps in 2.5 Mbps.
export type Prefer = 'sharp' | 'smooth';
export type Fps = 5 | 15 | 30 | 60;
/** The most a picture is sent at: up to 1080p or 1440p (in pixels, any shape), or the screen's own size. */
export type Size = '1080' | '1440' | 'full';

export const FPS: readonly Fps[] = [5, 15, 30, 60];
export const SIZES: readonly Size[] = ['1080', '1440', 'full'];
const PIXELS: Record<Size, number> = { '1080': 1920 * 1080, '1440': 2560 * 1440, full: Infinity };

/** Sharp: text, code and slides, at full detail and a low frame rate. Smooth: video and games. Smooth started at 60 fps
 * until 2026-12-25: 30 costs the sharer's computer 18 to 43 % fewer CPU cycles (docs/decisions/0013-share-presets.md). */
export const PRESETS: Record<Prefer, { fps: Fps; size: Size }> = {
  sharp: { fps: 15, size: '1440' },
  smooth: { fps: 30, size: '1080' },
};

/** The bitrate both presets start at, before the upload limits it: about LiveKit's 1080p15 (2.5 Mbps) scaled to 1440p.
 * Smooth had 8 Mbps (5 Mbps at 30 fps) until 2026-11-29: a sender that fast overflows an upload that drops, and its
 * viewers freeze longer (docs/testing/latency.md, "A web sender on a squeezed upload"). */
export const PRESET_KBPS = 4_000;

/** How much to scale a `w` x `h` picture down so it fits `size`: 1 or more. 1 for an unknown size. */
export function scaleFor(w: number, h: number, size: Size): number {
  if (!(w > 0 && h > 0)) return 1;
  return Math.max(1, Math.sqrt((w * h) / PIXELS[size]));
}
/** The size a `w` x `h` picture is sent at. */
export function fitted(w: number, h: number, size: Size): { w: number; h: number } {
  const k = scaleFor(w, h, size);
  return { w: Math.floor(w / k), h: Math.floor(h / k) };
}
