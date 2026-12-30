// The voice call, moved from Room.svelte so it outlives the screen that shows it.
import { tick, untrack } from 'svelte';
import { callEvent, idleCall, micOff, toggledMute, wireVoiceState } from './call';
import { onLogout, session } from './session.svelte';
import type { Playback } from './playback';
import { restoreVolumes, saveVolumes, shareVolumeKey } from './volume';
import type { Capture } from './audio/capture';
import { captureContext } from './audio/context';
import { loadSettings, saveSettings, type AudioSettings } from './audio/settings';
import { DEVICE_MESSAGES, MIC_FALLBACK, SPEAKER_FALLBACK, applyBitrate, classifyMediaError, deviceGone, micStartError, missingDevice, newInputs, trackLive, watchDevices } from './devices';
import { pttKeyEvent } from './audio/ptt';
import { isTyping } from './ui/keys';
import { MIC_QUIET, micSilence, type MicWarning } from './audio/mic-silence';
import { MUTED_QUIET, SPEECH_RMS, mutedSpeech } from './audio/muted-speech';
import type { DenoiseMode } from './audio/mode';
import type { Diag } from './diag';
import type { Quality } from './ui/quality';
import type { Link } from './ui/link';
import { callCue, shareCue, type CallSnap } from './ui/cues';
import type { Peer } from './gen/Peer';
import { chime } from './ui/chime';
import { loadLevelling, loadPrefs, saveLevelling } from './ui/prefs';
import { lazy } from './ui/lazy';
import { api } from './api';
import type { CallTally } from './call-summary';
import type { ServerMsg } from './gen/ServerMsg';
import type { ShareSettings } from './share/prefs';
import { clearShares, shares, type Mine } from './share/state.svelte';
import type { Signaling } from './signaling';
import { claimSoundError } from './sound-claim';

// Accessing localStorage itself throws when storage is blocked.
const storage = (() => { try { return localStorage; } catch { return null; } })();

class Voice {
  joinedRoom = $state<number | null>(null);
  joining = $state(false);
  forceMuted = $state(false);
  forceMutedUntil = $state<number | null>(null);
  joined = $state(false);
  error = $state('');
  userId = $state('');
  muted = $state(false);
  deafened = $state(false);
  volumes = $state<Record<string, number>>({});
  speaking = $state<Set<string>>(new Set());
  mic = $state.raw<MediaStream>();
  capture = $state.raw<Capture>();
  settings = $state<AudioSettings>(loadSettings(storage));
  joinedBitrate = $state(64); // set at join
  pc = $state.raw<RTCPeerConnection>();
  /** The channel my gamepad goes out on, where the server has games. */
  pad = $state.raw<RTCDataChannel>();
  deviceError = $state('');
  /** A saved mic or speaker was gone, so the default one is used. */
  notice = $state('');
  offered = $state<MediaDeviceInfo | null>(null);
  pttHeld = $state(false);
  mode = $state<DenoiseMode>('deepfilter');
  modeReason = $state('');
  micWarning = $state<MicWarning>(null);
  /** The mic hears speech while you are muted: the call bar says "You are muted" (muted-speech.ts). */
  mutedSpeech = $state(false);
  quality = $state<Quality>('unknown');
  /** The last stats summary behind `quality`, for qualityText. */
  diag = $state.raw<Diag | null>(null);
  /** Connection quality per person in the call (you too), keyed on user_id. Empty when not in a call. */
  links = $state.raw<Record<string, Link>>({});
  /** True while Retry microphone runs. */
  retrying = $state(false);
  /** The room of a call whose socket dropped: joined again on the next socket, for up to REJOIN_MS. */
  rejoin = $state<number | null>(null);
  /** The socket dropped mid-call, and the call goes on: the next socket takes it back (`resume`), for up to REJOIN_MS. */
  resuming = $state(false);
  /** A resume has taken longer than RECONNECTING_AFTER_MS: the call bar says "Reconnecting". A shorter gap shows nothing. */
  reconnecting = $state(false);
  /** "Even out voices" (Settings > Voice), saved in this browser. */
  levelling = $state(loadLevelling());
}
export const voice = new Voice();

let callOff: (() => void) | undefined; // drops the call's handlers from the shared socket
let callSession = 0; // the server's number for this call, for `resume` (0: an older server, no resume)
let callRebind: ((s: Signaling) => void) | undefined; // moves the call's handlers to a new socket
let quietTimer: ReturnType<typeof setTimeout> | undefined; // sets voice.reconnecting
/** A resume that takes longer than this shows "Reconnecting" in the call bar. */
export const RECONNECTING_AFTER_MS = 4000;
let playback: Playback | undefined;
let sender: RTCRtpSender | undefined;
let video: RTCRtpSender | undefined; // the screen share's sender, from joinRoom
let sound: RTCRtpSender | undefined; // its sound's
let soundMids: ReadonlySet<string> = new Set(); // the m-lines of share sound
let applying: Promise<unknown> = Promise.resolve(); // a sender takes one setParameters at a time
let captureRate = 0; // the rate last asked of my shared track
let known: MediaDeviceInfo[] = [];
let poll: ReturnType<typeof setInterval> | undefined;
let statsPoll: ReturnType<typeof setInterval> | undefined;
let releaseLock: (() => void) | undefined;
let silence = MIC_QUIET;
let heardMuted = MUTED_QUIET;
let tally: CallTally | undefined; // this call's summary for Your recent calls, sent when it ends
let posted: Promise<unknown> = Promise.resolve(); // the last summary post, which sign out waits for
let rejoinTimer: ReturnType<typeof setTimeout> | undefined;
let silentRejoin = false; // the pending rejoin replaces a silent call, so it may not ask for another
export const DISCONNECTED = 'Disconnected from the server.';
export const REJOINING = 'Connection lost. You rejoin the call as soon as it is back.';
/** How long a call whose socket dropped waits for the socket to come back before it gives up. */
export const REJOIN_MS = 60_000;
function cancelRejoin() {
  clearTimeout(rejoinTimer);
  voice.rejoin = null;
}
/** Ends the call here and joins `room` again once a socket is up, giving up after REJOIN_MS. */
function rejoinLater(room: number | null) {
  teardown();
  clearTimeout(rejoinTimer);
  voice.rejoin = room;
  rejoinTimer = setTimeout(() => {
    voice.rejoin = null;
    voice.error = DISCONNECTED;
  }, REJOIN_MS);
}
// The media of the call still runs: a resume can keep it.
const mediaUp = () => !!voice.pc && voice.pc.connectionState !== 'failed' && voice.pc.connectionState !== 'closed';
const tracks = new Map<string, string>(); // remote track id to user_id, for the per-person stats

// The call code (call-stack.ts) is a chunk of its own: loaded at idle after start (startVoice), on a hover, focus or press
// of Join voice, else at the join.
let stack: typeof import('./call-stack') | undefined;
// The chunk is preloaded at idle, so a failed load at the join is most likely a deploy that replaced its file.
export const CALL_LOAD_FAILED = 'Vesper was updated. Reload the page to join.';
export const loadCall = lazy(() => import('./call-stack').then((m) => (stack = m)));
export const preloadCall = (): Promise<unknown> => loadCall().catch(() => {});

// Push to talk is mute-gated: the track is live only when not muted and (PTT off or key held).
function applyTrack() {
  voice.capture?.setLive(trackLive(micOff(voice), voice.settings.pushToTalk.enabled, voice.pttHeld));
}
function sendVoiceState() {
  session.sig?.send({ type: 'set_voice_state', ...wireVoiceState(voice) });
}
export function toggleMute(): void {
  if (voice.forceMuted) return;
  const wasDeafened = voice.deafened;
  ({ muted: voice.muted, deafened: voice.deafened } = toggledMute(voice));
  if (!voice.muted) voice.mutedSpeech = false; // the next poll would too
  if (wasDeafened !== voice.deafened) playback?.setDeafened(voice.deafened);
  applyTrack();
  sendVoiceState();
}
export function updateSettings(next: AudioSettings): void {
  const prev = voice.settings;
  voice.settings = next;
  saveSettings(storage, next);
  // Only a mic/capture-affecting change can fix a device error.
  if (next.micId !== prev.micId || next.mode !== prev.mode || next.noiseSuppression !== prev.noiseSuppression || next.autoGain !== prev.autoGain)
    voice.deviceError = '';
  if (next.micId !== prev.micId || next.speakerId !== prev.speakerId) voice.notice = '';
  if (!next.pushToTalk.enabled || next.pushToTalk.key !== prev.pushToTalk.key) voice.pttHeld = false;
  voice.capture?.setSettings(next);
  applyTrack();
  if (sender && next.bitrateKbps !== prev.bitrateKbps)
    applyBitrate(sender, next.bitrateKbps).catch((e) => (voice.error = `bitrate change failed: ${e}`));
  if (next.speakerId !== prev.speakerId) {
    const pb = playback;
    pb?.setSink(next.speakerId).catch((e) => {
      if (!next.speakerId || !deviceGone(e)) return void (voice.error = 'could not switch speaker');
      void pb.setSink(null).catch(() => {}); // a failed switch keeps the old output; the notice says default
      speakerGone(pb);
    });
  }
}
// Drops a saved device id that no longer exists, without rebuilding the capture (it already uses the default).
function forget(patch: Partial<AudioSettings>) {
  voice.settings = { ...voice.settings, ...patch };
  saveSettings(storage, voice.settings);
}
function speakerGone(pb: Playback) {
  forget({ speakerId: null });
  if (playback === pb) showNotice(SPEAKER_FALLBACK);
}
// The fallback notice is the call bar's lowest line and goes after a while: it must not hide a live warning for long.
export const NOTICE_MS = 12_000;
let noticeTimer: ReturnType<typeof setTimeout> | undefined;
function showNotice(text: string) {
  clearTimeout(noticeTimer);
  voice.notice = text;
  noticeTimer = setTimeout(() => (voice.notice = ''), NOTICE_MS);
}
/**
 * Retry microphone (the call bar, after the mic ended or with "no sound"): a new mic and capture graph in the same call.
 * With "no sound" the new graph also keeps the browser filter, so no second mic track is opened (see capture.ts).
 */
export async function retryMic(): Promise<void> {
  const cap = voice.capture;
  if (!cap || voice.retrying) return;
  voice.retrying = true;
  try {
    await cap.retry(voice.micWarning === 'mic'); // success or the reason why not both arrive through onModeChange
  } finally {
    voice.retrying = false;
  }
}
export function useOfferedMic(): void {
  updateSettings({ ...voice.settings, micId: voice.offered!.deviceId });
  voice.offered = null;
}
export function dismissOffered(): void {
  voice.offered = null;
}
function onKey(type: 'keydown' | 'keyup') {
  return (e: KeyboardEvent) => {
    const r = pttKeyEvent(voice.pttHeld, {
      type, code: e.code, pttKey: voice.settings.pushToTalk.key, enabled: voice.settings.pushToTalk.enabled,
      typing: isTyping(e.target as Element | null), capturing: false, // Settings stops keys itself while capturing
    });
    if (r.prevent) e.preventDefault();
    if (r.held !== voice.pttHeld) {
      voice.pttHeld = r.held;
      applyTrack();
    }
  };
}

/** Starts the key, blur, visibility and device listeners and the socket subscription. Returns the cleanup, which also ends the call. */
export function startVoice(): () => void {
  voice.settings = loadSettings(storage); // a fresh start, as a new Room mount had
  // The call chunk loads once the app is idle: a join is then warm, and a tab left open over a deploy already has it
  // (the old hashed file is gone after one).
  const ric = 'requestIdleCallback' in window; // not in Safari before 26
  const idle = ric ? window.requestIdleCallback(() => void preloadCall(), { timeout: 5000 }) : setTimeout(() => void preloadCall(), 2000);
  const [kd, ku] = [onKey('keydown'), onKey('keyup')];
  window.addEventListener('keydown', kd);
  window.addEventListener('keyup', ku);
  // keyup never arrives if focus leaves while the key is held, which would leave the mic hot.
  const release = () => { voice.pttHeld = false; applyTrack(); };
  window.addEventListener('blur', release);
  document.addEventListener('visibilitychange', release);
  const stop = watchDevices((list) => {
    // Unplug detection only covers an explicitly selected mic (null = system default is not tracked).
    if (voice.joined && missingDevice(list, voice.settings.micId)) voice.deviceError = DEVICE_MESSAGES.unplugged;
    const fresh = newInputs(known, list);
    if (voice.joined && fresh.length) voice.offered = fresh[0];
    // Heals a pre-permission (unlabelled) list as soon as labels show up.
    if (list.some((d) => d.kind === 'audioinput' && d.deviceId && d.label)) known = list;
  });
  void navigator.mediaDevices.enumerateDevices().then((l) => { if (!known.length) known = l; }, () => {});
  // Sign out: end the call first, so its summary goes out while the session still works.
  const offLogout = onLogout(() => (voice.joined && leave(), posted));
  const offSocket = $effect.root(() => {
    // My own call sounds: one per change of the call's state, none for the state found at start.
    let was: CallSnap | null = null;
    $effect(() => {
      const now = { joined: voice.joined, muted: voice.muted, deafened: voice.deafened, online: session.online };
      const prefs = loadPrefs();
      const cue = callCue(was, now, prefs);
      was = now;
      if (cue) untrack(() => chime(cue, voice.settings.speakerId, prefs.volume));
    });
    // Someone in my call starts or stops sharing.
    let peers: Peer[] = [];
    $effect(() => {
      const next = session.state.voice;
      const room = voice.joinedRoom;
      const prefs = loadPrefs();
      const cue = room !== null && prefs.call ? shareCue(peers, next, room) : null;
      peers = next;
      if (cue) untrack(() => chime(cue, voice.settings.speakerId, prefs.volume));
    });
    // A new socket is up (its hello arrived) after a drop mid-call: join that room again.
    $effect(() => {
      const room = voice.rejoin;
      if (room === null || !session.online || voice.joined || voice.joining) return;
      untrack(() => void join(room));
    });
    // A new socket is up while the call goes on: take the call back on it. The answer is `resumed` or `resume_failed`.
    $effect(() => {
      const s = session.sig;
      if (!voice.resuming || !s || !session.online) return;
      untrack(() => {
        if (!mediaUp()) return rejoinLater(voice.joinedRoom); // the media died meanwhile: nothing to keep
        callRebind?.(s);
        s.send({ type: 'resume', room_id: voice.joinedRoom ?? 0, session: callSession, ...wireVoiceState(voice) });
      });
    });
    // Call events on the shared socket. It is replaced after a reconnect, so this re-subscribes.
    $effect(() => {
      const s = session.sig;
      if (!s) return;
      const offMsg = s.onMessage((m) => {
        if (m.type === 'resumed' && voice.resuming) {
          voice.resuming = voice.reconnecting = false;
          clearTimeout(quietTimer);
          clearTimeout(rejoinTimer);
        } else if (m.type === 'resume_failed' && voice.resuming) {
          rejoinLater(voice.joinedRoom); // the server ended the call: join it again on this socket
        }
        if (m.type === 'peer_left') {
          playback?.remove(m.user_id);
          if (voice.speaking.has(m.user_id)) voice.speaking = new Set([...voice.speaking].filter((i) => i !== m.user_id));
        }
        onShareMsg(m);
        if (m.type === 'sound_play' && voice.joined && !voice.deafened && playback) {
          const pb = playback;
          void import('./sounds.svelte').then((s) => s.heard(m, pb)); // the board's code stays out of the first load
        }
        const c = callEvent(m, { userId: voice.joined ? voice.userId : '', room: voice.joinedRoom, muted: voice.muted });
        if (c.end) {
          if (c.leave) session.sig?.leave();
          teardown();
          voice.error = c.end;
        } else if (c.forceMuted !== undefined) {
          voice.forceMuted = c.forceMuted;
          voice.forceMutedUntil = c.forceMutedUntil ?? null;
          if (c.muted !== voice.muted) {
            voice.muted = !!c.muted;
            applyTrack();
          }
        }
      });
      // The socket dropped. The server keeps the call for a while and the media runs on its own, so the call goes on and
      // the next socket takes it back. Without a call number (an older server), or when the media is gone, the call ends
      // here and is joined again as soon as a new socket is up. A close the server meant (4001, 4003) or ours ends it.
      const offClose = s.onClose((byClient, code) => {
        if (!voice.joined) return;
        if (!byClient && code !== 4001 && code !== 4003 && callSession && mediaUp()) {
          voice.resuming = true;
          clearTimeout(quietTimer);
          quietTimer = setTimeout(() => (voice.reconnecting = true), RECONNECTING_AFTER_MS);
          clearTimeout(rejoinTimer);
          rejoinTimer = setTimeout(() => {
            teardown();
            voice.error = DISCONNECTED;
          }, REJOIN_MS);
          return;
        }
        rejoinLater(voice.joinedRoom);
      });
      return () => {
        offMsg();
        offClose();
      };
    });
  });
  return () => {
    if (ric) window.cancelIdleCallback(idle);
    else clearTimeout(idle);
    teardown();
    cancelRejoin();
    // Nothing from this call may reach the next sign-in (the 4001 close handler can run just before this).
    voice.error = '';
    voice.mode = 'deepfilter';
    flushVolumes(); // now, before the map is emptied for the next account
    voice.volumes = {};
    voice.userId = '';
    voice.joinedBitrate = 64;
    known = [];
    stop();
    offSocket();
    offLogout();
    window.removeEventListener('keydown', kd);
    window.removeEventListener('keyup', ku);
    window.removeEventListener('blur', release);
    document.removeEventListener('visibilitychange', release);
  };
}
export function setLevelling(on: boolean): void {
  voice.levelling = on;
  saveLevelling(on);
  playback?.setLevelling(on);
}
export function toggleDeafen(): void {
  // Deafen mutes the mic too; undeafen gives back the mute you had by hand (call.ts).
  voice.deafened = !voice.deafened;
  playback?.setDeafened(voice.deafened);
  applyTrack();
  sendVoiceState();
}
// A slider drag sends about 60 values a second: save at most every 250 ms, always including the last one.
let saveTimer: ReturnType<typeof setTimeout> | undefined;
export function setVolume(id: string, v: number): void {
  voice.volumes[id] = v;
  playback?.setVolume(id, v);
  saveTimer ??= setTimeout(flushVolumes, 250);
}
/** The volume of `id`'s share sound, apart from their voice. */
export function setShareVolume(id: string, v: number): void {
  voice.volumes[shareVolumeKey(id)] = v;
  playback?.setShareVolume(id, v);
  if (shares.quiet.has(id)) muteShare(id, false); // the slider moved: they want to hear it
  saveTimer ??= setTimeout(flushVolumes, 250);
}
/** Mutes or unmutes `id`'s share sound here, for this call. */
export function muteShare(id: string, on: boolean): void {
  const q = new Set(shares.quiet);
  if (on) q.add(id);
  else q.delete(id);
  shares.quiet = q; // the call bar tells the playback (silenceShares)
}
/** The shares not to be heard: muted, or hidden (their `watch off` waits for the grace). */
export const silenceShares = (ids: string[]): void => playback?.setQuiet(new Set(ids));
function flushVolumes() {
  if (saveTimer === undefined) return;
  clearTimeout(saveTimer);
  saveTimer = undefined;
  saveVolumes(localStorage, new Map(Object.entries(voice.volumes)));
}
export function leave(): void {
  session.sig?.leave();
  teardown();
  voice.error = '';
}
function teardown() {
  // Whatever ended the call (Leave, a kick, a dropped socket): one summary, to your own list only. A failure loses it.
  if (tally) posted = api('POST', '/api/me/calls', tally.summary(voice.mode, performance.now())).catch(() => {});
  tally = undefined;
  callOff?.();
  callOff = undefined;
  callSession = 0;
  callRebind = undefined;
  if (voice.resuming) clearTimeout(rejoinTimer);
  clearTimeout(quietTimer);
  voice.resuming = voice.reconnecting = false;
  voice.joinedRoom = null;
  clearInterval(poll);
  clearInterval(statsPoll);
  playback?.close();
  playback = undefined;
  releaseLock?.();
  releaseLock = undefined;
  voice.capture?.close();
  voice.capture = undefined;
  sender = undefined;
  endShare();
  cutAt = 0;
  video = undefined;
  sound = undefined;
  soundMids = new Set();
  stack?.resetWatches(); // no call code, no gates
  clearShares();
  voice.pc?.close();
  voice.pc = undefined;
  voice.pad = undefined;
  voice.deviceError = '';
  clearTimeout(noticeTimer);
  voice.notice = '';
  voice.offered = null;
  voice.mic = undefined;
  voice.modeReason = '';
  silence = MIC_QUIET;
  voice.micWarning = null;
  heardMuted = MUTED_QUIET;
  voice.mutedSpeech = false;
  voice.quality = 'unknown';
  voice.diag = null;
  voice.links = {};
  tracks.clear();
  ({ muted: voice.muted, deafened: voice.deafened, forceMuted: voice.forceMuted, forceMutedUntil: voice.forceMutedUntil } = idleCall());
  voice.speaking = new Set();
  voice.joined = false;
}

/** The call's stats without share sound, so the figures are the voices'. */
export const voiceStats = (r: RTCStatsReport): RTCStatsReport => stack?.withoutSound(r, soundMids) ?? r;

// Connection quality for the call bar: one stats summary every 2 s while joined.
function pollStats(conn: RTCPeerConnection, m: NonNullable<typeof stack>) {
  let prev: RTCStatsReport | null = null;
  let at = 0;
  statsPoll = setInterval(() => {
    conn.getStats().then((all) => {
      const cur = voiceStats(all);
      if (voice.pc !== conn) return; // the call ended while getStats ran
      const now = performance.now();
      voice.diag = m.summarize(prev, cur, (now - at) / 1000, conn.iceConnectionState);
      tally?.poll(voice.diag, cur);
      voice.quality = m.quality(voice.diag);
      const samples = m.linkSamples(prev, cur, tracks);
      samples.set(voice.userId, m.ownSample(voice.diag));
      const muted = (id: string) => session.state.voice.some((p) => p.user_id === id && (p.muted || p.force_muted));
      const live = new Set([...tracks.values(), voice.userId]);
      voice.links = Object.fromEntries([...live].map((id) => [id, m.stepLink(voice.links[id], samples.get(id), muted(id))]));
      prev = cur;
      at = now;
    }, () => {});
  }, 2000);
}

/**
 * Joins `roomId`. Call it from the click handler itself: it creates and resumes the AudioContexts before its first await.
 * Resolves true when the join failed after it started, so the caller moves focus to `voice.error`.
 */
export async function join(roomId: number): Promise<boolean> {
  if (voice.joining) return false; // a second Join (the switcher) while the first waits for the chunk or the mic
  voice.error = '';
  const sig = session.sig;
  if (!sig || !session.online) {
    voice.error = 'Not connected to the server. Wait a moment and try again.';
    return false;
  }
  const afterSilent = silentRejoin && voice.rejoin === roomId; // the one fresh join after a silent call
  silentRejoin = false;
  cancelRejoin(); // this join is the rejoin, or replaces it
  const room = roomId;
  voice.joining = true;
  ({ muted: voice.muted, deafened: voice.deafened, forceMuted: voice.forceMuted, forceMutedUntil: voice.forceMutedUntil } = idleCall()); // before the join: the server re-sends force_muted after it
  // Create and resume the AudioContexts inside the click gesture, before any await (autoplay policy). Usually the call
  // code is here already (loaded at idle, or by a hover, focus or press of Join voice). If not, make both contexts now and wait for it.
  let code = stack;
  let early: [AudioContext, AudioContext] | undefined;
  if (!code) {
    early = [new AudioContext(), captureContext()];
    early.forEach((c) => void c.resume().catch(() => {}));
    try {
      code = await loadCall();
    } catch {
      early.forEach((c) => void c.close().catch(() => {}));
      voice.error = CALL_LOAD_FAILED;
      voice.joining = false;
      await tick();
      return true;
    }
  }
  playback = new code.Playback(restoreVolumes(localStorage), early?.[0]);
  playback.setLevelling(voice.levelling); // a new Playback each join, so the levelling starts from 0 dB
  // Held for the call's lifetime so the browser does not freeze the tab's audio in the background.
  // The resolver exists up front so teardown releases it even if the lock callback has not run yet.
  const held = new Promise<void>((res) => (releaseLock = res));
  if (navigator.locks) void navigator.locks.request('vesper-call', () => held);
  else console.warn('navigator.locks missing: audio may stop when the tab is backgrounded');
  const pb = playback;
  // A saved speaker that is gone: the context keeps the default output, so forget the id and say so; the join goes on.
  void pb.setSink(voice.settings.speakerId).catch((e) => {
    if (voice.settings.speakerId && deviceGone(e)) speakerGone(pb);
  });
  // Called before any await: it creates its AudioContext (or takes the early one, made inside the click).
  const capturing = code.createCapture(voice.settings, {
    ...(early && { createContext: () => early[1] }),
    startLive: trackLive(false, voice.settings.pushToTalk.enabled, false),
    onMicFallback: () => {
      forget({ micId: null });
      showNotice(MIC_FALLBACK);
    },
  });
  voice.mode = voice.settings.mode;
  let asked = false; // a failure before joinRoom (no mic) never reached the server, so it needs no leave
  try {
    const cap = (voice.capture = await capturing);
    const stream = cap.stream;
    voice.mic = stream;
    // Firefox lists devices without names until the mic is allowed: list them again now.
    void navigator.mediaDevices.enumerateDevices().then((l) => (known = l), () => {});
    voice.volumes = Object.fromEntries(restoreVolumes(localStorage));
    asked = true;
    const r = await code.joinRoom(sig, {
      roomId: room, stream, bitrateKbps: voice.settings.bitrateKbps, dtx: voice.settings.dtx,
      sound: session.features.includes('share_sound'),
      pad: session.features.includes('game'),
      onError: (err) => claimSoundError((err as { code?: string }).code, (err as { said?: string }).said) || (voice.error = shareRefused(err) ?? (shareLimited(err) ? SHARE_CUT : err.message)),
      // ICE restarts did not bring the media back: join the room again, as after a failed resume.
      onLost: () => rejoinLater(room),
      // Firefox sends nothing on a call that a restart first connected: leave it and join again, once.
      onSilent: afterSilent ? undefined : () => {
        session.sig?.leave(); // the server holds the call as connected and refuses a second join
        silentRejoin = true;
        rejoinLater(room);
      },
      onRemoteStream: (id, s, kind) => {
        if (kind === 'video') return void (shares.streams = new Map(shares.streams).set(id, s)); // never to playback
        if (kind === 'sound') return playback?.addShare(id, s);
        tracks.forEach((u, t) => u === id && tracks.delete(t));
        s.getAudioTracks().forEach((t) => tracks.set(t.id, id));
        playback?.addRemote(id, s);
      },
      onRemoteStreamEnd: (id, kind) => {
        if (kind === 'sound') return playback?.removeShare(id);
        if (kind === 'video') {
          const next = new Map(shares.streams);
          next.delete(id);
          return void (shares.streams = next);
        }
        tracks.forEach((u, t) => u === id && tracks.delete(t));
        if (id in voice.links) voice.links = Object.fromEntries(Object.entries(voice.links).filter(([u]) => u !== id)); // a rejoin starts measuring again
        playback?.remove(id);
      },
    });
    callOff = r.off;
    callSession = r.session ?? 0;
    callRebind = r.rebind;
    voice.userId = r.userId;
    voice.pc = r.pc;
    voice.pad = r.pad;
    voice.joinedBitrate = voice.settings.bitrateKbps;
    video = r.video;
    sound = r.sound;
    soundMids = r.soundMids;
    shares.canSound = !!sound;
    code.resetWatches(); // the server forgot this client's watches: send them again
    playback?.addLocal(r.userId, stream);
    const audioSender = r.pc.getSenders().find((s) => s.track?.kind === 'audio');
    sender = audioSender;
    if (audioSender) cap.setSender(audioSender);
    applyTrack();
    tally = new code.CallTally(performance.now());
    cap.onModeChange((m, reason) => {
      tally?.mode(reason, reason.startsWith('loading'), performance.now());
      voice.mode = m;
      voice.modeReason = reason;
      voice.deviceError = reason.startsWith('microphone lost') ? DEVICE_MESSAGES[classifyMediaError(reason) === 'unknown' ? 'unplugged' : classifyMediaError(reason)] : '';
      applyTrack(); // also after a device error: the new/absent track must still obey mute/PTT
      // The speaking analyser is bound to the old track; re-tap the swapped one.
      playback?.remove(r.userId);
      playback?.addLocal(r.userId, stream);
    });
    poll = setInterval(() => {
      const next = playback?.speaking() ?? new Set<string>();
      if (next.size !== voice.speaking.size || [...next].some((i) => !voice.speaking.has(i))) voice.speaking = next;
      const gated = !trackLive(micOff(voice), voice.settings.pushToTalk.enabled, voice.pttHeld);
      const visible = document.visibilityState === 'visible';
      silence = micSilence(silence, performance.now(), voice.capture?.getStats() ?? null, { gated, visible });
      voice.micWarning = silence.show;
      // Muted by hand only: a moderator's mute has its own notice, and deafened is away. Only a level is read here.
      const listening = voice.muted && !voice.forceMuted && !voice.deafened && voice.settings.mutedNotice && visible;
      const rms = listening ? (voice.capture?.hear() ?? null) : (voice.capture?.unhear(), null);
      heardMuted = mutedSpeech(heardMuted, performance.now(), { listening, speech: rms !== null && rms > SPEECH_RMS });
      voice.mutedSpeech = heardMuted.show;
    }, 100);
    pollStats(r.pc, code);
    voice.joinedRoom = room;
    voice.joined = true;
    return false;
  } catch (err) {
    if (asked && session.sig === sig) sig.leave(); // the server may have let us in before the failure
    teardown();
    // Before joinRoom only the mic can have failed.
    voice.error = !asked ? micStartError(err) : err instanceof DOMException ? DEVICE_MESSAGES[classifyMediaError(err)] : err instanceof Error ? err.message : String(err);
    await tick();
    return true;
  } finally {
    voice.joining = false;
  }
}

// Screen share. Mine starts with the encoder off; the server's watcher count turns it on and off.
const SHARE_FAILED = 'Could not share your screen.';
const SHARE_CUT = 'Your screen share sent more than 35 Mbps and was stopped.';
const SHARE_DM = 'Screen share is only in group rooms.';
const SHARE_STOPPED = 'A moderator stopped your screen share.';
const shareLowered = (kbps: number) => `Your screen share was lowered to ${(kbps / 1000).toFixed(1)} Mbps so every share in the room fits.`;
const MARKER_MS = 3000;
let cutAt = 0; // when the server last cut my share
let before: Mine | null | undefined; // my share before my last share_start (null: it started one), for a refusal

/** The bitrate to send: the setting, or the preset's when none is set, never above the browser's ceiling for the size sent. */
function shareKbps(code: NonNullable<typeof stack>, s: ShareSettings, track: MediaStreamTrack): number {
  const { width = 0, height = 0 } = track.getSettings();
  const { w, h } = code.fitted(width, height, s.size);
  const ceiling = code.ceilingKbps(code.engineOf(navigator.userAgent), w, h);
  return Math.min(s.kbps ?? code.suggestKbps(null, ceiling, code.PRESET_KBPS), ceiling);
}
function applyMine(): Promise<unknown> {
  const m = shares.mine;
  const s = video;
  if (!m || !s) return applying;
  const a = sound;
  return (applying = applying.then(async () => {
    await stack!.applyShare(s, m, m.watchers > 0);
    if (a && m.sound) await stack!.applySound(a, m.sound, m.watchers > 0 && m.soundOn);
    checkEncoder(s);
  }).catch(() => {
    if (shares.mine) voice.error = `${SHARE_FAILED} The settings did not apply.`;
  }));
}
let checking: ReturnType<typeof setTimeout> | undefined;
/** Goes back to VP8 when the H.264 encoder fails, also in the middle of the share. */
function checkEncoder(s: RTCRtpSender) {
  clearTimeout(checking);
  if (shares.mine?.h264 && shares.mine.watchers) checking = setTimeout(async () => {
    if (await stack!.h264Works(s).catch(() => true)) checkEncoder(s);
    else void applyMine();
  }, 5000);
}
/** Asks my shared track for the rate that its settings and its watchers call for (share/capture-rate.ts). */
function setCaptureRate() {
  const m = shares.mine;
  if (!m) return;
  const fps = stack!.captureFps(m.fps, m.watchers);
  if (fps === captureRate) return;
  captureRate = fps;
  void m.track.applyConstraints({ frameRate: fps }).catch(() => {});
}
/** Ends my share here only. True if there was one. */
function endShare(): boolean {
  const m = shares.mine;
  if (!m) return false;
  shares.mine = null;
  m.track.stop();
  m.sound?.stop();
  void video?.replaceTrack(null).catch(() => {});
  void sound?.replaceTrack(null).catch(() => {});
  return true;
}
/** The server sends rate_limited when it cuts a share, after telling me the share ended. */
const shareLimited = (e: Error & { code?: string }) => e.code === 'rate_limited' && Date.now() - cutAt < 5000;
/** The server refused my last share_start: a new share ends here (the server has none to stop), new settings go back.
 * Returns the text to show, or null if it was not that. */
function shareRefused(e: Error & { code?: string }): string | null {
  const m = shares.mine;
  if ((e.code !== 'share_cap' && e.code !== 'forbidden') || !m || before === undefined) return null;
  const prev = before;
  before = undefined;
  if (!prev) endShare();
  else {
    shares.mine = { ...prev, watchers: m.watchers, h264: m.h264 };
    setCaptureRate();
    void applyMine();
  }
  return e.code === 'forbidden' ? SHARE_DM : e.message;
}
function onShareMsg(m: ServerMsg) {
  if (m.type === 'watchers' && shares.mine) {
    shares.mine = { ...shares.mine, watchers: m.count };
    setCaptureRate(); // the frames come before the encoder is on
    void applyMine();
  } else if (m.type === 'share_codec' && shares.mine) {
    shares.mine = { ...shares.mine, h264: m.codec === 'h264' };
    void applyMine();
  } else if (m.type === 'peer_share' && m.user_id === voice.userId && !m.share) {
    if (endShare()) cutAt = Date.now(); // the server cut my share; its error says why
  } else if (m.type === 'peer_share' && m.user_id === voice.userId && m.share && shares.mine && m.share.bitrate_kbps < shares.mine.kbps) {
    // The server gave my share less than I asked for (the room's budget): send at that rate.
    shares.mine = { ...shares.mine, kbps: m.share.bitrate_kbps };
    void applyMine();
    showNotice(shareLowered(m.share.bitrate_kbps));
  } else if (m.type === 'share_stopped') {
    endShare(); // already ended by the peer_share before it
    showNotice(SHARE_STOPPED);
  } else if (m.type === 'point') {
    const mk = { share: m.user_id, from: m.from, x: m.x, y: m.y, until: Date.now() + MARKER_MS };
    shares.markers = [...shares.markers, mk];
    setTimeout(() => (shares.markers = shares.markers.filter((k) => k !== mk)), MARKER_MS);
  }
}

/** Opens the browser's screen picker and shares the pick. Does nothing if the person cancels it. */
export async function startShare(s: ShareSettings): Promise<void> {
  const sender = video;
  if (!sender || shares.mine) return;
  const code = stack!; // loaded: there is a call
  let track: MediaStreamTrack | null = null;
  try {
    const got = await code.capture(s.fps, s.prefer, s.sound && !!sound);
    if (!got) return;
    track = got.track;
    if (video !== sender || shares.mine) return void (track.stop(), got.sound?.stop()); // the call ended, or another start won, during the picker
    const t = track;
    shares.mine = { track: t, sound: got.sound, soundOn: !!got.sound, fps: s.fps, kbps: shareKbps(code, s, t), prefer: s.prefer, size: s.size, watchers: 0 };
    captureRate = s.fps; // what `capture` asked for
    t.addEventListener('ended', () => shares.mine?.track === t && stopShare()); // the browser's own Stop sharing
    await code.applyShare(sender, shares.mine, false);
    await sender.replaceTrack(t);
    const a = got.sound;
    if (a) code.followSound(t, a, () => soundGone(a));
    if (sound && a) await code.applySound(sound, a, false);
  } catch (e) {
    if (track) {
      if (shares.mine?.track !== track) return; // the call ended meanwhile
      endShare();
    }
    voice.error = `${SHARE_FAILED} Details: ${e}`;
    return;
  }
  const m = shares.mine;
  if (m?.track !== track) return;
  setCaptureRate(); // nobody watches yet
  before = null;
  sendShareStart(m);
  if (s.sound && sound && !m.sound) showNotice(code.SOUND_MESSAGES.noSound);
}
const sendShareStart = (m: Mine) => session.sig?.send({ type: 'share_start', fps: m.fps, bitrate_kbps: m.kbps, sound: m.soundOn });
/** My share's sound ended or may not go on: the picture stays. */
function soundGone(a: MediaStreamTrack) {
  const m = shares.mine;
  if (m?.sound !== a) return;
  void sound?.replaceTrack(null).catch(() => {});
  shares.mine = { ...m, sound: null, soundOn: false };
  sendShareStart(shares.mine);
}
/** New settings for my running share. */
export async function updateShare(s: ShareSettings): Promise<void> {
  const m = shares.mine;
  if (!m) return;
  shares.mine = { ...m, fps: s.fps, kbps: shareKbps(stack!, s, m.track), prefer: s.prefer, size: s.size, soundOn: !!m.sound && s.sound };
  setCaptureRate();
  before = m;
  sendShareStart(shares.mine);
  await applyMine();
}
export function stopShare(): void {
  if (endShare()) session.sig?.send({ type: 'share_stop' });
}
export function watchShare(userId: string, on: boolean): void {
  session.sig?.send({ type: 'watch', user_id: userId, on });
}
export function pointAt(userId: string, x: number, y: number): void {
  session.sig?.send({ type: 'point', user_id: userId, x, y });
}
