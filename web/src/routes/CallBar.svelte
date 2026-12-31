<script lang="ts">
  import * as I from '../lib/ui/icons';
  import type { Peer } from '../lib/gen/Peer';
  import { inRoom, sharersIn } from '../lib/peers';
  import { href, parse } from '../lib/route';
  import { route, session } from '../lib/session.svelte';
  import { findRoom } from '../lib/state';
  import { onDestroy, onMount, tick } from 'svelte';
  import { dismissOffered, leave, retryMic, silenceShares, toggleDeafen, toggleMute, useOfferedMic, voice, watchShare } from '../lib/voice.svelte';
  import { enter, exit } from '../lib/ui/motion';
  import { morph } from '../lib/ui/motion-lazy';
  import { clock } from '../lib/ui/clock';
  import Roll from '../lib/ui/c/Roll.svelte';
  import { togglePerson } from '../lib/ui/person.svelte';
  import { qualityText } from '../lib/ui/quality';
  import { keyName } from '../lib/ui/keys';
  import { UI_MESSAGES as M } from '../lib/ui/messages';
  import Avatar from '../lib/ui/c/Avatar.svelte';
  import Icon from '../lib/ui/c/Icon.svelte';
  import Button from '../lib/ui/c/Button.svelte';
  import IconButton from '../lib/ui/c/IconButton.svelte';
  import ShareCard from './ShareCard.svelte';
  import ShareDialog from './ShareDialog.svelte';
  import Soundboard from './Soundboard.svelte';
  import { hasSoundboard } from '../lib/sounds.svelte';
  import { gamepad, monitorUp, tv as tvIcon } from '../lib/share/icons';
  import { hasTv, showTv, tv } from '../lib/tv/state.svelte';
  import { canBring, game, showGame } from '../lib/game/state.svelte';
  import { canPopOut, closePopOut } from '../lib/share/pip';
  import { shares } from '../lib/share/state.svelte';
  import { hears, syncWatches, tabCounts } from '../lib/share/watch';
  import { shareVolumeKey } from '../lib/volume';
  import Status from '../lib/ui/c/Status.svelte';
  import { MUTED_HINT, MUTED_SPEECH } from '../lib/audio/muted-speech';
  import { forceMutedText } from '../lib/force-mute';
  import { shownMuted } from '../lib/call';
  // The call, a tray docked across the foot of the main pane while you are in voice (Horizon, 3.0). Everything here is read from the voice
  // store; nothing animates while the call runs but the timer's digits, once a second (the speaking ring is an instant
  // toggle from the store's 100 ms poll).
  let { height = $bindable(0) }: { height?: number } = $props();

  // Enter on mount. On leave the bar goes at once (no stale buttons or notices) and an inert copy of it fades out.
  function motion(n: HTMLElement) {
    enter(n.firstElementChild!, 'rise');
    const host = n.parentElement;
    return () => {
      const ghost = n.cloneNode(true) as HTMLElement;
      ghost.inert = true;
      Object.assign(ghost.style, { position: 'absolute', left: '0', right: '0', bottom: '0' }); // out of the flow: the pane takes the room back at once
      ghost.setAttribute('aria-hidden', 'true');
      host?.append(ghost);
      void exit(ghost.firstElementChild!, 'rise').then(() => ghost.remove());
    };
  }

  let sharing = $state(false); // the share dialog is open
  const AVATARS = 5; // drawn; the rest is "+n"
  const room = $derived(findRoom(session.state, voice.joinedRoom));
  const me = $derived(session.state.me?.user);
  const mutedNow = $derived(shownMuted(voice)); // deafened or force-muted shows muted too
  const people = $derived.by<Peer[]>(() => {
    const others = voice.joinedRoom === null ? [] : inRoom(session.state.voice, voice.joinedRoom).filter((p) => p.user_id !== me?.user_id);
    return me ? [{ user_id: me.user_id, name: me.display_name, room_id: voice.joinedRoom ?? 0, muted: mutedNow, deafened: voice.deafened, force_muted: voice.forceMuted, share: shares.mine && { fps: shares.mine.fps, bitrate_kbps: shares.mine.kbps, sound: shares.mine.soundOn } }, ...others] : others;
  });
  const user = (p: Peer) => session.state.users[p.user_id] ?? { user_id: p.user_id, display_name: p.name, accent: '' };
  const LEVEL = { good: 3, fair: 2, poor: 1, unknown: 0 } as const;
  const qText = $derived(voice.reconnecting ? 'Reconnecting' : voice.quality === 'good' ? 'Good connection' : voice.quality === 'unknown' ? 'Checking connection' : qualityText(voice.quality, voice.diag));
  const [qWords, qFigure = ''] = $derived(qText.split(': '));
  const key = $derived(keyName(voice.settings.pushToTalk.key));
  const warning = $derived(
    voice.micWarning === 'mic' ? 'No sound from your microphone. Check the input device, its volume, and the mute switch.'
      : voice.micWarning === 'pipeline' ? 'The audio pipeline stopped. Leave and join again.' : '',
  );
  const noise = $derived(`Noise suppression: ${voice.mode}${voice.modeReason ? ` (${voice.modeReason})` : ''}`);
  const notice = $derived((voice.retrying ? 'Getting the microphone again.' : voice.deviceError) || (voice.forceMuted ? forceMutedText(voice.forceMutedUntil) : '') || warning || voice.notice);
  const micLost = $derived(voice.modeReason.startsWith('microphone lost'));
  // Talking while muted (muted-speech.ts, at most once a minute): the mic button shakes once and a hint shows over it.
  let shaking = $state(false);
  $effect(() => {
    if (voice.mutedSpeech) shaking = true;
  });

  // Watching (design: "What counts as watching"): a tile in the open panel while the tab is visible, or the pop-out. The bar
  // is mounted exactly while joined, so it runs again after a rejoin, which forgot every watch (resetWatches). Here, not in
  // the shell, to keep it out of the first load.
  const sharers = $derived(voice.joined ? sharersIn(session.state.voice, voice.joinedRoom, voice.userId) : []);
  const theirs = $derived(sharers.filter((id) => id !== tv.now?.screen)); // the TV has a panel of its own
  let had = false;
  $effect(() => {
    if (theirs.length && !had) shares.panelOpen = true; // the first share in the call opens the panel
    had = theirs.length > 0;
    if (shares.popped && !sharers.includes(shares.popped)) closePopOut(); // that share ended
    const loud = sharers.filter((id) => (voice.volumes[shareVolumeKey(id)] ?? 100) > 0 && session.state.voice.some((p) => p.user_id === id && p.share?.sound));
    syncWatches(sharers, loud, watchShare);
    silenceShares(sharers.filter((id) => !hears(id)));
  });
  const visible = () => (shares.tabVisible = tabCounts(document.visibilityState, canPopOut()));
  onMount(visible);
  onDestroy(closePopOut); // a popped-out share outlives the room page, not the call
  // Away from the call room, the shares there are one link back (the panel lives on that room's page).
  const away = $derived.by(() => {
    const r = parse(route.path);
    return r.name === 'room' && r.id === voice.joinedRoom ? 0 : theirs.length;
  });

  // The call timer, rolling its digits (Roll). shortcut: counts from when this bar mounted, so a rejoin after a dropped
  // socket starts it again; keep a join time in the voice store if that matters.
  const started = Date.now();
  let now = $state(started);
  onMount(() => {
    const t = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(t);
  });
  const time = $derived(clock(now - started));

  // The pill: on this device (vesper.callbar) the bar can be small, the room, the mic and the timer. Hover or focus opens
  // it to the full bar over the timeline; it closes 300 ms after the pointer and focus leave. A notice or an error keeps
  // it full, so nothing important hides. The timeline keeps the pill's room while it peeks.
  const CALLBAR_KEY = 'vesper.callbar';
  let small = $state((() => { try { return localStorage.getItem(CALLBAR_KEY) === 'small'; } catch { return false; } })());
  let peek = $state(false);
  const compact = $derived(small && !peek && !voice.error && !notice && !voice.mutedSpeech);
  let leaving: ReturnType<typeof setTimeout> | undefined;
  const show = () => { clearTimeout(leaving); peek = true; };
  const hide = () => { clearTimeout(leaving); leaving = setTimeout(() => (peek = false), 300); };
  onDestroy(() => clearTimeout(leaving));
  function setSmall(on: boolean) {
    [small, peek] = [on, false];
    try { if (on) localStorage.setItem(CALLBAR_KEY, 'small'); else localStorage.removeItem(CALLBAR_KEY); } catch { /* storage blocked: this call only */ }
  }
  async function open(e: MouseEvent) {
    show();
    if (e.detail) return; // a click: the pointer already holds it open
    await tick();
    section?.querySelector<HTMLElement>('a, button:not(:disabled)')?.focus();
  }
  let barH = $state(0);
  $effect(() => {
    if (!small || !peek) height = barH;
  });
  // The morph between pill and bar: the size before the swap, then morph() after it.
  let section = $state<HTMLElement>();
  let from: { width: number; height: number; radius: string } | null = null;
  let drawn: boolean | null = null; // compact as last drawn: only a real change morphs, not the mount
  $effect.pre(() => {
    if (compact === drawn) return;
    const r = section?.getBoundingClientRect();
    from = section && r && drawn !== null ? { width: r.width, height: r.height, radius: getComputedStyle(section).borderRadius } : null;
  });
  $effect(() => {
    if (compact === drawn || !section) return;
    if (from) morph(section, from);
    [drawn, from] = [compact, null];
  });
</script>

<div class="callbar flex shrink-0 flex-col" class:folds={small} bind:clientHeight={barH} {@attach motion}>
  <section aria-label="Call" bind:this={section} class="bar flex max-w-full min-w-0 flex-col {compact ? 'small my-2 ml-3 self-start rounded-full border border-line bg-raised' : 'tray border-t border-subtle'}"
    onpointerenter={show} onpointerleave={hide} onfocusin={show} onfocusout={(e) => section?.contains(e.relatedTarget as Node) || hide()}>
    {#if compact}
    <button type="button" class="pill flex h-9 min-w-0 items-center gap-2 rounded-full pr-3.5 pl-3 text-sm" onclick={open}>
      <span class="flex" class:text-danger={mutedNow} class:text-fg-2={!mutedNow}><Icon d={mutedNow ? I.micOff : I.mic} /></span>
      <span class="max-w-40 truncate font-medium text-fg">{room?.name}</span>
      <span class="text-xs text-fg-3"><Roll text={time} /></span>
      <span class="sr-only">{time}{mutedNow ? ', muted' : ''}. Show the call controls</span>
    </button>
    {:else}
    <div class="flex h-16 min-w-0 items-center gap-1 pr-3 pl-4">
      <!-- A fixed width, so the bar does not move when the quality text changes. -->
      <!-- It shrinks no narrower than the timer and the bars, so they never slide under the mic. -->
      <div class="mr-2 flex w-48 min-w-10 flex-col">
        <span class="flex min-w-0 items-baseline gap-2">
          <span class="fit min-w-0 flex-1 basis-0"><a class="block truncate text-sm font-medium text-fg hover:underline" href={href({ name: 'room', id: voice.joinedRoom ?? 0 })} title={room?.name}>{room?.name}</a></span>
          <span class="ml-auto shrink-0 text-xs text-fg-3"><Roll text={time} /><span class="sr-only">{time}</span></span>
        </span>
        <!-- Only the words are live; the figure changes every 2 s poll and would be read out each time. -->
        <span class="flex min-w-0 items-center gap-1.5 text-xs" class:text-fg-3={voice.quality !== 'poor'} class:text-warn={voice.quality === 'poor'} title={qText}>
          <svg class="shrink-0" class:text-ok={voice.quality === 'good'} width="12" height="12" viewBox="0 0 12 12" fill="currentColor" aria-hidden="true">
            {#each [1, 2, 3] as n (n)}<rect x={n * 4 - 4} y={10 - n * 3} width="3" height={n * 3 + 1} rx="0.5" opacity={n <= LEVEL[voice.quality] ? 1 : 0.3} />{/each}
          </svg>
          <span class="truncate"><span role="status">{qWords}</span>{#if qFigure}<span>: {qFigure}</span>{/if}</span>
        </span>
      </div>

      <!-- No aria-pressed: the label swap (Mute, Unmute) carries the state (plan Rulings). Tooltips open upwards: below the
           bar there is only the screen edge. -->
      <!-- The icon stays and its slash draws itself over it (slashed, below). Deafen mutes too, so it slashes both. -->
      <span class="mute relative flex" class:shake={shaking} onanimationend={() => (shaking = false)}>
        <IconButton icon={I.mic} label={mutedNow ? 'Unmute' : 'Mute'} tip="up" danger={mutedNow} disabled={voice.forceMuted} onclick={toggleMute}>{@render slashed(I.mic, mutedNow)}</IconButton>
        <span class="bub" class:on={voice.mutedSpeech} role="status">{#if voice.mutedSpeech}<span aria-hidden="true">{MUTED_HINT}</span><span class="sr-only">{MUTED_SPEECH}</span>{/if}</span>
      </span>
      <IconButton icon={I.headphones} label={voice.deafened ? 'Undeafen' : 'Deafen'} tip="up" danger={voice.deafened} onclick={toggleDeafen}>{@render slashed(I.headphones, voice.deafened)}</IconButton>
      {#if room?.kind !== 'dm'}
        {#if shares.mine}
          <ShareCard onsettings={() => (sharing = true)} />
        {:else}
          <IconButton icon={monitorUp} label="Share screen" tip="up" onclick={() => (sharing = true)} />
        {/if}
      {/if}
      {#if hasTv() && room?.kind !== 'dm'}
        <IconButton icon={tvIcon} label={tv.now ? 'Show the TV' : 'Turn on the TV'} tip="up" pressed={!!tv.now} onclick={showTv} />
      {/if}
      {#if canBring() && room?.kind !== 'dm'}
        <IconButton icon={gamepad} label={game.now ? 'Show the game' : 'Bring a game in'} tip="up" pressed={!!game.now} onclick={showGame} />
      {/if}
      {#if hasSoundboard()}<Soundboard />{/if}
      {#if voice.settings.pushToTalk.enabled}
        <!-- Both texts share one grid cell, so the pill keeps its width while the key goes down and up. Not a live region:
             it changes on every press, and the Mute state already speaks. -->
        <span class="ptt ml-1 grid h-7 shrink-0 items-center rounded-sm px-2 text-xs" class:held={voice.pttHeld}>
          <span class="col-start-1 row-start-1 flex items-center justify-center gap-1.5" class:invisible={!voice.pttHeld}><span class="dot" aria-hidden="true"></span>Talking</span>
          <span class="col-start-1 row-start-1" class:invisible={voice.pttHeld}>Push to talk: hold {key}</span>
        </span>
      {/if}

      <span class="mx-2 h-6 w-px shrink-0 bg-subtle" aria-hidden="true"></span>
      <ul class="flex shrink-0 items-center gap-1" aria-label="In this call">
        {#each people.slice(0, AVATARS) as p (p.user_id)}
          {@const s = voice.speaking.has(p.user_id)}
          <li class="peer" class:talking={s} class:muted={p.deafened || p.muted || p.force_muted}>
            <button type="button" class="who flex size-7 items-center justify-center rounded-full" title={p.name}
              onclick={(e) => togglePerson(p.user_id, e.currentTarget, 'top')}>
              <Avatar user={user(p)} size={20} speaking={s} />
              <span class="sr-only">{p.name}{s ? ', speaking' : ''}{p.deafened ? ', deafened' : p.muted || p.force_muted ? ', muted' : ''}</span>
            </button>
          </li>
        {/each}
        {#if people.length > AVATARS}<li class="px-1 text-xs text-fg-2 tabular-nums">+{people.length - AVATARS}</li>{/if}
      </ul>
      <span class="mx-2 h-6 w-px shrink-0 bg-subtle" aria-hidden="true"></span>

      <!-- The mode, on the right of the tray; a notice gets a line of its own below. -->
      <div class="fit min-w-0 flex-1 basis-0 px-2"><p class="truncate text-right text-xs text-fg-3" role="status" title={noise}>{noise}</p></div>
      {#if away}
        <a class="details flex h-8 shrink-0 items-center gap-1.5 rounded-md px-2 text-sm text-fg-2" href={href({ name: 'room', id: voice.joinedRoom ?? 0 })}><Icon d={I.monitor} />{M.sharing(away)}</a>
      {/if}
      <a class="details call-details flex h-8 shrink-0 items-center rounded-md px-2 text-sm text-fg-2" href={href({ name: 'settings', section: 'diagnostics' })}>Call details</a>
      <a class="details call-details-icon hidden size-8 shrink-0 items-center justify-center rounded-md text-fg-2" href={href({ name: 'settings', section: 'diagnostics' })} aria-label="Call details" data-tip="Call details" data-tip-up><Icon d={I.signal} /></a>
      <Button variant="danger-ghost" onclick={leave}><Icon d={I.phoneOff} />Leave</Button>
      <IconButton icon={small ? I.chevronUp : I.chevronDown} label={small ? 'Keep the call bar open' : 'Make the call bar small'} tip="up" data-tip-end onclick={() => setSmall(!small)} />
    </div>

    <!-- One status line, always the same height, so the bar does not jump when a notice comes and goes. The noise
         suppression mode stays at its end, so a force-muted user still sees it. -->
    {#if voice.error || notice || voice.offered}
    <div class="line flex h-7 min-w-0 items-center gap-2 px-4 text-xs text-fg-3">
      {#if voice.error}
        <p class="min-w-0 truncate text-danger" role="alert" title={voice.error}>{voice.error}</p>
      {:else if notice}
        <Status kind="warn"><span class="block truncate" title={notice}>{notice}</span></Status>
        {#if micLost || voice.micWarning === 'mic'}<button type="button" class="link" disabled={voice.retrying} onclick={retryMic}>Retry microphone</button>{/if}
      {:else if voice.offered}
        <p class="min-w-0 truncate text-fg-2" role="status">New microphone: {voice.offered.label || voice.offered.deviceId}</p>
        <button type="button" class="link" onclick={useOfferedMic}>Use it</button>
        <button type="button" class="link" onclick={dismissOffered}>Dismiss</button>
      {/if}
    </div>
    {/if}
    {/if}
  </section>
</div>
<svelte:document onvisibilitychange={visible} />
{#snippet slashed(d: string, on: boolean)}
  <svg class="shrink-0" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
    <path {d} /><path class="slash" class:on pathLength="1" d="M2 2L22 22" />
  </svg>
{/snippet}
{#if sharing}<ShareDialog edit={!!shares.mine} onclose={() => (sharing = false)} />{/if}

<style>
  /* The speaking ring's gap is drawn in the sidebar colour; in the tray it takes the pane's, on the pill its own. */
  .tray { --bg-sidebar: var(--bg-app); }
  .small { --bg-sidebar: var(--bg-raised); }
  /* Mute and deafen: the slash draws from the top left in --dur-slash and goes back the same way. Under reduced motion it
     switches at once (app.css). */
  .slash { stroke-dasharray: 1; stroke-dashoffset: 1; transition: stroke-dashoffset var(--dur-slash) var(--ease-out); }
  .slash.on { stroke-dashoffset: 0; }
  /* The hint over the mic: in with the pop pose, gone at once. */
  .bub { position: absolute; bottom: calc(100% + 8px); left: 50%; z-index: 51; padding: 2px 8px; border: 1px solid var(--danger-line); border-radius: var(--radius-sm); background: var(--bg-raised); color: var(--danger-fg); font-size: 12px; line-height: 16px; white-space: nowrap; pointer-events: none; opacity: 0; transform: translate(-50%, 4px); }
  .bub.on { opacity: 1; transform: translate(-50%, 0); transition: opacity var(--dur-2) var(--ease-out), transform var(--dur-2) var(--ease-out); }
  .shake { animation: shake var(--dur-shake) var(--ease-out) 1; }
  @media (prefers-reduced-motion: reduce) { .shake { animation: none; } } /* no shake at all: the hint still shows */
  @keyframes shake { 0%, 100% { transform: none; } 20% { transform: translateX(-3px); } 40% { transform: translateX(3px); } 60% { transform: translateX(-2px); } 80% { transform: translateX(1px); } }
  .ptt { background: var(--bg-element); border: 1px solid var(--line-subtle); color: var(--fg-2); }
  .ptt.held { color: var(--fg); }
  .dot { width: 6px; height: 6px; border-radius: 50%; background: var(--accent); }
  .who { transition: background-color var(--dur-1) var(--ease-out); }
  .pill { transition: background-color var(--dur-1) var(--ease-out); }
  .pill:hover { background: var(--bg-hover); }
  .who:hover, .details:hover { background: var(--bg-hover); }
  .details { transition: background-color var(--dur-1) var(--ease-out), color var(--dur-1) var(--ease-out); }
  .details:hover { color: var(--fg); }
  .line :global(.status.warn) { min-width: 0; margin: 0 -8px; padding: 2px 8px; font-size: 12px; line-height: 16px; }
  .line :global(.status .mark) { height: 16px; }
  /* The room's name and the mode take the free space only (flex: 1 1 0), so the mode gives up its width first. Under
     40 px they go: a cut "…" alone reads as a broken picture. */
  .fit, .tray { container-type: inline-size; }
  /* In a narrow bar Call details is an icon (the same name), so Leave and the size button keep their place. */
  @container (width < 680px) { .call-details { display: none; } .call-details-icon { display: flex; } }
  @container (width < 40px) { .fit > * { display: none; } }
  .link { flex-shrink: 0; color: var(--fg-2); text-decoration: underline; text-underline-offset: 2px; }
  .link:hover { color: var(--fg); }
</style>
