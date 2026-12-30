// The sharer's side: the screen capture and the video sender's encoding. In the call chunk (voice.svelte.ts gets it there).
import { isShareH264 } from '../protocol';
import { engineOf } from './ceiling';
import { fitted, scaleFor, type Prefer, type Size } from './presets';
import { soundAllowed, soundFrom, withSound } from './sound';

type Settings = { track: MediaStreamTrack; fps: number; kbps: number; prefer: Prefer; size: Size; h264?: boolean };
type Picture = { width?: number; height?: number };

/** One layer, scaled down to the size's pixels (`picture` is the captured track's size). Voice gets the higher
 * priority (join.ts). */
export function encodingFor(s: { fps: number; kbps: number; size: Size }, picture: Picture, active: boolean): RTCRtpEncodingParameters {
  const scaleResolutionDownBy = scaleFor(picture.width ?? 0, picture.height ?? 0, s.size);
  return { active, maxBitrate: s.kbps * 1000, maxFramerate: s.fps, scaleResolutionDownBy, priority: 'low', networkPriority: 'low' };
}
export const degradationFor = (p: Prefer): RTCDegradationPreference => (p === 'sharp' ? 'maintain-resolution' : 'maintain-framerate');
export const hintFor = (p: Prefer): 'detail' | 'motion' => (p === 'sharp' ? 'detail' : 'motion');

// TypeScript's DOM types have neither yet (WebRTC-SVC, WebRTC extensions).
type Encoding = RTCRtpEncodingParameters & { codec?: RTCRtpCodec; scalabilityMode?: string };

/** Why this page sends VP8 whatever the server says: H.264 failed here once. */
let failed = false;

/** The ways to send H.264, the most temporal layers first, from what the relay and the browser agreed on, and only where the browser says the computer has an encoder
 * for it in hardware: in software VP8 is better for a screen. Firefox encodes it in software only. */
async function h264(sender: RTCRtpSender, s: Settings, picture: Picture): Promise<Encoding[]> {
  const codec = sender.getParameters().codecs.find(isShareH264);
  if (failed || !codec || engineOf(navigator.userAgent) === 'firefox') return [];
  const { w: width, h: height } = fitted(picture.width || 1920, picture.height || 1080, s.size);
  const contentType = `${codec.mimeType};${codec.sdpFmtpLine}`;
  const video = { contentType, width, height, bitrate: s.kbps * 1000, framerate: s.fps };
  const modes: Encoding[] = [];
  // One question for each: Chrome takes three layers from a card that makes fewer, and then encodes in software. One layer is
  // what every encoder makes, so that is asked without a mode.
  for (const scalabilityMode of ['L1T3', 'L1T2', 'L1T1']) {
    const ask = { ...video, ...(scalabilityMode !== 'L1T1' && { scalabilityMode }) };
    const { powerEfficient } = await navigator.mediaCapabilities.encodingInfo({ type: 'webrtc', video: ask });
    if (powerEfficient) modes.push({ codec, scalabilityMode });
  }
  return modes;
}

/** Frames of the share, at the last check. From 0, so an encoder that never starts is found at the first one. */
let last: { made: number; came: number } | undefined = { made: 0, came: 0 };

/** Asked every few seconds while a share may be H.264. False, once, when its encoder failed: it makes no frames of the ones that
 * come, or the browser changed to software, as it does on its own. The next `applyShare` sends VP8. */
export async function h264Works(sender: RTCRtpSender): Promise<boolean> {
  if (failed) return true;
  // Without a connection the browser encodes nothing, and that is no fault of the encoder. The next check starts anew.
  if (!/^(connected|completed)$/.test(sender.transport?.iceTransport.state ?? 'connected')) {
    last = undefined;
    return true;
  }
  const stats = await sender.getStats();
  let came = 0, out: Record<string, any> | undefined;
  for (const r of stats.values()) {
    if (r.type === 'media-source') came = r.frames ?? 0;
    if (r.type === 'outbound-rtp' && /h264/i.test(stats.get(r.codecId)?.mimeType)) out = r;
  }
  const made = out?.framesEncoded ?? 0;
  failed = !!out && (out.powerEfficientEncoder === false || (!!last && made === last.made && came > last.came + 5));
  last = { made, came };
  return !failed;
}

/** `active` false stops the encoder: nobody watches. `s.track` is the shared one (the sender has none before it is
 * attached); its size sets the scale. Also sets its content hint, for a changed preference. */
export async function applyShare(sender: RTCRtpSender, s: Settings, active: boolean): Promise<void> {
  const t = s.track;
  if ('contentHint' in t) t.contentHint = hintFor(s.prefer);
  const picture = t.getSettings?.() ?? {};
  const ways = s.h264 && active ? await h264(sender, s, picture).catch(() => []) : [];
  const set = (withPref: boolean, way?: Encoding) => {
    const p = sender.getParameters();
    const e: Encoding = p.encodings[0];
    // Back from H.264, to the three layers it started with. Named: Chromium keeps H.264 when no codec is given.
    if (e.codec) Object.assign(e, { codec: p.codecs.find((c) => /vp8/i.test(c.mimeType)), scalabilityMode: 'L1T3' });
    p.encodings = [{ ...e, ...encodingFor(s, picture, active), ...way }];
    return sender.setParameters(withPref ? { ...p, degradationPreference: degradationFor(s.prefer) } : p);
  };
  for (const way of ways) if (await set(true, way).then(() => true, () => false)) return;
  if (ways.length) failed = true; // refused, after all: VP8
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
