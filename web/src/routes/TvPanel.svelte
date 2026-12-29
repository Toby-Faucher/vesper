<script lang="ts">
  import type { Snippet } from 'svelte';
  import { chat } from '../lib/chat.svelte';
  import * as I from '../lib/ui/icons';
  import type { Tv } from '../lib/gen/Tv';
  import type { TvItem } from '../lib/gen/TvItem';
  import type { TvKind } from '../lib/gen/TvKind';
  import { inRoom } from '../lib/peers';
  import { session } from '../lib/session.svelte';
  import { maximize, theater, tv as tvIcon } from '../lib/share/icons';
  import { sendTv, setTheater, tv as store } from '../lib/tv/state.svelte';
  import { voice } from '../lib/voice.svelte';
  import Avatar from '../lib/ui/c/Avatar.svelte';
  import Button from '../lib/ui/c/Button.svelte';
  import Icon from '../lib/ui/c/Icon.svelte';
  import IconButton from '../lib/ui/c/IconButton.svelte';
  import Menu from '../lib/ui/c/Menu.svelte';
  import MenuItem from '../lib/ui/c/MenuItem.svelte';
  import Status from '../lib/ui/c/Status.svelte';
  import TextInput from '../lib/ui/c/TextInput.svelte';
  import TvBar from './TvBar.svelte';
  import TvCountdown from './TvCountdown.svelte';
  import TvScreen from './TvScreen.svelte';
  import TvStart from './TvStart.svelte';
  import TvYouTube from './TvYouTube.svelte';
  // The call's TV (ADR 0022), beside the chat: what is on, the remote, and the list people vote on. The server decides
  // everything; a button hidden here is one it would refuse. Controls sit around the picture, never on it: a browser's own
  // above it for the holder, and one row under it for everyone. What is rare, or ends something, is in that row's menu.
  // Theater mode tucks the chat away and gives the picture the room. Full screen is this whole panel, not the picture alone:
  // the holder keeps the tabs and the address, and everyone still sees who has the remote. Without the remote, full screen
  // of the TV's browser is a film: the picture takes the whole screen and the row lies over its bottom edge, the one thing
  // that goes on the picture. That person never clicks it. The row fades after a quiet moment.
  let { tv }: { tv: Tv } = $props();

  const me = $derived(session.state.me?.user);
  const staff = $derived(me?.role === 'owner' || me?.role === 'moderator');
  const mine = $derived(tv.holder === me?.user_id);
  const others = $derived(inRoom(session.state.voice, voice.joinedRoom ?? 0).filter((p) => p.user_id !== me?.user_id && p.user_id !== tv.screen));
  const name = (id: string) => (id === me?.user_id ? 'you' : (session.state.users[id]?.display_name ?? 'someone who left'));
  const most = $derived(Math.max(0, ...tv.queue.map((i) => i.votes.length)));
  const ranked = $derived([...tv.queue].sort((a, b) => b.votes.length - a.votes.length || a.id - b.id));

  const KINDS: Record<TvKind, string> = { youtube: 'YouTube', countdown: 'Countdown', web: 'Website', file: 'Video file' };
  const screen = $derived(tv.now?.kind === 'web' || tv.now?.kind === 'file');
  // The one field, unless there is nothing it could open. The countdown is behind its button then.
  const bar = $derived(tv.browser || tv.youtube);
  let counting = $state(false);
  let more = $state(false);
  let moreButton = $state<HTMLButtonElement | null>(null);
  let panel = $state<HTMLElement>();
  let filling = $state(false); // full screen
  const fill = () => (filling ? document.exitFullscreen() : panel?.requestFullscreen())?.catch(() => {});
  const tucked = $derived(store.theater || filling); // the chat is out of sight
  const unread = $derived(tucked && voice.joinedRoom !== null ? (session.state.unread[voice.joinedRoom]?.unread ?? 0) : 0);
  const film = $derived(filling && screen && !mine);
  let quiet = $state(false); // nothing was moved, touched or pressed for a moment
  $effect(() => {
    if (!film) return;
    let timer: ReturnType<typeof setTimeout>;
    let woke = false;
    const wake = () => {
      quiet = false;
      clearTimeout(timer);
      timer = setTimeout(() => (quiet = true), 3000);
    };
    // The press that brings the row back does not also press what was out of sight under it.
    const down = () => {
      woke = quiet;
      wake();
    };
    const click = (e: MouseEvent) => {
      if (woke && e.detail) {
        e.preventDefault();
        e.stopPropagation();
      }
      woke = false;
    };
    const off = new AbortController();
    const on = { capture: true, signal: off.signal };
    addEventListener('pointermove', wake, on);
    addEventListener('pointerdown', down, on);
    addEventListener('keydown', wake, on);
    addEventListener('click', click, on);
    wake();
    return () => {
      off.abort();
      clearTimeout(timer);
      quiet = false;
    };
  });
  function toChat() {
    if (filling) void fill();
    setTheater(false);
  }
  $effect(() => {
    chat.tucked = tucked;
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

{#snippet controls(sound?: Snippet)}
  <div class="row flex min-h-8 shrink-0 flex-wrap items-center gap-x-2 gap-y-1 text-xs text-fg-2">
    <span class="flex items-center gap-1.5 text-fg-3"><Icon d={tvIcon} />Vesper TV</span>
    <span role="status">{mine ? 'You have the remote' : tv.holder ? `${name(tv.holder)} has the remote` : 'Nobody has the remote'}</span>
    {#if !mine && (!tv.holder || staff)}<Button size="sm" onclick={() => sendTv({ type: 'tv_take' })}>Take the remote</Button>{/if}
    {#if mine && others.length}
      <span class="flex min-w-0 flex-wrap items-center gap-1" role="group" aria-label="Pass the remote">
        <span class="text-fg-3" aria-hidden="true">Pass to</span>
        {#each others as p (p.user_id)}
          {@const user = session.state.users[p.user_id]}
          <Button size="sm" aria-label="Pass the remote to {name(p.user_id)}" onclick={() => sendTv({ type: 'tv_pass', user_id: p.user_id })}>
            {#if user}<Avatar {user} size={20} />{/if}<span class="max-w-32 truncate">{name(p.user_id)}</span>
          </Button>
        {/each}
      </span>
    {/if}
    <span class="ml-auto flex items-center gap-1">
      <span role="status">{#if unread}<Button variant="ghost" size="sm" onclick={toChat}><Icon d={I.room} />{unread} new in chat</Button>{/if}</span>
      {#if filling && tv.queue.length}<Button variant="ghost" size="sm" onclick={fill}>{tv.queue.length} {tv.queue.length === 1 ? 'suggestion' : 'suggestions'}</Button>{/if}
      {@render sound?.()}
      {#if !filling}<IconButton icon={theater} label="Theater mode" tip="up" pressed={store.theater} onclick={() => setTheater(!store.theater)} />{/if}
      {#if screen || filling}<IconButton icon={maximize} label={filling ? 'Leave full screen' : 'Full screen'} tip="up" onclick={fill} />{/if}
      <IconButton icon={I.more} label="More for the TV" tip="up" data-tip-end bind:el={moreButton} onclick={() => (more = !more)} />
      <Menu anchor={moreButton} open={more} onclose={() => (more = false)} label="More for the TV">
        {#if bar && !film}<MenuItem onselect={() => (counting = !counting)}>{counting ? 'Close the countdown form' : 'Suggest a countdown'}</MenuItem>{/if}
        {#if tv.now && mine && !tv.tabs}<MenuItem onselect={() => sendTv({ type: 'tv_close' })}>Close "{tv.now.title}"</MenuItem>{/if}
        <MenuItem onselect={() => (store.open = false)}>Hide the TV</MenuItem>
        {#if mine || !tv.holder || staff}<MenuItem danger onselect={() => sendTv({ type: 'tv_off' })}>Turn off the TV</MenuItem>{/if}
      </Menu>
    </span>
  </div>
{/snippet}

<svelte:document onfullscreenchange={() => (filling = !!panel && document.fullscreenElement === panel)} />

<section bind:this={panel} class="tv flex min-h-0 min-w-0 flex-1 flex-col gap-2 overflow-x-hidden overflow-y-auto px-4 pt-2 pb-3" class:theater={store.theater} class:film class:asleep={film && quiet && !more} aria-label="Vesper TV">
  {#if store.notice}<div class="relative z-10"><Status kind="error">{store.notice}</Status></div>{/if}

  <!-- Above the picture for the holder; also for everyone while nothing is on, where the start screen points to it. -->
  {#if bar && (mine || !tv.now)}<TvBar {tv} {mine} focus={mine && !tv.now} />{/if}
  {#if screen}
    <TvScreen userId={tv.screen} {mine} {film} bar={controls} />
  {:else if tv.now?.kind === 'countdown'}
    <TvCountdown item={tv.now} clock={tv.clock} at={store.at} {mine} holder={tv.holder ? name(tv.holder) : ''} />
  {:else if tv.now}
    {#key tv.now.id}<TvYouTube item={tv.now} clock={tv.clock} at={store.at} {mine} />{/key}
  {:else}
    <TvStart {tv} {mine} me={me?.user_id ?? ''} oncountdown={() => (counting = true)} />
  {/if}
  {#if !screen}{@render controls()}{/if}
  {#if bar && !mine && tv.now && !filling}<TvBar {tv} {mine} />{/if}
  {#if (counting && !film) || !bar}
    <form class="flex shrink-0 flex-wrap items-center gap-2" aria-label="Suggest a countdown" onsubmit={suggest} {@attach (f) => void (counting && f.querySelector('input')?.focus())}>
      <div class="min-w-40 flex-1"><TextInput aria-label="What to watch" placeholder="What to watch, for example a show and episode" maxlength={120} required bind:value={title} /></div>
      <div class="min-w-40 flex-1"><TextInput aria-label="Link" placeholder="https:// link (optional)" maxlength={1000} bind:value={target} /></div>
      <Button type="submit">Suggest</Button>
      {#if bar}<p class="w-full text-xs text-fg-3">For a service the TV cannot play: "3, 2, 1, play", and everyone watches on their own account.</p>{/if}
    </form>
  {/if}

  {#if ranked.length && !filling}<ul class="queue shrink-0" aria-label="Suggestions">{#each ranked as i (i.id)}{@render row(i)}{/each}</ul>{/if}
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
  .tv:fullscreen { justify-content: safe center; background: var(--bg-app); }
  /* The film's row: over the bottom edge. Faded it is still there for the keyboard and a screen reader. */
  .film .row { position: absolute; inset: auto 0 0; padding: 8px 16px; background: color-mix(in srgb, var(--bg-app) 88%, transparent); transition: opacity var(--dur-2) var(--ease-out); }
  .asleep { cursor: none; }
  .asleep .row:not(:has(:focus-visible)) { opacity: 0; pointer-events: none; }
  @media (prefers-reduced-motion: reduce) { .film .row { transition: none; } }
  .queue { max-height: 9.5rem; overflow-y: auto; }
</style>
