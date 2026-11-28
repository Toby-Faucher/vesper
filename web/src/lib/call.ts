import type { ServerMsg } from './gen/ServerMsg';

/**
 * The call's own voice flags. A new call and an ended one both start from `idleCall()`. `forceMutedUntil` is when a
 * timed force-mute lifts (Unix ms), null while one holds until a moderator lifts it or none holds.
 */
export type CallFlags = { muted: boolean; deafened: boolean; forceMuted: boolean; forceMutedUntil: number | null };
// forceMuted resets too: the server sends force_muted again on join if it still holds.
export const idleCall = (): CallFlags => ({ muted: false, deafened: false, forceMuted: false, forceMutedUntil: null });

export const CALL_ENDED = 'Your call ended. You may have joined from another tab, or a moderator removed you.';
export const ROOM_GONE = 'You no longer have access to that room.';

/**
 * What a socket message does to the call. `userId` and `room` are empty or null when not in a call.
 * `end` is the text to show when the call is over; `leave` says to tell the server too.
 */
export function callEvent(
  m: ServerMsg,
  c: { userId: string; room: number | null; muted: boolean },
): { end?: string; leave?: boolean; forceMuted?: boolean; forceMutedUntil?: number | null; muted?: boolean } {
  switch (m.type) {
    case 'peer_left':
      // Our own id: another tab took the call, a moderator kicked us, or access was lost.
      return c.userId && m.user_id === c.userId ? { end: CALL_ENDED } : {};
    case 'force_muted':
      // Lifting a force-mute does not unmute, whether a moderator lifted it or its time ran out.
      return { forceMuted: m.muted, forceMutedUntil: (m.muted && m.until_ms) || null, muted: c.muted || m.muted };
    case 'rooms_changed':
      // An archived room comes to the owner only, and ends the call like a room that is gone.
      return c.room !== null && !m.rooms.some((r) => r.id === c.room && !r.archived) ? { end: ROOM_GONE, leave: true } : {};
    default:
      return {};
  }
}

/** The moderator mute lengths a person card offers. No `seconds`: it holds until a moderator lifts it. */
export const FORCE_MUTE_CHOICES: { label: string; long: string; seconds?: number }[] = [
  { label: '15 min', long: 'for 15 minutes', seconds: 15 * 60 },
  { label: '1 h', long: 'for 1 hour', seconds: 3600 },
  { label: 'Until lifted', long: 'until a moderator lifts it' },
];

/** The call bar's notice while a moderator holds a force-mute. A timed one says when it ends, with the day if not today. */
export function forceMutedText(until: number | null, now = Date.now()): string {
  if (until === null) return 'A moderator muted you.';
  const end = new Date(until);
  const today = end.toDateString() === new Date(now).toDateString();
  const time = end.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
  const day = today ? '' : `${end.toLocaleDateString([], { weekday: 'long' })} `;
  return `A moderator muted you until ${day}${time}.`;
}
