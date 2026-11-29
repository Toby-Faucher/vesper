<script lang="ts" module>
  import { emoji, emojiUrl } from '../lib/emoji.svelte';
  import { SETS, TABS, searchStd } from '../lib/emoji-sets';
  import { QUICK, loadRecentEmoji } from '../lib/emoji-recent';
  import { twemojiUrl } from '../lib/twemoji';

  // Each tab's icon (a Twemoji picture); Ours shows the group's first emoji instead, when there is one.
  const ICON: Record<string, string> = { Recent: '🕘', People: '😀', Nature: '🌿', Food: '🍕', Activities: '⚽', Things: '💡', Symbols: '❤️', Ours: '⭐' };
  /** The width to give the Popover around the picker: its 352 px plus the Popover's padding and border. */
  export const PICKER_POPOVER_WIDTH = 362;
  const VISIBLE = 63; // the cells the grid shows before a scroll: 9 columns by 7 rows
  let lastTab = ''; // the tab open when the picker last closed, for the next open (this page load)

  // Pictures fetched ahead of an open: each URL once per page load. The browser cache keeps them, so the cells draw at
  // once instead of blank.
  const fetched = new Set<string>();
  function fetchPic(url: string) {
    if (fetched.has(url)) return;
    fetched.add(url);
    const img = new Image();
    img.decoding = 'async';
    img.src = url;
  }
  const recentOrQuick = () => {
    const r = loadRecentEmoji();
    return r.length ? r : QUICK;
  };
  const picUrl = (e: string) => {
    const m = /^:([a-z0-9_]{2,32}):$/.exec(e);
    if (!m) return twemojiUrl(e);
    const c = emoji.list.find((x) => x.name === m[1]);
    return c ? emojiUrl(c) : null;
  };

  /** Starts fetching what the picker shows when it opens: the tab icons, the group's emoji, Recent, and the tab it opens
   * on. Call it on hover or focus of a button that opens the picker. Cheap after the first call. */
  export function preloadPicker(): void {
    const urls = [
      ...Object.values(ICON).map(twemojiUrl),
      ...emoji.list.map(emojiUrl),
      ...recentOrQuick().map(picUrl),
      ...(SETS[lastTab] ?? SETS.People).slice(0, VISIBLE).map((e) => twemojiUrl(e.ch)),
    ];
    for (const u of urls) if (u) fetchPic(u);
  }

  /** The other tabs, at idle once the picker is open, so switching tabs does not show blanks either. */
  function preloadRest() {
    const go = () => { for (const t of TABS) for (const e of SETS[t]) fetchPic(twemojiUrl(e.ch)); };
    if ('requestIdleCallback' in window) window.requestIdleCallback(go, { timeout: 2000 });
    else setTimeout(go, 300);
  }
</script>

<script lang="ts">
  // The emoji picker, for the composer and for reactions: "Ours" (the group's own emoji, feature custom_emoji) first, then
  // Recent and the standard tabs. The search matches names and words across every tab; a single symbol typed there can be
  // used as is. The foot names the emoji under the pointer and offers Add emoji to whoever may add one.
  // `verb` prefixes each cell's name ("React 👍"); `pressed` marks the reactions already given.
  import { session } from '../lib/session.svelte';
  import { pushRecentEmoji } from '../lib/emoji-recent';
  import * as I from '../lib/ui/icons';
  import Icon from '../lib/ui/c/Icon.svelte';
  import Emoji from '../lib/ui/c/Emoji.svelte';
  import AddEmoji from './AddEmoji.svelte';

  let { onpick, verb = '', pressed }: { onpick: (text: string) => void; verb?: string; pressed?: (e: string) => boolean } = $props();

  const tabs = $derived([...(emoji.on ? ['Ours'] : []), 'Recent', ...TABS]);
  let tab = $state(lastTab);
  const current = $derived(tabs.includes(tab) ? tab : tabs[0]);
  $effect(() => { lastTab = current; });
  let q = $state('');
  let hover = $state('');
  let adding = $state({ mounted: false, open: false });
  let recent = $state(recentOrQuick());
  const role = $derived(session.state.me?.user.role ?? 'member');
  const canAdd = $derived(emoji.on && (emoji.adders === 'members' || role !== 'member') && emoji.list.length < emoji.max);
  const query = $derived(q.trim().toLowerCase().replace(/^:|:$/g, ''));
  // A single symbol typed in the search (not a letter or a digit): offered first, so any emoji can be used.
  const typed = $derived.by(() => {
    const s = q.trim();
    const g = [...new Intl.Segmenter().segment(s)];
    return g.length === 1 && !/^[\p{L}\p{N}_:]$/u.test(s) ? s : '';
  });
  const ours = $derived(emoji.list.filter((e) => !query || e.name.includes(query)));
  // What the grid shows: `:name:` for the group's emoji, the character for the rest.
  const cells = $derived.by((): string[] => {
    if (query) return [...new Set([...(typed ? [typed] : []), ...ours.map((e) => `:${e.name}:`), ...searchStd(query)])];
    if (current === 'Ours') return emoji.list.map((e) => `:${e.name}:`);
    if (current === 'Recent') return recent.filter((e) => picUrl(e) !== null || !e.startsWith(':'));
    return SETS[current].map((e) => e.ch);
  });
  const custom = (e: string) => (e.startsWith(':') && e.length > 2 ? emoji.list.find((x) => `:${x.name}:` === e) : undefined);
  const words = new Map(Object.values(SETS).flat().map((e) => [e.ch, e.words[0]]));
  const nameOf = (e: string) => (custom(e) ? e : `${e} ${words.get(e) ?? ''}`.trim());

  function pick(e: string) {
    recent = pushRecentEmoji(e);
    onpick(e);
  }
  $effect(() => preloadRest());
</script>

<div class="picker">
  <label class="search">
    <Icon d={I.search} size={16} />
    <input class="min-w-0 flex-1 bg-transparent outline-none" placeholder="Search emoji or type a symbol" aria-label="Search emoji" bind:value={q} />
  </label>
  {#if !query}
    <div class="tabs" role="tablist" aria-label="Emoji groups">
      {#each tabs as t (t)}
        <button type="button" role="tab" aria-label={t} data-tip={t} aria-selected={t === current} class:on={t === current} onclick={() => (tab = t)}>
          {#if t === 'Ours' && emoji.list[0]}<img src={emojiUrl(emoji.list[0])} alt="" draggable="false" />{:else}<Emoji ch={ICON[t]} class="pemo" eager />{/if}
        </button>
      {/each}
    </div>
  {/if}
  <div class="grid" role="group" aria-label={query ? 'Results' : current}>
    {#each cells as x (x)}
      {@const c = custom(x)}
      <button type="button" class="cell" aria-label={verb ? `${verb} ${x}` : x} aria-pressed={pressed ? pressed(x) : undefined}
        onclick={() => pick(x)} onpointerenter={() => (hover = nameOf(x))} onfocus={() => (hover = nameOf(x))}>
        {#if c}<img src={emojiUrl(c)} alt="" draggable="false" />{:else}<Emoji ch={x} class="pemo" eager />{/if}
      </button>
    {:else}
      <p class="empty">{query ? 'No emoji with that name.' : current === 'Ours' ? 'No emoji of your own yet.' : 'Nothing here yet.'}</p>
    {/each}
  </div>
  <div class="foot">
    <span class="truncate text-fg">{hover}</span>
    {#if canAdd}
      <button type="button" class="add" onclick={() => (adding = { mounted: true, open: true })}><Icon d={I.upload} size={16} />Add emoji</button>
    {/if}
  </div>
</div>

{#if adding.mounted}
  <AddEmoji open={adding.open} onclose={() => (adding.open = false)} onadded={(n) => { tab = 'Ours'; hover = `:${n}:`; }} />
{/if}

<style>
  .picker { width: 352px; max-width: 100%; }
  .search { display: flex; height: 32px; align-items: center; gap: 8px; padding: 0 8px; border: 1px solid var(--line); border-radius: var(--radius); background: var(--bg-element); color: var(--fg-3); }
  .search input { color: var(--fg); }
  .search input:focus-visible { outline: none; } /* the field draws the focus */
  .search:focus-within { border-color: var(--focus); }
  .tabs { display: flex; gap: 2px; margin-top: 8px; padding-bottom: 8px; border-bottom: 1px solid var(--line-subtle); }
  .tabs button { display: flex; width: 32px; height: 28px; align-items: center; justify-content: center; border-radius: var(--radius-sm); }
  .tabs button:hover { background: var(--bg-hover); }
  .tabs button.on { background: var(--bg-selected); }
  .tabs img, .tabs :global(.pemo) { width: 18px; height: 18px; object-fit: contain; }
  .grid { display: grid; grid-template-columns: repeat(9, 1fr); gap: 2px; height: 240px; margin-top: 8px; overflow-y: auto; align-content: start; }
  .cell { display: flex; width: 36px; height: 36px; align-items: center; justify-content: center; border-radius: var(--radius); font-size: 22px; }
  .cell:hover, .cell:focus-visible, .cell[aria-pressed='true'] { background: var(--bg-hover); }
  .cell[aria-pressed='true'] { box-shadow: inset 0 0 0 1px var(--accent-line); }
  .cell img, .cell :global(.pemo) { width: 26px; height: 26px; object-fit: contain; transition: transform var(--dur-2) var(--ease-pop); }
  /* The emoji under the pointer (or keyboard focus) lifts a little; instant under reduced motion (app.css). */
  .cell:hover img, .cell:hover :global(.pemo), .cell:focus-visible img, .cell:focus-visible :global(.pemo) { transform: translateY(-2px) scale(1.15); }
  .empty { grid-column: 1 / -1; padding: 16px 4px; color: var(--fg-3); }
  .foot { display: flex; height: 28px; align-items: center; justify-content: space-between; gap: 8px; margin-top: 8px; padding-top: 8px; border-top: 1px solid var(--line-subtle); box-sizing: content-box; }
  .add { display: inline-flex; align-items: center; gap: 6px; height: 24px; padding: 0 6px; border-radius: var(--radius-sm); color: var(--fg-2); white-space: nowrap; }
  .add:hover { color: var(--fg); background: var(--bg-hover); }
</style>
