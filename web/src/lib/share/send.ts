// The sharer's side: the screen capture and the video sender's encoding. In the call chunk (voice.svelte.ts gets it there).
import { scaleFor, type Prefer, type Size } from './presets';
import { soundAllowed, soundFrom, withSound } from './sound';

type Settings = { track: MediaStreamTrack; fps: number; kbps: number; prefer: Prefer; size: Size };
type Picture = { width?: number; height?: number };

/** One layer, scaled down to the size's pixels (`picture` is the captured track's size). Voice gets the higher
 * priority (join.ts). */
export function encodingFor(s: { fps: number; kbps: number; size: Size }, picture: Picture, active: boolean): RTCRtpEncodingParameters {
  const scaleResolutionDownBy = scaleFor(picture.width ?? 0, picture.height ?? 0, s.size);
  return { active, maxBitrate: s.kbps * 1000, maxFramerate: s.fps, scaleResolutionDownBy, priority: 'low', networkPriority: 'low' };
}
export const degradationFor = (p: Prefer): RTCDegradationPreference => (p === 'sharp' ? 'maintain-resolution' : 'maintain-framerate');
export const hintFor = (p: Prefer): 'detail' | 'motion' => (p === 'sharp' ? 'detail' : 'motion');

/** `active` false stops the encoder: nobody watches. `s.track` is the shared one (the sender has none before it is
 * attached); its size sets the scale. Also sets its content hint, for a changed preference. */
export async function applyShare(sender: RTCRtpSender, s: Settings, active: boolean): Promise<void> {
  const t = s.track;
  if ('contentHint' in t) t.contentHint = hintFor(s.prefer);
  const picture = t.getSettings?.() ?? {};
  const set = (withPref: boolean) => {
    const p = sender.getParameters();
    p.encodings = [{ ...p.encodings[0], ...encodingFor(s, picture, active) }];
    return sender.setParameters(withPref ? { ...p, degradationPreference: degradationFor(s.prefer) } : p);
  };
  // A browser without degradationPreference may refuse the whole call: the encoding matters more.
  await set(true).catch(() => set(false));
}

/** What was picked: the screen, and its sound if it was asked for, came along and can be shared. */
export type Captured = { track: MediaStreamTrack; sound: MediaStreamTrack | null };

/** The browser's screen picker. Null when the person cancels it. */
export async function capture(fps: number, prefer: Prefer, sound: boolean): Promise<Captured | null> {
  let s: MediaStream;
  try {
    s = await navigator.mediaDevices.getDisplayMedia(withSound({ frameRate: fps }, sound ? soundFrom() : 'none'));
  } catch (e) {
    const name = (e as { name?: string } | null)?.name;
    if (name === 'NotAllowedError' || name === 'AbortError') return null;
    throw e;
  }
  const t = s.getVideoTracks()[0];
  if ('contentHint' in t) t.contentHint = hintFor(prefer);
  const a = sound ? s.getAudioTracks()[0] : undefined;
  if (!a) return { track: t, sound: null };
  if (!soundAllowed(t.getSettings().displaySurface, a.getSettings())) {
    a.stop();
    return { track: t, sound: null };
  }
  if ('contentHint' in a) a.contentHint = 'music';
  return { track: t, sound: a };
}
