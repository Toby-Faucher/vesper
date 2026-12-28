<script lang="ts">
  import * as I from '../lib/ui/icons';
  import type { TvClock } from '../lib/gen/TvClock';
  import type { TvItem } from '../lib/gen/TvItem';
  import { countIn, parseTime, position, timeText } from '../lib/tv/clock';
  import { sendTv } from '../lib/tv/state.svelte';
  import Button from '../lib/ui/c/Button.svelte';
  import Icon from '../lib/ui/c/Icon.svelte';
  import TextInput from '../lib/ui/c/TextInput.svelte';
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

  const set = (playing: boolean, ms: number) => sendTv({ type: 'tv_set', playing, position_ms: Math.max(0, Math.round(ms)) });
  let jump = $state('');
  function go(e: SubmitEvent) {
    e.preventDefault();
    const ms = parseTime(jump);
    if (ms === null) return;
    set(false, ms);
    jump = '';
  }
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
{#if mine}
  <div class="flex shrink-0 flex-wrap items-center gap-2">
    {#if clock.playing}<Button onclick={() => set(false, position(clock, performance.now() - at))}>Pause for everyone</Button>
    {:else}<Button variant="primary" onclick={() => set(true, pos)}>Start 3, 2, 1</Button>{/if}
    <form class="flex items-center gap-1" onsubmit={go}>
      <div class="w-24"><TextInput aria-label="Time to go to" placeholder="12:30" bind:value={jump} /></div>
      <Button type="submit" disabled={parseTime(jump) === null}>Go to time</Button>
    </form>
  </div>
{/if}

<style>
  .screen { aspect-ratio: 16 / 9; max-height: 55vh; background: var(--bg-raised); }
  .num { font-size: 72px; line-height: 80px; font-weight: 600; }
</style>
