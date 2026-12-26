import { afterEach, describe, expect, it, vi } from 'vitest';
import { CAP, applyChatMsg, cap, chat, jumpTo, lastOwn, loadLatest, loadNewer, loadOlder, mergeLatest, openRoom, prefetchRoom, resync, trimRooms, typers, upload, type ChatState } from './chat.svelte';
import type { Message } from './gen/Message';

const msg = (id: number, over: Partial<Message> = {}): Message => ({
  id, room_id: 1, author_id: 'a', body: `m${id}`, created_at: id, edited_at: null, updated_at: id, deleted: false, reply_to: null,
  reactions: [], attachments: [], mentions: [], pinned: false, ...over,
});
const loaded = (ids: number[], moreAfter = false): ChatState => ({
  rooms: { 1: { messages: ids.map((i) => msg(i)), moreBefore: true, moreAfter } }, typing: {},
});
const ids = (s: ChatState) => s.rooms[1].messages.map((m) => m.id);

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  chat.state = { rooms: {}, typing: {} };
});

describe('applyChatMsg', () => {
  it('poll_updated changes the poll in place and keeps updated_at', () => {
    const poll = (votes: string[][]) => ({ question: 'q', options: votes.map((voters, i) => ({ text: `o${i}`, voters })) });
    const start: ChatState = { rooms: { 1: { messages: [msg(1), msg(2, { poll: poll([[], []]) })], moreBefore: false, moreAfter: false } }, typing: {} };
    const s = applyChatMsg(start, { type: 'poll_updated', room_id: 1, message_id: 2, poll: poll([['a'], []]) });
    expect(s.rooms[1].messages[1].poll?.options[0].voters).toEqual(['a']);
    expect(s.rooms[1].messages[1].updated_at).toBe(2);
    expect(s.rooms[1].messages[0]).toBe(start.rooms[1].messages[0]);
    // Not loaded: nothing changes.
    expect(applyChatMsg(start, { type: 'poll_updated', room_id: 1, message_id: 9, poll: poll([[]]) })).toBe(start);
    expect(applyChatMsg(start, { type: 'poll_updated', room_id: 5, message_id: 2, poll: poll([[]]) })).toBe(start);
  });

  it('lastOwn skips a poll: Up does not edit one', () => {
    chat.state = { rooms: { 1: { messages: [msg(1), msg(2, { poll: { question: 'q', options: [] } })], moreBefore: false, moreAfter: false } }, typing: {} };
    expect(lastOwn(1, 'a')?.id).toBe(1);
  });

  it('message_new appends in id order and ignores duplicates', () => {
    let s = applyChatMsg(loaded([1, 3]), { type: 'message_new', message: msg(4) });
    s = applyChatMsg(s, { type: 'message_new', message: msg(2) });
    s = applyChatMsg(s, { type: 'message_new', message: msg(4) });
    expect(ids(s)).toEqual([1, 2, 3, 4]);
  });

  it('message_new is not added to an older slice or an unloaded room', () => {
    expect(ids(applyChatMsg(loaded([1], true), { type: 'message_new', message: msg(9) }))).toEqual([1]);
    expect(applyChatMsg(loaded([1]), { type: 'message_new', message: msg(9, { room_id: 2 }) }).rooms[2]).toBeUndefined();
  });

  it('message_updated_replaces_in_place', () => {
    const s = applyChatMsg(loaded([1, 2, 3]), { type: 'message_updated', message: msg(2, { body: 'new', edited_at: 10, updated_at: 10 }) });
    expect(ids(s)).toEqual([1, 2, 3]);
    expect(s.rooms[1].messages[1].body).toBe('new');
    // An update for a message outside the loaded slice is not inserted.
    expect(ids(applyChatMsg(s, { type: 'message_updated', message: msg(7) }))).toEqual([1, 2, 3]);
  });

  it('a stale message_updated never replaces a newer copy', () => {
    const upd = (over: Partial<Message>) => ({ type: 'message_updated' as const, message: msg(1, over) });
    let s = applyChatMsg(loaded([1]), upd({ body: 'second', edited_at: 20, updated_at: 20 }));
    s = applyChatMsg(s, upd({ body: 'first', edited_at: 10, updated_at: 10 }));
    expect(s.rooms[1].messages[0].body).toBe('second');
    // Two reaction or pin changes that race: the older copy arriving last is dropped.
    s = applyChatMsg(s, upd({ body: 'second', edited_at: 20, updated_at: 22, pinned: true }));
    s = applyChatMsg(s, upd({ body: 'second', edited_at: 20, updated_at: 21, pinned: false }));
    expect(s.rooms[1].messages[0].pinned).toBe(true);
    s = applyChatMsg(s, upd({ body: '', deleted: true, edited_at: 20, updated_at: 30 }));
    s = applyChatMsg(s, upd({ body: 'second', edited_at: 20, updated_at: 22, pinned: true }));
    expect(s.rooms[1].messages[0].deleted).toBe(true);
  });

  it('typing_expires_after_5s', () => {
    vi.useFakeTimers();
    let s = applyChatMsg(loaded([1]), { type: 'typing', room_id: 1, user_id: 'b' });
    expect(typers(s, 1)).toEqual(['b']);
    vi.advanceTimersByTime(4900);
    expect(typers(s, 1)).toEqual(['b']);
    vi.advanceTimersByTime(100);
    expect(typers(s, 1)).toEqual([]);
    // A message from the typer ends the line at once.
    s = applyChatMsg(s, { type: 'typing', room_id: 1, user_id: 'b' });
    s = applyChatMsg(s, { type: 'message_new', message: msg(2, { author_id: 'b' }) });
    expect(typers(s, 1)).toEqual([]);
  });

  it('a_fast_typist_s_line_ends_1500ms_after_the_last_event_and_each_event_is_a_beat', () => {
    vi.useFakeTimers();
    let s = applyChatMsg(loaded([1]), { type: 'typing', room_id: 1, user_id: 'b' });
    const first = s.typingAt?.[1]?.b;
    vi.advanceTimersByTime(250);
    s = applyChatMsg(s, { type: 'typing', room_id: 1, user_id: 'b' });
    expect(s.typingAt?.[1]?.b).toBe(first! + 250); // the dots hop on this
    vi.advanceTimersByTime(1499);
    expect(typers(s, 1)).toEqual(['b']);
    vi.advanceTimersByTime(1);
    expect(typers(s, 1)).toEqual([]);
    // A client that sends every 3 s (before 3.0) keeps the 5 s line, so it does not blink.
    s = applyChatMsg(s, { type: 'typing', room_id: 1, user_id: 'b' });
    vi.advanceTimersByTime(3000);
    s = applyChatMsg(s, { type: 'typing', room_id: 1, user_id: 'b' });
    vi.advanceTimersByTime(4900);
    expect(typers(s, 1)).toEqual(['b']);
  });

  it('a message or an edit keeps who is mid-typing, so their next event is not a first one', () => {
    vi.useFakeTimers();
    for (const m of [
      { type: 'message_new' as const, message: msg(2) },
      { type: 'message_updated' as const, message: msg(1, { body: 'new', updated_at: 10 }) },
    ]) {
      const typing = { type: 'typing' as const, room_id: 1, user_id: 'b' };
      let s = applyChatMsg(loaded([1]), typing);
      vi.advanceTimersByTime(250);
      s = applyChatMsg(applyChatMsg(s, m), typing);
      vi.advanceTimersByTime(1500);
      expect(typers(s, 1)).toEqual([]); // the quiet line, not the 5 s one of a first event
    }
  });
});

describe('mergeLatest (refetch after a reconnect)', () => {
  const page = (ms: Message[], more_before = true) => ({ messages: ms, more_before, more_after: false });

  it('keeps older held messages and takes the fetched copies', () => {
    const held = loaded([1, 2, 3]).rooms[1];
    const r = mergeLatest(held, page([msg(2, { body: 'edited', edited_at: 5, updated_at: 5 }), msg(3), msg(4)]));
    expect(r.messages.map((m) => m.id)).toEqual([1, 2, 3, 4]);
    expect(r.messages[1].body).toBe('edited');
    expect(r.moreBefore).toBe(true);
  });

  it('a held copy newer than the fetched one wins', () => {
    const held = { messages: [msg(2, { deleted: true, body: '', updated_at: 9 })], moreBefore: false, moreAfter: false };
    expect(mergeLatest(held, page([msg(2)])).messages[0].deleted).toBe(true);
  });

  it('a held message newer than the page is kept', () => {
    const held = { messages: [1, 2, 3, 4, 5].map((i) => msg(i)), moreBefore: false, moreAfter: false };
    expect(mergeLatest(held, page([msg(2), msg(3), msg(4)])).messages.map((m) => m.id)).toEqual([1, 2, 3, 4, 5]);
    expect(mergeLatest(held, page([msg(60)])).messages.map((m) => m.id)).toEqual([60]);
  });

  it('a message pushed while the newest page is in flight is not lost', async () => {
    for (const before of [undefined, [1, 2, 3, 4]]) {
      // `before` undefined is the first open of the room, else a refetch after a reconnect.
      chat.state = before ? loaded(before) : { rooms: {}, typing: {} };
      let answer!: (r: Response) => void;
      vi.stubGlobal('fetch', vi.fn(() => new Promise<Response>((r) => (answer = r))));
      const done = loadLatest(1);
      chat.state = applyChatMsg(chat.state, { type: 'message_new', message: msg(5) });
      answer(Response.json(page([msg(2), msg(3), msg(4)])));
      await done;
      expect(ids(chat.state)).toEqual(before ? [1, 2, 3, 4, 5] : [2, 3, 4, 5]);
    }
  });

  it('opening a room while its prefetch is in flight waits for the page, with one fetch', async () => {
    let answer!: (r: Response) => void;
    const f = vi.fn(() => new Promise<Response>((r) => (answer = r)));
    vi.stubGlobal('fetch', f);
    prefetchRoom(1);
    prefetchRoom(1); // held (the placeholder): no second fetch
    let opened = false;
    const done = openRoom(1).then(() => (opened = true));
    await Promise.resolve();
    expect(opened).toBe(false);
    answer(Response.json(page([msg(7)])));
    await done;
    expect(ids(chat.state)).toEqual([7]);
    expect(f).toHaveBeenCalledOnce();
  });

  it('re-entering a room left on an older slice shows the newest page', async () => {
    const f = vi.fn(async () => Response.json(page([msg(9)])));
    vi.stubGlobal('fetch', f);
    chat.state = loaded([3], true); // left after a jump
    await openRoom(1, true); // the jump's own switch keeps the slice
    expect(ids(chat.state)).toEqual([3]);
    await openRoom(1);
    expect(ids(chat.state)).toEqual([9]);
    expect(f).toHaveBeenCalledOnce();
    expect(chat.active).toBe(1);
  });

  it('a gap or an older slice is replaced by the page', () => {
    const r = mergeLatest(loaded([1, 2]).rooms[1], page([msg(60), msg(61)]));
    expect(r.messages.map((m) => m.id)).toEqual([60, 61]);
    expect(mergeLatest(loaded([1, 70], true).rooms[1], page([msg(60)])).messages.map((m) => m.id)).toEqual([60]);
    expect(mergeLatest(undefined, page([], false))).toEqual({ messages: [], moreBefore: false, moreAfter: false });
  });
});

describe('history across a reconnect', () => {
  type Asked = { url: string; answer: (ms: Message[], more_after?: boolean) => void; fail: () => void };
  let asked: Asked[] = [];
  /** Every request waits to be answered by hand. `abortable`: it also ends when its signal aborts, as a real one does. */
  function server(abortable = false) {
    chat.active = null; // no room is shown, unless the test says so
    vi.stubGlobal('fetch', (url: string, init: RequestInit) => new Promise<Response>((ok, no) => {
      if (abortable) init.signal?.addEventListener('abort', () => no(new DOMException('aborted', 'AbortError')));
      asked.push({
        url,
        answer: (ms, more_after = false) => ok(Response.json({ messages: ms, more_before: true, more_after })),
        fail: () => no(new TypeError('network')),
      });
    }));
  }
  const tick = () => new Promise((r) => setTimeout(r));
  const held = (room = 1) => chat.state.rooms[room]?.messages.map((m) => m.id);
  const two = (id: number) => msg(id, { room_id: 2 });
  /** A shown room with `ids` loaded. */
  const show = (ids: number[], moreAfter = false) => {
    chat.state = loaded(ids, moreAfter);
    chat.active = 1;
  };
  afterEach(async () => {
    chat.active = null;
    for (let i = 0; i < asked.length; i++) {
      asked[i].fail(); // nothing stays in flight for the next test
      await tick();
    }
    asked = [];
  });

  it('a late page of a room that was dropped is not kept, and opening the room asks again', async () => {
    server();
    prefetchRoom(2);
    void resync();
    asked[0].answer([two(1)]);
    await tick();
    expect(chat.state.rooms[2]).toBeUndefined();
    prefetchRoom(2);
    void resync();
    openRoom(2).catch(() => {}); // before the old request has answered
    expect(asked).toHaveLength(3);
  });

  it('an old load that fails late does not remove what a newer one loaded', async () => {
    server();
    prefetchRoom(2);
    void resync();
    const done = loadLatest(2);
    asked.at(-1)!.answer([two(5)]);
    await done;
    asked[0].fail();
    await tick();
    expect(held(2)).toEqual([5]);
  });

  it('a jump that crosses a reconnect is asked again after the reload and lands', async () => {
    server();
    show([50, 51]);
    const done = jumpTo(1, 10);
    await tick();
    const reload = resync();
    asked[0].answer([msg(10)], true);
    await tick();
    expect(held()).toEqual([50, 51]); // the old answer writes nothing
    asked[1].answer([msg(60)]);
    await reload;
    await tick();
    expect(asked[2].url).toContain('around=10');
    asked[2].answer([msg(9), msg(10), msg(11)], true);
    await done;
    expect(held()).toEqual([9, 10, 11]);
  });

  it('a jump does not wait for a request the reconnect cut off', async () => {
    server(true);
    const done = jumpTo(2, 10); // another room, from a search hit
    await tick();
    void resync();
    await tick();
    expect(asked).toHaveLength(2);
    asked[1].answer([two(10)]);
    await done;
    expect(held(2)).toEqual([10]);
  });

  it('an older page from before a reconnect is not put in front of a slice that replaced a gap', async () => {
    server(true);
    show([50, 51]);
    const older = loadOlder(1);
    const reload = resync();
    await tick();
    expect(asked).toHaveLength(2); // nothing is asked again before the reload has answered
    asked[1].answer([msg(200), msg(201)]);
    await reload;
    const added = await older;
    expect(held()).toEqual([200, 201]);
    expect(added).toBe(false); // the timeline keeps its scroll position as it is
    expect(asked).toHaveLength(2);
  });

  it('an older page from before a reconnect without a gap is asked again', async () => {
    server();
    show([50, 51]);
    const older = loadOlder(1);
    const reload = resync();
    asked[0].answer([msg(48), msg(49)]);
    await tick();
    expect(held()).toEqual([50, 51]);
    asked[1].answer([msg(51), msg(52)]);
    await reload;
    await tick();
    expect(asked[2].url).toContain('before=50');
    asked[2].answer([msg(48), msg(49)]);
    expect(await older).toBe(true);
    expect(held()).toEqual([48, 49, 50, 51, 52]);
  });

  it('an older page asked after the hello is dropped when the reload then replaces the slice', async () => {
    server();
    show([50, 51]);
    const reload = resync();
    const older = loadOlder(1); // the button, before the reload has answered
    asked[0].answer([msg(200), msg(201)]);
    await reload;
    asked[1].answer([msg(48), msg(49)]);
    const added = await older;
    expect(held()).toEqual([200, 201]);
    expect(added).toBe(false);
  });

  it('a newer page asked after the hello is dropped when the reload then replaces the slice', async () => {
    server();
    show([3], true);
    const reload = resync();
    const newer = loadNewer(1);
    asked[0].answer([msg(200)]);
    await reload;
    asked[1].answer([msg(4)], true);
    await newer;
    expect(held()).toEqual([200]);
    expect(chat.state.rooms[1].moreAfter).toBe(false);
  });

  it('a newer page from before a reconnect writes nothing', async () => {
    server();
    show([3], true);
    const newer = loadNewer(1);
    const reload = resync();
    asked[1].answer([msg(90)]);
    await reload;
    asked[0].answer([msg(4)], true);
    await newer;
    expect(held()).toEqual([90]);
  });

  it('a first open that the first hello overtakes ends with the reload, loaded or failed', async () => {
    for (const fails of [false, true]) {
      server();
      chat.state = { rooms: {}, typing: {} };
      let got = 'waiting';
      openRoom(1).then(() => (got = 'loaded'), () => (got = 'failed'));
      void resync();
      expect(asked).toHaveLength(2);
      asked[0].answer([msg(1)]);
      await tick();
      expect(got).toBe('waiting');
      if (fails) asked[1].fail();
      else asked[1].answer([msg(1), msg(2)]);
      await tick();
      expect(got).toBe(fails ? 'failed' : 'loaded');
      expect(held()).toEqual(fails ? undefined : [1, 2]); // never an empty room that reads "No messages yet"
      asked = [];
    }
  });
});

describe('cap and trimRooms', () => {
  const log = (n: number, from = 1) => ({ messages: Array.from({ length: n }, (_, i) => msg(from + i)), moreBefore: false, moreAfter: false });

  it('keeps the newest CAP messages once a page past it, and says there is more before', () => {
    const small = log(CAP + 50);
    expect(cap(small)).toBe(small);
    const big = cap(log(CAP + 51));
    expect(big.messages.length).toBe(CAP);
    expect(big.messages[0].id).toBe(52);
    expect(big.messages.at(-1)!.id).toBe(CAP + 51);
    expect(big.moreBefore).toBe(true);
  });

  it('trims the shown room only at the bottom, other rooms always', () => {
    chat.state = { rooms: { 1: log(CAP + 60), 2: log(CAP + 60, 10_000) }, typing: {} };
    trimRooms(1, false);
    expect(chat.state.rooms[1].messages.length).toBe(CAP + 60);
    expect(chat.state.rooms[2].messages.length).toBe(CAP);
    trimRooms(1, true);
    expect(chat.state.rooms[1].messages.length).toBe(CAP);
  });
});

describe('lastOwn', () => {
  it('is my newest message, skipping deleted ones and other authors', () => {
    chat.state = { rooms: { 1: { messages: [msg(1, { author_id: 'me' }), msg(2, { author_id: 'me' }), msg(3, { author_id: 'me', deleted: true }), msg(4)], moreBefore: false, moreAfter: false } }, typing: {} };
    expect(lastOwn(1, 'me')?.id).toBe(2);
    expect(lastOwn(1, 'nobody')).toBeNull();
    expect(lastOwn(2, 'me')).toBeNull();
  });
});

describe('upload', () => {
  class FakeXhr {
    static last: FakeXhr;
    upload: { onprogress?: (e: ProgressEvent) => void } = {};
    onload?: () => void;
    onerror?: () => void;
    onabort?: () => void;
    aborted = 0;
    sent: unknown = null;
    headers: Record<string, string> = {};
    constructor() {
      FakeXhr.last = this;
    }
    open() {}
    setRequestHeader(k: string, v: string) {
      this.headers[k] = v;
    }
    send(body: unknown) {
      this.sent = body;
    }
    abort() {
      this.aborted++;
      this.onabort?.();
    }
  }
  const file = () => new File(['x'], 'a.png', { type: 'image/png' });

  it('aborts the request when the signal aborts and rejects with AbortError', async () => {
    vi.stubGlobal('XMLHttpRequest', FakeXhr);
    const ctrl = new AbortController();
    const p = upload(1, file(), undefined, ctrl.signal);
    expect(FakeXhr.last.sent).not.toBeNull();
    expect(FakeXhr.last.headers).toEqual({ 'vesper-protocol': '3' });
    ctrl.abort();
    await expect(p).rejects.toMatchObject({ name: 'AbortError' });
    expect(FakeXhr.last.aborted).toBe(1);
  });

  it('rejects at once with AbortError when the signal is already aborted', async () => {
    vi.stubGlobal('XMLHttpRequest', FakeXhr);
    const before = FakeXhr.last;
    const ctrl = new AbortController();
    ctrl.abort();
    await expect(upload(1, file(), undefined, ctrl.signal)).rejects.toMatchObject({ name: 'AbortError' });
    expect(FakeXhr.last).toBe(before); // nothing was sent
  });
});

// A vote comes as `message_updated` with the message's new stamp, so the stale-copy rule covers it.
describe('a vote and what was on its way before it', () => {
  const poll = (voters: string[]) => ({ question: 'q', options: [{ text: 'o', voters }] });
  const voted = (updated_at: number, voters: string[], over: Partial<Message> = {}) =>
    ({ type: 'message_updated' as const, message: msg(2, { poll: poll(voters), updated_at, ...over }) });
  const before: ChatState = { rooms: { 1: { messages: [msg(1), msg(2, { poll: poll([]) })], moreBefore: false, moreAfter: false } }, typing: {} };
  const voters = (s: ChatState) => s.rooms[1].messages[1].poll?.options[0].voters;

  it('a page fetched before the vote lands after it', () => {
    const s = applyChatMsg(before, voted(10, ['a']));
    const merged = mergeLatest(s.rooms[1], { messages: before.rooms[1].messages, more_before: false, more_after: false });
    expect(merged.messages[1].poll?.options[0].voters).toEqual(['a']);
  });

  it('two votes in the wrong order', () => {
    const s = applyChatMsg(applyChatMsg(before, voted(11, ['a', 'b'])), voted(10, ['a']));
    expect(voters(s)).toEqual(['a', 'b']);
  });

  it('a vote arriving after the delete', () => {
    const gone = applyChatMsg(before, voted(12, [], { deleted: true, poll: undefined }));
    const s = applyChatMsg(gone, voted(11, ['a']));
    expect(s.rooms[1].messages[1]).toMatchObject({ deleted: true, poll: undefined });
  });
});
