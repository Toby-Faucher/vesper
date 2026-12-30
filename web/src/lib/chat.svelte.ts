import { ApiFailure, api } from './api';
import type { ApiErrorCode } from './gen/ApiErrorCode';
import type { Attachment } from './gen/Attachment';
import type { Message } from './gen/Message';
import type { MessagePage } from './gen/MessagePage';
import type { SearchPage } from './gen/SearchPage';
import type { SearchQuery } from './gen/SearchQuery';
import type { ServerMsg } from './gen/ServerMsg';
import type { UploadDone } from './gen/UploadDone';
import { PROTOCOL, PROTOCOL_HEADER } from './protocol';

/**
 * The loaded slice of one room's history, oldest first. `moreAfter` is set after a jump into the past. `unloaded` marks
 * the empty log that stands in while a room's first page is in flight.
 */
export type RoomLog = { messages: Message[]; moreBefore: boolean; moreAfter: boolean; unloaded?: boolean };
export type ChatState = {
  rooms: Record<number, RoomLog>;
  /** Room id, then user id, then when the "is typing" line ends (ms). */
  typing: Record<number, Record<string, number>>;
  /** Room id, then user id, then when their last typing event came (ms): the typing dots hop on each (Composer.svelte). */
  typingAt?: Record<number, Record<string, number>>;
};

/**
 * How long the typing line stays after a typing event. Clients send one per keystroke, at most every TYPING_EVERY_MS;
 * while events come that fast the line ends TYPING_QUIET_MS after the last one. A first event, or one from a client
 * that sends every 3 s (before 3.0), keeps it TYPING_MS, so it does not blink between them.
 */
export const TYPING_MS = 5000;
export const TYPING_QUIET_MS = 1500;
export const TYPING_EVERY_MS = 250;
/** Bytes per upload: the server's `Me.upload_max`, set by each hello (session.svelte.ts). 25 MiB until the first. */
export const uploadCap = { max: 25 * 1024 * 1024 };
const PAGE = 50;

/**
 * True when `incoming` is older than `held` and must not replace it. Events for one message can arrive out of
 * order; the server raises `updated_at` on every change, so the larger one is the newer copy.
 */
export const stale = (held: Message, incoming: Message) => held.updated_at > incoming.updated_at;

/** Inserts or replaces `m` by id, keeping the list sorted. Returns the same list when nothing changed. */
export function upsert(list: Message[], m: Message, insert = true): Message[] {
  const i = list.findIndex((x) => x.id >= m.id);
  if (i >= 0 && list[i].id === m.id) return stale(list[i], m) ? list : list.map((x, j) => (j === i ? m : x));
  if (!insert) return list;
  return i < 0 ? [...list, m] : [...list.slice(0, i), m, ...list.slice(i)];
}

/**
 * The newest page merged into what is held. With a gap between them the held slice is dropped. Held messages newer
 * than the page are kept: they arrived live while the page was in flight.
 */
export function mergeLatest(log: RoomLog | undefined, page: MessagePage): RoomLog {
  const last = page.messages.at(-1)?.id ?? 0;
  const newer = log && !log.moreAfter ? log.messages.filter((m) => m.id > last) : [];
  const first = page.messages[0];
  if (!log || log.moreAfter || !first || !log.messages.some((m) => m.id >= first.id))
    return { messages: [...page.messages, ...newer], moreBefore: page.more_before, moreAfter: false };
  const held = new Map(log.messages.map((m) => [m.id, m]));
  const older = log.messages.filter((m) => m.id < first.id);
  const merged = page.messages.map((p) => {
    const h = held.get(p.id);
    return h && stale(h, p) ? h : p;
  });
  return { messages: [...older, ...merged, ...newer], moreBefore: older.length ? log.moreBefore : page.more_before, moreAfter: false };
}

export function applyChatMsg(s: ChatState, m: ServerMsg): ChatState {
  switch (m.type) {
    case 'message_new':
    case 'message_updated': {
      const msg = m.message;
      const typing = { ...s.typing, [msg.room_id]: { ...s.typing[msg.room_id] } };
      if (m.type === 'message_new') delete typing[msg.room_id][msg.author_id];
      const log = s.rooms[msg.room_id];
      // Not loaded, or showing an older slice: the message is fetched when the newest page loads.
      if (!log || (m.type === 'message_new' && log.moreAfter)) return { ...s, typing };
      const messages = upsert(log.messages, msg, m.type === 'message_new');
      return { ...s, typing, rooms: messages === log.messages ? s.rooms : { ...s.rooms, [msg.room_id]: { ...log, messages } } };
    }
    case 'poll_updated': {
      // A vote from a server up to 3.0.1, with no stamp: the held copy with the new poll. Its updated_at stays.
      const old = s.rooms[m.room_id]?.messages.find((x) => x.id === m.message_id);
      return old ? applyChatMsg(s, { type: 'message_updated', message: { ...old, poll: m.poll } }) : s;
    }
    case 'typing': {
      const now = Date.now();
      const last = s.typingAt?.[m.room_id]?.[m.user_id] ?? -Infinity;
      const until = now + (now - last < 1000 ? TYPING_QUIET_MS : TYPING_MS);
      return {
        ...s,
        typing: { ...s.typing, [m.room_id]: { ...s.typing[m.room_id], [m.user_id]: until } },
        typingAt: { ...s.typingAt, [m.room_id]: { ...s.typingAt?.[m.room_id], [m.user_id]: now } },
      };
    }
    default:
      return s; // `read` is unread state, kept in state.ts
  }
}

/** User ids typing in a room right now. */
export const typers = (s: ChatState, roomId: number, now = Date.now()) =>
  Object.entries(s.typing[roomId] ?? {}).filter(([, until]) => until > now).map(([id]) => id);

/** Messages kept per room while it is read at the bottom; older ones are dropped and fetched again on scroll up. */
export const CAP = 500;

/** `log` with only its newest CAP messages. Waits for a page more than CAP, so not every new message trims. */
export function cap(log: RoomLog, max = CAP): RoomLog {
  if (log.messages.length <= max + PAGE) return log;
  return { ...log, messages: log.messages.slice(-max), moreBefore: true };
}

export const chat = $state({
  state: { rooms: {}, typing: {} } as ChatState,
  /** The room shown, refetched after a reconnect. */
  active: null as number | null,
  /** Unsent text by room id, in memory only. */
  drafts: {} as Record<number, string>,
  /** A message the timeline scrolls to and flashes once it is loaded (a search hit, a reply quote, a link). */
  jump: null as number | null,
  /** Chat is out of sight (the TV's theater mode): what arrives stays unread. */
  tucked: false,
  /** The same for a screen share: the chat beside it is a drawer, and it is shut (CallStage.svelte). */
  drawerShut: false,
  /** Raised by Esc: the timeline goes to the newest message. */
  latest: 0,
  /** A message to open for editing (Up in an empty composer); the row takes it and clears it. */
  edit: null as number | null,
  /** Raised when that edit ends: focus goes back to the composer. */
  refocus: 0,
});

/** Your newest loaded message in a room that is not deleted, for Up in an empty composer. */
export function lastOwn(roomId: number, myId: string): Message | null {
  const list = chat.state.rooms[roomId]?.messages ?? [];
  for (let i = list.length - 1; i >= 0; i--) if (list[i].author_id === myId && !list[i].deleted && !list[i].poll) return list[i]; // a poll is not edited
  return null;
}

/**
 * Caps the rooms not shown, and the shown one when it is read at the bottom. A room scrolled up keeps what it has
 * until the reader comes back down.
 */
export function trimRooms(shown: number | null, atBottom: boolean): void {
  let rooms: Record<number, RoomLog> | null = null;
  for (const [k, log] of Object.entries(chat.state.rooms)) {
    if (Number(k) === shown && !atBottom) continue;
    const c = cap(log);
    if (c !== log) (rooms ??= { ...chat.state.rooms })[Number(k)] = c;
  }
  if (rooms) chat.state = { ...chat.state, rooms };
}

const setLog = (roomId: number, log: RoomLog) => (chat.state = { ...chat.state, rooms: { ...chat.state.rooms, [roomId]: log } });

// One per connection: resync() ends it, and with it every history request still in flight.
let generation = new AbortController();

/** A page of history, or null when a reconnect came first: that page may miss events, so nothing is made of it. */
async function history(roomId: number, q = ''): Promise<MessagePage | null> {
  const { signal } = generation;
  const page = await api<MessagePage>('GET', `/api/rooms/${roomId}/messages?limit=${PAGE}${q}`, undefined, signal).catch((e) => {
    if (!signal.aborted) throw e;
  });
  return signal.aborted ? null : page!;
}

// The newest-page load in flight per room, so an open during a prefetch waits for it instead of showing the empty placeholder.
const inflight = new Map<number, Promise<void>>();

/** Loads the newest page of a room, merged into what is held. */
export function loadLatest(roomId: number): Promise<void> {
  const p = fetchLatest(roomId).finally(() => inflight.get(roomId) === p && inflight.delete(roomId));
  inflight.set(roomId, p);
  return p;
}

async function fetchLatest(roomId: number): Promise<void> {
  // An empty log first, so a message pushed while the page is in flight is held and then merged.
  const placeholder = !chat.state.rooms[roomId];
  if (placeholder) setLog(roomId, { messages: [], moreBefore: false, moreAfter: false, unloaded: true });
  let page: MessagePage | null;
  try {
    page = await history(roomId);
  } catch (e) {
    if (placeholder) {
      const { [roomId]: _, ...rooms } = chat.state.rooms; // not loaded: the next open tries again
      chat.state = { ...chat.state, rooms };
    }
    throw e;
  }
  if (page) setLog(roomId, mergeLatest(chat.state.rooms[roomId], page));
  // Cut off by a reconnect. Who waits for the shown room waits for its reload; any other room was dropped.
  else if (chat.active === roomId) return inflight.get(roomId);
}

/** After a reconnect events may have been missed: drop other rooms and refetch the shown one. */
export function resync(): Promise<void> {
  generation.abort();
  generation = new AbortController();
  inflight.clear();
  const keep = chat.active;
  const kept = keep === null ? undefined : chat.state.rooms[keep];
  // A placeholder is not kept: the reload makes its own, and removes it again if it fails.
  chat.state = { rooms: kept && !kept.unloaded ? { [keep!]: kept } : {}, typing: {} };
  return keep === null ? Promise.resolve() : loadLatest(keep).catch(() => {});
}

/** Puts the page before the loaded slice in front of it. False when it added nothing. */
export async function loadOlder(roomId: number): Promise<boolean> {
  const log = chat.state.rooms[roomId];
  if (!log?.moreBefore || !log.messages.length) return false;
  const before = log.messages[0].id;
  const page = await history(roomId, `&before=${before}`);
  if (!page) await inflight.get(roomId)?.catch(() => {}); // cut off by a reconnect: let its reload land first
  const now = chat.state.rooms[roomId];
  // The slice this page belongs to is gone (a gap after a reconnect, or a jump): put in front of another, it leaves a hole.
  if (now?.messages[0]?.id !== before) return false;
  if (!page) return loadOlder(roomId);
  setLog(roomId, { ...now, messages: [...page.messages.filter((m) => m.id < before), ...now.messages], moreBefore: page.more_before });
  return true;
}

export async function loadNewer(roomId: number): Promise<void> {
  const log = chat.state.rooms[roomId];
  if (!log?.moreAfter) return;
  const after = log.messages.at(-1)?.id;
  const page = await history(roomId, `&after=${after ?? 0}`);
  if (!page) return; // cut off by a reconnect, whose reload shows the newest page
  const now = chat.state.rooms[roomId];
  if (!now || now.messages.at(-1)?.id !== after) return; // the slice was replaced meanwhile, as in loadOlder
  let messages = now.messages;
  for (const m of page.messages) messages = upsert(messages, m);
  setLog(roomId, { ...now, messages, moreAfter: page.more_after });
}

/** Shows a room: its newest page, unless it is cached or `jumping` (a jump just loaded a slice of it). */
export function openRoom(roomId: number, jumping = false): Promise<void> {
  chat.active = roomId;
  const log = chat.state.rooms[roomId];
  // Back in a room left on an older slice after a jump: show the newest page again, so live messages and mark-read work.
  return inflight.get(roomId) ?? (!log || (log.moreAfter && !jumping) ? loadLatest(roomId) : Promise.resolve());
}

/** Warms a room's newest page before it is opened (hover or focus on its row). Silent; skipped when held or on save-data. */
export function prefetchRoom(roomId: number): void {
  const saveData = (navigator as Navigator & { connection?: { saveData?: boolean } }).connection?.saveData;
  if (!chat.state.rooms[roomId] && !saveData) loadLatest(roomId).catch(() => {});
}

/** Shows the history around one message (a search hit). */
export async function jumpTo(roomId: number, id: number): Promise<void> {
  await inflight.get(roomId)?.catch(() => {}); // a prefetch landing after the jump would replace its slice
  const page = await history(roomId, `&around=${id}`);
  if (!page) return jumpTo(roomId, id); // cut off by a reconnect: the reader still wants to go there
  setLog(roomId, { messages: page.messages, moreBefore: page.more_before, moreAfter: page.more_after });
}

function apply(m: Message): void {
  chat.state = applyChatMsg(chat.state, { type: 'message_updated', message: m });
}

export async function send(roomId: number, body: string, replyTo: number | null = null, attachments: string[] = []): Promise<void> {
  const m = await api<Message>('POST', `/api/rooms/${roomId}/messages`, { body, reply_to: replyTo, attachments });
  chat.state = applyChatMsg(chat.state, { type: 'message_new', message: m });
}
export const edit = async (id: number, body: string) => apply(await api<Message>('PATCH', `/api/messages/${id}`, { body }));
export const remove = (id: number) => api<void>('DELETE', `/api/messages/${id}`); // the message_updated event shows it
export const react = async (id: number, emoji: string, on: boolean) =>
  apply(await api<Message>('PUT', `/api/messages/${id}/reaction`, { emoji, on }));
export const pin = async (id: number, on: boolean) => apply(await api<Message>('PUT', `/api/messages/${id}/pin`, { on }));
/** A room's pinned messages, newest pin first. */
export const pins = (roomId: number) => api<Message[]>('GET', `/api/rooms/${roomId}/pins`);
export const markRead = (roomId: number, lastReadId: number) =>
  api<void>('PUT', `/api/rooms/${roomId}/read`, { last_read_id: lastReadId });

/**
 * Uploads one file as a raw body. XHR, because fetch has no upload progress. Rejects with ApiFailure, a TypeError when
 * the network fails, or a DOMException named AbortError when `signal` aborts (the server deletes the partial file).
 */
export function upload(roomId: number, file: File, onProgress?: (done: number) => void, signal?: AbortSignal): Promise<Attachment> {
  if (signal?.aborted) return Promise.reject(new DOMException('Upload cancelled', 'AbortError'));
  if (file.size > uploadCap.max) return Promise.reject(new ApiFailure(413, 'too_large'));
  return new Promise((resolve, reject) => {
    const x = new XMLHttpRequest();
    const stop = () => x.abort();
    signal?.addEventListener('abort', stop, { once: true });
    const done = () => signal?.removeEventListener('abort', stop);
    x.open('POST', `/api/rooms/${roomId}/uploads?name=${encodeURIComponent(file.name || 'file')}`);
    x.setRequestHeader(PROTOCOL_HEADER, `${PROTOCOL}`);
    x.upload.onprogress = (e) => e.lengthComputable && onProgress?.(e.loaded / e.total);
    x.onload = () => {
      done();
      let body: unknown;
      try {
        body = JSON.parse(x.responseText);
      } catch {
        body = null;
      }
      if (x.status >= 200 && x.status < 300 && body) resolve((body as UploadDone).attachment);
      else {
        const code = (body as { code?: unknown } | null)?.code;
        reject(new ApiFailure(x.status, typeof code === 'string' ? (code as ApiErrorCode) : 'internal'));
      }
    };
    x.onerror = () => {
      done();
      reject(new TypeError('network'));
    };
    x.onabort = () => {
      done();
      reject(new DOMException('Upload cancelled', 'AbortError'));
    };
    x.send(file);
  });
}

export function search(q: SearchQuery, signal?: AbortSignal): Promise<SearchPage> {
  const p = new URLSearchParams();
  for (const [k, v] of Object.entries(q)) if (v !== null && v !== '') p.set(k, String(v));
  return api<SearchPage>('GET', `/api/search?${p}`, undefined, signal);
}
