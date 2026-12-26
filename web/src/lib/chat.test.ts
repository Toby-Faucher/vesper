import { afterEach, describe, expect, it, vi } from 'vitest';
import { CAP, anchorTop, applyChatMsg, cap, chat, lastOwn, loadLatest, mergeLatest, openRoom, prefetchRoom, trimRooms, typers, upload, type ChatState } from './chat.svelte';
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

describe('helpers', () => {
  it('anchorTop keeps the viewport stable when older rows are prepended', () => {
    // 300 px of older messages arrived above; the reader stays on the same row.
    expect(anchorTop(40, 1000, 1300)).toBe(340);
    expect(anchorTop(0, 500, 500)).toBe(0);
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
