<script lang="ts">
  import * as I from '../lib/ui/icons';
  import type { Tv } from '../lib/gen/Tv';
  import type { TvItem } from '../lib/gen/TvItem';
  import type { TvKind } from '../lib/gen/TvKind';
  import { inRoom } from '../lib/peers';
  import { session } from '../lib/session.svelte';
  import { tv as tvIcon } from '../lib/share/icons';
  import { sendTv, tv as store } from '../lib/tv/state.svelte';
  import { voice } from '../lib/voice.svelte';
  import Button from '../lib/ui/c/Button.svelte';
  import Icon from '../lib/ui/c/Icon.svelte';
  import IconButton from '../lib/ui/c/IconButton.svelte';
  import Select from '../lib/ui/c/Select.svelte';
  import Status from '../lib/ui/c/Status.svelte';
  import TextInput from '../lib/ui/c/TextInput.svelte';
  import TvCountdown from './TvCountdown.svelte';
  import TvScreen from './TvScreen.svelte';
  import TvYouTube from './TvYouTube.svelte';
  import YouTubeTerms from './YouTubeTerms.svelte';
  // The call's TV (ADR 0022), beside the chat: what is on, the remote, and the list people vote on. The server decides
  // everything; a button hidden here is one it would refuse. Controls sit under the picture, never on it.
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
  const can = $derived<Record<TvKind, boolean>>({ youtube: tv.youtube, web: tv.browser, file: tv.browser && tv.files.length > 0, countdown: true });
  const kinds = $derived((['youtube', 'web', 'file', 'countdown'] as const).filter((k) => can[k]));
  let picked = $state<TvKind>('countdown');
  const kind = $derived(can[picked] ? picked : 'countdown'); // the TV's machine can go away
  let title = $state('');
  let target = $state('');
  function suggest(e: SubmitEvent) {
    e.preventDefault();
    sendTv({ type: 'tv_suggest', kind, target, title });
    title = target = '';
  }
  const LINK: Partial<Record<TvKind, string>> = { countdown: 'https:// link (optional)', web: 'https:// address', youtube: 'Link to a YouTube video' };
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

<section class="tv flex min-h-0 min-w-0 flex-1 flex-col gap-3 overflow-y-auto px-4 pt-2 pb-3" aria-label="Vesper TV">
  <div class="flex min-h-8 shrink-0 flex-wrap items-center gap-x-2 text-xs text-fg-2">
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
    <span class="ml-auto flex items-center">
      {#if mine || !tv.holder || staff}<Button variant="danger-ghost" size="sm" onclick={() => sendTv({ type: 'tv_off' })}>Turn off</Button>{/if}
      <Button variant="ghost" size="sm" onclick={() => (store.open = false)}>Hide</Button>
    </span>
  </div>

  {#if store.notice}<Status kind="error">{store.notice}</Status>{/if}

  {#if tv.now?.kind === 'countdown'}
    <TvCountdown item={tv.now} clock={tv.clock} at={store.at} {mine} holder={tv.holder ? name(tv.holder) : ''} />
  {:else if tv.now?.kind === 'web' || tv.now?.kind === 'file'}
    <TvScreen userId={tv.screen} {mine} />
  {:else if tv.now}
    {#key tv.now.id}<TvYouTube item={tv.now} clock={tv.clock} at={store.at} {mine} />{/key}
  {:else}
    <div class="screen flex shrink-0 flex-col items-center justify-center gap-1 rounded-md border border-subtle text-center">
      <p class="text-sm text-fg-2">Nothing is on.</p>
      <p class="text-xs text-fg-3">Suggest something below. It opens when more than half of the call votes for it.</p>
    </div>
  {/if}
  {#if tv.now && mine}<div class="flex shrink-0"><Button size="sm" onclick={() => sendTv({ type: 'tv_close' })}>Close "{tv.now.title}"</Button></div>{/if}

  <form class="flex shrink-0 flex-wrap items-center gap-2" aria-label="Suggest something" onsubmit={suggest}>
    {#if kinds.length > 1}
      <Select aria-label="What it is" bind:value={() => kind, (k) => { picked = k; target = ''; }}>{#each kinds as k (k)}<option value={k}>{KINDS[k]}</option>{/each}</Select>
    {/if}
    <div class="min-w-40 flex-1"><TextInput aria-label="What to watch" placeholder={kind === 'countdown' ? 'What to watch, for example a show and episode' : 'Name (optional)'} maxlength={120} required={kind === 'countdown'} bind:value={title} /></div>
    <div class="min-w-40 flex-1">
      {#if kind === 'file'}
        <Select aria-label="File" required bind:value={target}><option value="">Pick a video</option>{#each tv.files as f (f)}<option value={f}>{f}</option>{/each}</Select>
      {:else}
        <TextInput aria-label="Link" placeholder={LINK[kind] ?? 'Link'} maxlength={1000} required={kind !== 'countdown'} bind:value={target} />
      {/if}
    </div>
    <Button type="submit">Suggest</Button>
  </form>
  {#if !tv.youtube}<p class="shrink-0 text-xs text-fg-3">YouTube is switched off on this server.</p>{:else if kind === 'youtube' && tv.now?.kind !== 'youtube'}<YouTubeTerms />{/if}

  {#if ranked.length}<ul class="shrink-0" aria-label="Suggestions">{#each ranked as i (i.id)}{@render row(i)}{/each}</ul>{/if}
</section>

<style>
  /* RoomView's row: the chat becomes a column beside the TV. */
  :global(div):has(> .tv) { flex-direction: row; }
  .tv ~ :global(#room-chat) { flex: none; width: 340px; min-width: 260px; border-left: 1px solid var(--line-subtle); }
  .tv { min-width: 360px; }
  .screen { aspect-ratio: 16 / 9; max-height: 55vh; background: var(--bg-raised); }
</style>
