<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { HTMLButtonAttributes } from 'svelte/elements';
  // Primary is the amber fill: at most one per view. Call is the primary for Join voice: the accent as a gradient, a
  // heavier icon, and a soft glow on hover. The rest of the attributes (aria-*, data-*) pass through.
  // `loading`: a spinner over the hidden label (same width), aria-busy, and clicks do nothing. It stays focusable (not
  // disabled), so keyboard focus is not lost while a send or a save runs.
  // Primary, call and secondary buttons carry a soft light under the pointer (3.0 motion, idea 2): --x and --y follow it
  // while hovered; nothing runs at rest. aria-disabled="true" looks disabled and ignores
  // clicks the same way, for a button that must stay focusable (Join voice while offline).
  let {
    variant = 'secondary',
    size = 'md',
    type = 'button',
    loading = false,
    el = $bindable(null),
    children,
    onclick,
    ...rest
  }: {
    variant?: 'primary' | 'call' | 'secondary' | 'ghost' | 'danger' | 'danger-ghost';
    size?: 'sm' | 'md';
    loading?: boolean;
    el?: HTMLButtonElement | null; // bind:el to anchor a Popover or Menu
    children: Snippet;
  } & HTMLButtonAttributes = $props();
</script>

<button
  bind:this={el}
  {type}
  {...rest}
  class="btn {variant} {size}"
  aria-busy={loading || undefined}
  aria-disabled={loading || rest['aria-disabled']}
  onpointermove={(e) => { const r = e.currentTarget.getBoundingClientRect(); e.currentTarget.style.setProperty('--x', `${e.clientX - r.left}px`); e.currentTarget.style.setProperty('--y', `${e.clientY - r.top}px`); }}
  onclick={(e) => (loading || String(rest['aria-disabled']) === 'true' ? e.preventDefault() : onclick?.(e))}
>
  <span class="label">{@render children()}</span>
  {#if loading}
    <svg class="spin" width="16" height="16" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <circle cx="8" cy="8" r="6" stroke="currentColor" stroke-opacity="0.3" stroke-width="2" />
      <path d="M14 8a6 6 0 0 0-6-6" stroke="currentColor" stroke-width="2" stroke-linecap="round" />
    </svg>
  {/if}
</button>

<style>
  .btn {
    position: relative;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    border: 1px solid transparent;
    border-radius: var(--radius);
    font-weight: var(--weight-ui);
    white-space: nowrap;
    user-select: none;
    transition: background-color var(--dur-1) var(--ease-out), border-color var(--dur-1) var(--ease-out), color var(--dur-1) var(--ease-out), transform var(--dur-1) var(--ease-out);
  }
  /* The light under the pointer: on hover only, under the label (the button is isolated). Reduced motion: none. */
  .btn { isolation: isolate; }
  .primary::before, .call::before, .secondary::before {
    content: ''; position: absolute; inset: -1px; z-index: -1; border-radius: inherit; pointer-events: none; opacity: 0;
    background: radial-gradient(120px circle at var(--x, 50%) var(--y, 50%), var(--btn-light), transparent 70%);
    transition: opacity var(--dur-2) var(--ease-out);
  }
  .secondary::before { background: radial-gradient(110px circle at var(--x, 50%) var(--y, 50%), var(--btn-light-line), transparent 70%); }
  .btn:hover:enabled:not([aria-disabled='true'])::before { opacity: 1; }
  .secondary:hover:enabled:not([aria-disabled='true']) { border-color: var(--accent-line); }
  @media (prefers-reduced-motion: reduce) { .btn::before { display: none; } }
  /* Press feedback, plain CSS like hover: the button sinks a little while held. */
  @media (prefers-reduced-motion: no-preference) { .btn:active:enabled:not([aria-disabled='true']) { transform: scale(0.97); } }
  .md { height: 32px; padding: 0 12px; }
  .sm { height: 28px; padding: 0 8px; }
  .primary { background: var(--accent); color: var(--on-accent); }
  .primary:hover:enabled { background: var(--accent-hover); }
  /* Both ends pass the accent's text rule (--on-accent on --accent and on --accent-hover), so every point between does. */
  .call { background: linear-gradient(135deg, var(--accent-hover), var(--accent)); color: var(--on-accent); transition-property: background-color, border-color, color, transform, box-shadow; transition-duration: var(--dur-2); }
  .call :global(svg) { stroke-width: 2.25; }
  .call:hover:enabled:not([aria-disabled='true']) { box-shadow: 0 0 0 1px color-mix(in oklab, var(--accent) 35%, transparent), 0 0 16px 2px color-mix(in oklab, var(--accent) 45%, transparent); }
  .secondary { background: var(--bg-element); border-color: var(--line); color: var(--fg); }
  .secondary:hover:enabled { background: var(--bg-hover); border-color: var(--line-strong); }
  .ghost { color: var(--fg-2); }
  .ghost:hover:enabled { background: var(--bg-hover); color: var(--fg); }
  .danger { background: var(--danger-solid); color: var(--on-danger); }
  .danger:hover:enabled { background: color-mix(in oklab, var(--danger-solid), var(--fg) 8%); }
  .danger-ghost { color: var(--danger-fg); }
  .danger-ghost:hover:enabled { background: var(--danger-subtle); }
  .label { display: contents; }
  [aria-busy] { cursor: progress; }
  [aria-busy] .label { visibility: hidden; }
  .spin { position: absolute; inset: 0; margin: auto; animation: spin 0.8s linear infinite; }
  @keyframes spin { to { transform: rotate(1turn); } }
  .btn:disabled, .btn[aria-disabled='true']:not([aria-busy]) { cursor: not-allowed; background: var(--bg-element); border-color: var(--line-subtle); color: var(--fg-disabled); }
  .ghost:disabled { background: none; border-color: transparent; }
</style>
