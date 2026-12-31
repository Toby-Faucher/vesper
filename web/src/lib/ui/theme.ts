// The one place that says which theme is on. Default: none, the plain Vesper look (tokens.css), dark or light. Per device
// (vesper.theme), like the colour scheme. A theme is one entry here: a stylesheet under html[data-theme='<id>'], loaded only
// when it is picked, and the scheme it is drawn in, which then wins over the Colour scheme choice. Components never read it.
// public/scheme-init.js repeats the fixed schemes for the first paint (theme.test.ts keeps the two in step).
import type { Scheme } from './accent';

export type ThemeDef = { name: string; scheme: Scheme; load: () => Promise<{ start?: () => () => void }> };
export const THEMES = {
  ink: { name: 'Ink', scheme: 'dark', load: () => import('../../styles/ink') },
} satisfies Record<string, ThemeDef>;
export type ThemeId = keyof typeof THEMES;
export const THEME_KEY = 'vesper.theme';

export function loadTheme(store: Storage | null): ThemeId | null {
  try {
    const id = store?.getItem(THEME_KEY) ?? '';
    return Object.hasOwn(THEMES, id) ? (id as ThemeId) : null;
  } catch {
    return null; // storage blocked: the plain look
  }
}
export function saveTheme(store: Storage | null, id: ThemeId | null): void {
  try {
    if (id) store?.setItem(THEME_KEY, id);
    else store?.removeItem(THEME_KEY);
  } catch {
    // storage blocked: applied for this visit only
  }
}

/** The scheme the theme on `root` is drawn in; undefined with no theme, when the person's choice applies. */
export const fixedScheme = (root: HTMLElement): Scheme | undefined => (THEMES as Record<string, ThemeDef>)[root.getAttribute?.('data-theme') ?? '']?.scheme;

let stop: (() => void) | undefined; // what the theme on now started
let latest = 0;
/** Puts a theme on <html> once its stylesheet is here, or takes it off (null). A later call wins over one still loading.
 * Rejects when the stylesheet does not load: the look then stays as it was. Call applyScheme() after it. */
export async function setTheme(id: ThemeId | null, root: HTMLElement = document.documentElement): Promise<void> {
  const n = ++latest;
  const theme: Awaited<ReturnType<ThemeDef['load']>> | null = id && (await THEMES[id].load());
  if (n !== latest) return;
  stop?.();
  stop = undefined;
  if (id) root.setAttribute('data-theme', id);
  else root.removeAttribute('data-theme');
  stop = theme?.start?.();
}
