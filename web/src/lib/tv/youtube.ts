import type { TvClock } from '../gen/TvClock';
import { position } from './clock';

// YouTube's player follows the TV's clock (ADR 0022). The player is a frame of theirs and is driven with the messages their
// own script would send, so that script never runs on our page. Times are ms, `now` is performance.now().

export const PLAYER = 'https://www.youtube-nocookie.com';
export const playerUrl = (id: string, origin: string): string =>
  `${PLAYER}/embed/${id}?${new URLSearchParams({ enablejsapi: '1', playsinline: '1', rel: '0', origin })}`;

/** What the player says about itself. */
export interface Info { playerState?: number; currentTime?: number; duration?: number }
export type Heard = { info: Info } | { error: number } | null;

/** One message from the player's frame; null when it says nothing we use. */
export function hear(data: unknown): Heard {
  try {
    const m = JSON.parse(data as string) as { event?: string; info?: unknown } | null;
    if (m?.event === 'onError') return { error: Number(m.info) };
    if ((m?.event === 'infoDelivery' || m?.event === 'initialDelivery') && m.info && typeof m.info === 'object') return { info: m.info };
    if (m?.event) return { info: {} };
  } catch {
    // not one of theirs
  }
  return null;
}

/** Their error numbers in words. */
export const errorText = (code: number): string =>
  code === 101 || code === 150 ? 'The owner of this video lets it play on YouTube only.'
  : code === 100 ? 'This video is gone or private.'
  : code === 153 ? 'YouTube refused the player, because your browser or an extension hides which site it is on.'
  : `YouTube could not play this video (error ${code}).`;

export type Command = [func: 'playVideo' | 'pauseVideo'] | [func: 'seekTo', seconds: number];
/** Why the video does not follow: this person paused it, it is out of sight, or the browser did not let it start. */
export type Hint = 'own' | 'hidden' | 'stuck' | '';

const OFF_MS = 1500; // each seek interrupts the video, so nearer than this is left alone
const [ENDED, PLAYING, PAUSED, BUFFERING] = [0, 1, 2, 3];

export class Follower {
  private state = -1;
  private ms = 0;
  private seen = 0; // when `ms` was said
  private moved = -Infinity; // when it last changed: in an advert the state is "playing" and the video stands still
  private length = 0;
  private own = false;
  private pausedAt = -Infinity;
  private playedAt = -Infinity;
  private stopped = false; // we paused it: one that was loading then goes on saying "buffering", and stands still
  private tries = 0;
  private soughtAt = -Infinity;
  private wait = 4000; // between two seeks: doubles while they do not help, as on a slow line
  private clock: TvClock | null = null;

  report(i: Info, now: number): void {
    if (i.duration) this.length = i.duration * 1000;
    if (i.currentTime !== undefined) {
      const ms = i.currentTime * 1000;
      if (ms !== this.ms) this.moved = now;
      this.ms = ms;
      this.seen = now;
    }
    if (i.playerState === undefined || i.playerState === this.state) return;
    // Paused and not by us: this person pressed pause in the player.
    if (i.playerState === PAUSED && this.state === PLAYING && this.clock?.playing && now - this.pausedAt > 1500) this.own = true;
    if (i.playerState === PLAYING || i.playerState === ENDED) this.own = false;
    if (i.playerState === PLAYING) Object.assign(this, { tries: 0, stopped: false });
    this.state = i.playerState;
  }

  /** The person wants to watch with the others again. */
  rejoin(): void {
    this.own = false;
    this.playedAt = -Infinity;
  }

  /** What to tell the player now. `since` is how long ago `clock` came; `visible`: more than half of the player is in sight. */
  step(clock: TvClock, since: number, visible: boolean, now: number): { commands: Command[]; hint: Hint } {
    const fresh = clock !== this.clock;
    if (fresh) Object.assign(this, { clock, wait: 4000, soughtAt: -Infinity });
    const target = position(clock, since);
    const state = this.state === BUFFERING && this.stopped ? PAUSED : this.state;
    const going = state === PLAYING || state === BUFFERING;
    const at = this.state === PLAYING ? this.ms + now - this.seen : this.ms;
    const off = Math.abs(at - target) > OFF_MS;
    const out = (commands: Command[], hint: Hint = '') => ({ commands, hint });
    const seek = (): Command => {
      this.soughtAt = now;
      return ['seekTo', target / 1000];
    };
    const pause = (): Command => {
      this.pausedAt = now;
      this.stopped = true;
      return ['pauseVideo'];
    };

    if (!clock.playing || since < clock.count_in_ms) {
      this.own = false;
      this.tries = 0;
      if (going) return out([pause()]);
      // A seek can start a paused player, so it is told to pause again.
      if (state === PAUSED && off && now - this.soughtAt > 1000) return out([seek(), pause()]);
      return out([]);
    }
    if (this.own) return out([], 'own');
    if (this.length && target > this.length - 1000) return out([]); // over: the player shows its own end
    if (going) {
      if (!off) this.wait = 4000;
      const stands = state === BUFFERING || now - this.moved > 1000;
      if (off && (fresh || (!stands && now - this.soughtAt > this.wait))) {
        this.wait = Math.min(60_000, this.wait * 2);
        return out([seek()]);
      }
      return out([]);
    }
    // YouTube's rule: nothing starts on its own unless more than half of the player is in sight.
    if (!visible) return out([], 'hidden');
    const hint = this.tries > 2 ? 'stuck' : '';
    if (now - this.playedAt < 2000) return out([], hint);
    this.playedAt = now;
    this.stopped = false;
    this.tries++;
    return out(off ? [seek(), ['playVideo']] : [['playVideo']], hint);
  }
}
