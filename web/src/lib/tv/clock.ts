import type { TvClock } from '../gen/TvClock';

// The TV's clock (ADR 0022). The server sends relative times only; `since` is how long ago (ms) the clock arrived here.

/** Where playback is now, in ms. */
export const position = (c: TvClock, since: number): number =>
  c.playing ? c.position_ms + Math.max(0, since - c.count_in_ms) : c.position_ms;

/** The "3, 2, 1" before it moves: whole seconds left, 0 once it runs or while paused. */
export const countIn = (c: TvClock, since: number): number => (c.playing ? Math.max(0, Math.ceil((c.count_in_ms - since) / 1000)) : 0);

/** 65000 is "1:05", 3665000 is "1:01:05". */
export function timeText(ms: number): string {
  const s = Math.floor(ms / 1000);
  const two = (n: number) => String(n).padStart(2, '0');
  const [h, m] = [Math.floor(s / 3600), Math.floor(s / 60) % 60];
  return h ? `${h}:${two(m)}:${two(s % 60)}` : `${m}:${two(s % 60)}`;
}

/** Reads "1:05", "1:01:05" or "65" (seconds) as ms; null when it is no time. */
export function parseTime(text: string): number | null {
  const m = /^(?:(?:(\d{1,2}):)?(\d{1,3}):)?(\d{1,5})$/.exec(text.trim());
  if (!m || (m[2] !== undefined && Number(m[3]) > 59) || (m[1] !== undefined && Number(m[2]) > 59)) return null;
  return ((Number(m[1] ?? 0) * 60 + Number(m[2] ?? 0)) * 60 + Number(m[3])) * 1000;
}
