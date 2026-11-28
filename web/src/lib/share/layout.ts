// The share panel's layout, on this device. Apart from prefs.ts so the first load does not carry the presets.
export type Layout = 'grid' | 'focus' | 'dock';
export const LAYOUT_KEY = 'vesper.shareLayout';

const storage = (() => { try { return localStorage; } catch { return null; } })();

export function loadLayout(): Layout {
  try {
    const v = storage?.getItem(LAYOUT_KEY);
    return v === 'focus' || v === 'dock' ? v : 'grid';
  } catch {
    return 'grid';
  }
}
export function saveLayout(l: Layout): void {
  try { storage?.setItem(LAYOUT_KEY, l); } catch { /* storage blocked: the setting lasts this page */ }
}
