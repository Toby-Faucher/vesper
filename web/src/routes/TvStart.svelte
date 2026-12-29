<script lang="ts">
  import type { Tv } from '../lib/gen/Tv';
  import { forgetRecent, loadRecent, sendText, tv as store } from '../lib/tv/state.svelte';
  import Button from '../lib/ui/c/Button.svelte';
  // What the TV shows while nothing is on: what to do next, what you typed here before (this browser only) and the videos on
  // the TV. The field itself is above it, the same one as always.
  let { tv, mine, me, oncountdown }: { tv: Tv; mine: boolean; me: string; oncountdown: () => void } = $props();

  // Something this TV can open: without its browser only YouTube links, so no other address is offered then.
  const usable = $derived(store.recent.filter((t) => tv.browser || /youtu\.?be/i.test(t)));
  const open = (text: string) => sendText(text, false);
  const bar = $derived(tv.browser || tv.youtube);
  $effect(() => loadRecent(me));
</script>

{#snippet list(label: string, items: string[])}
  <div class="flex max-w-full flex-col items-center gap-1.5">
    <p class="text-xs text-fg-3">{label}</p>
    <ul class="flex max-w-full flex-wrap justify-center gap-1.5" aria-label={label}>
      {#each items as t (t)}
        <li class="flex max-w-full min-w-0"><Button size="sm" title={t} onclick={() => open(t)}><span class="max-w-56 truncate">{t.replace(/^https?:\/\//, '')}</span></Button></li>
      {/each}
    </ul>
  </div>
{/snippet}

<div class="start flex shrink-0 flex-col items-center justify-center gap-4 rounded-md border border-subtle px-4 py-5 text-center">
  <div class="flex flex-col gap-1">
    <p class="text-base font-semibold text-fg">Nothing is on.</p>
    <p class="text-xs text-fg-3">
      {#if !bar}Suggest something below. It opens when more than half of the call votes for it.
      {:else if mine}Type where to go in the field above. What the others suggest opens when more than half of the call votes for it.
      {:else}Suggest something in the field above. It opens when more than half of the call votes for it.{/if}
    </p>
  </div>
  {#if usable.length}
    <div class="flex max-w-full flex-col items-center gap-1">
      {@render list(mine ? 'Go there again' : 'Suggest again', usable)}
      <Button variant="ghost" size="sm" onclick={() => forgetRecent(me)}>Forget these</Button>
    </div>
  {/if}
  {#if tv.browser && tv.files.length}{@render list(mine ? 'Videos on the TV' : 'Suggest a video on the TV', tv.files.slice(0, 8))}{/if}
  {#if bar}
    <div class="flex flex-col items-center gap-1">
      <Button size="sm" onclick={oncountdown}>Suggest a countdown</Button>
      <p class="text-xs text-fg-3">For a service the TV cannot play: everyone watches on their own account.</p>
    </div>
  {/if}
</div>

<style>
  .start { min-height: 14rem; background: var(--bg-raised); }
</style>
