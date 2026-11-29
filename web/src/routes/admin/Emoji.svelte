<script lang="ts">
  // Admin > Emoji: the group's own emoji, up to 200. Moderators and the owner delete any; who may add is the server's
  // VESPER_EMOJI_ADD (members add from the composer's picker too). The list is the one emoji_changed keeps current.
  import { errorText } from '../../lib/api';
  import { emoji, emojiUrl } from '../../lib/emoji.svelte';
  import { deleteEmoji } from '../../lib/emoji-edit';
  import { session } from '../../lib/session.svelte';
  import { UI_MESSAGES as M } from '../../lib/ui/messages';
  import Button from '../../lib/ui/c/Button.svelte';
  import Dialog from '../../lib/ui/c/Dialog.svelte';
  import AddEmoji from '../AddEmoji.svelte';

  const name = (id: string) => session.state.users[id]?.display_name ?? 'Someone';
  const day = (ms: number) => new Date(ms).toLocaleDateString(undefined, { day: 'numeric', month: 'short', year: 'numeric' });
  let adding = $state({ mounted: false, open: false });
  let removing = $state<string | null>(null);
  let busy = $state(false);
  let error = $state('');

  async function remove() {
    if (!removing || busy) return;
    busy = true;
    error = '';
    try {
      await deleteEmoji(removing);
      emoji.list = emoji.list.filter((e) => e.name !== removing);
      removing = null;
    } catch (err) {
      error = errorText(err) || M.emojiDeleteFailed;
    } finally {
      busy = false;
    }
  }
</script>

{#if !emoji.on}
  <p class="text-sm text-fg-2">{M.emojiOff}</p>
{:else}
  <div class="mb-4 flex items-center gap-4">
    <p class="flex-1 text-sm text-fg-2">
      <span class="tabular-nums">{emoji.list.length} of {emoji.max}</span>.
      {emoji.adders === 'members' ? 'Anyone can add one.' : 'Moderators and the owner can add one.'} Use one as <code>:name:</code>.
    </p>
    <Button variant="primary" disabled={emoji.list.length >= emoji.max} onclick={() => (adding = { mounted: true, open: true })}>Add emoji</Button>
  </div>
  {#if !emoji.list.length}
    <p class="text-sm text-fg-2">{M.emojiEmpty}</p>
  {:else}
    <table class="tbl whitespace-nowrap">
      <thead><tr><th scope="col"><span class="sr-only">Picture</span></th><th scope="col">Name</th><th scope="col">Added by</th><th scope="col">Added</th><th><span class="sr-only">Actions</span></th></tr></thead>
      <tbody>
        {#each emoji.list as e (e.name)}
          <tr>
            <td><img class="pic" src={emojiUrl(e)} alt="" /></td>
            <td class="font-mono text-fg">:{e.name}:</td>
            <td>{name(e.added_by)}</td>
            <td class="tabular-nums">{day(e.created_at)}</td>
            <td class="text-right"><Button size="sm" variant="danger-ghost" onclick={() => ([removing, error] = [e.name, ''])}>Delete</Button></td>
          </tr>
        {/each}
      </tbody>
    </table>
  {/if}
{/if}

{#if adding.mounted}
  <AddEmoji open={adding.open} onclose={() => (adding.open = false)} />
{/if}

<Dialog open={removing !== null} title="Delete :{removing ?? ''}:?" onclose={() => (removing = null)}>
  <p>It goes from the picker for everyone. Messages and reactions that use it show its name instead.</p>
  {#if error}<p role="alert" class="mt-2 text-sm text-danger">{error}</p>{/if}
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (removing = null)}>Cancel</Button>
    <Button variant="danger" loading={busy} onclick={remove}>Delete</Button>
  {/snippet}
</Dialog>

<style>
  .pic { width: 28px; height: 28px; object-fit: contain; }
</style>
