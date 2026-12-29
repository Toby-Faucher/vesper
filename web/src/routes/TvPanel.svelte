<script lang="ts">
  import type { Snippet } from 'svelte';
  import { chat } from '../lib/chat.svelte';
  import * as I from '../lib/ui/icons';
  import type { Tv } from '../lib/gen/Tv';
  import type { TvItem } from '../lib/gen/TvItem';
  import type { TvKind } from '../lib/gen/TvKind';
  import { inRoom } from '../lib/peers';
  import { session } from '../lib/session.svelte';
  import { theater, tv as tvIcon } from '../lib/share/icons';
  import { sendTv, setTheater, tv as store } from '../lib/tv/state.svelte';
  import { voice } from '../lib/voice.svelte';
  import Button from '../lib/ui/c/Button.svelte';
  import Icon from '../lib/ui/c/Icon.svelte';
  import IconButton from '../lib/ui/c/IconButton.svelte';
  import Menu from '../lib/ui/c/Menu.svelte';
  import MenuItem from '../lib/ui/c/MenuItem.svelte';
  import Select from '../lib/ui/c/Select.svelte';
  import Status from '../lib/ui/c/Status.svelte';
  import TextInput from '../lib/ui/c/TextInput.svelte';
  import TvBar from './TvBar.svelte';
  import TvCountdown from './TvCountdown.svelte';
  import TvScreen from './TvScreen.svelte';
  import TvYouTube from './TvYouTube.svelte';
  // The call's TV (ADR 0022), beside the chat: what is on, the remote, and the list people vote on. The server decides
  // everything; a button hidden here is one it would refuse. Controls sit around the picture, never on it: a browser's own
  // above it for the holder, and one row under it for everyone. What is rare, or ends something, is in that row's menu.
  // Theater mode tucks the chat away and gives the picture the room.
  let { tv }: { tv: Tv } = $props();

  const me = $derived(session.state.me?.user);
  const staff = $derived(me?.role === 'owner' || me?.role === 'moderator');
  const mine = $derived(tv.holder === me?.user_id);
  const others = $derived(inRoom(session.state.voice, voice.joinedRoom ?? 0).filter((p) => p.user_id !== me?.user_id && p.user_id !== tv.screen));
  const name = (id: string) => (id === me?.user_id ? 'you' : (session.state.users[id]?.display_name ?? 'someone who left'));
  const most = $derived(Math.max(0, ...tv.queue.map((i) => i.votes.length)));
  const ranked = $derived([...tv.queue].sort((a, b) => b.votes.length - a.votes.length || a.id - b.id));

  let passTo = $state('');
  $effect(() => {
    if (!others.some((p) => p.user_id === passTo)) passTo = others[0]?.user_id ?? '';
  });

  const KINDS: Record<TvKind, string> = { youtube: 'YouTube', countdown: 'Countdown', web: 'Website', file: 'Video file' };
  const screen = $derived(tv.now?.kind === 'web' || tv.now?.kind === 'file');
  // The one field, unless there is nothing it could open. The countdown is behind its button then.
  const bar = $derived(tv.browser || tv.youtube);
  let counting = $state(false);
  let more = $state(false);
  let moreButton = $state<HTMLButtonElement | null>(null);
  const unread = $derived(store.theater && voice.joinedRoom !== null ? (session.state.unread[voice.joinedRoom]?.unread ?? 0) : 0);
  $effect(() => {
    chat.tucked = store.theater;
    return () => (chat.tucked = false);
  });
  let title = $state('');
  let target = $state('');
  function suggest(e: SubmitEvent) {
    e.preventDefault();
    sendTv({ type: 'tv_suggest', kind: 'countdown', target, title });
    title = target = '';
    counting = false;
  }
</script>

{#snippet row(i: TvItem)}
  {@const voted = i.votes.includes(me?.user_id ?? '')}
  <li class="flex min-h-11 items-center gap-2 border-b border-subtle py-1.5 last:border-0">
    <div class="min-w-0 flex-1">
      <p class="truncate text-sm font-medium text-fg" title={i.title}>{i.title}</p>
      <p class="truncate text-xs text-fg-3">{KINDS[i.kind]}, from {name(i.by)}</p>
    </div>
    <span class="shrink-0 text-xs text-fg-2 tabular-nums" title={i.votes.map(name).join(', ')}>{i.votes.length} of {tv.votes_needed} votes</span>
    <Button size="sm" aria-pressed={voted} aria-label="Vote for {i.title}" onclick={() => sendTv({ type: 'tv_vote', item_id: i.id, on: !voted })}>
      {#if voted}<Icon d={I.check} />Voted{:else}Vote{/if}
    </Button>
    {#if mine && i.votes.length === most}<Button size="sm" aria-label="Open {i.title}" onclick={() => sendTv({ type: 'tv_open', item_id: i.id })}>Open now</Button>{/if}
    {#if mine || staff || i.by === me?.user_id}<IconButton icon={I.x} label="Remove {i.title}" onclick={() => sendTv({ type: 'tv_remove', item_id: i.id })} />{/if}
  </li>
{/snippet}

{#snippet controls(sound?: Snippet, fullScreen?: Snippet)}
  <div class="flex min-h-8 shrink-0 flex-wrap items-center gap-x-2 gap-y-1 text-xs text-fg-2">
    <span class="flex items-center gap-1.5 text-fg-3"><Icon d={tvIcon} />Vesper TV</span>
    <span role="status">{mine ? 'You have the remote' : tv.holder ? `${name(tv.holder)} has the remote` : 'Nobody has the remote'}</span>
    {#if !mine && (!tv.holder || staff)}<Button size="sm" onclick={() => sendTv({ type: 'tv_take' })}>Take the remote</Button>{/if}
    {#if mine && others.length}
      <form class="flex items-center gap-1" onsubmit={(e) => { e.preventDefault(); sendTv({ type: 'tv_pass', user_id: passTo }); }}>
        <Select aria-label="Pass the remote to" bind:value={passTo}>
          {#each others as p (p.user_id)}<option value={p.user_id}>{name(p.user_id)}</option>{/each}
        </Select>
        <Button size="sm" type="submit">Pass</Button>
      </form>
    {/if}
    <span class="ml-auto flex items-center gap-1">
      <span role="status">{#if unread}<Button variant="ghost" size="sm" onclick={() => setTheater(false)}><Icon d={I.room} />{unread} new in chat</Button>{/if}</span>
      {@render sound?.()}
      <IconButton icon={theater} label="Theater mode" tip="up" pressed={store.theater} onclick={() => setTheater(!store.theater)} />
      {@render fullScreen?.()}
      <IconButton icon={I.more} label="More for the TV" tip="up" data-tip-end bind:el={moreButton} onclick={() => (more = !more)} />
      <Menu anchor={moreButton} open={more} onclose={() => (more = false)} label="More for the TV">
        {#if bar}<MenuItem onselect={() => (counting = !counting)}>{counting ? 'Close the countdown form' : 'Suggest a countdown'}</MenuItem>{/if}
        {#if tv.now && mine && !tv.tabs}<MenuItem onselect={() => sendTv({ type: 'tv_close' })}>Close "{tv.now.title}"</MenuItem>{/if}
        <MenuItem onselect={() => (store.open = false)}>Hide the TV</MenuItem>
        {#if mine || !tv.holder || staff}<MenuItem danger onselect={() => sendTv({ type: 'tv_off' })}>Turn off the TV</MenuItem>{/if}
      </Menu>
    </span>
  </div>
{/snippet}

<section class="tv flex min-h-0 min-w-0 flex-1 flex-col gap-2 overflow-x-hidden overflow-y-auto px-4 pt-2 pb-3" class:theater={store.theater} aria-label="Vesper TV">
  {#if store.notice}<Status kind="error">{store.notice}</Status>{/if}

  {#if bar && mine}<TvBar {tv} {mine} />{/if}
  {#if screen}
    <TvScreen userId={tv.screen} {mine} bar={controls} />
  {:else if tv.now?.kind === 'countdown'}
    <TvCountdown item={tv.now} clock={tv.clock} at={store.at} {mine} holder={tv.holder ? name(tv.holder) : ''} />
  {:else if tv.now}
    {#key tv.now.id}<TvYouTube item={tv.now} clock={tv.clock} at={store.at} {mine} />{/key}
  {:else}
    <div class="screen flex shrink-0 flex-col items-center justify-center gap-1 rounded-md border border-subtle text-center">
      <p class="text-sm text-fg-2">Nothing is on.</p>
      <p class="text-xs text-fg-3">{mine && bar ? 'Type where to go above. What the others suggest' : 'Suggest something below. It'} opens when more than half of the call votes for it.</p>
    </div>
  {/if}
  {#if !screen}{@render controls()}{/if}
  {#if bar && !mine}<TvBar {tv} {mine} />{/if}
  {#if counting || !bar}
    <form class="flex shrink-0 flex-wrap items-center gap-2" aria-label="Suggest a countdown" onsubmit={suggest}>
      <div class="min-w-40 flex-1"><TextInput aria-label="What to watch" placeholder="What to watch, for example a show and episode" maxlength={120} required bind:value={title} /></div>
      <div class="min-w-40 flex-1"><TextInput aria-label="Link" placeholder="https:// link (optional)" maxlength={1000} bind:value={target} /></div>
      <Button type="submit">Suggest</Button>
      {#if bar}<p class="w-full text-xs text-fg-3">For a service the TV cannot play: "3, 2, 1, play", and everyone watches on their own account.</p>{/if}
    </form>
  {/if}

  {#if ranked.length}<ul class="queue shrink-0" aria-label="Suggestions">{#each ranked as i (i.id)}{@render row(i)}{/each}</ul>{/if}
</section>

<style>
  /* RoomView's row: the chat becomes a column beside the TV. */
  :global(div):has(> .tv) { flex-direction: row; }
  .tv ~ :global(#room-chat) { flex: 0 1 340px; min-width: 260px; border-left: 1px solid var(--line-subtle); }
  .tv { min-width: 360px; }
  /* A phone, or half a window: the chat goes under it. */
  @media (max-width: 860px) {
    :global(div):has(> .tv) { flex-direction: column; }
    .tv { flex: 0 1 auto; min-width: 0; max-height: 65%; }
    .tv ~ :global(#room-chat) { flex: 1; width: auto; border: 0; border-top: 1px solid var(--line-subtle); }
  }
  /* Theater: chat is out of sight but laid out, so it keeps its scroll and draft (as the share panel's drawer). */
  .theater { justify-content: safe center; }
  .theater ~ :global(#room-chat) { position: absolute; inset: 0 0 0 auto; width: 340px; visibility: hidden; }
  @media (max-width: 860px) {
    .theater { flex: 1; max-height: none; }
  }
  .queue { max-height: 9.5rem; overflow-y: auto; }
  .screen { aspect-ratio: 16 / 9; max-height: 55vh; background: var(--bg-raised); }
</style>
