import { afterEach, describe, expect, it, vi } from 'vitest';
import init from '../../../public/scheme-init.js?raw';
import ink from '../../styles/ink/ink.css?raw';
import { applyScheme } from './scheme';
import { THEME_KEY, THEMES, fixedScheme, loadTheme, saveTheme, setTheme } from './theme';

const box = () => {
  const m = new Map<string, string>();
  return { getItem: (k: string) => m.get(k) ?? null, setItem: (k: string, v: string) => void m.set(k, v), removeItem: (k: string) => void m.delete(k) } as unknown as Storage;
};
const page = () => {
  const a = new Map<string, string>();
  return { getAttribute: (k: string) => a.get(k) ?? null, setAttribute: (k: string, v: string) => void a.set(k, v), removeAttribute: (k: string) => void a.delete(k), style: { setProperty() {} } } as unknown as HTMLElement;
};

describe('the setting', () => {
  it('is_off_until_turned_on_survives_a_reload_and_turns_off_again', () => {
    const store = box();
    expect(loadTheme(store)).toBe(null);
    saveTheme(store, 'ink');
    expect(loadTheme(store)).toBe('ink'); // a reload reads the store again
    saveTheme(store, null);
    expect(loadTheme(store)).toBe(null);
    expect(store.getItem(THEME_KEY)).toBe(null); // off leaves nothing behind
  });

  it('an_unknown_theme_or_blocked_storage_is_the_plain_look', () => {
    const store = box();
    for (const v of ['nope', 'toString', '']) {
      store.setItem(THEME_KEY, v);
      expect(loadTheme(store)).toBe(null);
    }
    const blocked = { getItem: () => { throw new Error('blocked'); }, setItem: () => { throw new Error('blocked'); } } as unknown as Storage;
    expect(loadTheme(blocked)).toBe(null);
    expect(() => saveTheme(blocked, 'ink')).not.toThrow();
  });
});

describe('set_theme', () => {
  const load = THEMES.ink.load;
  afterEach(() => { THEMES.ink.load = load; });

  it('marks_the_page_once_the_stylesheet_is_here_and_undoes_it', async () => {
    const root = page();
    const stop = vi.fn();
    let here!: () => void;
    THEMES.ink.load = () => new Promise((r) => (here = () => r({ start: () => stop })));
    const on = setTheme('ink', root);
    expect(root.getAttribute('data-theme')).toBe(null);
    here();
    await on;
    expect(root.getAttribute('data-theme')).toBe('ink');
    expect(stop).not.toHaveBeenCalled();
    await setTheme(null, root);
    expect(root.getAttribute('data-theme')).toBe(null);
    expect(stop).toHaveBeenCalledOnce();
  });

  it('off_wins_over_an_on_that_is_still_loading', async () => {
    const root = page();
    let here!: () => void;
    THEMES.ink.load = () => new Promise((r) => (here = () => r({ start: () => () => {} })));
    const on = setTheme('ink', root);
    await setTheme(null, root);
    here();
    await on;
    expect(root.getAttribute('data-theme')).toBe(null);
  });

  it('a_stylesheet_that_does_not_load_leaves_the_look_as_it_was', async () => {
    const root = page();
    THEMES.ink.load = () => Promise.reject(new Error('offline'));
    await expect(setTheme('ink', root)).rejects.toThrow('offline');
    expect(root.getAttribute('data-theme')).toBe(null);
  });
});

it('a_theme_fixes_the_scheme_and_the_choice_comes_back_after_it', () => {
  const root = page();
  root.setAttribute('data-theme', 'ink');
  expect(fixedScheme(root)).toBe('dark');
  expect(applyScheme('light', root)).toBe('dark');
  root.removeAttribute('data-theme');
  expect(applyScheme('light', root)).toBe('light');
});

it('the_first_paint_script_knows_each_theme_its_scheme_and_its_page_colour', () => {
  const map = [...init.matchAll(/(\w+): \['(\w+)', '(#\w+)'\]/g)].map((m) => [m[1], m[2], m[3]]);
  expect(map).toEqual(Object.entries(THEMES).map(([id, t]) => [id, t.scheme, ink.match(/--bg-canvas: (#\w+)/)![1]]));
});

it('nothing_in_ink_reaches_a_page_without_it_or_moves_for_ever', () => {
  const css = ink.replace(/\/\*[\s\S]*?\*\//g, '');
  const top = [...css.matchAll(/^(?!@|\}|\s)(.+?)\s*\{/gm)].map((m) => m[1]);
  expect(top.length).toBeGreaterThan(3);
  expect(top.filter((s) => !s.startsWith("html[data-theme='ink']"))).toEqual([]);
  expect(css).not.toContain('infinite');
});
