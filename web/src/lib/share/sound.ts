// A share's sound (docs/decisions/0021-share-sound.md): what this browser can capture, and how it is sent. In the call chunk.

/** What the sound is sent at, in kbps: stereo Opus. The server counts the same in the room's budget (`SHARE_SOUND_KBPS`). */
export const SOUND_KBPS = 128;

// TypeScript's DOM types do not have these yet (Screen Capture extensions).
type Supported = MediaTrackSupportedConstraints & { suppressLocalAudioPlayback?: boolean; restrictOwnAudio?: boolean };
type Settings = MediaTrackSettings & { restrictOwnAudio?: boolean };

/**
 * What sound this browser can share. `none`: none at all (Firefox and Safari give no audio with a screen). `tab`: a tab's own.
 * `all`: also a whole screen's, because this browser can leave our own page's sound (the call) out of it.
 */
export type SoundFrom = 'none' | 'tab' | 'all';
export function soundFrom(supported: Supported = navigator.mediaDevices?.getSupportedConstraints?.() ?? {}): SoundFrom {
  // A constraint for the audio of a captured tab: only browsers that capture one have it.
  if (!supported.suppressLocalAudioPlayback) return 'none';
  return supported.restrictOwnAudio ? 'all' : 'tab';
}

/** The picker's options with sound. The sound comes as it is: no echo cancellation, noise filter or gain. */
export function withSound(video: MediaTrackConstraints, from: SoundFrom): DisplayMediaStreamOptions {
  if (from === 'none') return { video, audio: false };
  const audio = {
    echoCancellation: false, noiseSuppression: false, autoGainControl: false, channelCount: 2,
    suppressLocalAudioPlayback: false, // the sharer goes on hearing it
    ...(from === 'all' && { restrictOwnAudio: true }),
  };
  // Our own tab, and a window's sound (it can be all of this browser's, the call in it too), are not offered.
  const picker = { selfBrowserSurface: 'exclude', systemAudio: from === 'all' ? 'include' : 'exclude', windowAudio: 'exclude' };
  return { video, audio, ...picker } as DisplayMediaStreamOptions;
}

/**
 * Whether the sound that came with a `surface` can be shared: only when the call cannot be in it, or the others would hear
 * themselves. A tab's sound is that tab's. A screen's is everything that plays, so the browser must say it left our page out.
 */
export function soundAllowed(surface: string | undefined, sound: Settings): boolean {
  return surface === 'browser' || (surface === 'monitor' && sound.restrictOwnAudio === true);
}

/** Starts (`track`) or ends (null) sending. `active` false stops the encoder: nobody watches, or the sound is switched off. */
export async function applySound(sender: RTCRtpSender, track: MediaStreamTrack | null, active: boolean): Promise<void> {
  const p = sender.getParameters();
  // Between voice and the picture on a busy link.
  p.encodings = [{ ...p.encodings[0], active, maxBitrate: SOUND_KBPS * 1000, priority: 'medium', networkPriority: 'medium' }];
  await sender.setParameters(p).catch(() => {}); // best effort, as voice's priority: the SDP has the bitrate too
  if (sender.track !== track) await sender.replaceTrack(track);
}

/** Stops the sound and calls `gone` when it ends before the picture, or when the person switches the share to a surface whose
 * sound the call may be in. */
export function followSound(picture: MediaStreamTrack, sound: MediaStreamTrack, gone: () => void): void {
  sound.addEventListener('ended', gone);
  const check = () => {
    if (soundAllowed(picture.getSettings().displaySurface, sound.getSettings())) return;
    sound.stop(); // fires no `ended`
    gone();
  };
  for (const t of [picture, sound]) t.addEventListener('configurationchange', check);
}
