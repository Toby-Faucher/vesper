import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { SPARKS, grow, sparks, spot } from './reaction-motion';

// reaction-motion.ts in node: the pill and its dots are stand-ins; matchMedia and the computed tokens are stubbed.
let reduce = false;
const TOKENS: Record<string, string> = { '--dur-2': '160ms', '--dur-3': '220ms', '--ease-out': 'cubic-bezier(0.2, 0, 0, 1)', '--ease-pop': 'cubic-bezier(0.34, 1.56, 0.64, 1)' };
type Dot = { className: string; attrs: Record<string, string>; removed: boolean; calls: [unknown, KeyframeAnimationOptions][] };
let finish: () => void;
beforeEach(() => {
  reduce = false;
  const finished = new Promise<void>((r) => (finish = r));
  vi.stubGlobal('matchMedia', () => ({ matches: reduce }));
  vi.stubGlobal('getComputedStyle', () => ({ getPropertyValue: (n: string) => TOKENS[n] ?? '' }));
  vi.stubGlobal('document', {
    documentElement: {},
    createElement: (): Dot & Record<string, unknown> => {
      const d = { className: '', attrs: {} as Record<string, string>, removed: false, calls: [] as Dot['calls'] };
      return Object.assign(d, {
        setAttribute: (k: string, v: string) => (d.attrs[k] = v),
        remove: () => (d.removed = true),
        animate: (k: unknown, o: KeyframeAnimationOptions) => (d.calls.push([k, o]), { finished }),
      });
    },
  });
});
afterEach(() => vi.unstubAllGlobals());

const pill = () => {
  const dots: Dot[] = [];
  return { dots, el: { animate: () => {}, append: (d: Dot) => dots.push(d) } as unknown as HTMLElement };
};

it('five_dots_fly_out_over_the_top_then_are_removed', async () => {
  const { el, dots } = pill();
  sparks(el);
  expect(dots).toHaveLength(SPARKS);
  expect(dots.every((d) => d.className === 'spark' && d.attrs['aria-hidden'] === 'true')).toBe(true);
  expect(dots[0].calls[0][1]).toMatchObject({ duration: 380, easing: TOKENS['--ease-out'], fill: 'forwards' });
  finish();
  await Promise.resolve(); await Promise.resolve();
  expect(dots.every((d) => d.removed)).toBe(true);
});

it('the_fan_spreads_over_the_top_and_is_symmetric', () => {
  const all = Array.from({ length: SPARKS }, (_, i) => spot(i));
  expect(all.every((p) => p.dy < 0)).toBe(true); // all upwards
  expect(all[0].dx).toBe(-all[SPARKS - 1].dx);
  expect(all[2]).toEqual({ dx: 0, dy: -16 }); // the middle one straight up
});

it('none_under_reduced_motion', () => {
  reduce = true;
  const { el, dots } = pill();
  sparks(el);
  expect(dots).toHaveLength(0);
  const pop = { cancel: vi.fn() };
  const picker = { getAnimations: () => [pop], animate: vi.fn() };
  grow(picker as unknown as HTMLElement);
  expect(picker.animate).not.toHaveBeenCalled();
  expect(pop.cancel).not.toHaveBeenCalled(); // the popover's own calm fade stays
});

it('the_picker_grows_from_the_button_with_a_pop_in_place_of_the_popovers_own', () => {
  const pop = { cancel: vi.fn() };
  const picker = { getAnimations: () => [pop], animate: vi.fn() };
  grow(picker as unknown as HTMLElement);
  expect(pop.cancel).toHaveBeenCalled();
  expect(picker.animate).toHaveBeenCalledWith(
    { transform: ['translateY(6px) scale(0.92)', 'translateY(0) scale(1)'], opacity: [0, 1] },
    { duration: 160, easing: 'cubic-bezier(0.34, 1.56, 0.64, 1)' },
  );
});
