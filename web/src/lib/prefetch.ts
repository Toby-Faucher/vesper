// Loads rooms with unread messages before they are opened, so a room switch shows them at once: the newest page of
// each and the newest pictures in it. Bounded on purpose: at most PREFETCH_ROOMS rooms, one at a time, only when the
// browser is idle, the tab is visible and the app is online. Never in a call (its audio and share come first) and never
// on a connection that asks to save data or costs money. A room already held (it then stays current from the socket),
// or one whose load failed since the last connect, is skipped. The hover prefetch in chat.svelte.ts stays; this one is for rooms nobody pointed at yet.
import type { Message } from './gen/Message';
import type { Unread } from './gen/Unread';

/** Rooms loaded ahead, the ones with the most mentions first, then in sidebar order. */
export const PREFETCH_ROOMS = 3;
/** Pictures warmed per room: the newest ones, about one screen. */
export const PREFETCH_IMAGES = 6;
/** Only pictures in this many newest messages: one screen of a room. */
const SCREEN = 12;
/** Waits this long after the last change (a hello, a new message) before it starts. */
export const PREFETCH_DELAY_MS = 2000;

/** Up to `max` rooms with unread messages to load: not the open one, not one held or tried. */
export function pickRooms(order: number[], unread: Record<number, Unread>, skip: (id: number) => boolean, max = PREFETCH_ROOMS): number[] {
  return order
    .map((id, i) => ({ id, i, u: unread[id] }))
    .filter((r) => (r.u?.unread ?? 0) > 0 && !skip(r.id))
    .sort((a, b) => b.u!.mentions - a.u!.mentions || a.i - b.i)
    .slice(0, max)
    .map((r) => r.id);
}

type Connection = { saveData?: boolean; type?: string; effectiveType?: string };

/** False on a connection that asks to save data, is metered (cellular) or slow (2G). Unknown is fine. */
export function connectionOk(c: Connection | undefined): boolean {
  if (!c) return true;
  return !c.saveData && c.type !== 'cellular' && c.effectiveType !== '2g' && c.effectiveType !== 'slow-2g';
}

/** The upload ids of the newest pictures in the newest messages of `messages` (oldest first), newest first. */
export function imagesToWarm(messages: Message[], max = PREFETCH_IMAGES): string[] {
  const out: string[] = [];
  for (const m of messages.slice(-SCREEN).reverse()) {
    if (m.deleted) continue;
    for (const a of m.attachments) if (a.kind === 'image' && out.length < max) out.push(a.id);
  }
  return out;
}

export type PrefetchDeps = {
  /** Loads a room's newest page (chat.svelte.ts `loadLatest`). */
  load: (roomId: number) => Promise<void>;
  /** The messages held for a room after its load. */
  held: (roomId: number) => Message[] | undefined;
  /** Fetches one picture into the browser's cache. */
  warm: (id: string) => Promise<void>;
  /** Whether it may run now: idle-worthy conditions read fresh each step (call, tab, connection, online). */
  allowed: () => boolean;
  /** Runs `f` when the browser is idle. */
  idle: (f: () => void) => () => void;
  /** Runs `f` after `ms`. */
  later: (f: () => void, ms: number) => () => void;
};

export type PrefetchInput = { order: number[]; unread: Record<number, Unread>; active: number | null };

/**
 * The scheduler. `update` on every change to the inputs: it waits PREFETCH_DELAY_MS of quiet, then loads up to
 * PREFETCH_ROOMS picked rooms, one per idle period, each with its pictures before the next. `reset` after a reconnect
 * (held rooms were dropped, and failed ones may be tried again). `stop` cancels what is waiting; a load in flight finishes.
 */
export function prefetcher(d: PrefetchDeps) {
  const tried = new Set<number>();
  let input: PrefetchInput | null = null;
  let cancel: (() => void) | null = null;
  let busy = false;
  let burst = 0; // rooms loaded since the last quiet period

  const next = () => (input ? pickRooms(input.order, input.unread, (id) => id === input!.active || tried.has(id) || !!d.held(id))[0] : undefined);

  function arm(ms: number) {
    cancel?.();
    const off1 = d.later(() => {
      const off2 = d.idle(step);
      cancel = off2;
    }, ms);
    cancel = off1;
  }

  async function step() {
    cancel = null;
    if (busy || !d.allowed()) return;
    const id = next();
    if (id === undefined || burst >= PREFETCH_ROOMS) return;
    tried.add(id);
    burst++;
    busy = true;
    try {
      await d.load(id);
      await Promise.all(imagesToWarm(d.held(id) ?? []).map((a) => d.warm(a).catch(() => {})));
    } catch {
      // a failed load is not tried again until the next reset
    } finally {
      busy = false;
    }
    if (next() !== undefined && burst < PREFETCH_ROOMS) arm(0);
  }

  return {
    update(i: PrefetchInput) {
      input = i;
      if (busy) return;
      burst = 0;
      arm(PREFETCH_DELAY_MS);
    },
    reset() {
      tried.clear();
    },
    stop() {
      cancel?.();
      cancel = null;
    },
    /** For tests: the rooms tried so far. */
    tried: () => [...tried],
  };
}

export type Prefetcher = ReturnType<typeof prefetcher>;

/** Browser glue: requestIdleCallback where there is one (Safari has none: a timeout stands in). */
export const browserIdle = (f: () => void): (() => void) => {
  if (typeof requestIdleCallback === 'function') {
    const h = requestIdleCallback(f, { timeout: 10_000 });
    return () => cancelIdleCallback(h);
  }
  const h = setTimeout(f, 200);
  return () => clearTimeout(h);
};

export const browserLater = (f: () => void, ms: number): (() => void) => {
  const h = setTimeout(f, ms);
  return () => clearTimeout(h);
};

/** Fetches a picture at low priority into the HTTP cache (uploads are served `immutable`), decoded off the main thread. */
export function warmImage(id: string): Promise<void> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.decoding = 'async';
    img.fetchPriority = 'low';
    img.onload = () => resolve();
    img.onerror = () => reject(new Error('image'));
    img.src = `/api/uploads/${id}`;
  });
}

/** The browser's connection, where it tells (Chromium). */
export const connection = () => (navigator as Navigator & { connection?: Connection }).connection;
