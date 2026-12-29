// Reads the gamepad of the person who plays and sends it over the call's `pad` channel (ADR 0026). Every message is the whole
// pad, so a lost one is made good by the next. The server takes them from the player only, and passes on nothing but a pad.

/** Standard-mapping button index to its bit. Index 6 and 7 are the triggers; Guide (16) is left out, as on the server. */
const BITS = [0x1000, 0x2000, 0x4000, 0x8000, 0x0100, 0x0200, 0, 0, 0x0020, 0x0010, 0x0040, 0x0080, 0x0001, 0x0002, 0x0004, 0x0008];
const STATE = 12;
export const POLL_MS = 4;
/** An unchanged pad goes out again this often: the other end lets go of everything after a second without a word. */
export const AGAIN_MS = 100;
/** More than this waiting in the channel: the line is slow, and a newer state is better than one more old one. */
const WAITING = 256;

/** The parts of `Gamepad` used here. */
export type PadLike = Pick<Gamepad, 'id' | 'connected' | 'mapping' | 'axes'> & { buttons: readonly { pressed: boolean; value: number }[] };

const unit = (v: number | undefined, least: number) => Math.min(1, Math.max(least, Number.isFinite(v) ? v! : 0));
const axis = (v: number | undefined) => Math.round(unit(v, -1) * 32767);
const trigger = (v: number | undefined) => Math.round(unit(v, 0) * 255);

/** `g`'s state for the wire; without one, a pad nobody touches. */
export function state(g?: PadLike): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(STATE);
  if (!g) return out;
  const v = new DataView(out.buffer);
  v.setUint16(0, BITS.reduce((all, bit, i) => (g.buttons[i]?.pressed ? all | bit : all), 0), true);
  out[2] = trigger(g.buttons[6]?.value);
  out[3] = trigger(g.buttons[7]?.value);
  // Browsers count down as positive, a game's pad up.
  [g.axes[0], -(g.axes[1] ?? 0), g.axes[2], -(g.axes[3] ?? 0)].forEach((a, i) => v.setInt16(4 + 2 * i, axis(a), true));
  return out;
}

/** The pad to play with: the first the browser knows the buttons of. */
export const pick = (pads: readonly (PadLike | null)[]): PadLike | undefined =>
  pads.find((p): p is PadLike => !!p?.connected && p.mapping === 'standard');

/** `Gamepad.id` without the browser's own words after the name. */
export const padName = (id: string) => id.replace(/\s*\((STANDARD GAMEPAD|Vendor:).*$/i, '').trim() || 'Gamepad';

export type Channel = Pick<RTCDataChannel, 'readyState' | 'bufferedAmount' | 'send'>;

/** What the player's page sends, one look at the pad at a time. */
export class Sender {
  private seq = 0;
  private last?: Uint8Array;
  private at = -Infinity;

  constructor(private channel: Channel) {}

  /** `g` is what is pressed now. It goes out when it changed, and every [`AGAIN_MS`]. */
  look(g: PadLike | undefined, now: number): void {
    const s = state(g);
    if (now - this.at < AGAIN_MS && this.last?.every((b, i) => b === s[i])) return;
    if (this.channel.readyState !== 'open' || this.channel.bufferedAmount > WAITING) return;
    const m = new Uint8Array(4 + STATE);
    new DataView(m.buffer).setUint32(0, ++this.seq, true);
    m.set(s, 4);
    this.channel.send(m);
    [this.last, this.at] = [s, now];
  }
}

/**
 * Sends the pad until the returned function runs. Nothing is pressed while the page is hidden or another window has the
 * focus: what someone does there is not meant for the game. `onpad` hears which pad is used, or null.
 */
export function playPad(channel: Channel, onpad: (name: string | null) => void): () => void {
  const sender = new Sender(channel);
  let name: string | null | undefined;
  const look = () => {
    const g = pick(navigator.getGamepads());
    const is = g ? padName(g.id) : null;
    if (is !== name) onpad((name = is));
    sender.look(document.hasFocus() && document.visibilityState === 'visible' ? g : undefined, performance.now());
  };
  // A hidden page's timer runs once a second, so it lets go before that.
  document.addEventListener('visibilitychange', look);
  window.addEventListener('blur', look);
  const timer = setInterval(look, POLL_MS);
  look();
  return () => {
    clearInterval(timer);
    document.removeEventListener('visibilitychange', look);
    window.removeEventListener('blur', look);
    sender.look(undefined, Infinity);
  };
}
