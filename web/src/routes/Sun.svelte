<script lang="ts">
  import { untrack } from 'svelte';
  import { voice } from '../lib/voice.svelte';
  import { sun, type Sun } from '../lib/ui/sunrise';
  import { reduced } from '../lib/ui/motion';
  // The main pane's foot while a call connects (sunrise.ts, the --sun-* tokens). Shell mounts it from the call chunk once
  // a join starts; between calls it draws nothing. Under the pane's content (main is isolated), over its colour.
  let phase = $state<Sun>(null);
  $effect(() => {
    const next = sun(untrack(() => phase), { connecting: voice.joining || voice.reconnecting, joined: voice.joined, reduced: reduced() });
    if (next !== untrack(() => phase)) phase = next;
  });
</script>

{#if phase}<div class="sun" data-sun={phase} aria-hidden="true" onanimationend={(e) => e.animationName.endsWith('sunrise') && (phase = null)}></div>{/if}

<style>
  .sun { position: absolute; inset: auto 0 0; z-index: -1; height: var(--glow-h); pointer-events: none; }
  /* Under reduced motion: a still band while connecting (no animation at all) and no rise (sunrise.ts skips it). */
  .sun[data-sun='breathe'] { background: var(--sun-band); opacity: 0.6; animation: breathe var(--dur-breathe) ease-in-out infinite alternate; }
  .sun[data-sun='rise'] { height: 100%; background: var(--sun-rise); opacity: 0; animation: sunrise var(--dur-sunrise) var(--ease-out) 1 both; }
  @media (prefers-reduced-motion: reduce) { .sun { animation: none; } }
  @keyframes breathe { from { opacity: 0.45; } to { opacity: 1; } }
  @keyframes sunrise { 0% { opacity: 0.5; transform: translateY(30%); } 50% { opacity: 1; transform: none; } 100% { opacity: 0; transform: none; } }
</style>
