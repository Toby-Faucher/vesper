<script lang="ts">
  import { chat } from '../lib/chat.svelte';
  import { sharersIn } from '../lib/peers';
  import { session } from '../lib/session.svelte';
  import { tv as icon } from '../lib/share/icons';
  import { game } from '../lib/game/state.svelte';
  import { shares } from '../lib/share/state.svelte';
  import { tv } from '../lib/tv/state.svelte';
  import { voice } from '../lib/voice.svelte';
  import Button from '../lib/ui/c/Button.svelte';
  import Icon from '../lib/ui/c/Icon.svelte';
  import GameBar from './GameBar.svelte';
  import SharePanel from './SharePanel.svelte';
  import TvPanel from './TvPanel.svelte';
  // What my call shows on its room's page, beside the chat: the screens shared in it, and its TV. A hidden TV is one row.
  // Hidden or on another page, the TV's panel is gone, and a player in it stops.
  // The TV's own picture is in its panel.
  const ids = $derived(sharersIn(session.state.voice, voice.joinedRoom, voice.userId).filter((id) => id !== tv.now?.screen));
  // In Grid and Focus the open share panel leaves the chat in a drawer (SharePanel.svelte). Shut, nobody sees it.
  const drawerShut = $derived(shares.panelOpen && shares.layout !== 'dock' && !shares.chatOpen && ids.some((id) => !shares.hidden.has(id)));
  $effect(() => {
    chat.drawerShut = drawerShut;
    return () => (chat.drawerShut = false);
  });
</script>

{#if ids.length}<SharePanel {ids} />{/if}
{#if game.now}<GameBar game={game.now} />{/if}
{#if game.notice}<p class="shrink-0 px-4 pt-1 text-xs text-danger" role="alert">{game.notice}</p>{/if}
{#if tv.now && tv.open}
  <TvPanel tv={tv.now} />
{:else if tv.now}
  <div class="flex min-h-9 shrink-0 items-center gap-1.5 px-4 pt-2 text-xs text-fg-3">
    <Icon d={icon} />The TV is on{tv.now.now ? `: ${tv.now.now.title}` : ''}
    <Button variant="ghost" size="sm" onclick={() => (tv.open = true)}>Show</Button>
  </div>
{/if}
