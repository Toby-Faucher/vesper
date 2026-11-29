<script lang="ts">
  // Makes a poll (feature polls): a question and 2 to 6 options, one line each, as the server checks.
  import { ApiFailure, errorText } from '../lib/api';
  import { sendPoll } from '../lib/polls';
  import * as I from '../lib/ui/icons';
  import { UI_MESSAGES as M } from '../lib/ui/messages';
  import Button from '../lib/ui/c/Button.svelte';
  import Dialog from '../lib/ui/c/Dialog.svelte';
  import Field from '../lib/ui/c/Field.svelte';
  import IconButton from '../lib/ui/c/IconButton.svelte';
  import TextInput from '../lib/ui/c/TextInput.svelte';

  let { roomId, open, onclose }: { roomId: number; open: boolean; onclose: () => void } = $props();

  let question = $state('');
  let options = $state(['', '']);
  let error = $state('');
  let busy = $state(false);
  const filled = $derived(options.map((o) => o.trim()).filter(Boolean));
  const ok = $derived(!!question.trim() && filled.length >= 2 && new Set(filled.map((o) => o.toLowerCase())).size === filled.length);

  function shut() {
    [question, options, error] = ['', ['', ''], ''];
    onclose();
  }

  async function submit(e: Event) {
    e.preventDefault();
    if (!ok || busy) return;
    busy = true;
    error = '';
    try {
      await sendPoll(roomId, question, filled);
      shut();
    } catch (err) {
      error = err instanceof ApiFailure && err.code === 'bad_request' ? M.pollBad : errorText(err);
    } finally {
      busy = false;
    }
  }
</script>

<Dialog {open} title="New poll" onclose={shut}>
  <form id="new-poll" class="flex flex-col gap-4" onsubmit={submit}>
    <Field label="Question">
      <TextInput bind:value={question} maxlength={200} autocomplete="off" />
    </Field>
    <fieldset class="flex flex-col gap-2">
      <legend class="mb-1.5 text-sm font-ui text-fg">Options</legend>
      {#each options as _, i (i)}
        <div class="flex items-center gap-2">
          <input class="control h-8 min-w-0 flex-1 px-2.5" aria-label="Option {i + 1}" maxlength="80" autocomplete="off" bind:value={options[i]} />
          {#if options.length > 2}
            <IconButton icon={I.x} label="Remove option {i + 1}" onclick={() => options.splice(i, 1)} />
          {/if}
        </div>
      {/each}
      {#if options.length < 6}
        <div><Button size="sm" variant="ghost" onclick={() => options.push('')}>Add option</Button></div>
      {/if}
    </fieldset>
    <p class="text-sm text-fg-2">One vote each. People can change their vote.</p>
    {#if error}<p class="text-sm text-danger" role="alert">{error}</p>{/if}
  </form>
  {#snippet footer()}
    <Button variant="ghost" onclick={shut}>Cancel</Button>
    <Button type="submit" variant="primary" form="new-poll" loading={busy} disabled={!ok}>Post poll</Button>
  {/snippet}
</Dialog>
