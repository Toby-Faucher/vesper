import { describe, expect, it } from 'vitest';
import { decorate } from '../markdown';
import { boxParts, emojiSpots, isFlat, layerRuns, picName, pointAt, readBox, toConvert, type BoxNode } from './editbox';

// Stand-ins for DOM nodes: text, <br>, <img src> and elements with children.
const t = (v: string): BoxNode => ({ nodeType: 3, nodeName: '#text', nodeValue: v, childNodes: [] });
const br = (): BoxNode => ({ nodeType: 1, nodeName: 'BR', nodeValue: null, childNodes: [] });
const img = (name: string): BoxNode => ({ nodeType: 1, nodeName: 'IMG', nodeValue: null, childNodes: [], getAttribute: (a) => (a === 'src' ? `/api/emoji/${name}?v=v1` : null) });
const el = (name: string, ...kids: BoxNode[]): BoxNode => ({ nodeType: 1, nodeName: name, nodeValue: null, childNodes: kids, getAttribute: () => null });
const known = (n: string) => ['fire', 'pog'].includes(n);

describe('editbox', () => {
  it('reads a picture from its src only', () => {
    expect(picName('/api/emoji/fire?v=abc')).toBe('fire');
    expect(picName('http://x/api/emoji/a_1')).toBe('a_1');
    for (const s of ['/twemoji/1f525.svg', '/api/emoji/Fire?v=1', '/api/emoji/x?v=1', '', null]) expect(picName(s)).toBeNull();
  });

  it('reads the box back as the message text', () => {
    expect(readBox(el('DIV', t('hi '), img('fire'), t(' x'))).text).toBe('hi :fire: x');
    // The browser's extra line break at the end is not text; a copied part keeps its own.
    expect(readBox(el('DIV', t('ab\n\n'))).text).toBe('ab\n');
    expect(readBox(el('DIV', t('ab'), br(), br())).text).toBe('ab\n');
    expect(readBox(el('DIV', t('ab\n')), false).text).toBe('ab\n');
    expect(readBox(el('DIV', br())).text).toBe('');
    // What a browser may leave after its own edits: blocks start a line, styling is read through, other pictures are not text.
    const odd = el('DIV', t('a'), el('DIV', t('b'), el('B', t('c'))), el('DIV', el('BR')), el('IMG'));
    expect(readBox(odd).text).toBe('a\nbc\n'); // the last block is an empty line
    expect(isFlat(odd)).toBe(false);
    expect(isFlat(el('DIV', t('a'), br(), img('pog')))).toBe(true);
    const { leaves } = readBox(el('DIV', t('a '), img('pog'), t('!')));
    expect(leaves.map(({ s, e, pic }) => [s, e, pic])).toEqual([[0, 2, undefined], [2, 7, 'pog'], [7, 8, undefined]]);
  });

  it('maps a text offset to a point beside a picture, never in it', () => {
    const a = t('hi ');
    const p = img('fire');
    const b = t('!');
    const root = el('DIV', a, p, b);
    expect(pointAt(root, 1)).toEqual({ node: a, off: 1 });
    expect(pointAt(root, 3)).toEqual({ node: a, off: 3 }); // the end of the text before the picture
    expect(pointAt(root, 5)).toEqual({ node: root, off: 2 }); // inside :fire: goes after it
    expect(pointAt(root, 9)).toEqual({ node: b, off: 0 });
    expect(pointAt(root, 10)).toEqual({ node: b, off: 1 });
    const two = el('DIV', img('fire'), img('pog'));
    expect(pointAt(two, 0)).toEqual({ node: two, off: 0 });
    expect(pointAt(two, 6)).toEqual({ node: two, off: 1 });
    expect(pointAt(two, 11)).toEqual({ node: two, off: 2 });
    expect(pointAt(el('DIV'), 0)).toEqual({ node: expect.anything(), off: 0 });
  });

  it('finds the known emoji Markdown would draw', () => {
    expect(emojiSpots('a :fire: `:pog:` 10:30 x:pog: :nope: **:pog:**', known)).toEqual([
      { s: 2, e: 8, name: 'fire' },
      { s: 39, e: 44, name: 'pog' },
    ]);
  });

  it('converts only the emoji an edit touched that are still text', () => {
    const text = ':pog: and :fire:';
    const leaves = readBox(el('DIV', img('pog'), t(' and :fire:'))).leaves;
    expect(toConvert(text, leaves, known, 15, 16)).toEqual([{ s: 10, e: 16, name: 'fire' }]); // the closing colon typed
    expect(toConvert(text, leaves, known, 0, 1)).toEqual([]); // :pog: is a picture already
    expect(toConvert(text, leaves, known, 6, 7)).toEqual([]); // an edit away from both
    expect(toConvert(text, readBox(el('DIV', t(text))).leaves, known, 0, 16).map((x) => x.name)).toEqual(['pog', 'fire']);
  });

  it('builds the box for a draft', () => {
    expect(boxParts('hi :fire: :nope:', known)).toEqual([{ t: 'text', v: 'hi ' }, { t: 'pic', name: 'fire' }, { t: 'text', v: ' :nope:' }]);
    expect(boxParts(':pog::fire:', known)).toEqual([{ t: 'pic', name: 'pog' }, { t: 'pic', name: 'fire' }]);
    expect(boxParts('a\n', known)).toEqual([{ t: 'text', v: 'a\n\n' }]); // the extra line break that shows an empty last line
    expect(boxParts('', known)).toEqual([]);
  });

  it('cuts the layer runs where the box has a picture', () => {
    const text = '**x :fire:** y';
    const runs = layerRuns(decorate(text), [{ s: 4, e: 10 }]);
    expect(runs).toEqual([
      { v: '**', k: 'mk' }, { v: 'x ', k: 'b' }, { v: '', k: 'b emo', pic: true }, { v: '**', k: 'mk' }, { v: ' y', k: '' },
    ]);
    // A picture where Markdown sees text (it was made before a backtick closed a code span) still keeps its place.
    expect(layerRuns(decorate('`:fire:`'), [{ s: 1, e: 7 }])).toEqual([
      { v: '`', k: 'mk' }, { v: '', k: 'code', pic: true }, { v: '`', k: 'mk' },
    ]);
    expect(layerRuns(decorate('plain'), [])).toEqual([{ v: 'plain', k: '' }]);
  });
});
