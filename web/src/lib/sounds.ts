import type { Sound } from './gen/Sound';

// The soundboard's pure parts (ADR 0018). The store is sounds.svelte.ts.

/** Clip volume, for you: 0 to 100, saved in this browser. */
export const CLIP_VOLUME_KEY = 'vesper.clipVolume';
export const CLIP_VOLUME_DEFAULT = 60;

export function loadClipVolume(storage: Pick<Storage, 'getItem'> | null): number {
  const v = Number(storage?.getItem(CLIP_VOLUME_KEY) ?? NaN);
  return Number.isFinite(v) ? Math.min(100, Math.max(0, Math.round(v))) : CLIP_VOLUME_DEFAULT;
}

/**
 * Alt+1 to Alt+9 play clips only when turned on (on the board): Firefox on Linux uses those keys to pick a tab. Saved in
 * this browser, off unless turned on. The desktop app has no such clash and always takes them.
 */
export const CLIP_KEYS_KEY = 'vesper.clipKeys';
export const loadClipKeys = (storage: Pick<Storage, 'getItem'> | null): boolean => storage?.getItem(CLIP_KEYS_KEY) === 'on';

/** The gain of a clip at a volume of 0 to 100. Squared, so the low half of the slider is usable. */
export const clipGain = (volume: number) => (Math.min(100, Math.max(0, volume)) / 100) ** 2;

/** "0:02": a clip's length, rounded up to whole seconds. */
export const clipLength = (ms: number) => `0:${String(Math.min(59, Math.ceil(ms / 1000))).padStart(2, '0')}`;

/** The clip's audio. The URL with its version is immutable, so the browser caches it. */
export const clipUrl = (s: Pick<Sound, 'id' | 'version'>) => `/api/sounds/${s.id}/audio?v=${s.version}`;

/** Clips whose name holds `query`, ignoring case, in board order. */
export function findClips(list: Sound[], query: string): Sound[] {
  const q = query.trim().toLowerCase();
  return q ? list.filter((s) => s.name.toLowerCase().includes(q)) : list;
}

/** Alt+1 to Alt+9 (by key position, so any layout and macOS's Option work): the clip's place on the board, 0 to 8. */
export function clipKey(e: Pick<KeyboardEvent, 'altKey' | 'ctrlKey' | 'metaKey' | 'shiftKey' | 'code' | 'repeat'>): number | null {
  if (!e.altKey || e.ctrlKey || e.metaKey || e.shiftKey || e.repeat) return null;
  const m = /^(?:Digit|Numpad)([1-9])$/.exec(e.code);
  return m ? Number(m[1]) - 1 : null;
}

/**
 * The server's Sound limit (`limits.rs`): 3 in a row, then one every 4 s. The client keeps the same count, so a button
 * press past it says so at once instead of sending a play the server refuses.
 */
export class PlayBudget {
  static readonly BURST = 3;
  static readonly PER_MS = 4000;
  private tokens = PlayBudget.BURST;
  private at = 0;

  /** Takes one, or returns the ms until one is free. */
  take(now: number): number {
    this.tokens = Math.min(PlayBudget.BURST, this.tokens + (this.at ? (now - this.at) / PlayBudget.PER_MS : 0));
    this.at = now;
    if (this.tokens >= 1) {
      this.tokens -= 1;
      return 0;
    }
    return Math.ceil((1 - this.tokens) * PlayBudget.PER_MS);
  }
}

/** What an upload refusal says, from the server's message when it has one. */
export function uploadError(status: number, detail: string): string {
  if (status === 413) return 'That file is over 512 KB. Clips are short: up to 5 seconds.';
  if (status === 403) return 'Only moderators add clips on this server.';
  if (status === 409) return detail.includes('full') ? 'The soundboard is full. Remove a clip first.' : 'A clip with that name exists.';
  if (status === 429) return 'Too many uploads. Wait a minute and try again.';
  if (status === 400 && detail) return `${detail[0].toUpperCase()}${detail.slice(1)}.`;
  return 'The clip could not be added. Try again.';
}
