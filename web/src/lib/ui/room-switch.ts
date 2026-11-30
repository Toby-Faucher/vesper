// The room switch (Timeline.svelte, after the new room's first scroll): the header crossfades in place, then the
// messages on screen rise one after another, newest first, so you read the room's name and then its latest message.
// --dur-2 (160 ms) is D: the header and the composer fade in over D; each row rises 10 px and fades in over D x 1.1,
// starting D x 0.3 in and 24 ms after the row below it. At most CASCADE rows move; the rest, and rows off screen, are
// there at once. In a call (data-call on <html>) the switch is instant; under reduced motion the pane fades in over
// 100 ms. In the chat chunk only.
import { ms, reduced, token } from './motion';

export const CASCADE = 9;
export const STEP_MS = 24;

/** The rows to cascade, newest (lowest on screen) first: those that overlap the list's box, at most CASCADE. */
export function onScreen<T extends { getBoundingClientRect(): { top: number; bottom: number } }>(rows: T[], box: { top: number; bottom: number }): T[] {
  return rows.filter((r) => { const b = r.getBoundingClientRect(); return b.bottom > box.top && b.top < box.bottom; }).reverse().slice(0, CASCADE);
}

export function roomSwitch(list: HTMLElement): void {
  if ('call' in document.documentElement.dataset || !list.animate) return;
  const ease = token('--ease-out');
  if (reduced()) {
    list.animate({ opacity: [0, 1] }, { duration: 100, easing: ease });
    return;
  }
  const d = ms('--dur-2');
  const pane = list.closest('main') ?? document;
  for (const el of [pane.querySelector('header'), pane.querySelector('[data-composer]')]) {
    el?.animate({ opacity: [0, 1] }, { duration: d, easing: ease });
  }
  const rows = onScreen([...list.querySelectorAll<HTMLElement>(':scope > article')], list.getBoundingClientRect());
  rows.forEach((r, i) => r.animate(
    { opacity: [0, 1], transform: ['translateY(10px)', 'translateY(0)'] },
    { duration: d * 1.1, delay: d * 0.3 + i * STEP_MS, easing: ease, fill: 'backwards' },
  ));
}
