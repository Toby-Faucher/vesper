// The emoji you picked last (in the composer or as a reaction), most recent first, on this device:
// localStorage['vesper.emoji.recent']. The picker's Recent tab shows them; before any pick it shows QUICK.
export const RECENT_KEY = 'vesper.emoji.recent';
export const MAX_RECENT_EMOJI = 24;
export const QUICK = ['👍', '😂', '❤️', '🎉', '😮', '😢'];
type Store = Pick<Storage, 'getItem' | 'setItem'> | null;

const store = (): Store => {
  try {
    return localStorage;
  } catch {
    return null;
  }
};

export function loadRecentEmoji(s: Store = store()): string[] {
  try {
    const v: unknown = JSON.parse(s?.getItem(RECENT_KEY) ?? '[]');
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string' && x.length > 0 && x.length <= 40).slice(0, MAX_RECENT_EMOJI) : [];
  } catch {
    return [];
  }
}

/** Puts `e` (a symbol or a `:name:`) first and keeps MAX_RECENT_EMOJI. Returns the new list. */
export function pushRecentEmoji(e: string, s: Store = store()): string[] {
  const list = [e, ...loadRecentEmoji(s).filter((x) => x !== e)].slice(0, MAX_RECENT_EMOJI);
  try { s?.setItem(RECENT_KEY, JSON.stringify(list)); } catch { /* storage full or blocked */ }
  return list;
}
