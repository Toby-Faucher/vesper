<script lang="ts">
  import * as I from '../lib/ui/icons';
  import type { TvClock } from '../lib/gen/TvClock';
  import type { TvItem } from '../lib/gen/TvItem';
  import { countIn, position, timeText } from '../lib/tv/clock';
  import Icon from '../lib/ui/c/Icon.svelte';
  import TvRemote from './TvRemote.svelte';
  // "3, 2, 1, play" (ADR 0022) for what each person watches on their own account: a shared clock and a link, no video.
  let { item, clock, at, mine, holder }: { item: TvItem; clock: TvClock; at: number; mine: boolean; holder: string } = $props();

  let now = $state(performance.now());
  $effect(() => {
    void at; // a new clock: count from it at once
    now = performance.now();
    if (!clock.playing) return;
    const t = setInterval(() => (now = performance.now()), 100);
    return () => clearInterval(t);
  });
  const since = $derived(Math.max(0, now - at));
  const left = $derived(countIn(clock, since));
  const pos = $derived(position(clock, since));
  const justStarted = $derived(clock.playing && !left && since < clock.count_in_ms + 1500);
</script>

<div class="screen flex shrink-0 flex-col items-center justify-center gap-2 rounded-md border border-subtle px-4 text-center">
  <p class="max-w-full truncate text-base font-semibold text-fg">{item.title}</p>
  <!-- Seconds are not read out one by one: only the words below are live. -->
  <p class="num tabular-nums text-fg" aria-hidden="true">{left || (justStarted ? 'Play' : timeText(pos))}</p>
  <p class="text-sm text-fg-2" role="status">
    {#if left}Get ready to press play{:else if clock.playing}Playing. Your own player should show this time.
    {:else}Open it, go to {timeText(pos)} and pause. {mine ? 'Start when everyone is ready.' : holder ? `${holder} starts the countdown.` : 'Take the remote to start the countdown.'}{/if}
  </p>
  {#if item.target}<a class="flex items-center gap-1.5 text-sm text-accent-fg underline underline-offset-2" href={item.target} target="_blank" rel="noopener noreferrer"><Icon d={I.externalLink} />Open it in a new tab</a>{/if}
</div>
{#if mine}<TvRemote {clock} {at} play="Start 3, 2, 1" />{/if}

<style>
  .screen { aspect-ratio: 16 / 9; max-height: 55vh; background: var(--bg-raised); }
  .num { font-size: 72px; line-height: 80px; font-weight: 600; }
</style>
