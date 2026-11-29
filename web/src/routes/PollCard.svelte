<script lang="ts">
  // A poll in the timeline (feature polls): the question, one row per option with a bar of its share, and the count.
  // Your vote is marked with the accent line and a check (the selection marker). Click an option to vote or change your
  // vote; click yours again to take it back. Bars move live as `poll_updated` arrives. Names and text are untrusted:
  // text nodes only.
  import type { Poll } from '../lib/gen/Poll';
  import * as I from '../lib/ui/icons';
  import Icon from '../lib/ui/c/Icon.svelte';

  let { poll, myId, names, onvote }: {
    poll: Poll;
    myId: string;
    names: (ids: string[]) => string;
    /** Sends the vote (an option, or null to take yours back); the row shows any error. */
    onvote: (option: number | null) => Promise<unknown>;
  } = $props();

  const total = $derived(poll.options.reduce((n, o) => n + o.voters.length, 0));
  const mine = $derived(poll.options.findIndex((o) => o.voters.includes(myId)));
  const pct = (n: number) => (total ? Math.round((n * 100) / total) : 0);
  let busy = $state(false);

  async function pick(i: number) {
    if (busy) return;
    busy = true;
    try {
      await onvote(i === mine ? null : i);
    } finally {
      busy = false;
    }
  }
</script>

<div class="poll" role="group" aria-label="Poll: {poll.question}">
  <p class="q"><Icon d={I.poll} size={16} /><span class="min-w-0 break-words">{poll.question}</span></p>
  {#each poll.options as o, i (i)}
    {@const n = o.voters.length}
    <button type="button" class="opt" class:mine={i === mine} aria-pressed={i === mine} aria-busy={busy || undefined}
      title={n ? names(o.voters) : undefined} onclick={() => pick(i)}>
      <i class="bar" style:width="{pct(n)}%"></i>
      {#if i === mine}<span class="ck"><Icon d={I.check} size={16} /></span>{/if}
      <span class="min-w-0 flex-1 truncate text-left">{o.text}</span>
      <span class="p tabular-nums">{n} · {pct(n)}%</span>
    </button>
  {/each}
  <p class="ft">
    <span class="tabular-nums">{total} {total === 1 ? 'vote' : 'votes'}</span>
    <span>{mine >= 0 ? 'You voted. Click another to change.' : 'Click an option to vote.'}</span>
  </p>
</div>

<style>
  .poll { width: min(420px, 100%); margin-top: 6px; padding: 12px 14px; border: 1px solid var(--line); border-radius: var(--radius-lg); background: var(--bg-raised); }
  .q { display: flex; align-items: center; gap: 8px; color: var(--fg); font-size: 14px; font-weight: var(--weight-strong); }
  .q :global(svg) { flex: none; color: var(--fg-3); }
  .opt { position: relative; display: flex; width: 100%; height: 32px; align-items: center; gap: 8px; margin-top: 8px; padding: 0 10px; overflow: hidden; border: 1px solid var(--line-subtle); border-radius: var(--radius); color: var(--fg); font-size: 13px; }
  .opt:hover { border-color: var(--line-strong); }
  .opt > :not(.bar) { position: relative; }
  .bar { position: absolute; inset: 0 auto 0 0; background: var(--bg-selected); transition: width var(--dur-3) var(--ease-out); }
  .opt.mine { border-color: var(--accent-line); }
  .opt.mine .bar { background: var(--accent-subtle); }
  .ck { display: inline-flex; color: var(--accent-fg); }
  .p { color: var(--fg-2); }
  .ft { display: flex; gap: 12px; margin-top: 8px; color: var(--fg-3); font-size: 12px; }
  @media (prefers-reduced-motion: reduce) { .bar { transition: none; } }
</style>
