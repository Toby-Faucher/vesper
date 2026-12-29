<script lang="ts">
  import { untrack, type Snippet } from 'svelte';
  import type { TvNav } from '../lib/gen/TvNav';
  import { pointIn } from '../lib/share/geometry';
  import { maximize, volume2, volumeX } from '../lib/share/icons';
  import { shares } from '../lib/share/state.svelte';
  import { Input } from '../lib/tv/input';
  import { sendInput } from '../lib/tv/state.svelte';
  import { muteShare, setShareVolume, voice } from '../lib/voice.svelte';
  import { shareVolumeKey } from '../lib/volume';
  import IconButton from '../lib/ui/c/IconButton.svelte';
  import Range from '../lib/ui/c/Range.svelte';
  // The TV's browser (ADR 0023): its picture and sound are a screen share by the TV's own participant, `userId` (null until it
  // is in the call). For the person with the remote the picture is also a mouse and keyboard. `bar` is the panel's row under
  // the picture, which takes this screen's sound and full screen controls.
  let { userId, mine, bar }: { userId: string | null; mine: boolean; bar: Snippet<[Snippet, Snippet]> } = $props();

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
    // A browser's own keys, for the browser on the TV. Ctrl+T and Ctrl+W are not among them: this person's browser keeps those.
    const nav: TvNav | false = e.altKey ? e.key === 'ArrowLeft' ? 'back' : e.key === 'ArrowRight' && 'forward' : e.ctrlKey && e.key === 'r' && 'reload';
    const field = e.ctrlKey && e.key === 'l' && document.getElementById('tv-field');
    if (nav || field) {
      e.preventDefault();
      if (field) field.focus();
      else if (nav && down) sendInput({ type: 'nav', to: nav });
      return;
    }
    if (e.metaKey || (e.ctrlKey && 'tw'.includes(e.key)) || e.isComposing || !input.key(e.key, down)) return;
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

  const quiet = $derived(!!userId && shares.quiet.has(userId));
  const volume = $derived(userId ? (voice.volumes[shareVolumeKey(userId)] ?? 100) : 100);
  const full = () => (document.fullscreenElement ? document.exitFullscreen() : box?.requestFullscreen())?.catch(() => {});
</script>

<!-- The stage takes the height that is left, and the picture is as large as fits in it. -->
<div class="stage">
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
</div>
{#snippet sound()}
  {#if userId}
    {@const id = userId}
    <IconButton icon={quiet ? volumeX : volume2} label="Mute the TV for me" tip="up" pressed={quiet} onclick={() => muteShare(id, !quiet)} />
    <span class="mr-1 flex w-24 items-center"><Range min={0} max={100} value={quiet ? 0 : volume} aria-label="Volume of the TV" oninput={(e) => setShareVolume(id, +e.currentTarget.value)} /></span>
  {/if}
{/snippet}
{#snippet fullScreen()}<IconButton icon={maximize} label="Full screen" tip="up" onclick={full} />{/snippet}
{@render bar(sound, fullScreen)}
{#if mine && ready}
  <p class="-mt-1 shrink-0 text-xs text-fg-3">{focused ? 'Shift and Tab leaves the TV.' : 'Click the picture to use the TV.'} Everyone sees what you type: never sign in here.</p>
{/if}

<style>
  .stage { display: grid; flex: 0 1 auto; width: 100%; aspect-ratio: 16 / 9; min-height: 180px; place-items: center; container-type: size; }
  .screen { width: min(100cqw, 100cqh * 16 / 9); aspect-ratio: 16 / 9; background: var(--bg-raised); }
  .screen:fullscreen { width: 100%; height: 100%; aspect-ratio: auto; border: 0; border-radius: 0; background: var(--bg-app); }
  .hands { touch-action: none; }
  .hands:focus-visible { outline-offset: -2px; }
</style>
