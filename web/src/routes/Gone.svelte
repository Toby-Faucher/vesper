<script lang="ts">
  import { voice } from '../lib/voice.svelte';
  import { href } from '../lib/route';
  import { navigate, session } from '../lib/session.svelte';
  import { UI_MESSAGES } from '../lib/ui/messages-first';
  import Button from '../lib/ui/c/Button.svelte';
  // A missing room or page (3.0 motion, idea 15): an empty doorway with a crossed-out sign that swings toward the
  // pointer. Lazy: Shell loads it only for a bad link. Still while you are in a call; at once under reduced motion.
  // `room`: a room link that leads nowhere (removed, or not yours); else a page that does not exist.
  let { room = false }: { room?: boolean } = $props();
  const first = $derived(room ? [...session.state.rooms].sort((a, b) => a.position - b.position)[0] : undefined); // as the sidebar lists them
  let art = $state<SVGSVGElement>();
  let tilt = $state(-8);
  function onpointermove(e: PointerEvent) {
    if (!art || voice.joined) return;
    const r = art.getBoundingClientRect();
    if (e.clientY < r.top - 200 || e.clientY > r.bottom + 200) return;
    tilt = -Math.max(-14, Math.min(14, (e.clientX - (r.left + r.width / 2)) / 20));
  }
</script>

<svelte:window {onpointermove} />
<div class="flex flex-wrap items-center justify-center gap-6 px-6 py-12">
  <svg bind:this={art} class="art" width="150" height="190" viewBox="0 0 150 190" aria-hidden="true">
    <path d="M28 186V30a6 6 0 0 1 6-6h82a6 6 0 0 1 6 6v156" fill="none" stroke="var(--line-strong)" stroke-width="4" stroke-linejoin="round" />
    <path d="M38 186V36h74v150" fill="var(--bg-canvas)" />
    <path d="M8 186h134" stroke="var(--line)" stroke-width="3" stroke-linecap="round" />
    <ellipse cx="75" cy="182" rx="40" ry="5" fill="var(--face-halo)" />
    <circle cx="75" cy="60" r="3" fill="var(--fg-3)" />
    <g class="sign" style:transform="rotate({tilt}deg)">
      <path d="M75 60 52 88M75 60 98 88" stroke="var(--fg-3)" stroke-width="1.5" fill="none" />
      <rect x="38" y="86" width="74" height="30" rx="5" fill="var(--accent)" />
      <text x="75" y="106" text-anchor="middle" font-size="14" font-weight="700" fill="var(--on-accent)" font-family="var(--font-sans)">{room ? 'room' : '404'}</text>
      <path d="M46 92l58 18" stroke="var(--on-accent)" stroke-width="2.5" stroke-linecap="round" opacity="0.7" />
    </g>
    <g fill="var(--fg-3)" opacity="0.6"><circle cx="58" cy="160" r="1.6" /><circle cx="92" cy="150" r="1.2" /><circle cx="70" cy="140" r="1" /></g>
  </svg>
  <div class="flex max-w-64 flex-col items-start gap-2">
    <p class="text-base font-medium text-fg">{room ? UI_MESSAGES.roomMissing : UI_MESSAGES.pageMissing}</p>
    {#if room}<p class="text-sm text-fg-3">{UI_MESSAGES.roomMissingBody}</p>{/if}
    {#if !room}<div class="mt-1"><Button onclick={() => navigate('/')}>{UI_MESSAGES.goHome}</Button></div>
    {:else if first}<div class="mt-1"><Button onclick={() => navigate(href({ name: 'room', id: first.id }))}>{UI_MESSAGES.openFirstRoom(first.name)}</Button></div>{/if}
  </div>
</div>

<style>
  .art { flex-shrink: 0; overflow: visible; }
  .sign { transform-origin: 75px 60px; transition: transform var(--dur-swing) var(--ease-swing); }
</style>
