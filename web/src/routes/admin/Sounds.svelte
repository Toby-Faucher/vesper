<script lang="ts">
  import { ApiFailure, api, errorText } from '../../lib/api';
  import type { Sound } from '../../lib/gen/Sound';
  import { session } from '../../lib/session.svelte';
  import { clipLength, clipUrl, uploadError } from '../../lib/sounds';
  import { loadSounds, sounds } from '../../lib/sounds.svelte';
  import Button from '../../lib/ui/c/Button.svelte';
  import Dialog from '../../lib/ui/c/Dialog.svelte';
  import Field from '../../lib/ui/c/Field.svelte';
  import TextInput from '../../lib/ui/c/TextInput.svelte';
  // Admin > Sounds (ADR 0018), for moderators and the owner, next to Members. The list is the soundboard's, which
  // sounds_changed keeps current. Who may add clips is the server's VESPER_SOUNDS_ADD; renaming and removing are moderators'.
  $effect(() => void loadSounds());
  const who = (id: string) => session.state.users[id]?.display_name ?? 'Someone who left';

  // Add a clip: a file and a name. The server transcodes it and says no with a reason.
  let file = $state<File | null>(null);
  let name = $state('');
  let adding = $state(false);
  let addError = $state('');
  let added = $state('');
  function picked(e: Event) {
    const f = (e.currentTarget as HTMLInputElement).files?.[0] ?? null;
    file = f;
    if (f && !name.trim()) name = f.name.replace(/\.[^.]*$/, '').replace(/[_-]+/g, ' ').trim().slice(0, 32);
  }
  async function add(e: SubmitEvent) {
    e.preventDefault();
    if (!file || adding) return;
    [adding, addError, added] = [true, '', ''];
    try {
      const s = await api<Sound>('POST', `/api/sounds?name=${encodeURIComponent(name)}`, file);
      [file, name, added] = [null, '', s.name];
      (e.currentTarget as HTMLFormElement).reset();
    } catch (err) {
      addError = err instanceof ApiFailure ? uploadError(err.status, err.detail) : errorText(err);
    } finally {
      adding = false;
    }
  }

  // A preview plays here only, never in a call.
  let preview: HTMLAudioElement | null = null;
  function hear(s: Sound) {
    preview?.pause();
    preview = new Audio(clipUrl(s));
    void preview.play().catch(() => (listError = 'This browser could not play the clip.'));
  }

  let busy = $state(0);
  let listError = $state('');
  let editing = $state<{ id: number; value: string } | null>(null);
  async function rename(e: SubmitEvent) {
    e.preventDefault();
    const ed = editing;
    if (!ed || busy) return;
    [busy, listError] = [ed.id, ''];
    try {
      await api<Sound>('PATCH', `/api/sounds/${ed.id}`, { name: ed.value });
      editing = null;
    } catch (err) {
      listError = err instanceof ApiFailure && err.status === 409 ? 'A clip with that name exists.' : err instanceof ApiFailure && err.status === 400 ? 'A name is 1 to 32 characters.' : errorText(err);
    } finally {
      busy = 0;
    }
  }
  let removing = $state<Sound | null>(null);
  async function remove(s: Sound) {
    [busy, listError] = [s.id, ''];
    try {
      await api('DELETE', `/api/sounds/${s.id}`);
    } catch (err) {
      listError = errorText(err);
    } finally {
      [busy, removing] = [0, null];
    }
  }
</script>

<div class="sections">
  {#if sounds.canAdd}
  <section role="group" aria-labelledby="sounds-new">
    <h3 id="sounds-new" class="text-base font-medium text-fg">Add a clip</h3>
    <form onsubmit={add} class="flex max-w-120 flex-col gap-3">
      <Field label="Audio file" help="Up to 5 seconds and 512 KB: mp3, wav, ogg, opus, flac or m4a. Silence at the ends is cut.">
        <input type="file" accept="audio/*,.mp3,.wav,.ogg,.opus,.flac,.m4a,.webm" required onchange={picked} class="text-sm text-fg-2" />
      </Field>
      <Field label="Name" help="1 to 32 characters. Everyone sees it on the board.">
        <div class="flex gap-2">
          <div class="min-w-0 flex-1"><TextInput bind:value={name} required maxlength={32} autocomplete="off" /></div>
          <Button type="submit" variant="primary" loading={adding} disabled={!file}>Add clip</Button>
        </div>
      </Field>
      {#if addError}
        <p role="alert" class="-mt-1 text-sm text-danger">{addError}</p>
      {:else}
        <p role="status" class="-mt-1 text-sm text-fg-2">{added ? `Added ${added}.` : ''}</p>
      {/if}
    </form>
  </section>
  {/if}
  <section role="group" aria-labelledby="sounds-list">
    <h3 id="sounds-list" class="text-base font-medium text-fg">Clips <span class="text-sm font-normal text-fg-3">{sounds.list.length} of 100</span></h3>
    {#if listError}<p role="alert" class="text-sm text-danger">{listError}</p>{/if}
    {#if !sounds.loaded}
      <p class="text-fg-2" role="status">{sounds.notice || 'Loading...'}</p>
    {:else if !sounds.list.length}
      <p class="text-fg-2">No clips yet. People in a call play them from the Sounds button.</p>
    {:else}
    <table class="tbl table-fixed" aria-labelledby="sounds-list">
      <thead>
        <tr><th scope="col">Name</th><th scope="col" class="w-20">Length</th><th scope="col" class="w-40">Added by</th><th class="w-64"><span class="sr-only">Actions</span></th></tr>
      </thead>
      <tbody>
        {#each sounds.list as s (s.id)}
          <tr data-sound={s.id}>
            <td>
              {#if editing?.id === s.id}
                <form onsubmit={rename} class="flex gap-2">
                  <input type="text" class="control h-8 w-full px-2.5" bind:value={editing.value} maxlength={32} required aria-label="Name for {s.name}" />
                  <Button type="submit" size="sm" loading={busy === s.id}>Save</Button>
                  <Button size="sm" variant="ghost" onclick={() => (editing = null)}>Cancel</Button>
                </form>
              {:else}
                <span class="truncate text-fg">{s.name}</span>
              {/if}
            </td>
            <td class="tabular-nums text-fg-2">{clipLength(s.duration_ms)}</td>
            <td class="truncate text-fg-2">{who(s.added_by)}</td>
            <td>
              <div class="flex justify-end gap-1">
                <Button size="sm" variant="ghost" onclick={() => hear(s)}>Play here</Button>
                {#if sounds.canManage && editing?.id !== s.id}
                  <Button size="sm" variant="ghost" onclick={() => (editing = { id: s.id, value: s.name })}>Rename</Button>
                  <Button size="sm" variant="danger-ghost" onclick={() => (removing = s)}>Remove</Button>
                {/if}
              </div>
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
    {/if}
  </section>
</div>

<Dialog open={!!removing} title={removing ? `Remove ${removing.name}?` : ''} onclose={() => (removing = null)}>
  <p>It goes from everyone's board at once. This cannot be undone.</p>
  {#snippet footer()}
    <Button variant="ghost" onclick={() => (removing = null)}>Cancel</Button>
    <Button variant="danger" loading={!!removing && busy === removing.id} onclick={() => removing && remove(removing)}>Remove</Button>
  {/snippet}
</Dialog>
