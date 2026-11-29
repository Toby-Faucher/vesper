// The group's own emoji (feature custom_emoji): the list from GET /api/emoji, kept current by `emoji_changed`. A message
// writes one as `:name:`; Markdown.svelte and the reaction pills draw the picture when the name is in this list, and the
// name as text when it is not (a deleted emoji, or a server without the feature).
import { api } from './api';
import type { CustomEmoji } from './gen/CustomEmoji';
import type { EmojiAdders } from './gen/EmojiAdders';
import type { EmojiList } from './gen/EmojiList';
import { session } from './session.svelte';

export const emoji = $state({ list: [] as CustomEmoji[], adders: 'members' as EmojiAdders, max: 200, on: false });

/** The emoji called `name`, or undefined. */
export const findEmoji = (name: string): CustomEmoji | undefined => emoji.list.find((e) => e.name === name);

/** The name in a reaction's `:name:` token, or null for any other reaction. */
export function emojiToken(s: string): string | null {
  const m = /^:([a-z0-9_]{2,32}):$/.exec(s);
  return m ? m[1] : null;
}

/** The name in a composer run of `decorate` (`pog` for `:pog:`, marked `emo`), or null for any other run. */
export const emojiOf = (r: { v: string; k: string }): string | null => (/(^| )emo$/.test(r.k) ? r.v.slice(1, -1) : null);

export const emojiUrl = (e: CustomEmoji) => `/api/emoji/${e.name}?v=${encodeURIComponent(e.version)}`;

/** Loads the list when the socket's hello has the feature: the session clears `session.emoji` at each hello and sets it
 * on each `emoji_changed`. Runs once this chunk loads (the chat chunk), so the first load carries none of it. */
let loading = false;
export function followEmoji(): void {
  $effect.root(() => {
    $effect(() => {
      emoji.on = session.features.includes('custom_emoji');
      const list = session.emoji;
      if (!emoji.on) emoji.list = [];
      else if (list) emoji.list = list;
      else if (!loading) {
        loading = true;
        api<EmojiList>('GET', '/api/emoji').then(
          (l) => {
            Object.assign(emoji, { adders: l.adders, max: l.max });
            session.emoji = l.emoji;
          },
          () => {},
        ).finally(() => (loading = false));
      }
    });
  });
}
followEmoji();
