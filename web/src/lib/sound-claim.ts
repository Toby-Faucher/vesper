// Whether a server error in a call answers a soundboard play (ADR 0018) or a TV message (ADR 0022) just sent. The server's `error` names no request,
// so the time is the link. Its own small module: voice.svelte.ts (first load) asks it, sounds.svelte.ts and tv/state.svelte.ts (lazy) feed it.
const CLAIM_MS = 3000;
const CODES = ['rate_limited', 'bad_message', 'forbidden'];
let askedAt = 0;
let say: ((code: string, message: string) => void) | null = null;

/** A play or a TV message was just sent; `show` puts the answer next to it. */
export function asked(show: (code: string, message: string) => void): void {
  askedAt = Date.now();
  say = show;
}

/** True, and shown, when `code` within 3 s of `asked` is one it can get. */
export function claimSoundError(code: string | undefined, message = ''): boolean {
  if (!code || Date.now() - askedAt > CLAIM_MS || !CODES.includes(code)) return false;
  askedAt = 0;
  say?.(code, message);
  return true;
}
