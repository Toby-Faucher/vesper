<script lang="ts">
  import * as I from '../lib/ui/icons';
  import type { TvClock } from '../lib/gen/TvClock';
  import type { TvItem } from '../lib/gen/TvItem';
  import { tv } from '../lib/tv/state.svelte';
  import { errorText, Follower, hear, PLAYER, playerUrl, type Hint } from '../lib/tv/youtube';
  import Button from '../lib/ui/c/Button.svelte';
  import Icon from '../lib/ui/c/Icon.svelte';
  import TvRemote from './TvRemote.svelte';
  import YouTubeTerms from './YouTubeTerms.svelte';
  // YouTube's own player, one for each viewer, kept in step with the call's clock (ADR 0022). It loads only after this person
  // says so, once for each TV. Their rules: at least 200 x 200, nothing on top of it, and no start while it is out of sight.
  let { item, clock, at, mine }: { item: TvItem; clock: TvClock; at: number; mine: boolean } = $props();

  let frame = $state<HTMLIFrameElement>();
  let hint = $state<Hint>('');
  let error = $state('');
  const f = new Follower();
  // The page's own policy is `no-referrer`; YouTube wants to know the site, so this one frame sends our origin and no path.
  const src = $derived(playerUrl(item.target, location.origin));

  $effect(() => {
    const el = frame;
    if (!el) return;
    let heard = false;
    let seen = false;
    const post = (m: object) => el.contentWindow?.postMessage(JSON.stringify({ id: 1, channel: 'widget', ...m }), PLAYER);
    const tell = (func: string, ...args: unknown[]) => post({ event: 'command', func, args });
    const onmessage = (e: MessageEvent) => {
      if (e.origin !== PLAYER || e.source !== el.contentWindow) return;
      const m = hear(e.data);
      if (!m) return;
      if (!heard) tell('addEventListener', 'onError');
      heard = true;
      if ('error' in m) error = errorText(m.error);
      else f.report(m.info, performance.now());
    };
    const eye = new IntersectionObserver((es) => (seen = es[es.length - 1].intersectionRatio > 0.5), { threshold: [0, 0.5, 0.51, 1] });
    eye.observe(el);
    addEventListener('message', onmessage);
    const t = setInterval(() => {
      if (!heard) return post({ event: 'listening' }); // until the player is up and answers
      const now = performance.now();
      const next = f.step(clock, now - at, seen && document.visibilityState === 'visible', now);
      hint = next.hint;
      for (const [func, seconds] of next.commands) if (seconds === undefined) tell(func); else tell(func, seconds, true);
    }, 250);
    return () => {
      clearInterval(t);
      eye.disconnect();
      removeEventListener('message', onmessage);
    };
  });

  const HINT: Record<Hint, string> = {
    '': '',
    own: 'You paused it for yourself.',
    hidden: 'It starts when more than half of the player is in view.',
    stuck: 'Your browser did not let it start. Press play in the player.',
  };
</script>

{#if tv.watching}
  <!-- Nothing goes on top of the player, not even a message. -->
  <iframe class="player shrink-0 rounded-md" bind:this={frame} {src} title="YouTube: {item.title}" referrerpolicy="strict-origin-when-cross-origin" allow="autoplay; fullscreen; picture-in-picture"></iframe>
  {#if error || HINT[hint]}
    <p class="flex shrink-0 flex-wrap items-center gap-2 text-sm text-fg-2" role="status">{error || HINT[hint]}
      {#if !error && hint === 'own'}<Button size="sm" onclick={() => f.rejoin()}>Go on with the call</Button>{/if}
    </p>
  {/if}
{:else}
  <div class="player flex shrink-0 flex-col items-center justify-center gap-3 rounded-md border border-subtle p-4 text-center">
    <p class="max-w-full truncate text-base font-semibold text-fg">{item.title}</p>
    <p class="max-w-lg text-sm text-fg-2">YouTube's own player loads here, so YouTube sees your IP address and what you watch. Whoever has the remote starts, pauses and skips it for everyone.</p>
    <Button variant="primary" onclick={() => (tv.watching = true)}>Watch with the call</Button>
    <YouTubeTerms />
  </div>
{/if}
{#if mine}<TvRemote {clock} {at} play="Play for everyone" keep />{/if}
{#if tv.watching}
  <div class="flex shrink-0 flex-wrap items-center gap-x-4 gap-y-1 text-xs text-fg-3">
    <a class="flex items-center gap-1 underline underline-offset-2" href="https://www.youtube.com/watch?v={item.target}" target="_blank" rel="noopener noreferrer"><Icon d={I.externalLink} />Open on YouTube</a>
    <YouTubeTerms />
  </div>
{/if}

<style>
  .player { width: 100%; aspect-ratio: 16 / 9; min-height: 200px; max-height: 60vh; background: var(--bg-raised); }
  :global(.theater) .player { max-height: 75vh; }
</style>
