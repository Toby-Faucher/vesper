import { describe, expect, it } from 'vitest';
import { CALL_ENDED, ROOM_GONE, callEvent, idleCall } from './call';
import { forceMutedText } from './force-mute';

const me = 'a'.repeat(32);
const inCall = { userId: me, room: 1, muted: false };
const room = (id: number) => ({ id, kind: 'room' as const, name: 'r', position: 0, restricted: false, members: [], archived: false });

describe('callEvent', () => {
  it('peer_left with our own id ends the call; another id does not', () => {
    expect(callEvent({ type: 'peer_left', user_id: me }, inCall)).toEqual({ end: CALL_ENDED });
    expect(callEvent({ type: 'peer_left', user_id: 'b'.repeat(32) }, inCall)).toEqual({});
    expect(callEvent({ type: 'peer_left', user_id: me }, { userId: '', room: null, muted: false })).toEqual({});
  });
  it('force_muted mutes and disables Mute; lifting it does not unmute', () => {
    expect(callEvent({ type: 'force_muted', muted: true }, inCall)).toEqual({ forceMuted: true, forceMutedUntil: null, muted: true });
    expect(callEvent({ type: 'force_muted', muted: false }, { ...inCall, muted: true })).toEqual({ forceMuted: false, forceMutedUntil: null, muted: true });
  });
  it('a timed force_muted keeps its end; the lift when it runs out does not unmute', () => {
    expect(callEvent({ type: 'force_muted', muted: true, until_ms: 5000 }, inCall)).toEqual({ forceMuted: true, forceMutedUntil: 5000, muted: true });
    expect(callEvent({ type: 'force_muted', muted: false }, { ...inCall, muted: true })).toEqual({ forceMuted: false, forceMutedUntil: null, muted: true });
  });
  it('a room that left the list ends the call and tells the server', () => {
    expect(callEvent({ type: 'rooms_changed', rooms: [room(2)] }, inCall)).toEqual({ end: ROOM_GONE, leave: true });
    expect(callEvent({ type: 'rooms_changed', rooms: [room(1)] }, inCall)).toEqual({});
    // The owner still gets an archived room, but the call in it is over.
    expect(callEvent({ type: 'rooms_changed', rooms: [{ ...room(1), archived: true }] }, inCall)).toEqual({ end: ROOM_GONE, leave: true });
    expect(callEvent({ type: 'rooms_changed', rooms: [] }, { userId: '', room: null, muted: false })).toEqual({});
  });
  it('an ended call is not force-muted on rejoin until the server says so', () => {
    let flags = { ...idleCall(), ...callEvent({ type: 'force_muted', muted: true }, inCall) };
    expect(flags.forceMuted).toBe(true);
    flags = idleCall(); // what teardown() and join() set
    expect(flags).toEqual({ muted: false, deafened: false, forceMuted: false, forceMutedUntil: null });
  });
});

describe('forceMutedText', () => {
  const at = (h: number, m: number, day = 28) => new Date(2026, 10, day, h, m).getTime();
  it('says who muted you, and until when for a timed mute', () => {
    expect(forceMutedText(null)).toBe('A moderator muted you.');
    const today = forceMutedText(at(14, 5), at(13, 50));
    const time = new Date(at(14, 5)).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
    expect(today).toBe(`A moderator muted you until ${time}.`);
  });
  it('names the day when the mute ends on another day', () => {
    const text = forceMutedText(at(9, 30, 30), at(23, 0));
    const day = new Date(at(9, 30, 30)).toLocaleDateString([], { weekday: 'long' });
    expect(text.startsWith(`A moderator muted you until ${day} `)).toBe(true);
  });
});
