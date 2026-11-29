<script lang="ts">
  import * as I from '../lib/ui/icons';
  import { ApiFailure, api } from '../lib/api';
  import type { Sound } from '../lib/gen/Sound';
  import { clipKey, clipLength, findClips, uploadError } from '../lib/sounds';
  import { loadSounds, playSound, setClipKeys, setClipVolume, sounds } from '../lib/sounds.svelte';
  import Button from '../lib/ui/c/Button.svelte';
  import IconButton from '../lib/ui/c/IconButton.svelte';
  import Popover from '../lib/ui/c/Popover.svelte';
  import Range from '../lib/ui/c/Range.svelte';
  import Switch from '../lib/ui/c/Switch.svelte';
  import TextInput from '../lib/ui/c/TextInput.svelte';
  import Icon from '../lib/ui/c/Icon.svelte';
  // The soundboard in the call tray (ADR 0018): a button and its board of clips. With "Alt+1 to 9 play clips" on (off at
  // first: Firefox on Linux picks tabs with them), Alt+1 to Alt+9 play the first nine
  // while the call runs, open or not. A clip plays for everyone in the call when the server says so, you too.
  // The mockup's 372 px popover, as on desktop (desktop/src/ui/board.rs). The board is that less the frame (4 px padding, 1 px border).
  const WIDTH = 372;
  let anchor = $state<HTMLButtonElement | null>(null);
  let open = $state(false);
  let query = $state('');
  $effect(() => void loadSounds()); // the list and every clip's file, at the start of the call
  const shown = $derived(findClips(sounds.list, query));
  const place = (s: Sound) => sounds.list.indexOf(s);

  function onkey(e: KeyboardEvent) {
    if (!sounds.keys) return;
    const i = clipKey(e);
    const s = i === null ? undefined : sounds.list[i];
    if (!s) return;
    e.preventDefault();
    playSound(s.id);
  }

  // Add clip: pick a file, name it (the file's name to start), send it. The server transcodes it and says no with a reason.
  let picker = $state<HTMLInputElement>();
  let file = $state<File | null>(null);
  let name = $state('');
  let busy = $state(false);
  let error = $state('');
  function picked() {
    const f = picker?.files?.[0];
    if (picker) picker.value = '';
    if (!f) return;
    error = '';
    if (f.size > sounds.maxBytes) return void (error = uploadError(413, ''));
    file = f;
    name = f.name.replace(/\.[^.]*$/, '').replace(/[_-]+/g, ' ').trim().slice(0, 32);
  }
  async function add(e: SubmitEvent) {
    e.preventDefault();
    if (!file || busy) return;
    busy = true;
    error = '';
    try {
      await api<Sound>('POST', `/api/sounds?name=${encodeURIComponent(name)}`, file);
      file = null;
    } catch (err) {
      error = err instanceof ApiFailure ? uploadError(err.status, err.detail) : 'Could not reach the server. Check your connection.';
    } finally {
      busy = false;
    }
  }
</script>

<svelte:window onkeydown={onkey} />
<IconButton bind:el={anchor} icon={I.sounds} label="Sounds" tip="up" pressed={open} onclick={() => (open = !open)} />
<Popover {anchor} {open} onclose={() => (open = false)} label="Sounds" side="top" width={WIDTH}>
  <div class="board max-w-full" style:width="{WIDTH - 10}px">
    <p class="flex h-9 items-baseline gap-2 px-3 pt-2 font-medium text-fg">Sounds <span class="text-xs font-normal text-fg-3">Everyone in the call hears them</span></p>
    {#if sounds.list.length > 9 || query}
      <label class="mx-3 mb-2 flex items-center gap-2">
        <span class="text-fg-3"><Icon d={I.search} /></span>
        <TextInput bind:value={query} placeholder="Search clips" aria-label="Search clips" />
      </label>
    {/if}
    {#if !sounds.loaded}
      <p class="px-3 pb-3 text-fg-2" role="status">{sounds.notice || 'Loading...'}</p>
    {:else if !sounds.list.length}
      <div class="px-3 pb-3">
        <p class="text-fg">No clips yet.</p>
        <p class="text-xs text-fg-2">{sounds.canAdd ? 'Add one: up to 5 seconds, everyone can play it.' : 'A moderator can add some.'}</p>
      </div>
    {:else if !shown.length}
      <p class="px-3 pb-3 text-fg-2">No clip is called that.</p>
    {:else}
      <ul class="grid max-h-72 grid-cols-3 gap-1.5 overflow-y-auto px-3 pb-2.5">
        {#each shown as s (s.id)}
          {@const n = place(s)}
          {@const on = sounds.playing === s.id}
          <li>
            <button type="button" class="clip" class:on onclick={() => playSound(s.id)} title={s.name}>
              <b>{s.name}</b>
              <span class="flex justify-between text-xs"><span class="tabular-nums">{clipLength(s.duration_ms)}</span>{#if on}<span>Playing</span>{:else if n < 9 && sounds.keys}<span class="tabular-nums">Alt+{n + 1}</span>{/if}</span>
            </button>
          </li>
        {/each}
      </ul>
    {/if}
    {#if sounds.notice && sounds.loaded}<p class="px-3 pb-2 text-xs text-warn" role="status">{sounds.notice}</p>{/if}
    {#if file}
      <form class="flex items-center gap-2 border-t border-subtle px-3 py-2" onsubmit={add}>
        <TextInput bind:value={name} maxlength={32} required aria-label="Clip name" />
        <Button type="submit" size="sm" disabled={busy || !name.trim()}>{busy ? 'Adding...' : 'Add'}</Button>
        <Button size="sm" variant="ghost" onclick={() => (file = null)}>Cancel</Button>
      </form>
    {/if}
    {#if error}<p class="px-3 pb-2 text-xs text-danger" role="alert">{error}</p>{/if}
    <div class="border-t border-subtle px-3 pt-1">
      <Switch checked={sounds.keys} onchange={(e) => setClipKeys(e.currentTarget.checked)} label="Alt+1 to 9 play clips" help="Off at first: in Firefox on Linux these keys pick a tab." />
    </div>
    <div class="flex items-center justify-between gap-3 border-t border-subtle px-3 py-2 text-xs text-fg-3">
      <label class="flex min-w-0 flex-1 items-center gap-2">
        <span class="shrink-0">Clip volume, for you: <span class="tabular-nums">{sounds.volume}%</span></span>
        <Range value={sounds.volume} oninput={(e) => setClipVolume(Number(e.currentTarget.value))} />
      </label>
      {#if sounds.canAdd}
        <button type="button" class="add flex shrink-0 items-center gap-1.5 font-medium text-fg" onclick={() => picker?.click()}><Icon d={I.upload} />Add clip</button>
        <!-- Only while open: the page keeps one file input per screen (Settings > Account has its own). -->
        {#if open}<input bind:this={picker} type="file" accept="audio/*,.mp3,.wav,.ogg,.opus,.flac,.m4a,.webm" hidden onchange={picked} />{/if}
      {/if}
    </div>
  </div>
</Popover>

<style>
  .clip { display: flex; width: 100%; height: 100%; min-height: 50px; flex-direction: column; justify-content: space-between; gap: 2px; border: 1px solid var(--line-subtle);
    border-radius: var(--radius); background: var(--bg-element); padding: 6px 9px; text-align: left; color: var(--fg-3);
    transition: background-color var(--dur-1) var(--ease-out), border-color var(--dur-1) var(--ease-out); }
  .clip b { overflow-wrap: anywhere; font-weight: 500; font-size: 12.5px; line-height: 17px; color: var(--fg); }
  .clip:hover { background: var(--bg-hover); }
  .clip.on { border-color: var(--accent-line); background: var(--accent-subtle); }
  .clip.on b { color: var(--accent-fg); }
  .add:hover { color: var(--accent-fg); }
</style>
