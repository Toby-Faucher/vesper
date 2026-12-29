import type { ClientMsg } from '../gen/ClientMsg';
import type { ServerMsg } from '../gen/ServerMsg';
import type { Tv } from '../gen/Tv';
import type { TvInput } from '../gen/TvInput';
import { href } from '../route';
import { navigate, session } from '../session.svelte';
import { asked } from '../sound-claim';
import { voice } from '../voice.svelte';
import { loadTvRecent, saveTvRecent, withRecent } from './recent';

// The TV of my call (ADR 0022). The server holds it and sends all of it on every change, so this only keeps the last one
// and when it came. Part of the lazy call chunk, which loads before a join can finish: the first `tv_state` comes right
// after `joined`.

// Theater mode is each person's own choice, kept in this browser.
export const THEATER_KEY = 'vesper.tvTheater';
const storage = (() => { try { return localStorage; } catch { return null; } })();
const savedTheater = () => { try { return storage?.getItem(THEATER_KEY) === 'on'; } catch { return false; } };

class Store {
  room = $state<number | null>(null);
  last = $state.raw<Tv | null>(null);
  /** When `last` came (performance.now()): its clock and time limit count from then. */
  at = $state(0);
  /** The panel is open on the call room's page. */
  open = $state(true);
  /** Chat is tucked away and the picture is as large as fits. */
  theater = $state(savedTheater());
  /** I pressed "Watch with the call": YouTube's player may load, until this TV goes off. */
  watching = $state(false);
  /** Why the server refused what I just did. */
  notice = $state('');
  /** The addresses I typed before, for the start screen. */
  recent = $state.raw<string[]>([]);
  /** The TV of the call I am in, or null while it is off. */
  get now(): Tv | null {
    return this.room !== null && this.room === voice.joinedRoom ? this.last : null;
  }
}
export const tv = new Store();

export function setTheater(on: boolean): void {
  tv.theater = on;
  try {
    if (on) storage?.setItem(THEATER_KEY, 'on');
    else storage?.removeItem(THEATER_KEY);
  } catch {
    // storage blocked: the choice lasts until reload
  }
}

// What I typed is kept once the server took it: its answer is a new state, or an error. A state that was on its way
// before the error keeps it too, so the error takes it out again.
let typed = '';
let undo = () => {};
let account = '';
function settle(): void {
  typed = '';
  undo = () => {};
}
function keep(): void {
  const [was, id] = [tv.recent, account];
  const set = (list: string[]) => saveTvRecent(storage, id, (tv.recent = list));
  set(withRecent(was, typed));
  typed = '';
  undo = () => set(was);
}
export function loadRecent(userId: string): void {
  account = userId;
  tv.recent = loadTvRecent(storage, userId);
}
export function forgetRecent(userId: string): void {
  settle();
  saveTvRecent(storage, userId, (tv.recent = []));
}

export const hasTv = () => session.features.includes('tv');

/** For every socket message. */
export function onTvMsg(m: ServerMsg): void {
  if (m.type !== 'tv_state') return;
  // A TV that comes on shows itself, also after someone hid the last one.
  if (m.tv && !tv.last) tv.open = true;
  if (!m.tv) tv.watching = false;
  Object.assign(tv, { room: m.room_id, last: m.tv, at: performance.now() });
  if (typed) keep();
}

let timer: ReturnType<typeof setTimeout> | undefined;
/** Sends a TV message. The server's answer is the new state, or an error whose words show in the panel. */
export function sendTv(m: Extract<ClientMsg, { type: `tv_${string}` }>): void {
  clearTimeout(timer);
  tv.notice = '';
  settle();
  asked((_, message) => {
    undo();
    settle();
    tv.notice = message;
    timer = setTimeout(() => (tv.notice = ''), 6000);
  });
  session.sig?.send(m);
}

/** What someone typed in the TV's field. A server from before the field gets a suggestion of the kind the text looks like. */
export function sendText(text: string, new_tab: boolean): void {
  const kind = /youtu\.?be/i.test(text) ? 'youtube' : tv.last?.files.includes(text) ? 'file' : 'web';
  sendTv(session.features.includes('tv_tabs') ? { type: 'tv_go', text, new_tab } : { type: 'tv_suggest', kind, target: text, title: '' });
  typed = text;
}

/** The mouse and keyboard, for the TV's browser. No answer comes: the server drops what it does not take. */
export const sendInput = (input: TvInput): void => session.sig?.send({ type: 'tv_input', input });

/** The call bar's TV button: turns the TV on, or brings the one that is on into view. */
export function showTv(): void {
  if (!tv.now) sendTv({ type: 'tv_on' });
  tv.open = true;
  if (voice.joinedRoom !== null) navigate(href({ name: 'room', id: voice.joinedRoom }));
}

$effect.root(() => {
  // The socket is replaced after a reconnect, so this subscribes again.
  $effect(() => session.sig?.onMessage(onTvMsg));
  // The call ended: its TV is not the next call's.
  $effect(() => {
    if (voice.joinedRoom === null) Object.assign(tv, { room: null, last: null, notice: '', watching: false });
  });
});
