// The motion that loads with anime.js, right after the first load (motion.ts imports this chunk): bigger effects whose
// code would otherwise grow what people wait for. Until it arrives they are instant, like every preset. motion.ts passes
// its token readers in (`Tokens`): an import back from here would split the first load into one more chunk.
export { waapi } from 'animejs/waapi';

export type Tokens = { ms: (name: string) => number; token: (name: string) => string; reduced: () => boolean };

// A person joins or leaves the voice list: a Svelte transition, in:member out:member (in:member={'x'} for the folded
// avatar stack, which opens sideways). In: the row opens first (its height, the first half of --dur-3), then slides
// 8 px in from the left as it fades in, and its avatars pop from scale 0.4 with --ease-pop over --dur-2. Out: it greys
// out first, then closes, --dur-3 in all, easing in. The rows below move with it instead of jumping. Its size moves,
// not only transforms: the voice list is in the sidebar, so only the sidebar lays out again, once per join or leave.
// Reduced motion: the --dur-calm fade in place. motion.ts's `member` checks the guards first.
export function member(el: Element, axis: 'x' | 'y' | undefined, { direction }: { direction: 'in' | 'out' | 'both' }, { ms, token, reduced }: Tokens): { duration: number } {
  const h = el as HTMLElement;
  const out = direction === 'out';
  if (out) h.inert = true;
  else h.getAnimations().forEach((a) => a.cancel());
  if (reduced()) {
    const duration = ms('--dur-calm');
    h.animate({ opacity: out ? [1, 0] : [0, 1] }, { duration, easing: token('--ease-out'), fill: 'forwards' });
    return { duration };
  }
  const x = axis === 'x';
  const cs = getComputedStyle(h);
  const size = x ? 'width' : 'height';
  const margin = x ? 'marginRight' : 'marginBottom';
  const open = { [size]: `${x ? h.offsetWidth : h.offsetHeight}px`, [margin]: cs[margin] };
  const shut = { [size]: '0px', [margin]: '0px' };
  const duration = ms('--dur-3');
  h.style.overflow = 'clip'; // while the box is smaller than its content
  const easing = token(out ? '--ease-in' : '--ease-out'); // each half eases on its own
  const a = h.animate(
    out
      ? [{ ...open, opacity: 1, filter: 'grayscale(0)', easing }, { ...open, opacity: 0.4, filter: 'grayscale(1)', offset: 0.5, easing }, { ...shut, opacity: 0, filter: 'grayscale(1)' }]
      : [{ ...shut, opacity: 0, transform: 'translateX(-8px)', easing }, { ...open, opacity: 0, transform: 'translateX(-8px)', offset: 0.5, easing }, { ...open, opacity: 1, transform: 'translateX(0)' }],
    { duration, fill: out ? 'forwards' : 'none' },
  );
  const done = () => void (h.style.overflow = '');
  a.finished.then(done, done);
  if (!out) {
    for (const av of h.querySelectorAll<HTMLElement>('.av')) {
      av.animate({ transform: ['scale(0.4)', 'scale(1)'] }, { duration: ms('--dur-2'), delay: duration / 2, easing: token('--ease-pop'), fill: 'backwards' });
    }
  }
  return { duration };
}

// The room list's spotlight: a soft warm light under the pointer, and the nearby rows' edges catching it (CSS in
// Sidebar.svelte). {@attach spotlight} on the list. Each pointer move (at most one per frame) sets --spot-x and --spot-y,
// the pointer in the viewport (the light is a fixed background), and data-spot while it is over the list. Off while you
// are in a call (data-call on <html>: a repaint per move is not worth it there), under reduced motion and for touch.
export function spotlight(node: HTMLElement): () => void {
  let frame = 0;
  let at = { x: 0, y: 0 };
  const off = () => {
    cancelAnimationFrame(frame);
    frame = 0;
    delete node.dataset.spot;
  };
  const move = (e: PointerEvent) => {
    if (e.pointerType === 'touch' || 'call' in document.documentElement.dataset || matchMedia('(prefers-reduced-motion: reduce)').matches) return off();
    at = { x: e.clientX, y: e.clientY };
    frame ||= requestAnimationFrame(() => {
      frame = 0;
      node.style.setProperty('--spot-x', `${at.x}px`);
      node.style.setProperty('--spot-y', `${at.y}px`);
      node.dataset.spot = '';
    });
  };
  node.addEventListener('pointermove', move);
  node.addEventListener('pointerleave', off);
  return () => {
    off();
    node.removeEventListener('pointermove', move);
    node.removeEventListener('pointerleave', off);
  };
}

// The focus line (app.css, Composer.svelte): a 2 px accent line along the foot of a text field grows out from where you
// clicked. A press on a text field (`input.control`, `textarea.control`, or anything marked data-focus-line) sets --ox,
// the press's place across it in percent; the CSS grows the line from there. Keyboard focus keeps the last value, or 0%,
// so it grows from the start, where the caret is. Watched from when this chunk loads (right after the first load): until
// then a line grows from the start.
export const watchFocusLine = (doc: Document): void =>
  doc.addEventListener('pointerdown', (e) => {
    const t = (e.target as Element).closest?.<HTMLElement>('input.control,textarea.control,[data-focus-line]');
    const r = t?.getBoundingClientRect();
    if (r) t!.style.setProperty('--ox', `${((e.clientX - r.left) / r.width) * 100}%`);
  }, true);
if (typeof document !== 'undefined') watchFocusLine(document);
