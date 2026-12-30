<script lang="ts">
  import type { TvClock } from '../lib/gen/TvClock';
  import { parseTime, position } from '../lib/tv/clock';
  import { sendTv } from '../lib/tv/state.svelte';
  import Button from '../lib/ui/c/Button.svelte';
  import TextInput from '../lib/ui/c/TextInput.svelte';
  // The holder's controls of the clock (ADR 0022). `play` names the button that starts it; `keep`: a skip goes on playing.
  let { clock, at, play, keep = false }: { clock: TvClock; at: number; play: string; keep?: boolean } = $props();

  const pos = () => position(clock, performance.now() - at);
  const set = (playing: boolean, ms: number) => sendTv({ type: 'tv_set', playing, position_ms: Math.max(0, Math.round(ms)) });
  const skip = (ms: number) => set(keep && clock.playing, ms);
  let jump = $state('');
  function go(e: SubmitEvent) {
    e.preventDefault();
    const ms = parseTime(jump);
    if (ms === null) return;
    skip(ms);
    jump = '';
  }
</script>

<div class="flex shrink-0 flex-wrap items-center gap-2">
  {#if clock.playing}<Button onclick={() => set(false, pos())}>Pause for everyone</Button>
  {:else}<Button variant="primary" onclick={() => set(true, pos())}>{play}</Button>{/if}
  {#if keep}
    <Button onclick={() => skip(pos() - 10_000)}>Back 10 s</Button>
    <Button onclick={() => skip(pos() + 10_000)}>Skip 10 s</Button>
  {/if}
  <form class="flex items-center gap-1" onsubmit={go}>
    <div class="w-24"><TextInput aria-label="Time to go to" placeholder="12:30" bind:value={jump} /></div>
    <Button type="submit" disabled={parseTime(jump) === null}>Go to time</Button>
  </form>
</div>
