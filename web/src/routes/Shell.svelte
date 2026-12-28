<script lang="ts">
  import * as I from '../lib/ui/icons';
  import { onMount, untrack } from 'svelte';
  import { href, parse } from '../lib/route';
  import { closePage, lastRoomKey, navigate, route, session } from '../lib/session.svelte';
  import { findRoom } from '../lib/state';
  import { loadCall, startVoice, toggleDeafen, toggleMute, voice } from '../lib/voice.svelte';
  import { closePerson, person } from '../lib/ui/person.svelte';
  import { setCollapsed, sidebar } from '../lib/ui/sidebar.svelte';
  import { layers } from '../lib/ui/layers.svelte';
  import { settle } from '../lib/ui/motion';
  import { chat } from '../lib/chat.svelte';
  import { ring } from '../lib/ring.svelte';
  import { isMac, isTyping, nextUnread, roomOrder, shortcut, stepRoom } from '../lib/ui/keys';
  import { loadRecent, pushRecent } from '../lib/ui/recent';
  import { UI_MESSAGES } from '../lib/ui/messages-first';
  import { mentionCount, titleFor } from '../lib/ui/notify';
  import Button from '../lib/ui/c/Button.svelte';
  import EmptyState from '../lib/ui/c/EmptyState.svelte';
  import IconButton from '../lib/ui/c/IconButton.svelte';
  import Dialog from '../lib/ui/c/Dialog.svelte';
  import { lazy } from '../lib/ui/lazy';
  import { takeSeen } from '../lib/whats-new';
  import SwitcherField from './SwitcherField.svelte';
  import { MAX_QUERY } from '../lib/ui/search-max';
  import ConnectionBanner from './ConnectionBanner.svelte';
  import RoomView from './RoomView.svelte';
  import Sidebar from './Sidebar.svelte';
  // The signed-in app: the sidebar and the routed page. It lives as long as the sign-in, so the call does too: startVoice()
  // runs once here, and its cleanup (sign out) ends the call and resets its state.
  onMount(startVoice);
  onMount(() => settle()); // the first rooms, counts and people appear without motion
  // The tab title carries the mention count; it drops as rooms are read.
  $effect(() => {
    document.title = titleFor(mentionCount(session.state));
    return () => (document.title = titleFor(0));
  });

  const LAST = $derived(lastRoomKey(session.state.me?.user.user_id ?? ''));
  const storage = (() => { try { return localStorage; } catch { return null; } })();
  const r = $derived(parse(route.path));
  const rooms = $derived([...session.state.rooms].sort((a, b) => a.position - b.position));
  const loaded = $derived(session.online || rooms.length > 0); // the room list came with hello
  const room = $derived(r.name === 'room' ? findRoom(session.state, r.id) : undefined);

  // Rooms with unread messages load while the app is idle, so switching to one is instant (ahead.svelte.ts, lazy).
  onMount(() => {
    let off: (() => void) | undefined, gone = false;
    import('../lib/ahead.svelte').then((m) => gone || (off = m.startAhead(() => room?.id ?? null)), () => {});
    return () => ((gone = true), off?.());
  });

  // `/` opens the last room, else the first.
  $effect(() => {
    if (r.name !== 'home' || !loaded) return;
    const last = Number(storage?.getItem(LAST));
    const to = rooms.find((x) => x.id === last) ?? rooms[0];
    if (to) untrack(() => navigate(href({ name: 'room', id: to.id }), true));
  });
  const uid = $derived(session.state.me?.user.user_id ?? '');
  let recent = $state<number[]>([]);
  $effect(() => {
    if (room) try { storage?.setItem(LAST, String(room.id)); } catch { /* storage blocked */ }
    recent = room ? pushRecent(storage, uid, room.id) : loadRecent(storage, uid);
  });
  // "What's new": the first Me of this sign-in stores the server's version; when it is newer than the one stored before,
  // the popup's chunk loads (WhatsNew.svelte). It waits while a call rings, and closes if one starts ringing.
  let WhatsNew = $state<typeof import('./WhatsNew.svelte').default>();
  let whatsNew = $state<{ seen: string; current: string } | null>(null);
  let versionChecked = false;
  $effect(() => {
    const current = session.state.me?.server?.version;
    if (!current || versionChecked) return;
    versionChecked = true;
    const seen = takeSeen(storage, current);
    if (seen) import('./WhatsNew.svelte').then((m) => ((WhatsNew = m.default), (whatsNew = { seen, current })), () => {});
  });
  // The open room left the list (made private, or archived): go to the first room, without a history entry.
  let had: number | null = null;
  $effect(() => {
    const id = room?.id ?? null;
    if (had !== null && id === null && r.name === 'room' && r.id === had) untrack(() => navigate('/', true));
    had = id;
  });

  // Same-origin links open in the app without a page load. Downloads, new tabs and /api go to the browser.
  function onclick(e: MouseEvent) {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    const a = (e.target as Element).closest?.('a');
    if (!a || a.target || a.hasAttribute('download') || a.origin !== location.origin || a.pathname.startsWith('/api/')) return;
    e.preventDefault();
    navigate(a.pathname + a.search + a.hash);
  }
  // The switcher and the shortcuts list are one chunk, loaded on first use. The switcher's dialog is here, in the first
  // load, so it opens at once with a field that takes the typing (not the composer) and a Loading line. A failed load
  // says so and is not kept: Ctrl+K, or closing and opening again, tries again.
  const loadLayers = lazy(() => import('./switcher-chunk'));
  let layersMod = $state<Awaited<ReturnType<typeof loadLayers>>>();
  let layersFailed = $state(false);
  let typed = $state(''); // the switcher's text, also while its chunk loads
  function load() {
    layersFailed = false;
    loadLayers().then((m) => (layersMod = m), () => { layersFailed = true; layers.shortcuts = false; });
  }
  $effect(() => {
    if ((layers.switcher || layers.shortcuts) && !layersMod) untrack(load);
  });
  $effect(() => {
    if (!layers.switcher && !layersMod) typed = '';
  });
  // Message search: the same pattern, its own chunk.
  const loadSearch = lazy(() => import('./SearchDialog.svelte'));
  let searchMod = $state<Awaited<ReturnType<typeof loadSearch>>>();
  let searchFailed = $state(false);
  let searchTyped = $state('');
  function openSearch() {
    searchFailed = false;
    layers.search = true;
    if (!searchMod) loadSearch().then((m) => (searchMod = m), () => (searchFailed = true));
  }
  $effect(() => {
    if (layers.search && !searchMod && !searchFailed) untrack(openSearch);
  });
  $effect(() => {
    if (!layers.search && !searchMod) [searchTyped, searchFailed] = ['', false]; // the next open tries the chunk again
  });

  const mac = isMac();
  function onkeydown(e: KeyboardEvent) {
    if (e.defaultPrevented || e.isComposing) return;
    // Settings stops the keys itself while it waits for a new push-to-talk key, so they never reach this handler.
    const ptt = { code: voice.settings.pushToTalk.enabled ? voice.settings.pushToTalk.key : null, held: voice.pttHeld };
    const s = shortcut(e, { typing: isTyping(e.target as Element | null), mac, capturingPtt: false, ptt });
    if (!s) return;
    if (s === 'escape') {
      // Dialogs, menus and popovers close themselves on Esc; with none open, the timeline goes to the newest message.
      if (document.querySelector('dialog[open], :popover-open')) return;
      if (room) chat.latest++;
      else if (r.name === 'settings' || r.name === 'admin') closePage();
      return;
    }
    if (e.repeat && s !== 'prev-room' && s !== 'next-room') return e.preventDefault(); // a held key toggles once
    const ids = roomOrder(session.state);
    const to = (id: number | null) => id !== null && navigate(href({ name: 'room', id }));
    if (s === 'search') openSearch();
    else if (s === 'switcher') {
      if (layers.switcher && layersFailed) load();
      else layers.switcher = !layers.switcher;
    } else if (s === 'help') layers.shortcuts = true;
    else if (s === 'mute' || s === 'deafen') {
      if (!voice.joined) return; // not in a call: Ctrl+Shift+M and D stay the browser's
      if (s === 'mute') toggleMute();
      else toggleDeafen();
    }
    else if (s === 'sidebar') setCollapsed(!sidebar.collapsed);
    else if (s === 'prev-room' || s === 'next-room') to(stepRoom(ids, room?.id ?? null, s === 'next-room' ? 1 : -1));
    else if (s === 'next-unread') to(nextUnread(ids, room?.id ?? null, session.state.unread));
    e.preventDefault();
  }
  let mainEl = $state<HTMLElement>();
  // The panels' glow band shows only in a call (tokens.css fades it on data-call).
  $effect(() => {
    document.documentElement.toggleAttribute('data-call', voice.joined);
    return () => document.documentElement.removeAttribute('data-call');
  });
  const title = $derived(r.name === 'settings' ? 'Settings' : r.name === 'admin' ? 'Admin' : '');
</script>

<!-- The handler only catches clicks on links, and Enter on a link is a click. -->
<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="shell grid h-screen overflow-hidden {sidebar.collapsed ? 'grid-cols-[1fr]' : 'grid-cols-[var(--sidebar-w)_1fr]'}" {onclick}>
  <!-- First Tab stop. It focuses main itself, so the address does not gain a #main. -->
  <a href="#main" class="skip" onclick={(e) => { e.preventDefault(); mainEl?.focus(); }}>Skip to main content</a>
  <!-- Hidden, not removed, while collapsed, so the toggles' aria-controls always points at it. Inert from the moment it
       is hidden: while it slides out it is still drawn, fixed over the left edge, out of the grid. -->
  <div id="sidebar" class="min-h-0 min-w-0" class:leaving={sidebar.collapsed && sidebar.sliding} hidden={sidebar.collapsed && !sidebar.sliding} inert={sidebar.collapsed}><Sidebar current={room?.id ?? null} /></div>
  <!-- overflow-clip, not hidden: a focus or a click must not scroll the pane sideways to something that sticks out. -->
  <main id="main" tabindex="-1" bind:this={mainEl} class="panel relative isolate overflow-clip flex min-h-0 min-w-0 flex-col">
    <!-- The band breathing while a call connects and the sun rising when it is up, from the call chunk. -->
    {#if voice.joining || voice.reconnecting || voice.joined}{#await loadCall() then m}<m.Sun />{/await}{/if}
    <ConnectionBanner />
    {#if room}
      <RoomView {room} />
    {:else if r.name === 'room' || r.name === 'home'}
      {#if loaded}
        {@render pageHeader('')}
        <div class="center">
        {#if r.name === 'room'}
          <!-- A bad link: the drawn doorway (Gone.svelte), lazy. -->
          {#await import('./Gone.svelte') then m}<m.default room />{/await}
        {:else}
          <EmptyState title={UI_MESSAGES.noRooms} body={UI_MESSAGES.noRoomsBody} />
        {/if}
        </div>
      {/if}
    {:else if r.name === 'settings'}
      {@render pageHeader(title, true)}
      {#await import('./settings/SettingsPage.svelte') then m}<m.default section={r.section} />{/await}
    {:else if r.name === 'welcome'}
      {@render pageHeader('')}
      {#await import('./Welcome.svelte') then m}<m.default />{/await}
    {:else if r.name === 'admin'}
      {@render pageHeader(title, true)}
      {#await import('./admin/AdminPage.svelte') then m}<m.default section={r.section} />{/await}
    {:else}
      {@render pageHeader('')}
      <div class="center">
        {#await import('./Gone.svelte') then m}<m.default />{/await}
      </div>
    {/if}
    <!-- The call bar is in the call chunk, loaded before a join can finish. -->
    <!-- The call is a tray docked across the foot of the pane, in the flow, so it never covers the timeline. -->
    {#if voice.joined}{#await loadCall() then m}<m.CallBar />{/await}{/if}
  </main>
</div>

<svelte:window {onkeydown} />

{#if person.id}
  {#await import('./PersonCard.svelte') then m}
    {#key person.anchor}
      <m.default userId={person.id} anchor={person.anchor} side={person.side} above={person.side === 'top' ? document.querySelector('[data-composer]') : null} asDialog={!person.anchor} onclose={closePerson} />
    {/key}
  {/await}
{/if}
<Dialog open={layers.switcher} title="Switch to" bare onclose={() => (layers.switcher = false)}>
  {#if layersMod}
    <layersMod.Switcher open={layers.switcher} current={room?.id ?? null} {recent} bind:q={typed} onclose={() => (layers.switcher = false)} />
  {:else}
    <SwitcherField bind:value={typed} />
    {#if layersFailed}
      <p role="alert" class="px-4 py-6 text-center text-fg-2">{UI_MESSAGES.switcherFailed}</p>
    {:else}
      <p class="px-4 py-6 text-center text-fg-3">{UI_MESSAGES.switcherLoading}</p>
    {/if}
  {/if}
</Dialog>
<Dialog id="search" open={layers.search} title="Search" bare onclose={() => (layers.search = false)}>
  {#if searchMod}
    <searchMod.default open={layers.search} current={room?.id ?? null} bind:q={searchTyped} onclose={() => (layers.search = false)} />
  {:else if layers.search}
    <SwitcherField bind:value={searchTyped} maxlength={MAX_QUERY} aria-label="Search messages" placeholder="Search messages. Try from:alice in:general" />
    {#if searchFailed}
      <p role="alert" class="px-4 py-6 text-center text-fg-2">{UI_MESSAGES.searchFailed}</p>
    {:else}
      <p class="px-4 py-6 text-center text-fg-3">{UI_MESSAGES.switcherLoading}</p>
    {/if}
  {/if}
</Dialog>
<!-- The incoming DM call prompt is a chunk of its own: loaded on the first ring. -->
{#if ring.list.length}{#await import('./RingPrompt.svelte') then m}<m.default />{/await}{/if}
{#if WhatsNew && whatsNew && !ring.list.length}<WhatsNew seen={whatsNew.seen} current={whatsNew.current} onclose={() => (whatsNew = null)} />{/if}
{#if layersMod}<layersMod.Shortcuts open={layers.shortcuts} onclose={() => (layers.shortcuts = false)} />{/if}

<style>
  /* Off screen until focused, then a raised chip at the top left, over the sidebar. */
  .skip {
    position: fixed;
    top: 8px;
    left: 8px;
    z-index: 60;
    padding: 6px 12px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--bg-raised);
    color: var(--fg);
    font-size: 14px;
    transform: translateY(-200%);
  }
  .skip:focus { transform: none; }
  /* Over the main pane, which slides under its edge (slide() in motion.ts). */
  #sidebar { position: relative; z-index: 1; }
  #sidebar.leaving { position: fixed; inset: var(--gutter) auto var(--gutter) var(--gutter); width: var(--sidebar-w); }
  /* The panels sit on the canvas with a gutter around and between them. */
  .shell { padding: var(--gutter); gap: var(--gutter); }
  /* Empty states sit in the middle of the pane; the bottom padding offsets the 48 px header, so they centre on the screen. */
  .center { display: flex; flex: 1; flex-direction: column; justify-content: center; padding-bottom: 48px; }
  /* Search: wider and taller than the switcher, for snippets and the filter row. */
  :global(dialog#search) { width: min(720px, calc(100vw - 32px)); max-height: min(640px, calc(100vh - 128px)); }
  main:focus-visible { outline: none; } /* the skip link's target: the whole pane, a ring there helps nobody */
</style>

{#snippet pageHeader(text: string, closable = false)}
  {#if text || sidebar.collapsed}
  <header class="flex h-12 shrink-0 items-center gap-3 border-b border-subtle px-4">
    {#if sidebar.collapsed}
      <span class="-ml-2"><IconButton icon={I.sidebar} label="Show sidebar" tip aria-expanded="false" aria-controls="sidebar" onclick={() => setCollapsed(false)} /></span>
    {/if}
    {#if text}<h1 class="min-w-0 truncate text-base font-medium text-fg">{text}</h1>{/if}
    {#if closable}<span class="ml-auto"><Button variant="ghost" onclick={closePage}>Close</Button></span>{/if}
  </header>
  {/if}
{/snippet}
