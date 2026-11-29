<script lang="ts">
  // One standard emoji as its Twemoji picture (lib/twemoji.ts). The alt is the character, so copying text keeps it. When the
  // picture does not load, the character shows instead, here and in every later row. `eager` (the picker's cells) loads
  // it at once instead of when scrolled near: the picker preloads them, and a lazy picture in a new popover drew blank.
  import { failed, twemojiFile, twemojiUrl } from '../../twemoji';
  let { ch, class: cls = 'temo', eager = false }: { ch: string; class?: string; eager?: boolean } = $props();
  let bad = $state(false);
  const gone = $derived(bad || failed.has(twemojiFile(ch)));
</script>

{#if gone}{ch}{:else}<img class={cls} src={twemojiUrl(ch)} alt={ch} draggable="false" loading={eager ? "eager" : "lazy"} decoding="async"
  onerror={() => { failed.add(twemojiFile(ch)); bad = true; }} />{/if}
