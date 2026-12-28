import type { TvInput } from '../gen/TvInput';

// The mouse and keyboard of the person with the remote, as messages for the TV's browser. Pure: TvScreen.svelte has the
// element and its events.

/** Moves sent a second, at most. The server allows 90 messages a second in all (`limits.rs`), so clicks and keys fit too. */
export const MOVE_MS = 1000 / 50;
/** Pixels of a wheel event that make one step. */
const STEP = 100;

const EDIT = ['Backspace', 'Tab', 'Enter', 'Escape', 'Delete', 'Home', 'End', 'PageUp', 'PageDown', 'ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Shift', 'Control'];

export class Input {
  private keys = new Set<string>();
  private buttons = new Set<number>();
  private wheel = { x: 0, y: 0 };
  private moved = 0;
  private late: ReturnType<typeof setTimeout> | undefined;
  constructor(private send: (i: TvInput) => void) {}

  /** The pointer is at `p` (0 to 1). The last place is always sent, if later. */
  move(p: { x: number; y: number }, now = performance.now()): void {
    clearTimeout(this.late);
    const wait = this.moved + MOVE_MS - now;
    if (wait > 0) this.late = setTimeout(() => this.move(p), wait);
    else {
      this.moved = now;
      this.send({ type: 'move', ...p });
    }
  }

  button(p: { x: number; y: number }, button: number, down: boolean): void {
    if (button > 2 || down === this.buttons.has(button)) return;
    if (down) this.buttons.add(button);
    else this.buttons.delete(button);
    // Where it was pressed, not where the last sent move was.
    clearTimeout(this.late);
    this.send({ type: 'move', ...p });
    this.send({ type: 'button', button, down });
  }

  /** `mode` as WheelEvent.deltaMode: 0 pixels, 1 lines, 2 pages. */
  scroll(dx: number, dy: number, mode: number): void {
    const px = [1, STEP / 3, STEP * 5][mode] ?? 1;
    const step = (axis: 'x' | 'y', d: number) => {
      this.wheel[axis] += d * px;
      const n = Math.trunc(this.wheel[axis] / STEP);
      this.wheel[axis] -= n * STEP;
      return Math.max(-10, Math.min(10, n));
    };
    const s = { dx: step('x', dx), dy: step('y', dy) };
    if (s.dx || s.dy) this.send({ type: 'wheel', ...s });
  }

  /** Whether the TV takes this key. The rest stay the page's own: F-keys, the Windows and Command keys, media keys. */
  key(key: string, down: boolean): boolean {
    if ([...key].length !== 1 && !EDIT.includes(key)) return false;
    if (down) this.keys.add(key);
    else if (!this.keys.delete(key)) return true;
    this.send({ type: 'key', key, down });
    return true;
  }

  /** The pointer or the focus went away: nothing stays held on the TV. */
  release(): void {
    clearTimeout(this.late);
    for (const key of this.keys) this.send({ type: 'key', key, down: false });
    for (const button of this.buttons) this.send({ type: 'button', button, down: false });
    this.keys.clear();
    this.buttons.clear();
  }
}
