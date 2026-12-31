// @vitest-environment node
import { expect, it } from 'vitest';
import { readdirSync, readFileSync } from 'node:fs';
import { inflateSync } from 'node:zlib';
import { PIECES, font, shapesCss } from './ink.mjs';

const dir = new URL('../src/styles/ink/', import.meta.url);
const read = (f) => readFileSync(new URL(f, dir));

it('the committed drawings are what the script draws', () => {
  expect(read('shapes.css').toString()).toBe(shapesCss());
  expect(readdirSync(dir).filter((f) => f.endsWith('.svg')).sort()).toEqual(Object.keys(PIECES).map((n) => n + '.svg').sort());
  for (const [n, svg] of Object.entries(PIECES)) expect(read(n + '.svg').toString(), n).toBe(svg);
});

// The tables of a WOFF, unpacked: another zlib may pack the same bytes differently.
const tables = (b) => Array.from({ length: b.readUInt16BE(12) }, (_, i) => {
  const at = 44 + i * 20, [o, packed, full] = [4, 8, 12].map((k) => b.readUInt32BE(at + k)), body = b.subarray(o, o + packed);
  return [b.toString('latin1', at, at + 4), (packed < full ? inflateSync(body) : body).toString('hex')];
});
it('the committed lettering is what the script draws', () => {
  expect(tables(read('blade.woff'))).toEqual(tables(font()));
});
