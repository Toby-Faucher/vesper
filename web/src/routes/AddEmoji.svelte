<script lang="ts">
  // Adds one of the group's own emoji: pick a picture, name it, save. The picture is scaled down to fit 128 px here,
  // so the server gets a small still file. From the emoji picker's foot and from Admin > Emoji.
  import { ApiFailure, errorText } from '../lib/api';
  import { EMOJI_NAME, addEmoji, emojiName, emojiPicture } from '../lib/emoji-edit';
  import { UI_MESSAGES as M } from '../lib/ui/messages';
  import Button from '../lib/ui/c/Button.svelte';
  import Dialog from '../lib/ui/c/Dialog.svelte';
  import Field from '../lib/ui/c/Field.svelte';
  import TextInput from '../lib/ui/c/TextInput.svelte';

  let { open, onclose, onadded }: { open: boolean; onclose: () => void; onadded?: (name: string) => void } = $props();

  let picture = $state<Blob | null>(null);
  let preview = $state('');
  let name = $state('');
  let error = $state('');
  let busy = $state(false);
  const ok = $derived(!!picture && EMOJI_NAME.test(name) && !busy);

  function reset() {
    if (preview) URL.revokeObjectURL(preview);
    [picture, preview, name, error] = [null, '', '', ''];
  }

  async function pick(file: File | undefined) {
    if (!file) return;
    error = '';
    try {
      const p = await emojiPicture(file);
      if (preview) URL.revokeObjectURL(preview);
      [picture, preview] = [p, URL.createObjectURL(p)];
      if (!name) name = emojiName(file.name);
    } catch (err) {
      const why = err instanceof Error ? err.message : '';
      error = why === 'type' ? M.pictureType : why === 'large' ? M.pictureTooLarge : M.pictureUnreadable;
    }
  }

  async function save(e: Event) {
    e.preventDefault();
    if (!picture) return;
    if (!EMOJI_NAME.test(name)) {
      error = M.emojiName;
      return;
    }
    busy = true;
    error = '';
    try {
      const added = await addEmoji(name, picture);
      onadded?.(added.name);
      reset();
      onclose();
    } catch (err) {
      error =
        err instanceof ApiFailure && err.code === 'conflict' ? M.emojiTaken
        : err instanceof ApiFailure && err.code === 'too_large' ? M.pictureTooLarge
        : err instanceof ApiFailure && err.code === 'bad_request' ? M.emojiRefused
        : errorText(err);
    } finally {
      busy = false;
    }
  }
</script>

<Dialog {open} title="Add emoji" onclose={() => { reset(); onclose(); }}>
  <form id="add-emoji" class="flex flex-col gap-4" onsubmit={save}>
    <div class="flex items-center gap-4">
      <div class="well">{#if preview}<img src={preview} alt="" />{/if}</div>
      <label class="pickfile">
        Choose a picture
        <input type="file" accept="image/png,image/jpeg,image/webp,image/gif" class="sr-only"
          onchange={(e) => { void pick(e.currentTarget.files?.[0]); e.currentTarget.value = ''; }} />
      </label>
    </div>
    <Field label="Name" help="Used as :name: in messages." error={error && error === M.emojiName ? error : undefined}>
      <TextInput bind:value={name} maxlength={32} autocomplete="off" spellcheck="false"
        oninput={() => (name = name.toLowerCase())} />
    </Field>
    {#if error && error !== M.emojiName}<p class="text-sm text-danger" role="alert">{error}</p>{/if}
  </form>
  {#snippet footer()}
    <Button variant="ghost" onclick={() => { reset(); onclose(); }}>Cancel</Button>
    <Button type="submit" variant="primary" form="add-emoji" loading={busy} disabled={!ok}>Add</Button>
  {/snippet}
</Dialog>

<style>
  .well { display: flex; width: 56px; height: 56px; align-items: center; justify-content: center; border: 1px dashed var(--line); border-radius: var(--radius); background: var(--bg-element); }
  .well img { max-width: 40px; max-height: 40px; }
  .pickfile { display: inline-flex; height: 32px; align-items: center; padding: 0 12px; border: 1px solid var(--line); border-radius: var(--radius); color: var(--fg); cursor: pointer; }
  .pickfile:hover { background: var(--bg-hover); }
  .pickfile:focus-within { outline: 2px solid var(--focus); outline-offset: 2px; }
</style>
