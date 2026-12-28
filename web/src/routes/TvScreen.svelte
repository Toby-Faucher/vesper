<script lang="ts">
  import { untrack } from 'svelte';
  import type { TvNav } from '../lib/gen/TvNav';
  import { pointIn } from '../lib/share/geometry';
  import { maximize, volume2, volumeX } from '../lib/share/icons';
  import { shares } from '../lib/share/state.svelte';
  import { Input } from '../lib/tv/input';
  import { sendInput } from '../lib/tv/state.svelte';
  import { muteShare, setShareVolume, voice } from '../lib/voice.svelte';
  import { shareVolumeKey } from '../lib/volume';
  import Button from '../lib/ui/c/Button.svelte';
  import IconButton from '../lib/ui/c/IconButton.svelte';
  import Range from '../lib/ui/c/Range.svelte';
  // The TV's browser (ADR 0023): its picture and sound are a screen share by the TV's own participant, `userId` (null until it
  // is in the call). For the person with the remote the picture is also a mouse and keyboard.
  let { userId, mine }: { userId: string | null; mine: boolean } = $props();

  let video = $state<HTMLVideoElement>();
  let box = $state<HTMLElement>();
  let ready = $state(false);
  let focused = $state(false);
  const stream = $derived(userId ? shares.streams.get(userId) : undefined);
  $effect(() => {
    if (video) video.srcObject = stream ?? null;
    if (!stream) ready = false;
  });
  // On screen, so watched: the server sends the picture to those who watch only.
  $effect(() => {
    const id = userId;
    if (!id) return;
    untrack(() => (shares.shown = new Set(shares.shown).add(id)));
    return () => untrack(() => {
      const s = new Set(shares.shown);
      s.delete(id);
      shares.shown = s;
    });
  });

  const input = new Input(sendInput);
  // The remote went to someone else, or the page closed. The server also lets go of everything.
  $effect(() => {
    if (mine) return () => input.release();
  });
  const at = (e: MouseEvent) => (video ? pointIn(e.clientX, e.clientY, video.getBoundingClientRect(), video.videoWidth, video.videoHeight) : null);
  let last = { x: 0.5, y: 0.5 };
  function onmove(e: PointerEvent) {
    const p = at(e);
    if (p) input.move((last = p));
  }
  function onbutton(e: PointerEvent, down: boolean) {
    const p = at(e);
    if (p) last = p;
    if (down && !p) return;
    if (down) (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    input.button(last, e.button, down);
  }
  function onkey(e: KeyboardEvent, down: boolean) {
    if (e.key === 'Tab' && e.shiftKey) return input.release(); // the way out for the keyboard
    if (e.metaKey || e.isComposing || !input.key(e.key, down)) return;
    e.preventDefault();
    e.stopPropagation();
  }
  // Not a passive listener: the wheel must not also scroll the panel.
  function wheel(el: HTMLElement) {
    const on = (e: WheelEvent) => {
      e.preventDefault();
      input.scroll(e.deltaX, e.deltaY, e.deltaMode);
    };
    el.addEventListener('wheel', on, { passive: false });
    return () => el.removeEventListener('wheel', on);
  }

  const NAV: [TvNav, string][] = [['back', 'Back'], ['forward', 'Forward'], ['reload', 'Reload'], ['close_page', 'Close page']];
  const nav = (to: TvNav) => sendInput({ type: 'nav', to });
  const quiet = $derived(!!userId && shares.quiet.has(userId));
  const volume = $derived(userId ? (voice.volumes[shareVolumeKey(userId)] ?? 100) : 100);
  const full = () => (document.fullscreenElement ? document.exitFullscreen() : box?.requestFullscreen())?.catch(() => {});
</script>

<div class="screen relative shrink-0 overflow-hidden rounded-md border border-subtle" bind:this={box}>
  <video class="block h-full w-full object-contain" bind:this={video} onloadeddata={() => (ready = true)} autoplay muted playsinline></video>
  {#if !ready}<p class="absolute inset-0 flex items-center justify-center text-sm text-fg-2" role="status">The TV is starting its browser.</p>{/if}
  {#if mine && ready}
    <!-- A picture that takes the mouse and keyboard, as a remote desktop does. -->
    <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
    <div class="hands absolute inset-0" role="application" tabindex="0" aria-label="The TV's browser. Your mouse and keyboard work in it. Shift and Tab leaves it."
      {@attach wheel} onpointermove={onmove} onpointerdown={(e) => onbutton(e, true)} onpointerup={(e) => onbutton(e, false)} onpointercancel={() => input.release()}
      onkeydown={(e) => onkey(e, true)} onkeyup={(e) => onkey(e, false)} oncontextmenu={(e) => e.preventDefault()}
      onfocus={() => (focused = true)} onblur={() => { focused = false; input.release(); }}></div>
  {/if}
</div>
<div class="flex shrink-0 flex-wrap items-center gap-1 text-xs text-fg-3">
  {#if mine}{#each NAV as [to, label] (to)}<Button size="sm" disabled={!ready} onclick={() => nav(to)}>{label}</Button>{/each}{/if}
  <span class="ml-auto flex items-center gap-1">
    {#if userId}
      {@const id = userId}
      <IconButton icon={quiet ? volumeX : volume2} label="Mute the TV for me" tip pressed={quiet} onclick={() => muteShare(id, !quiet)} />
      <span class="flex w-24 items-center"><Range min={0} max={100} value={quiet ? 0 : volume} aria-label="Volume of the TV" oninput={(e) => setShareVolume(id, +e.currentTarget.value)} /></span>
    {/if}
    <IconButton icon={maximize} label="Full screen" tip onclick={full} />
  </span>
</div>
{#if mine && ready}
  <p class="shrink-0 text-xs text-fg-3">{focused ? 'Your keyboard types on the TV. Shift and Tab leaves it.' : 'Click the picture to use the TV with your mouse and keyboard.'} Everyone sees what you type, so never sign in to anything here.</p>
{/if}

<style>
  .screen { aspect-ratio: 16 / 9; max-height: 60vh; background: var(--bg-raised); }
  .screen:fullscreen { max-height: none; border: 0; border-radius: 0; background: var(--bg-app); }
  .hands { touch-action: none; }
  .hands:focus-visible { outline-offset: -2px; }
</style>
