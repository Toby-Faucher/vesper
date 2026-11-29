export type Engine = 'firefox' | 'other';
export const MIN_KBPS = 500, MAX_KBPS = 30_000;
/** The most Vesper suggests: four shares at this rate fit the server's room cap, and it is the load the test measured. */
export const SUGGEST_MAX_KBPS = 10_000;

export const engineOf = (userAgent: string): Engine => (/Firefox\/\d/.test(userAgent) ? 'firefox' : 'other');

const blocks = (w: number, h: number) => Math.ceil(w / 16) * Math.ceil(h / 16);

/** Firefox caps the send rate by picture size (16x16 blocks). Other engines have no cap of their own. */
export function ceilingKbps(engine: Engine, width: number, height: number): number {
  if (engine !== 'firefox') return MAX_KBPS;
  const b = blocks(width, height);
  if (b >= blocks(1920, 1200)) return 10_000;
  if (b >= blocks(1280, 720)) return 5_000;
  if (b >= blocks(800, 480)) return 2_500;
  return 2_000;
}

/** About half the measured upload, rounded to 500, never above the preset's bitrate (`PRESET_KBPS`), 10 Mbps or the ceiling.
 * Unmeasured: the preset's bitrate. */
export function suggestKbps(uploadKbps: number | null, ceiling: number, preset: number): number {
  const want = uploadKbps === null ? preset : Math.min(preset, Math.round(uploadKbps / 2 / 500) * 500);
  return Math.min(ceiling, SUGGEST_MAX_KBPS, Math.max(MIN_KBPS, want));
}
