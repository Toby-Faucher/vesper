import { expect, it, vi } from 'vitest';
vi.mock('animejs/waapi', () => ({ waapi: {} }));
import { watchFocusLine } from './motion-late';

it('a_press_on_a_text_field_sets_ox_to_where_it_fell_and_others_are_left_alone', () => {
  let down!: (e: unknown) => void;
  watchFocusLine({ addEventListener: (_: string, f: (e: unknown) => void) => (down = f) } as unknown as Document);
  const props: Record<string, string> = {};
  const field = { style: { setProperty: (k: string, v: string) => (props[k] = v) }, getBoundingClientRect: () => ({ left: 100, width: 400 }) };
  const sel: string[] = [];
  down({ clientX: 200, target: { closest: (s: string) => (sel.push(s), field) } });
  expect(sel).toEqual(['input.control,textarea.control,[data-focus-line]']);
  expect(props['--ox']).toBe('25%');
  down({ clientX: 100, target: { closest: () => null } });
  down({ clientX: 100, target: {} }); // a press on something that is not an element (closest is missing)
  expect(props['--ox']).toBe('25%');
});
