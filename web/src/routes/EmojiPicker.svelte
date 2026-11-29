<script lang="ts" module>
  // A small set of common emoji per tab: enough for a group chat without shipping a full emoji table.
  const SETS: Record<string, string[]> = {
    People: '😀 😂 🙂 😉 😍 🥰 😎 🤔 😅 😭 😤 😴 🙃 😬 🤯 🥳 👍 👎 👏 🙌 🙏 💪 👀 🤝 👋 ✌️ 🤞 🫡 💀 🤡 🫠 🙈'.split(' '),
    Nature: '🐶 🐱 🦊 🐻 🐼 🐸 🐙 🦄 🐝 🌱 🌵 🌲 🌸 🌻 🍄 🌙 ⭐ ☀️ 🌈 ⚡ ❄️ 🔥 🌊 💧'.split(' '),
    Food: '🍕 🍔 🍟 🌮 🍣 🍜 🍩 🍪 🎂 🍫 🍿 🍎 🍌 🍓 🥑 🌶️ ☕ 🍵 🍺 🍷 🥤 🧃'.split(' '),
    Things: '❤️ 💔 ✨ 🎉 🎮 🎲 🎧 🎵 📷 💻 📱 🔔 💡 📌 ✅ ❌ ❓ ❗ 💯 🚀 🏆 🎯 ⏰ 🗓️'.split(' '),
  };
</script>

<script lang="ts">
  // The composer's emoji picker: "Ours" (the group's own emoji, feature custom_emoji) first, then the common ones. A
  // search field filters by name. The foot names the emoji under the pointer and offers Add emoji to whoever may add one.
  import { emoji, emojiUrl } from '../lib/emoji.svelte';
  import { session } from '../lib/session.svelte';
  import * as I from '../lib/ui/icons';
  import Icon from '../lib/ui/c/Icon.svelte';
  import Emoji from '../lib/ui/c/Emoji.svelte';
  import AddEmoji from './AddEmoji.svelte';

  let { onpick }: { onpick: (text: string) => void } = $props();

  const tabs = $derived([...(emoji.on ? ['Ours'] : []), ...Object.keys(SETS)]);
  let tab = $state('');
  const current = $derived(tabs.includes(tab) ? tab : tabs[0]);
  let q = $state('');
  let hover = $state('');
  let adding = $state({ mounted: false, open: false });
  const role = $derived(session.state.me?.user.role ?? 'member');
  const canAdd = $derived(emoji.on && (emoji.adders === 'members' || role !== 'member') && emoji.list.length < emoji.max);
  const query = $derived(q.trim().toLowerCase().replace(/^:|:$/g, ''));
  const ours = $derived(emoji.list.filter((e) => !query || e.name.includes(query)));
</script>

<div class="picker">
  <label class="search">
    <Icon d={I.search} size={16} />
    <input class="min-w-0 flex-1 bg-transparent outline-none" placeholder="Search emoji" aria-label="Search emoji" bind:value={q} />
  </label>
  {#if !query}
    <div class="tabs" role="tablist" aria-label="Emoji groups">
      {#each tabs as t (t)}
        <button type="button" role="tab" aria-selected={t === current} class:on={t === current} onclick={() => (tab = t)}>{t}</button>
      {/each}
    </div>
  {/if}
  <div class="grid" role="group" aria-label={query ? 'Results' : current}>
    {#if query || current === 'Ours'}
      {#each ours as e (e.name)}
        <button type="button" class="cell" aria-label=":{e.name}:" onclick={() => onpick(`:${e.name}:`)}
          onpointerenter={() => (hover = `:${e.name}:`)} onfocus={() => (hover = `:${e.name}:`)}>
          <img src={emojiUrl(e)} alt="" draggable="false" />
        </button>
      {:else}
        <p class="empty">{query ? 'No emoji with that name.' : 'No emoji of your own yet.'}</p>
      {/each}
    {:else}
      {#each SETS[current] as e (e)}
        <button type="button" class="cell" aria-label={e} onclick={() => onpick(e)} onpointerenter={() => (hover = e)} onfocus={() => (hover = e)}><Emoji ch={e} class="pemo" /></button>
      {/each}
    {/if}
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
  .picker { width: 300px; }
  .search { display: flex; height: 32px; align-items: center; gap: 8px; padding: 0 8px; border: 1px solid var(--line); border-radius: var(--radius); background: var(--bg-element); color: var(--fg-3); }
  .search input { color: var(--fg); }
  .search input:focus-visible { outline: none; } /* the field draws the focus */
  .search:focus-within { border-color: var(--focus); }
  .tabs { display: flex; gap: 2px; margin-top: 8px; }
  .tabs button { height: 24px; padding: 0 8px; border-radius: var(--radius-sm); color: var(--fg-2); font-size: 12px; }
  .tabs button:hover { color: var(--fg); background: var(--bg-hover); }
  .tabs button.on { color: var(--fg); background: var(--bg-selected); }
  .grid { display: grid; grid-template-columns: repeat(8, 1fr); gap: 2px; height: 156px; margin-top: 8px; overflow-y: auto; align-content: start; }
  .cell { display: flex; width: 34px; height: 34px; align-items: center; justify-content: center; border-radius: var(--radius); font-size: 20px; }
  .cell:hover, .cell:focus-visible { background: var(--bg-hover); }
  .cell img, .cell :global(.pemo) { width: 24px; height: 24px; object-fit: contain; }
  .empty { grid-column: 1 / -1; padding: 16px 4px; color: var(--fg-3); }
  .foot { display: flex; height: 28px; align-items: center; justify-content: space-between; gap: 8px; margin-top: 8px; padding-top: 8px; border-top: 1px solid var(--line-subtle); box-sizing: content-box; }
  .add { display: inline-flex; align-items: center; gap: 6px; height: 24px; padding: 0 6px; border-radius: var(--radius-sm); color: var(--fg-2); white-space: nowrap; }
  .add:hover { color: var(--fg); background: var(--bg-hover); }
</style>
