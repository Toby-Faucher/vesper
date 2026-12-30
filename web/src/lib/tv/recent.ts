// The addresses you typed into the TV's field, newest first, for the start screen: localStorage[tvRecentKey(<user id>)].
// Only your own words, only in this browser, and only what the server took. Signing out removes them.
import { tvRecentKey } from '../ui/recent';

export const MAX_TV_RECENT = 6;
type Store = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'> | null;

/** An address or a file name: one word with a dot in it. Words to search for are not kept. */
export const isKept = (text: string) => /^\S+\.\S+$/.test(text) && text.length <= 200;

export function loadTvRecent(storage: Store, userId: string): string[] {
  try {
    const v: unknown = JSON.parse(storage?.getItem(tvRecentKey(userId)) ?? '[]');
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string' && isKept(x)).slice(0, MAX_TV_RECENT) : [];
  } catch {
    return [];
  }
}

export function saveTvRecent(storage: Store, userId: string, list: string[]): void {
  try {
    if (list.length) storage?.setItem(tvRecentKey(userId), JSON.stringify(list));
    else storage?.removeItem(tvRecentKey(userId));
  } catch {
    // storage full or blocked: the list lasts until reload
  }
}

/** `list` with `text` first. */
export const withRecent = (list: string[], text: string) => (isKept(text) ? [text, ...list.filter((x) => x !== text)].slice(0, MAX_TV_RECENT) : list);
