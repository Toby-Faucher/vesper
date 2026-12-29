<script lang="ts">
  import type { Tv } from '../lib/gen/Tv';
  import type { TvNav } from '../lib/gen/TvNav';
  import type { TvTab } from '../lib/gen/TvTab';
  import { arrowLeft, arrowRight, plus, rotateCw } from '../lib/share/icons';
  import { sendInput, sendText, sendTv, tv as store } from '../lib/tv/state.svelte';
  import { x, type IconPath } from '../lib/ui/icons';
  import Button from '../lib/ui/c/Button.svelte';
  import IconButton from '../lib/ui/c/IconButton.svelte';
  import YouTubeTerms from './YouTubeTerms.svelte';
  // The TV's one field (ADR 0024). For the person with the remote it is a browser's address bar, with the tabs and the buttons
  // above the picture; for the others it suggests. The server finds out what the text is.
  let { tv, mine, focus = false }: { tv: Tv; mine: boolean; focus?: boolean } = $props();

  // Nothing is on and the remote is mine: the field is where to start. Not out of another field someone is typing in, and
  // not where focusing it would bring up a phone's keyboard.
  $effect(() => {
    if (!focus || !field || !matchMedia('(pointer: fine)').matches) return;
    if (!document.activeElement?.closest('input, textarea, select, [contenteditable]')) field.focus({ preventScroll: true });
  });

  const on = $derived(mine && (tv.now?.kind === 'web' || tv.now?.kind === 'file') ? tv.now : null);
  const tabs = $derived(on && tv.tabs);
  let fresh = $state(false); // the tab that "+" made: it is here only until it has an address
  let typed = $state<string | null>(null); // null: the address of what is on
  let sent = '';
  let field = $state<HTMLInputElement>();
  const text = $derived(typed ?? (on && !fresh ? on.target.replace('https://', '') : ''));

  function go(e: SubmitEvent) {
    e.preventDefault();
    sent = text.trim();
    if (!sent) return;
    sendText(sent, fresh);
    typed = null;
    fresh = false;
    if (mine) document.querySelector<HTMLElement>('.hands')?.focus(); // as a browser: from here you use the page
  }
  // Refused: the words come back, to be corrected.
  $effect(() => {
    if (store.notice && sent) typed = sent;
  });
  $effect(() => {
    void tv; // taken
    sent = '';
  });
  function open() {
    fresh = true;
    typed = null;
    field?.focus();
  }
  function show(t: TvTab) {
    fresh = false;
    typed = null;
    if (!t.active) sendTv({ type: 'tv_tab', tab: t.id, to: 'show' });
  }
  const close = (t: TvTab) => sendTv({ type: 'tv_tab', tab: t.id, to: 'close' });
  const name = (t: TvTab) => t.title || t.url.replace(/^https?:\/\//, '') || 'New tab';
  const full = $derived(!!tabs && tabs.length >= tv.tabs_max);
  const hint = $derived(mine ? 'Search or type an address' : 'Suggest a website, a YouTube link or a search');
  const NAV: [TvNav, string, IconPath][] = [['back', 'Back', arrowLeft], ['forward', 'Forward', arrowRight], ['reload', 'Reload', rotateCw]];
</script>

{#snippet tab(label: string, active: boolean, pick: () => void, shut: () => void)}
  <li class="tab flex min-w-0 items-center rounded-md" class:active {@attach active && ((el) => void (el.parentElement!.scrollLeft = el.offsetLeft))}>
    <button type="button" class="min-w-0 flex-1 truncate py-1.5 pl-2.5 text-left text-xs" aria-current={active || undefined} title={label} onclick={pick} onauxclick={(e) => e.button === 1 && shut()}>{label}</button>
    <IconButton icon={x} label="Close {label}" onclick={shut} />
  </li>
{/snippet}

<div class="flex shrink-0 flex-col gap-1">
  {#if tabs}
    <div class="flex items-center gap-1">
      <ul class="relative flex min-w-0 gap-1 overflow-x-auto" aria-label="Tabs">
        {#each tabs as t (t.id)}{@render tab(name(t), t.active && !fresh, () => show(t), () => close(t))}{/each}
        {#if fresh}{@render tab('New tab', true, () => field?.focus(), () => (fresh = false))}{/if}
      </ul>
      <IconButton icon={plus} label={full ? `${tv.tabs_max} tabs at most. Close one first` : 'New tab'} tip data-tip-end disabled={full || fresh} onclick={open} />
    </div>
  {/if}
  <form class="flex items-center gap-1" aria-label={mine ? 'Address' : 'Suggest something'} onsubmit={go}>
    {#if on}{#each NAV as [to, label, icon] (to)}<IconButton {icon} {label} tip disabled={fresh} onclick={() => sendInput({ type: 'nav', to })} />{/each}{/if}
    {#if on && !tabs}<IconButton icon={x} label="Close page" tip onclick={() => sendInput({ type: 'nav', to: 'close_page' })} />{/if}
    <input
      bind:this={field} bind:value={() => text, (v) => (typed = v)} id="tv-field" class="control h-8 min-w-0 flex-1 px-2.5" type="text" inputmode="url" enterkeyhint={mine ? 'go' : 'send'}
      aria-label={hint} placeholder={hint}
      maxlength={1000} autocomplete="off" autocapitalize="off" spellcheck="false" list="tv-files" onfocus={(e) => e.currentTarget.select()}
      onkeydown={(e) => { if (e.key === 'Escape') { typed = null; fresh = false; e.currentTarget.blur(); } }} onblur={() => { if (on && !fresh) typed = null; }}
    />
    <datalist id="tv-files">{#each tv.files as f (f)}<option value={f}></option>{/each}</datalist>
    {#if !mine}<Button type="submit">Suggest</Button>{/if}
  </form>
  {#if tv.youtube && /youtu\.?be/i.test(typed ?? '')}<YouTubeTerms />{/if}
</div>

<style>
  .tab { flex: 0 1 auto; width: 200px; min-width: 88px; color: var(--fg-2); }
  .tab:hover { background: var(--bg-hover); }
  .active { background: var(--bg-selected); color: var(--fg); }
</style>
