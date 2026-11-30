// The reaction pop, in the chat chunk only (MessageItem.svelte), not the first load:
// - `grow`: the reaction picker grows out of the button you clicked, 6 px up and from scale 0.92, --dur-2 with --ease-pop
//   (in place of the popover's own `pop`).
// - `sparks`: five small accent dots thrown up and out of a reaction pill when you add your reaction (your tap, or your
//   pick in the picker), then gone. One-shot, --dur-3 plus --dur-2, ease-out; the dots shrink as they fade.
// Reduced motion: no grow move (the popover's own calm fade stays) and no sparks.
import { ms, reduced, token } from './motion';

export function grow(el: HTMLElement): void {
  if (reduced() || !el.animate) return;
  el.getAnimations().forEach((a) => a.cancel()); // the popover's pop
  el.animate(
    { transform: ['translateY(6px) scale(0.92)', 'translateY(0) scale(1)'], opacity: [0, 1] },
    { duration: ms('--dur-2'), easing: token('--ease-pop') },
  );
}

export const SPARKS = 5;

/** Where spark `i` of `n` lands, from the pill's middle: a fan over its top, 16 px out. */
export function spot(i: number, n = SPARKS): { dx: number; dy: number } {
  const a = (-150 + (120 * i) / (n - 1)) * (Math.PI / 180);
  return { dx: Math.round(Math.cos(a) * 16), dy: Math.round(Math.sin(a) * 16) };
}

export function sparks(el: HTMLElement): void {
  if (reduced() || !el.animate) return;
  const duration = ms('--dur-3') + ms('--dur-2');
  for (let i = 0; i < SPARKS; i++) {
    const s = document.createElement('span');
    s.className = 'spark';
    s.setAttribute('aria-hidden', 'true');
    el.append(s);
    const { dx, dy } = spot(i);
    const a = s.animate(
      { transform: ['translate(-50%, -50%)', `translate(calc(${dx}px - 50%), calc(${dy}px - 50%)) scale(0.4)`], opacity: [1, 0] },
      { duration, easing: token('--ease-out'), fill: 'forwards' },
    );
    const done = () => s.remove();
    a.finished.then(done, done);
  }
}
