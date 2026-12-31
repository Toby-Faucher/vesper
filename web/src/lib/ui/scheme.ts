// Color scheme: dark, light, or follow the system. Per device (vesper.scheme), default dark so the look people have stays.
// The result is data-scheme="dark|light" on <html>; tokens.css reads only that. index.html sets it before the first paint with
// the same rules (scheme.test.ts keeps the two in step).
import { applyAccent, loadAccent, type Scheme } from './accent';
import { fixedScheme } from './theme';

export const SCHEME_KEY = 'vesper.scheme';
export const CHOICES = [
  { id: 'dark', name: 'Dark' },
  { id: 'light', name: 'Light' },
  { id: 'system', name: 'System' },
] as const;
export type Choice = (typeof CHOICES)[number]['id'];
const QUERY = '(prefers-color-scheme: light)';

export function loadScheme(store: Storage | null): Choice {
  let v: string | null = null;
  try {
    v = store?.getItem(SCHEME_KEY) ?? null;
  } catch {
    // storage blocked: dark
  }
  return CHOICES.find((c) => c.id === v)?.id ?? 'dark';
}

/** The scheme to draw: the choice (System asks the browser). */
export function resolveScheme(choice: Choice, systemLight: boolean): Scheme {
  return choice === 'system' ? (systemLight ? 'light' : 'dark') : choice;
}

/** Sets data-scheme on <html> (a theme's own scheme wins over the choice), the browser's tab colour, and repaints the accent for the scheme. */
export function applyScheme(choice: Choice, root: HTMLElement = document.documentElement): Scheme {
  const scheme = fixedScheme(root) ?? resolveScheme(choice, typeof matchMedia === 'function' && matchMedia(QUERY).matches);
  root.setAttribute('data-scheme', scheme);
  applyAccent(loadAccent(), root);
  const doc = root.ownerDocument;
  const colour = doc && getComputedStyle(root).getPropertyValue('--bg-canvas').trim();
  if (colour) doc.querySelector('meta[name="theme-color"]')?.setAttribute('content', colour);
  return scheme;
}

/** Follows the system while the choice is System. */
export function watchScheme(store: Storage | null): void {
  if (typeof matchMedia === 'function') matchMedia(QUERY).addEventListener('change', () => applyScheme(loadScheme(store)));
}
