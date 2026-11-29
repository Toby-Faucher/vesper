<script lang="ts">
  // The files of one message. An image whose size the server sent (v3.0) takes its exact box before it loads, so nothing
  // moves when it comes. One without takes the largest box (360 x 280), so a late image never pushes the list; once
  // loaded that box takes the image's own shape, and keepView holds the reader's place. A click opens the
  // viewer. Other files are a card with a Download link. Audio and video are the same card with the browser's player on
  // top, in a fixed box (a 16:9 frame or one control bar) so a late load never moves the list; a file the browser cannot
  // play (a codec it lacks) drops the player and leaves the card. A playable video's card also has a button that opens it in
  // the viewer. Every file comes from the same-origin route by id; the
  // name is text only (the alt, the label, the title, the download name) and never part of a URL.
  import { tick } from 'svelte';
  import type { Attachment } from '../lib/gen/Attachment';
  import * as I from '../lib/ui/icons';
  import { BOX, expandIcon, fileSize, fit, keepView, typeLabel } from '../lib/ui/attachments';
  import { UI_MESSAGES } from '../lib/ui/messages';
  import Icon from '../lib/ui/c/Icon.svelte';
  import IconButton from '../lib/ui/c/IconButton.svelte';

  let { list, onview }: { list: Attachment[]; onview: (id: string) => void } = $props();

  // Shown size by id, once the image loaded (or failed: a short box with a line of text).
  let shown = $state<Record<string, { w: number; h: number; failed?: boolean }>>({});

  // The box before the image loads: the server's size when it sent one.
  const known = (a: Attachment) => (a.width && a.height ? fit(a.width, a.height) : undefined);

  function settle(el: HTMLImageElement, a: Attachment, failed: boolean) {
    const id = a.id;
    if (shown[id]) return;
    const box = known(a);
    // Already in its exact box: only remember it (no keepView, nothing moves). A failure still shrinks it.
    if (box && !failed) return void (shown[id] = box);
    void keepView(el, async () => {
      shown[id] = failed ? { w: BOX.w, h: 48, failed } : fit(el.naturalWidth, el.naturalHeight);
      await tick();
    });
  }

  // Media the browser could not play, by id: shown as a plain file card.
  let unplayable = $state<Record<string, true>>({});
  function noPlay(el: Element, id: string) {
    void keepView(el, async () => {
      unplayable[id] = true;
      await tick();
    });
  }
</script>

{#each list as a (a.id)}
  {#if a.kind === 'image'}
    {@const loaded = shown[a.id]}
    {@const s = loaded ?? known(a)}
    <!-- focus() first: Safari does not focus a clicked button, and the viewer gives focus back to the focused element. -->
    <button type="button" class="img" class:failed={s?.failed} class:shown={loaded && !loaded.failed} aria-label="Open image {a.name}"
      style:width={s ? `${s.w}px` : null} style:aspect-ratio={s ? `${s.w} / ${s.h}` : null} onclick={(e) => { e.currentTarget.focus(); if (!s?.failed) onview(a.id); }}>
      <img src="/api/uploads/{a.id}" alt={a.name} draggable="false"
        onload={(e) => settle(e.currentTarget as HTMLImageElement, a, false)} onerror={(e) => settle(e.currentTarget as HTMLImageElement, a, true)}
        {@attach (el) => { if (el.complete && el.naturalWidth) settle(el, a, false); }} />
      {#if s?.failed}<span class="err">{UI_MESSAGES.imageFailed}</span>{/if}
    </button>
  {:else}
    {@const media = (a.kind === 'audio' || a.kind === 'video') && !unplayable[a.id] ? a.kind : null}
    <div class="card" class:media>
      {#if media === 'video'}
        <!-- svelte-ignore a11y_media_has_caption: user uploads come with no captions -->
        <video src="/api/uploads/{a.id}" controls preload="metadata" playsinline aria-label="Video {a.name}"
          onerror={(e) => noPlay(e.currentTarget, a.id)}></video>
      {:else if media === 'audio'}
        <audio src="/api/uploads/{a.id}" controls preload="metadata" aria-label="Audio {a.name}"
          onerror={(e) => noPlay(e.currentTarget, a.id)}></audio>
      {/if}
      <span class="ic"><Icon d={I.file} /></span>
      <div class="min-w-0 flex-1">
        <p class="truncate text-fg" title={a.name}>{a.name}</p>
        <p class="meta">{[typeLabel(a.mime, a.name), fileSize(a.size)].filter(Boolean).join(', ')}</p>
      </div>
      {#if media === 'video'}
        <IconButton icon={expandIcon} label="Open video {a.name}" onclick={(e) => { e.currentTarget.focus(); onview(a.id); }} />
      {/if}
      <a class="mini-act" href="/api/uploads/{a.id}" download={a.name} aria-label="Download {a.name}"><Icon d={I.download} size={16} />Download</a>
    </div>
  {/if}
{/each}

<style>
  .img, .card { width: min(360px, 100%); margin-top: 4px; border-radius: var(--radius); }
  .img {
    position: relative;
    display: block;
    max-width: 100%;
    aspect-ratio: 360 / 280;
    overflow: hidden;
    background: var(--bg-element);
    cursor: zoom-in;
  }
  /* Loaded: no fill behind it, so a transparent image blends in. */
  .img.shown { background: none; }
  .img img { display: block; width: 100%; height: 100%; object-fit: contain; }
  .img:focus-visible { outline-offset: 2px; }
  .img.failed { cursor: default; }
  .img.failed img { visibility: hidden; }
  .err { position: absolute; inset: 0; display: flex; align-items: center; padding: 0 12px; color: var(--fg-2); font-size: 12px; line-height: 16px; }
  .card {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 8px 8px 8px 12px;
    border: 1px solid var(--line-subtle);
    background: var(--bg-raised);
    font-size: 13px;
    line-height: 20px;
  }
  .card.media { flex-wrap: wrap; row-gap: 8px; padding-left: 8px; }
  .media video, .media audio { display: block; flex: 0 0 100%; width: 100%; border-radius: var(--radius-sm); }
  .media video { aspect-ratio: 16 / 9; background: var(--bg-element); object-fit: contain; }
  .media audio { height: 40px; }
  .ic { display: inline-flex; flex-shrink: 0; color: var(--fg-2); }
  .meta { color: var(--fg-2); font-size: 12px; line-height: 16px; }
</style>
