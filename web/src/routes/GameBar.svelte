<script lang="ts">
  import type { Game } from '../lib/gen/Game';
  import { canBring, game as store, sendGame } from '../lib/game/state.svelte';
  import { session } from '../lib/session.svelte';
  import { gamepad } from '../lib/share/icons';
  import { voice } from '../lib/voice.svelte';
  import Button from '../lib/ui/c/Button.svelte';
  import Icon from '../lib/ui/c/Icon.svelte';
  // The game in the call (ADR 0026), one row: who has the pad, and for whoever brought it in, who gets it. Its picture is a
  // shared screen like any other, above this row.
  let { game }: { game: Game } = $props();

  const name = (id: string) => (id === voice.userId ? 'You' : (session.state.users[id]?.display_name ?? 'Someone'));
  const host = $derived(game.host === voice.userId);
  const mine = $derived(game.player === voice.userId);
  const has = (id: string) => `${name(id)} ${id === voice.userId ? 'have' : 'has'} the pad.`;
</script>

<section class="flex min-h-9 shrink-0 flex-wrap items-center gap-x-1.5 gap-y-1 px-4 pt-2 text-xs text-fg-2" aria-label="Game night">
  <Icon d={gamepad} />
  <span role="status">{!game.screen ? 'The game is coming.' : game.player ? has(game.player) : 'Nobody has the pad.'}</span>
  {#if mine}<span class="text-fg-3" role="status">{store.pad ? `Playing with ${store.pad}.` : 'Connect a gamepad and press a button on it.'}</span>{/if}
  {#if mine || (game.player && (host || canBring()))}
    <Button variant="ghost" size="sm" onclick={() => sendGame({ type: 'game_pad', user_id: null })}>{mine ? 'Give the pad back' : 'Take the pad back'}</Button>
  {/if}
  {#if host && game.screen}
    {#each game.able.filter((id) => id !== game.player) as id (id)}
      <Button variant="ghost" size="sm" onclick={() => sendGame({ type: 'game_pad', user_id: id })}>{id === voice.userId ? 'Play yourself' : `Give ${name(id)} the pad`}</Button>
    {/each}
  {/if}
  {#if host || canBring()}<Button variant="ghost" size="sm" onclick={() => sendGame({ type: 'game_off' })}>Turn off the game</Button>{/if}
</section>
