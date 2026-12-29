import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Tv } from '../gen/Tv';

// session.svelte reads location and history when it loads.
vi.stubGlobal('location', { pathname: '/', search: '', hash: '', protocol: 'http:', host: 'x' });
vi.stubGlobal('history', { pushState: () => {}, replaceState: () => {}, state: null });
const voice = vi.hoisted(() => ({ joinedRoom: 1 as number | null }));
vi.mock('../voice.svelte', () => ({ voice }));
let S: typeof import('./state.svelte');
let claim: typeof import('../sound-claim').claimSoundError;
let session: typeof import('../session.svelte').session;
beforeAll(async () => {
  ({ session } = await import('../session.svelte'));
  S = await import('./state.svelte');
  ({ claimSoundError: claim } = await import('../sound-claim'));
});

const TV: Tv = { holder: null, queue: [], now: null, clock: { playing: false, position_ms: 0, count_in_ms: 0 }, votes_needed: 1, ends_in_ms: 1, youtube: false, browser: false, files: [], screen: null, tabs: null, tabs_max: 0 };

describe('the TV store', () => {
  let sent: unknown[];
  beforeEach(() => {
    sent = [];
    voice.joinedRoom = 1;
    session.sig = { send: (m: unknown) => sent.push(m), onMessage: () => () => {} } as unknown as typeof session.sig;
    S.onTvMsg({ type: 'tv_state', room_id: 1, tv: null });
  });

  it('shows the TV of my call only', () => {
    S.onTvMsg({ type: 'tv_state', room_id: 1, tv: TV });
    expect(S.tv.now).toEqual(TV);
    voice.joinedRoom = 2;
    expect(S.tv.now).toBeNull();
  });

  it('sends the text as it is, and a suggestion to a server from before the field', () => {
    S.onTvMsg({ type: 'tv_state', room_id: 1, tv: { ...TV, files: ['bunny.webm'] } });
    session.features = ['tv', 'tv_tabs'];
    S.sendText('example.com', true);
    expect(sent.splice(0)).toEqual([{ type: 'tv_go', text: 'example.com', new_tab: true }]);
    session.features = ['tv'];
    for (const t of ['example.com', 'https://youtu.be/aqz-KE-bpKQ', 'bunny.webm']) S.sendText(t, false);
    expect(sent.map((m) => (m as { kind: string }).kind)).toEqual(['web', 'youtube', 'file']);
    claim('forbidden', ''); // answered, so the next test starts with nothing asked
  });

  it('keeps what I typed once the server took it, and not what it refused', () => {
    S.loadRecent('u1');
    session.features = ['tv', 'tv_tabs'];
    S.sendText('example.com', false);
    expect(S.tv.recent).toEqual([]);
    S.onTvMsg({ type: 'tv_state', room_id: 1, tv: TV });
    expect(S.tv.recent).toEqual(['example.com']);
    S.sendText('netflix.com', false);
    S.onTvMsg({ type: 'tv_state', room_id: 1, tv: TV }); // someone else's vote, before the refusal
    claim('bad_message', 'That does not play here.');
    expect(S.tv.recent).toEqual(['example.com']);
    S.sendText('file:/etc', false);
    claim('bad_message', 'no');
    S.onTvMsg({ type: 'tv_state', room_id: 1, tv: TV });
    expect(S.tv.recent).toEqual(['example.com']);
    S.forgetRecent('u1');
    expect(S.tv.recent).toEqual([]);
  });

  it('opens the panel when a TV comes on, and keeps it hidden through later changes', () => {
    S.tv.open = false;
    S.onTvMsg({ type: 'tv_state', room_id: 1, tv: TV });
    expect(S.tv.open).toBe(true);
    S.tv.open = false;
    S.onTvMsg({ type: 'tv_state', room_id: 1, tv: { ...TV, votes_needed: 2 } });
    expect(S.tv.open).toBe(false);
  });

  it("shows the server's words when it refuses, and leaves other errors to the call", () => {
    expect(claim('forbidden', 'x')).toBe(false); // nothing asked
    S.sendTv({ type: 'tv_take' });
    expect(sent).toEqual([{ type: 'tv_take' }]);
    expect(claim('forbidden', 'Someone else has the remote.')).toBe(true);
    expect(S.tv.notice).toBe('Someone else has the remote.');
    S.sendTv({ type: 'tv_take' });
    expect(S.tv.notice).toBe('');
  });
});
