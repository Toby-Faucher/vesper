// The composer's editable box (Composer.svelte): a contenteditable that holds text, line breaks and one <img> per custom
// emoji picture. The message text is what these read back from it, with `:name:` for each picture, so the wire keeps the
// text form. The functions take plain nodes, so the tests use stand-ins for the DOM. Only the chat chunk imports this.
import { decorate, type Run } from '../markdown';

/** The parts of a DOM node read here. */
export interface BoxNode {
  nodeType: number;
  nodeName: string;
  nodeValue: string | null;
  childNodes: ArrayLike<BoxNode>;
  getAttribute?(name: string): string | null;
}

const TEXT = 3;
const BLOCKS = new Set(['DIV', 'P', 'LI']);

/** The emoji name in a picture's src (`/api/emoji/pog?v=1` gives `pog`), or null. */
export function picName(src: string | null | undefined): string | null {
  return /\/api\/emoji\/([a-z0-9_]{2,32})(?:\?|$)/.exec(src ?? '')?.[1] ?? null;
}

/** One leaf of the box and where its text sits: a text node, a line break, or a picture (`pic` is its name). */
export type Leaf = { node: BoxNode | null; s: number; e: number; pic?: string };

/** The box as text, and its leaves in order. Each picture reads as `:name:`, each line break and block start as a new line.
 * The browser keeps one extra line break at the very end so that an empty last line shows: `trail` drops it (the box
 * itself; not a copied part of it). */
export function readBox(root: BoxNode, trail = true): { text: string; leaves: Leaf[] } {
  let text = '';
  const leaves: Leaf[] = [];
  const push = (node: BoxNode | null, v: string, pic?: string) => {
    leaves.push({ node, s: text.length, e: text.length + v.length, pic });
    text += v;
  };
  const walk = (n: BoxNode) => {
    for (const c of Array.from(n.childNodes)) {
      if (c.nodeType === TEXT) push(c, c.nodeValue ?? '');
      else if (c.nodeName === 'BR') push(c, '\n');
      else if (c.nodeName === 'IMG') {
        const name = picName(c.getAttribute?.('src'));
        if (name) push(c, `:${name}:`, name);
      } else {
        if (BLOCKS.has(c.nodeName) && text && !text.endsWith('\n')) push(null, '\n');
        walk(c);
      }
    }
  };
  walk(root);
  if (trail && text.endsWith('\n')) text = text.slice(0, -1);
  return { text, leaves };
}

/** True when the box is only text, line breaks and pictures, side by side: what the composer writes. */
export function isFlat(root: BoxNode): boolean {
  return Array.from(root.childNodes).every((c) => c.nodeType === TEXT || c.nodeName === 'BR' || (c.nodeName === 'IMG' && !!picName(c.getAttribute?.('src'))));
}

/** The DOM point at a text offset: inside a text node when one holds it, else just before or after a picture or line
 * break (as its parent and index). Never inside a picture: an offset in one goes after it. */
export function pointAt(root: BoxNode, at: number): { node: BoxNode; off: number } {
  const { leaves } = readBox(root, false);
  for (const l of leaves) {
    if (!l.node) continue;
    if (l.node.nodeType === TEXT && at >= l.s && at <= l.e) return { node: l.node, off: at - l.s };
  }
  for (const l of leaves) {
    if (!l.node || at > l.e) continue;
    if (at <= l.s) return beside(root, l.node, 0);
    return beside(root, l.node, 1); // inside a picture: after it
  }
  return { node: root, off: root.childNodes.length };
}

function beside(root: BoxNode, n: BoxNode, after: 0 | 1): { node: BoxNode; off: number } {
  const parent = parentOf(root, n) ?? root;
  return { node: parent, off: Array.from(parent.childNodes).indexOf(n) + after };
}

function parentOf(root: BoxNode, n: BoxNode): BoxNode | null {
  for (const c of Array.from(root.childNodes)) {
    if (c === n) return root;
    const p = parentOf(c, n);
    if (p) return p;
  }
  return null;
}

/** Where `text` has a custom emoji that `known` has a picture for: each `:name:` that Markdown reads as an emoji, so
 * never in code, nor after a word character. */
export function emojiSpots(text: string, known: (name: string) => boolean): { s: number; e: number; name: string }[] {
  const out: { s: number; e: number; name: string }[] = [];
  let at = 0;
  for (const r of decorate(text)) {
    if (/(^| )emo$/.test(r.k)) {
      const name = r.v.slice(1, -1);
      if (known(name)) out.push({ s: at, e: at + r.v.length, name });
    }
    at += r.v.length;
  }
  return out;
}

/** The spots to turn into pictures after an edit from `a` to `b`: known emoji that touch the edit and are still text. */
export function toConvert(text: string, leaves: Leaf[], known: (name: string) => boolean, a: number, b: number) {
  return emojiSpots(text, known).filter((t) => t.e >= a && t.s <= b && !leaves.some((l) => l.pic && l.s < t.e && l.e > t.s));
}

/** What the box shows for `text`: text pieces and pictures. A last empty line gets the browser's extra line break. */
export function boxParts(text: string, known: (name: string) => boolean): ({ t: 'text'; v: string } | { t: 'pic'; name: string })[] {
  const out: ({ t: 'text'; v: string } | { t: 'pic'; name: string })[] = [];
  let at = 0;
  for (const p of emojiSpots(text, known)) {
    if (p.s > at) out.push({ t: 'text', v: text.slice(at, p.s) });
    out.push({ t: 'pic', name: p.name });
    at = p.e;
  }
  const rest = text.slice(at) + (text.endsWith('\n') ? '\n' : '');
  if (rest) out.push({ t: 'text', v: rest });
  return out;
}

/** The layer's runs: `decorate`'s, cut where the box has a picture. A picture's run has `pic` and its `:name:` as `v`. */
export function layerRuns(runs: Run[], pics: { s: number; e: number }[]): (Run & { pic?: boolean })[] {
  const out: (Run & { pic?: boolean })[] = [];
  let at = 0;
  for (const r of runs) {
    let i = 0;
    while (i < r.v.length) {
      const pos = at + i;
      const p = pics.find((x) => x.s <= pos && x.e > pos);
      if (p) {
        if (p.s === pos) out.push({ v: '', k: r.k, pic: true }); // a picture's text is drawn by the box
        i = Math.min(r.v.length, p.e - at);
        continue;
      }
      const next = pics.filter((x) => x.s > pos).reduce((m, x) => Math.min(m, x.s), Infinity);
      const end = Math.min(r.v.length, next - at);
      out.push({ v: r.v.slice(i, end), k: r.k });
      i = end;
    }
    at += r.v.length;
  }
  return out;
}
