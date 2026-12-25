// How fast my screen is captured. Firefox captures and converts it at the full rate while nobody watches, and captures
// and encodes a screen that does not change at the full rate too. Chromium captures only what changes, so the still
// rule never applies to it. Pure: voice.svelte.ts polls the sender and applies the rate. In the call chunk.

/** The capture rate while nobody watches, or while the screen does not change: half the share's. Not lower: the
 * encoder's rate control still counts on the slow rate when the full one comes back, overshoots, and frames queue.
 * Measured in Firefox 160 at 60 fps: after 1, 8 or 15 fps the watcher got a quarter to a half of the frames for up to
 * 3 s; after 30 it got about as many as with no slowing. */
export const slowFps = (fps: number): number => Math.ceil(fps / 2);
/** A browser that sends no more frames a second than this of an unchanged screen (Chromium: 1) skips them itself. */
export const SKIPPING_FPS = 10;
/** Slowing down waits for this long without a change. */
export const QUIET_MS = 2000;
/** VP8's quantizer (0 to 127) under which a still picture is sharp. Above it the encoder is still refining. */
export const SHARP_QP = 30;
/** Frames of a picture that does not change average no more than this. Measured in Firefox 160 (VP8, 1821x1138 and
 * 1920x1200): 440 to 470 bytes unchanged, 590 and up with one character moving. */
export const SMALL_BYTES = 530;

/** The sender's totals at `at` ms. */
export type Sample = { at: number; bytes: number; frames: number; qp: number };
export type Still = {
  slow: boolean;
  last: Sample | null;
  /** When the quiet run began, or null. */
  since: number | null;
  /** A large frame just ended a slow stretch. If the next sample is quiet, it was alone: slow again at once. */
  woke: boolean;
};
export const MOVING: Still = { slow: false, last: null, since: null, woke: false };

/** The next state after a sample. A sample with no new frame changes nothing. */
export function step(s: Still, now: Sample): Still {
  const { last } = s;
  if (!last) return { ...s, last: now };
  const frames = now.frames - last.frames;
  if (frames <= 0) return s;
  const quiet = (now.bytes - last.bytes) / frames <= SMALL_BYTES && (now.qp - last.qp) / frames < SHARP_QP;
  const moving = { ...MOVING, last: now };
  if (s.slow) return quiet ? { ...s, last: now } : { ...moving, woke: true };
  if (!quiet) return moving;
  // The browser's bandwidth probe (every 5 s) and a lone change look like this: no second QUIET_MS wait.
  if (s.woke) return { ...moving, slow: true };
  // A browser that already sends few frames of a still screen (Chromium) has nothing to save.
  if ((frames * 1000) / (now.at - last.at) <= SKIPPING_FPS) return moving;
  const since = s.since ?? last.at;
  return { ...moving, slow: now.at - since >= QUIET_MS, since };
}

/** The capture rate to ask for. `fps` is the share's own. */
export const captureFps = (fps: number, watchers: number, still: Still): number => (watchers === 0 || still.slow ? slowFps(fps) : fps);
/** How long to the next sample: short while slowed, so a change is not missed for long, and just after it. */
export const pollMs = (still: Still): number => (still.slow || still.woke ? 250 : 1000);

/** The video sender's totals. Null when the browser does not report them: then the rate is never lowered. */
export function sampleOf(report: RTCStatsReport): Sample | null {
  for (const r of report.values()) {
    const { type, timestamp: at, bytesSent: bytes, framesEncoded: frames, qpSum: qp } = r;
    if (type === 'outbound-rtp' && bytes !== undefined && frames !== undefined && qp !== undefined) return { at, bytes, frames, qp };
  }
  return null;
}
