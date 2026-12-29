import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Game } from '../gen/Game';

// session.svelte reads location and history when it loads.
vi.stubGlobal('location', { pathname: '/', search: '', hash: '', protocol: 'http:', host: 'x' });
vi.stubGlobal('history', { pushState: () => {}, replaceState: () => {}, state: null });
const voice = vi.hoisted(() => ({ joinedRoom: 1 as number | null, userId: 'me' }));
vi.mock('../voice.svelte', () => ({ voice }));
let S: typeof import('./state.svelte');
let claim: typeof import('../sound-claim').claimSoundError;
beforeAll(async () => {
  const { session } = await import('../session.svelte');
  session.sig = { send: () => {}, onMessage: () => () => {} } as unknown as typeof session.sig;
  S = await import('./state.svelte');
  ({ claimSoundError: claim } = await import('../sound-claim'));
});

const say = (game: Game | null) => S.onGameMsg({ type: 'game_state', room_id: 1, game });
const mine: Game = { host: 'me', screen: 'g', player: null, able: [] };

describe('the game leaves the call', () => {
  beforeEach(() => {
    say(null);
    S.game.notice = '';
  });

  it('says so to the person who brought it in, when they did not turn it off', () => {
    say(mine);
    say(null);
    expect(S.game.notice).toContain('Bring it in again');
  });

  it('says nothing to the others, nor after they turned it off', () => {
    say({ ...mine, host: 'someone' });
    say(null);
    say(mine);
    S.sendGame({ type: 'game_off' });
    say(null);
    expect(S.game.notice).toBe('');
    // That was the last game: the next one is new.
    say(mine);
    say(null);
    expect(S.game.notice).not.toBe('');
  });

  it("keeps the server's own words when it said why", () => {
    say(mine);
    S.sendGame({ type: 'game_on' });
    claim('bad_message', 'Too fast.');
    say(null);
    expect(S.game.notice).toBe('Too fast.');
  });
});
