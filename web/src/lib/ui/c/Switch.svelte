<script lang="ts">
  import type { HTMLInputAttributes } from 'svelte/elements';
  // A checkbox with role="switch", drawn as a 28x16 track; the label sits left of it on one row, `help` under the label, `tag` a
  // small mark after it (a beta).
  let {
    checked = $bindable(false),
    label,
    help,
    tag,
    ...rest
  }: { checked?: boolean; label: string; help?: string; tag?: string } & Omit<HTMLInputAttributes, 'checked' | 'type' | 'role'> = $props();
  const id = $props.id();
</script>

<div>
  <label class="flex min-h-8 items-center justify-between gap-4 text-sm text-fg has-disabled:text-fg-disabled">
    <span>{label}{#if tag}<span class="tag">{tag}</span>{/if}</span>
    <input type="checkbox" role="switch" aria-describedby={help ? `${id}-help` : undefined} {...rest} bind:checked />
  </label>
  {#if help}<p id="{id}-help" class="-mt-1 pr-11 text-xs text-fg-2">{help}</p>{/if}
</div>

<style>
  .tag { margin-left: 8px; padding: 1px 6px; border: 1px solid var(--accent-line); border-radius: var(--radius-sm); color: var(--accent-fg); font-size: 12px; line-height: 16px; }
  /* The knob springs (3.0 motion, idea 8): it stretches toward its way while held and overshoots a little as it lands
     (--ease-pop over --dur-spring). Reduced motion: it moves at once (app.css). */
  input {
    position: relative;
    flex-shrink: 0;
    width: 28px;
    height: 16px;
    margin: 0;
    border-radius: 8px;
    background: var(--bg-selected);
    box-shadow: inset 0 0 0 1px var(--line-strong);
    appearance: none;
    cursor: pointer;
    transition: background-color var(--dur-2) var(--ease-out);
  }
  input::before {
    content: '';
    position: absolute;
    top: 2px;
    left: 2px;
    width: 12px;
    height: 12px;
    border-radius: 6px;
    background: var(--fg-2);
    transition: transform var(--dur-spring) var(--ease-pop), width var(--dur-stretch) var(--ease-out), background-color var(--dur-2) var(--ease-out);
  }
  input:active:enabled::before { width: 15px; }
  input:checked { background: var(--accent); box-shadow: none; }
  input:checked::before { background: var(--on-accent); transform: translateX(12px); }
  input:checked:active:enabled::before { transform: translateX(9px); }
  input:disabled { cursor: not-allowed; opacity: 0.5; }
  /* On and locked (always on): neutral, so the amber stays for what you can change. */
  input:checked:disabled { background: var(--bg-selected); box-shadow: inset 0 0 0 1px var(--line-strong); }
  input:checked:disabled::before { background: var(--fg-2); }
</style>
