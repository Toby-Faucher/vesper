// Whether a server error in a call answers a soundboard play just asked (ADR 0018). The server's `error` names no request,
// so the time is the link. Its own small module: voice.svelte.ts (first load) asks it, sounds.svelte.ts (lazy) feeds it.
const CLAIM_MS = 3000;
const CODES = ['rate_limited', 'bad_message', 'forbidden'];
let askedAt = 0;
let say: ((code: string) => void) | null = null;

/** A play was just sent; `show` puts the answer on the board. */
export function asked(show: (code: string) => void): void {
  askedAt = Date.now();
  say = show;
}

/** True, and shown on the board, when `code` within 3 s of a play is one a play can get. */
export function claimSoundError(code: string | undefined): boolean {
  if (!code || Date.now() - askedAt > CLAIM_MS || !CODES.includes(code)) return false;
  askedAt = 0;
  say?.(code);
  return true;
}
