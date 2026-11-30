import { describe, expect, it } from 'vitest';
import type { Message } from './gen/Message';
import type { Unread } from './gen/Unread';
import { PREFETCH_DELAY_MS, connectionOk, imagesToWarm, pickRooms, prefetcher, type PrefetchDeps } from './prefetch';

const u = (room_id: number, unread: number, mentions = 0): Unread => ({ room_id, last_read_id: 0, unread, mentions });
const unread = (...list: Unread[]) => Object.fromEntries(list.map((x) => [x.room_id, x]));

const pic = (id: string) => ({ id, name: `${id}.png`, mime: 'image/png', size: 1, kind: 'image' as const });
const msg = (id: number, files: string[] = [], deleted = false) =>
  ({ id, room_id: 1, author_id: 'b', body: 'x', deleted, attachments: files.map(pic) }) as unknown as Message;

describe('pickRooms', () => {
  it('takes rooms with unread messages, mentions first, then sidebar order, at most 3', () => {
    const order = [1, 2, 3, 4, 5, 6];
    const got = pickRooms(order, unread(u(2, 4), u(3, 1), u(5, 9, 1), u(6, 2), u(4, 0)), () => false);
    expect(got).toEqual([5, 2, 3]);
  });
  it('skips the open room and held ones', () => {
    expect(pickRooms([1, 2, 3], unread(u(1, 1), u(2, 1), u(3, 1)), (id) => id !== 3)).toEqual([3]);
  });
});

describe('connectionOk', () => {
  it('stays off on save-data, cellular and 2G; unknown is fine', () => {
    expect(connectionOk(undefined)).toBe(true);
    expect(connectionOk({ effectiveType: '4g', type: 'wifi' })).toBe(true);
    expect(connectionOk({ saveData: true })).toBe(false);
    expect(connectionOk({ type: 'cellular', effectiveType: '4g' })).toBe(false);
    expect(connectionOk({ effectiveType: '2g' })).toBe(false);
    expect(connectionOk({ effectiveType: 'slow-2g' })).toBe(false);
  });
});

describe('imagesToWarm', () => {
  it('takes the newest pictures of the newest screen, newest first, and skips deleted messages and other files', () => {
    const old = msg(1, ['old']); // 13 messages back: off the first screen
    const list = [old, ...Array.from({ length: 10 }, (_, i) => msg(2 + i)), msg(12, ['a', 'b'], true), msg(13, ['c', 'd'])];
    list[5] = { ...msg(6), attachments: [{ ...pic('doc'), kind: 'file', mime: 'application/octet-stream' }] } as Message;
    expect(imagesToWarm(list)).toEqual(['c', 'd']);
    const many = Array.from({ length: 5 }, (_, i) => msg(i, [`p${i}a`, `p${i}b`]));
    expect(imagesToWarm(many)).toEqual(['p4a', 'p4b', 'p3a', 'p3b', 'p2a', 'p2b']);
  });
});

/** A fake clock: `later` and `idle` queue callbacks that `run` fires. */
function harness(over: Partial<PrefetchDeps> = {}) {
  const held: Record<number, Message[]> = {};
  const loads: number[] = [];
  const warmed: string[] = [];
  let timers: { at: number; f: () => void }[] = [];
  let now = 0;
  const deps: PrefetchDeps = {
    load: async (id) => {
      loads.push(id);
      held[id] = [msg(id * 10, [`img${id}`])];
    },
    held: (id) => held[id],
    warm: async (id) => void warmed.push(id),
    allowed: () => true,
    idle: (f) => deps.later(f, 5), // an idle period: 5 ms later
    later: (f, ms) => {
      const t = { at: now + ms, f };
      timers.push(t);
      return () => (timers = timers.filter((x) => x !== t));
    },
    ...over,
  };
  const run = async (ms: number) => {
    const end = now + ms;
    for (;;) {
      const due = timers.filter((t) => t.at <= end).sort((a, b) => a.at - b.at)[0];
      if (!due) break;
      timers = timers.filter((t) => t !== due);
      now = due.at;
      due.f();
      for (let i = 0; i < 10; i++) await Promise.resolve(); // let the load and the warm settle
    }
    now = end;
  };
  return { deps, held, loads, warmed, run, pending: () => timers.length };
}

describe('prefetcher', () => {
  const input = { order: [1, 2, 3, 4, 5], unread: unread(u(2, 1), u(3, 1), u(4, 1), u(5, 1)), active: 1 };

  it('waits for quiet, then loads at most 3 unread rooms one at a time with their pictures', async () => {
    const h = harness();
    const p = prefetcher(h.deps);
    p.update(input);
    await h.run(PREFETCH_DELAY_MS - 1);
    expect(h.loads).toEqual([]);
    await h.run(1 + 5);
    expect(h.loads).toEqual([2]); // one per idle period
    await h.run(10);
    expect(h.loads).toEqual([2, 3, 4]);
    expect(h.warmed).toEqual(['img2', 'img3', 'img4']);
    await h.run(60_000);
    expect(h.loads).toEqual([2, 3, 4]);
  });

  it('a change restarts the wait; held rooms and the open one are never loaded again', async () => {
    const h = harness();
    const p = prefetcher(h.deps);
    p.update(input);
    await h.run(1000);
    p.update({ ...input, active: 2 }); // the reader opened room 2 meanwhile
    h.held[2] = [];
    await h.run(1500);
    expect(h.loads).toEqual([]);
    await h.run(10_000);
    expect(h.loads).toEqual([3, 4, 5]);
    p.update(input);
    await h.run(10_000);
    expect(h.loads).toEqual([3, 4, 5]); // all held now
  });

  it('does nothing while not allowed (in a call, hidden, offline, metered)', async () => {
    let ok = false;
    const h = harness({ allowed: () => ok });
    const p = prefetcher(h.deps);
    p.update(input);
    await h.run(10_000);
    expect(h.loads).toEqual([]);
    ok = true;
    p.update(input); // the next change (the call ended, a message came) starts it
    await h.run(10_000);
    expect(h.loads).toEqual([2, 3, 4]);
  });

  it('a failed load is not tried again until reset; stop cancels what waits', async () => {
    let fail = true;
    const h = harness();
    const load = h.deps.load;
    h.deps.load = async (id) => (fail && id === 2 ? Promise.reject(new Error('down')) : load(id));
    const p = prefetcher(h.deps);
    p.update({ ...input, unread: unread(u(2, 1)) });
    await h.run(10_000);
    expect(p.tried()).toEqual([2]);
    expect(h.loads).toEqual([]);
    fail = false;
    p.update({ ...input, unread: unread(u(2, 1)) });
    await h.run(10_000);
    expect(h.loads).toEqual([]);
    p.reset();
    p.update({ ...input, unread: unread(u(2, 1)) });
    p.stop();
    await h.run(10_000);
    expect(h.loads).toEqual([]);
    expect(h.pending()).toBe(0);
    p.update({ ...input, unread: unread(u(2, 1)) });
    await h.run(10_000);
    expect(h.loads).toEqual([2]);
  });
});
