// Screen shares in the current call, for the call bar and the share panel. voice.svelte.ts fills and clears it.
import { loadLayout, type Layout } from './layout';
import type { Fps, Prefer, Size } from './presets';

/** A pointer click on a share, shown until `until` (Date.now() ms). */
export type Marker = { share: string; from: string; x: number; y: number; until: number };
/** My own share. `sound` is its sound's track, if it came with one, and `soundOn` whether that is sent. */
export type Mine = { sound: MediaStreamTrack | null; soundOn: boolean; track: MediaStreamTrack; fps: Fps; kbps: number; prefer: Prefer; size: Size; watchers: number; /** The server says everyone who watches shows H.264. */ h264?: boolean };

// Sets and Maps are replaced, not changed, so readers see the change (as voice.speaking).
class Shares {
  /** Remote video by user_id. Every member who can send video has one, sharing or not. */
  streams = $state.raw(new Map<string, MediaStream>());
  hidden = $state(new Set<string>());
  /** Sharers whose share's sound I muted, for this call. */
  quiet = $state.raw(new Set<string>());
  /** Tiles mounted in an open panel. */
  shown = $state(new Set<string>());
  popped = $state<string | null>(null);
  layout = $state<Layout>(loadLayout());
  focus = $state<string | null>(null);
  panelOpen = $state(true);
  chatOpen = $state(false);
  tabVisible = $state(true);
  markers = $state.raw<Marker[]>([]);
  mine = $state.raw<Mine | null>(null);
  /** This call can send a share's sound (the server has `share_sound`). */
  canSound = $state(false);
}
export const shares = new Shares();

/** The call ended: everything of it goes, without telling the server. My own track is stopped by the caller, and the watch
 * gates are reset by the call code (watch.ts). */
export function clearShares(): void {
  Object.assign(shares, {
    streams: new Map(), hidden: new Set(), quiet: new Set(), shown: new Set(), popped: null, focus: null, panelOpen: true, chatOpen: false, markers: [], mine: null,
  });
}
