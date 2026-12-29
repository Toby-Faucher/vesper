import type { ClientMsg } from '../gen/ClientMsg';
import type { Game } from '../gen/Game';
import type { ServerMsg } from '../gen/ServerMsg';
import { href } from '../route';
import { navigate, session } from '../session.svelte';
import { asked } from '../sound-claim';
import { voice } from '../voice.svelte';
import { playPad } from './pad';

// The game of my call (ADR 0026). The server holds it and sends all of it on every change. Part of the lazy call chunk, like
// the TV's store.
class Store {
  room = $state<number | null>(null);
  last = $state.raw<Game | null>(null);
  /** Why the server refused what I just did. */
  notice = $state('');
  /** The gamepad I play with, while I have the pad. */
  pad = $state<string | null>(null);
  /** The game of the call I am in, or null. */
  get now(): Game | null {
    return this.room !== null && this.room === voice.joinedRoom ? this.last : null;
  }
}
export const game = new Store();

export const hasGame = () => session.features.includes('game');
const moderator = () => !!session.state.me && session.state.me.user.role !== 'member';
/** Who may bring one in and turn it off. The server checks it. */
export const canBring = () => hasGame() && moderator();

let timer: ReturnType<typeof setTimeout> | undefined;
function notice(text: string): void {
  clearTimeout(timer);
  game.notice = text;
  timer = setTimeout(() => (game.notice = ''), 6000);
}

/** For every socket message. */
export function onGameMsg(m: ServerMsg): void {
  if (m.type !== 'game_state') return;
  // It went without a word of why, and I brought it in: its stream ended, or a moderator turned it off.
  if (!m.game && game.now?.host === voice.userId && !ending && !game.notice) notice('The game left the call. If nobody turned it off, its stream or connection broke. Bring it in again.');
  if (!m.game) ending = false;
  Object.assign(game, { room: m.room_id, last: m.game });
}

/** I turned it off. */
let ending = false;
/** Sends a game message. The server's answer is the new state, or an error whose words show above the chat. */
export function sendGame(m: Extract<ClientMsg, { type: `game_${string}` }>): void {
  game.notice = '';
  ending = m.type === 'game_off';
  asked((_, message) => notice(message));
  session.sig?.send(m);
}

/** The call bar's game button: brings the game in, or shows the one that is there. */
export function showGame(): void {
  if (!game.now) sendGame({ type: 'game_on' });
  if (voice.joinedRoom !== null) navigate(href({ name: 'room', id: voice.joinedRoom }));
}

$effect.root(() => {
  // The socket is replaced after a reconnect, so this subscribes again.
  $effect(() => session.sig?.onMessage(onGameMsg));
  // The call ended: its game is not the next call's.
  $effect(() => {
    if (voice.joinedRoom === null) Object.assign(game, { room: null, last: null, notice: '' });
  });
  // The pad is read and sent only while it is mine.
  const plays = $derived(!!game.now && game.now.player === voice.userId);
  $effect(() => {
    if (!plays || !voice.pad) return;
    const stop = playPad(voice.pad, (name) => (game.pad = name));
    return () => {
      stop();
      game.pad = null;
    };
  });
});
