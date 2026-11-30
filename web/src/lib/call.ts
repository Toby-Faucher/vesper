import type { ServerMsg } from './gen/ServerMsg';

/**
 * The call's own voice flags. A new call and an ended one both start from `idleCall()`. `forceMutedUntil` is when a
 * timed force-mute lifts (Unix ms), null while one holds until a moderator lifts it or none holds.
 */
export type CallFlags = { muted: boolean; deafened: boolean; forceMuted: boolean; forceMutedUntil: number | null };
// forceMuted resets too: the server sends force_muted again on join if it still holds.
export const idleCall = (): CallFlags => ({ muted: false, deafened: false, forceMuted: false, forceMutedUntil: null });

/**
 * Deafen mutes too, as in Discord. `muted` is the choice by hand and is kept through a deafen, so undeafen brings it
 * back. A force-mute sets `muted` as it comes and blocks the mute button while it holds, so undeafen never lifts it.
 */
type Flags = Pick<CallFlags, 'muted' | 'deafened' | 'forceMuted'>;
/** The mute button, its slash and your own row show muted: by hand, deafened or by a moderator. */
export const shownMuted = (f: Flags): boolean => f.muted || f.deafened || f.forceMuted;
/** The mic sends nothing while this holds (push to talk comes on top, in `trackLive`). */
export const micOff = shownMuted;
/** What `set_voice_state` and `resume` send: peers see you muted while you are deafened. */
export const wireVoiceState = (f: Flags): { muted: boolean; deafened: boolean } => ({ muted: f.muted || f.deafened, deafened: f.deafened });
/** Mute or unmute. Unmuting while deafened undeafens too. Nothing while a moderator holds a force-mute. */
export function toggledMute(f: Flags): { muted: boolean; deafened: boolean } {
  if (f.forceMuted) return { muted: f.muted, deafened: f.deafened };
  if (f.deafened) return { muted: false, deafened: false };
  return { muted: !f.muted, deafened: false };
}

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
