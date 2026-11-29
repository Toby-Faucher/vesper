import { api, errorText } from './api';
import type { ServerMsg } from './gen/ServerMsg';
import type { Sound } from './gen/Sound';
import type { SoundList } from './gen/SoundList';
import { CLIP_KEYS_KEY, CLIP_VOLUME_KEY, clipGain, clipUrl, loadClipKeys, loadClipVolume, PlayBudget } from './sounds';
import { session } from './session.svelte';
import { asked } from './sound-claim';

export { claimSoundError } from './sound-claim';

// The soundboard (ADR 0018): the clip list, this browser's clip volume, and playing a clip when the server says
// `sound_play`. Clips play on each client from its own copy; nothing goes through the mic path. The list comes from
// GET /api/sounds and then `sounds_changed`; both need the `soundboard` feature, so nothing here runs without it.

const storage = (() => { try { return localStorage; } catch { return null; } })();

class Sounds {
  list = $state<Sound[]>([]);
  loaded = $state(false);
  canAdd = $state(false);
  canManage = $state(false);
  maxMs = $state(5000);
  maxBytes = $state(512 * 1024);
  /** The clip playing now, for the board's "Playing" mark. */
  playing = $state<number | null>(null);
  /** Counts the plays heard and holds the last one's length: the pad's bar starts again on each and fills over `playMs`. */
  playStart = $state(0);
  playMs = $state(0);
  /** Clip volume, for you: 0 to 100. */
  volume = $state(loadClipVolume(storage));
  /** Alt+1 to Alt+9 play clips (off unless turned on: Firefox on Linux uses them for tabs). */
  keys = $state(loadClipKeys(storage));
  /** A short line on the board: a refused play or a clip that could not be fetched. */
  notice = $state('');
}
export const sounds = new Sounds();

export const hasSoundboard = () => session.features.includes('soundboard');

let loading: Promise<void> | null = null;
/** Fetches the list once per page (then `sounds_changed` keeps it), and starts fetching every clip's audio. */
export function loadSounds(force = false): Promise<void> {
  if (!hasSoundboard()) return Promise.resolve();
  if (loading && !force) return loading;
  loading = api<SoundList>('GET', '/api/sounds').then(
    (l) => {
      Object.assign(sounds, { list: l.sounds, canAdd: l.can_add, canManage: l.can_manage, maxMs: l.max_ms, maxBytes: l.max_bytes, loaded: true });
      l.sounds.forEach((s) => void audio(s).catch(() => {}));
    },
    (e) => {
      loading = null;
      sounds.notice = errorText(e);
    },
  );
  return loading;
}

/** For every socket message: keeps the list current. */
export function onSoundsMsg(m: ServerMsg): void {
  if (m.type !== 'sounds_changed') return;
  sounds.list = m.sounds;
  const keep = new Set(m.sounds.map(clipUrl));
  for (const k of files.keys()) if (!keep.has(k)) files.delete(k);
  if (sounds.loaded) m.sounds.forEach((s) => void audio(s).catch(() => {}));
}

const files = new Map<string, Promise<ArrayBuffer>>();
/** A clip's file, fetched once per version. A failed fetch is tried again next time. */
function audio(s: Sound): Promise<ArrayBuffer> {
  const url = clipUrl(s);
  let p = files.get(url);
  if (!p) {
    p = fetch(url, { credentials: 'same-origin' }).then((r) => (r.ok ? r.arrayBuffer() : Promise.reject(new Error(`${r.status}`))));
    p.catch(() => files.delete(url));
    files.set(url, p);
  }
  return p;
}

export function setClipKeys(on: boolean): void {
  sounds.keys = on;
  try { storage?.setItem(CLIP_KEYS_KEY, on ? 'on' : 'off'); } catch { /* storage blocked: the setting lasts this page */ }
}

export function setClipVolume(v: number): void {
  sounds.volume = v;
  try { storage?.setItem(CLIP_VOLUME_KEY, String(v)); } catch { /* storage blocked: the setting lasts this page */ }
}

const budget = new PlayBudget();
let noticeTimer: ReturnType<typeof setTimeout> | undefined;
function say(text: string) {
  clearTimeout(noticeTimer);
  sounds.notice = text;
  noticeTimer = setTimeout(() => (sounds.notice = ''), 4000);
}

/** Asks the server to play `id` for the call. Everyone hears it when the server's `sound_play` comes back, you too. */
export function playSound(id: number): void {
  const wait = budget.take(Date.now());
  if (wait) return say(`Too many clips. Wait ${Math.ceil(wait / 1000)} s.`);
  asked((code) => say(code === 'rate_limited' ? 'Too many clips. Wait a moment.' : code === 'forbidden' ? 'A moderator muted you, so you cannot play clips.' : 'That clip was removed.'));
  session.sig?.send({ type: 'play_sound', sound_id: id });
}

/** What plays a clip: the call's Playback (same output device, apart from the voices). */
export type ClipPlayer = { clip(data: ArrayBuffer, gain: number): Promise<number> };

let playingTimer: ReturnType<typeof setTimeout> | undefined;
/** The server said play: fetch (usually cached) and play at this browser's clip volume. */
export async function heard(m: Extract<ServerMsg, { type: 'sound_play' }>, player: ClipPlayer): Promise<void> {
  const s = sounds.list.find((x) => x.id === m.sound_id);
  if (!s) return void loadSounds(true); // a list from before the clip was added
  try {
    const secs = await player.clip(await audio(s), clipGain(sounds.volume));
    clearTimeout(playingTimer);
    sounds.playing = s.id;
    sounds.playMs = Math.round(secs * 1000);
    sounds.playStart++;
    playingTimer = setTimeout(() => (sounds.playing = null), secs * 1000);
  } catch {
    say(`Could not play "${s.name}".`);
  }
}
