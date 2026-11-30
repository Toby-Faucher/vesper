// The app's prefetch of unread rooms (prefetch.ts): wired to the session, the open room and the call. A lazy chunk, so the
// first load carries only the shell's one-line import. Started once per sign-in; the returned function stops it.
import { untrack } from 'svelte';
import { chat, loadLatest } from './chat.svelte';
import { browserIdle, browserLater, connection, connectionOk, prefetcher, warmImage } from './prefetch';
import { session } from './session.svelte';
import { roomOrder } from './ui/keys';
import { voice } from './voice.svelte';

export function startAhead(active: () => number | null): () => void {
  const p = prefetcher({
    load: loadLatest,
    held: (id) => chat.state.rooms[id]?.messages,
    warm: warmImage,
    idle: browserIdle,
    later: browserLater,
    allowed: () => session.online && !voice.joined && document.visibilityState === 'visible' && connectionOk(connection()),
  });
  return $effect.root(() => {
    $effect(() => {
      if (session.online) untrack(() => p.reset()); // a reconnect dropped the held rooms
    });
    $effect(() => {
      const input = { order: roomOrder(session.state), unread: session.state.unread, active: active() };
      if (session.online) p.update(input);
      return () => p.stop();
    });
  });
}
