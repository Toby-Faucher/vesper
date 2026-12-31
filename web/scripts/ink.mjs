// Draws the Ink theme's art: node scripts/ink.mjs (from web/). It writes, all committed, into src/styles/ink/:
// - shapes.css: each silhouette as a CSS polygon() in a custom property. Every point is a percentage plus pixels, so a shape
//   follows its box and its nicks keep their size: nothing is stretched and nothing is measured at run time;
// - *.svg: the pieces of the ground (a tipped-over city, red slashes, white shards), each a fixed size;
// - blade.woff: the blade alphabet, A to Z, each letter a few straight strokes that taper. Any other character falls back
//   to the next font in the list.
// Flat polygons only: no curves, no strokes, no gradients. The random numbers are seeded, so two runs give the same files.
import { writeFileSync } from 'node:fs';
import { deflateSync } from 'node:zlib';
import { pathToFileURL } from 'node:url';

const INK = { black: '#12100f', grey: '#3a3735', mid: '#6f6a66', white: '#f6f3ee', red: '#ff1a2e' };
const SKEW = Math.tan((12 * Math.PI) / 180); // the lettering leans 12 degrees
const rng = (s) => () => { s |= 0; s = (s + 0x6d2b79f5) | 0; let t = Math.imul(s ^ (s >>> 15), 1 | s); t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t; return ((t ^ (t >>> 14)) >>> 0) / 4294967296; };
const round = (n, d = 1) => +n.toFixed(d) || 0;

// ---- shape tools. A vertex is [p, q, t, ox, oy]: the point t of the way from corner p to corner q, then moved by pixels.
/** A silhouette: long straight runs, then a nick, a burr or a step, like a blade through card. */
function cut(P, seed = 1, a = 3, run = 90) {
  const R = rng(seed), out = [];
  P.forEach((p, i) => {
    const q = P[(i + 1) % P.length], dx = q[0] - p[0], dy = q[1] - p[1], L = Math.hypot(dx, dy) || 1, ux = dx / L, uy = dy / L;
    out.push([p, p, 0, 0, 0]);
    let pos = 0, off = 0;
    for (;;) {
      pos += run * (0.35 + R() * 1.5);
      if (pos > L - run * 0.3) break;
      const at = (d, o) => out.push([p, q, pos / L, ux * d - uy * o, uy * d + ux * o]);
      at(0, off * 0.6);
      const n = (R() - 0.5) * 2 * a, k = R();
      if (k < 0.3) { at(1.5, n + a * 2.2); at(6 + R() * 5, n); } // burr
      else if (k < 0.5) { at(9 + R() * 8, n - a * 1.8); at(10 + R() * 9, n); } // nick
      else at(R() * 3, n); // step
      off = n;
    }
  });
  return [out];
}
/** Plain corners. */
const plain = (P) => [P.map((p) => [p, p, 0, 0, 0])];
/** A line that swells, steps in width, tapers to nothing and leaves fragments. */
function slash(p, q, w, seed = 1, peak = 0.38, frag = 3) {
  const R = rng(seed * 7 + 3), L = Math.hypot(q[0] - p[0], q[1] - p[1]) || 1, ux = (q[0] - p[0]) / L, uy = (q[1] - p[1]) / L, A = [], B = [];
  const at = (t, o) => [p, q, t, -uy * o, ux * o];
  const prof = (t) => (t < peak ? Math.pow(t / peak, 0.75) : Math.pow((1 - t) / (1 - peak), 0.85));
  const side = (arr, s) => { let t = 0.02 + R() * 0.05, k = 0.8; while (t < 0.97) { arr.push(at(t, ((s * w) / 2) * prof(t) * k)); if (R() < 0.62) { k = 0.45 + R() * 0.75; arr.push(at(t + 0.004, ((s * w) / 2) * prof(t) * k)); } t += 0.03 + R() * 0.12; } };
  side(A, 1);
  side(B, -1);
  const d = [[at(0, 0), ...A, at(1, 0), ...B.reverse()]];
  for (let i = 0; i < frag; i++) { const e = R() < 0.7 ? 1 + 0.012 + i * 0.028 + R() * 0.015 : -0.03 - i * 0.02, l = 0.006 + R() * 0.02, h = w * (0.08 + R() * 0.13); d.push([at(e, -h / 2), at(e + l * 0.8, -h * 0.7), at(e + l, h * 0.3), at(e + l * 0.1, h * 0.6)]); }
  return d;
}
/** A building face: windows mapped onto four corners (top left, top right, bottom right, bottom left). */
function windows(q, c, r, o = {}) {
  const R = rng(o.seed || 5), gx = o.gx ?? 0.26, gy = o.gy ?? 0.34, d = [];
  const m = (u, v) => [0, 1].map((k) => (q[0][k] * (1 - u) + q[1][k] * u) * (1 - v) + (q[3][k] * (1 - u) + q[2][k] * u) * v);
  let gone = -1;
  for (let j = 0; j < r; j++) for (let i = 0; i < c; i++) {
    if (R() < (o.skip ?? 0.16)) { gone = i; continue; }
    if (gone === i && R() < 0.5) continue;
    const u0 = (i + gx / 2 + R() * 0.05) / c, u1 = (i + 1 - gx / 2 - R() * 0.05) / c, v0 = (j + gy / 2 + R() * 0.06) / r, v1 = (j + 1 - gy / 2 - R() * 0.1) / r;
    d.push(...plain(R() < 0.12 ? [m(u0, v0), m(u1, v0), m(u0, v1)] : [m(u0, v0), m(u1, v0), m(u1, v1), m(u0, v1)]));
  }
  return d;
}
/** A broken, swelling arc of straight facets. */
function arc(x, y, r, a0, a1, w, seed) {
  const R = rng(seed), A = [], B = [], n = 9;
  for (let i = 0; i <= n; i++) { const t = i / n, a = ((a0 + (a1 - a0) * t) * Math.PI) / 180, k = (w / 2) * Math.pow(Math.sin(Math.PI * (t * 0.86 + 0.1)), 0.7) * (0.6 + R() * 0.7); A.push([x + Math.cos(a) * (r + k), y + Math.sin(a) * (r + k)]); B.push([x + Math.cos(a) * (r - k), y + Math.sin(a) * (r - k)]); }
  return plain([...A, ...B.reverse()]);
}

const xy = ([p, q, t, ox, oy]) => [p[0] + (q[0] - p[0]) * t + ox, p[1] + (q[1] - p[1]) * t + oy];
const path = (cs) => cs.map((c) => 'M' + c.map((v) => xy(v).map((n) => round(n)).join(' ')).join('L') + 'Z').join('');
const fill = (cs, colour) => `<path fill="${colour}" d="${path(cs)}"/>`;

// ---- shapes that follow a box. `draw(w, h, tag)` must be linear in w and h; `pad` is how far the box is grown past its owner
// (top right bottom left), so a point can stick out. tag() marks a corner that
// moves with the box; an unmarked one stays put, in pixels.
function polygon({ w, h, pad = [0, 0, 0, 0], frame, draw }) {
  const corner = (a, b, c) => Object.assign([...a], { kx: (b[0] - a[0]) / 100, ky: (c[1] - a[1]) / 100 });
  // The same corners at three sizes give each corner its share of the width and of the height.
  const collect = (ww, hh) => { const list = []; draw(ww, hh, (p) => (list.push(p), p)); return list; };
  const [one, two, three] = [collect(w, h), collect(w + 100, h), collect(w, h + 100)];
  let i = 0;
  const contours = draw(w, h, () => corner(one[i], two[i], three[i++]));
  const [pt, pr, pb, pl] = pad;
  const say = (k, c) => { const pc = round(k * 100), px = round(c, 0); return pc === 0 ? `${px}px` : px === 0 ? `${pc}%` : `calc(${pc}% ${px < 0 ? '-' : '+'} ${Math.abs(px)}px)`; };
  const point = ([p, q, t, ox, oy]) => {
    const [px, py, qx, qy] = [p.kx, p.ky, q.kx, q.ky].map((k) => k ?? 0), kx = px + (qx - px) * t, ky = py + (qy - py) * t;
    const x = p[0] + (q[0] - p[0]) * t - kx * w + ox, y = p[1] + (q[1] - p[1]) * t - ky * h + oy;
    return `${say(kx, x + pl - kx * (pl + pr))} ${say(ky, y + pt - ky * (pt + pb))}`;
  };
  // One polygon() holds one line: it walks to each further contour and back, which encloses nothing.
  const [first, ...rest] = contours;
  const start = point(first[0]);
  // `frame`: what is left of the box around the shape.
  return `polygon(${frame ? 'evenodd,' : ''}${[...(frame ? ['0 0,100% 0,100% 100%,0 100%,0 0'] : []), ...first.map(point), start, ...rest.flatMap((c) => [...c.map(point), point(c[0]), start])].join(',')})`;
}

const lean = (h, a) => a.map(([x, y]) => [x + (h / 2 - y) * 0.17, y]);
const PEER = [
  (w, h) => [[2, -20], [w * 0.3, 5], [w - 4, -2], [w + 3, h * 0.36], [w + 7, h + 20], [w * 0.62, h - 5], [-12, h + 3], [5, h * 0.34]],
  (w, h) => [[-22, -9], [w * 0.58, 8], [w + 2, -6], [w - 9, h * 0.55], [w + 20, h + 9], [w * 0.36, h - 6], [3, h + 6], [7, h * 0.3]],
  (w, h) => [[8, 3], [w * 0.46, -20], [w * 0.55, 1], [w + 8, 5], [w - 6, h * 0.5], [w - 2, h + 6], [w * 0.3, h - 7], [-22, h + 13], [2, h * 0.4]],
  (w, h) => [[-6, 2], [w * 0.7, 8], [w + 22, -14], [w, h * 0.5], [w - 8, h + 14], [w * 0.4, h - 5], [-6, h + 2], [6, h * 0.4]],
  (w, h) => [[-10, 9], [w * 0.34, -3], [w * 0.4, 1], [w + 20, -24], [w - 3, h * 0.4], [w - 10, h], [w * 0.46, h - 9], [-8, h + 17], [5, h * 0.5]],
];
const WHO = [
  (w, h) => [[-6, 6], [w + 10, -6], [w - 3, h * 0.6], [w - 9, h + 6], [2, h - 3]],
  (w, h) => [[2, -7], [w - 2, 4], [w + 8, h + 5], [w * 0.3, h - 2], [-8, h + 1]],
  (w, h) => [[-10, -4], [w + 2, 4], [w - 5, h + 9], [w * 0.45, h - 2], [1, h - 5]],
  (w, h) => [[4, 4], [w * 0.62, -10], [w * 0.7, 1], [w + 6, 3], [w - 3, h - 2], [-11, h + 7]],
  (w, h) => [[-3, 2], [w * 0.7, 1], [w + 11, -8], [w - 1, h * 0.5], [w + 1, h + 3], [-5, h + 5]],
];
const BTN = [
  (w, h) => [[-3, 5], [w + 9, -4], [w - 3, h - 2], [w * 0.3, h + 4], [-7, h - 3]],
  (w, h) => [[3, -6], [w - 1, 3], [w + 8, h + 4], [w * 0.4, h - 3], [-6, h]],
  (w, h) => [[-10, 0], [w * 0.7, 3], [w + 3, -4], [w - 4, h + 6], [2, h - 2]],
  (w, h) => [[2, 3], [w + 10, -5], [w - 2, h * 0.7], [w, h + 3], [-10, h + 2]],
];
const TILE_PAD = [26, 30, 26, 30];
const talking = (n) => (w, h, tag) => {
  const r = rng(n * 17 + 7), j = (a) => (r() - 0.5) * a;
  return cut([[-16 + j(8), 2], [w * 0.26, -7], [w * 0.3, 3], [w * 0.8, -10 + j(8)], [w + 26 + j(12), -16], [w + 2, h * 0.34], [w + 18 + j(10), h * 0.7], [w - 4, h + 9 + j(8)], [w * 0.6, h - 2], [w * 0.2, h + 7], [-24 + j(14), h + 12], [-2, h * 0.66], [-20 + j(14), h * 0.44], [2, h * 0.36]].map(tag), n + 3, 2.4, 34);
};

/** Every shape in shapes.css, by its property name less the `--ink-`. */
export const SHAPES = {
  // the open room, and the line under a row the pointer is on
  row: { w: 240, h: 35, pad: [10, 48, 6, 28], draw: (w, h, t) => cut([[-26, 6], [w * 0.24, -2], [w * 0.3, 3], [w * 0.8, 0], [w + 46, -9], [w + 2, h * 0.45], [w - 6, h - 4], [w * 0.5, h + 1], [-26, h - 3]].map(t), 9, 2, 46) },
  under: { w: 180, h: 35, draw: (w, h, t) => slash(t([-4, h - 3]), t([w * 0.94, h - 6]), 6, 5, 0.2, 0) },
  badge: { w: 24, h: 19, pad: [4, 10, 2, 8], draw: (w, h, t) => plain([[-8, h + 2], [1, 2], [w + 10, -4], [w + 1, h - 1]].map(t)) },
  // small plates: a button, a wide button, a face
  ...Object.fromEntries(BTN.map((f, i) => [`btn-${i + 1}`, { w: 38, h: 36, pad: [6, 10, 6, 10], draw: (w, h, t) => plain(f(w, h).map(t)) }])),
  wide: { w: 120, h: 34, pad: [6, 12, 6, 12], draw: (w, h, t) => cut([[-6, 3], [w * 0.7, 1], [w + 11, -5], [w - 3, h * 0.6], [w, h + 3], [w * 0.4, h - 1], [-11, h + 4], [-1, h * 0.5]].map(t), 12, 1.2, 60) },
  ...Object.fromEntries(WHO.map((f, i) => [`who-${i + 1}`, { w: 38, h: 38, pad: [10, 11, 9, 11], draw: (w, h, t) => plain(f(w, h).map(t)) }])),
  // a message that names you: a white slab with a red blade under it
  hit: { w: 640, h: 62, pad: [18, 70, 12, 48], draw: (w, h, t) => cut([[-18, 8], [w * 0.22, -5], [w * 0.26, 3], [w * 0.8, -6], [w + 66, -17], [w * 0.98, h * 0.36], [w + 4, h * 0.5], [w * 0.9, h - 4], [w * 0.5, h + 3], [w * 0.46, h - 4], [-46, h + 9], [-8, h * 0.52]].map(t), 8, 2.8, 60) },
  'hit-red': { w: 640, h: 62, pad: [18, 90, 14, 70], draw: (w, h, t) => [...slash(t([-70, h * 0.9]), t([w + 66, h * 0.5]), 34, 6, 0.3, 2), ...slash(t([w * 0.5, h + 9]), t([w + 90, h * 0.8]), 11, 8, 0.3, 0)] },
  // panels: a menu or popover, a dialog, and the shared picture's frame
  menu: { w: 190, h: 170, pad: [18, 40, 28, 34], draw: (w, h, t) => cut([[2, 2], [w * 0.4, -6], [w * 0.46, 0], [w + 40, -18], [w + 6, h * 0.3], [w + 8, h * 0.5], [w - 2, h + 6], [w * 0.3, h + 2], [-32, h + 28], [-6, h * 0.62]].map(t), 6, 2, 60) },
  panel: { w: 300, h: 260, pad: [14, 16, 14, 16], draw: (w, h, t) => cut([[-4, 2], [w * 0.36, -5], [w * 0.4, 0], [w + 14, -13], [w + 3, h * 0.24], [w + 8, h * 0.62], [w + 2, h + 5], [w * 0.62, h + 1], [w * 0.58, h + 7], [-14, h + 12], [-3, h * 0.6], [-8, h * 0.4]].map(t), 6, 2, 80) },
  dialog: { w: 440, h: 220, pad: [30, 46, 34, 40], draw: (w, h, t) => cut([[-8, 4], [w * 0.3, -12], [w * 0.34, -3], [w + 44, -28], [w + 6, h * 0.34], [w + 14, h * 0.6], [w - 2, h + 10], [w * 0.56, h + 2], [w * 0.5, h + 10], [-38, h + 32], [-6, h * 0.66], [-14, h * 0.4]].map(t), 6, 2.6, 80) },
  // drawn over the picture's edge, and the blades across two of its corners
  share: { w: 720, h: 405, frame: true, draw: (w, h, t) => cut([[7, 3], [w * 0.36, 7], [w * 0.4, 3], [w - 2, 1], [w - 9, h * 0.3], [w - 4, h * 0.46], [w, h - 6], [w * 0.7, h - 2], [w * 0.42, h - 8], [w * 0.38, h - 1], [1, h - 6], [7, h * 0.56], [2, h * 0.4]].map(t), 5, 1.6, 60) },
  'share-blade': { w: 720, h: 405, pad: [22, 30, 22, 30], draw: (w, h, t) => [...cut([[-26, -14], [w * 0.3, 4], [w * 0.12, 3], [6, 6], [3, h * 0.2], [-3, h * 0.62]].map(t), 21, 1.6, 60), ...cut([[w + 26, h + 16], [w * 0.66, h - 2], [w * 0.88, h - 3], [w - 6, h - 6], [w - 3, h * 0.8], [w + 3, h * 0.44]].map(t), 25, 1.6, 60)] },
  card: { w: 420, h: 90, draw: (w, h, t) => cut([[8, 3], [w * 0.4, 0], [w * 0.44, 5], [w, 1], [w - 9, h * 0.5], [w - 2, h - 5], [w * 0.6, h], [w * 0.56, h - 5], [0, h], [5, h * 0.5]].map(t), 7, 1.6, 90) },
  // people in the call
  ...Object.fromEntries(PEER.map((f, i) => [`tile-${i + 1}`, { w: 174, h: 106, pad: TILE_PAD, draw: (w, h, t) => cut(lean(h, f(w, h)).map(t), 6 + i, 2.4, 40) }])),
  ...Object.fromEntries([1, 2, 3].map((n) => [`talk-${n}`, { w: 174, h: 106, pad: TILE_PAD, draw: talking(n) }])),
  mute: { w: 190, h: 84, pad: [10, 40, 10, 40], draw: (w, h, t) => slash(t([-w * 0.1, h * 0.84]), t([w * 1.12, h * 0.16]), 16, 7, 0.4, 2) },
  'mute-s': { w: 36, h: 36, pad: [2, 6, 2, 6], draw: (w, h, t) => slash(t([-5, h * 0.86]), t([w + 5, h * 0.14]), 8, 7, 0.4, 0) },
  // the cross hair: the call's own edge, and the arm that locks on to whoever talks
  'cross-v': { w: 18, h: 800, draw: (w, h, t) => slash(t([7, -h * 0.03]), t([10, h * 1.02]), 15, 4, 0.46, 0) },
  'cross-h': { w: 316, h: 120, draw: () => [...slash([0, 67], [316, 55], 15, 9, 0.52, 0), ...arc(126, 60, 58, 100, 172, 11, 3), ...arc(126, 60, 57, 196, 268, 7, 5)] },
  'cross-p': { w: 110, h: 172, draw: (w, h, t) => [...slash(t([w / 2 + 2, -6]), t([w / 2 - 3, h + 10]), 11, 4, 0.5, 0)] },
  // long lines
  'line-v': { w: 14, h: 800, draw: (w, h, t) => [...slash(t([9, h * 0.1]), t([4, h + 40]), 5, 12, 0.3, 0), ...slash(t([12, -20]), t([6, 150]), 11, 14, 0.3, 0)] },
  'line-h': { w: 700, h: 14, draw: (w, h, t) => slash(t([0, 10]), t([w, 5]), 7, 8, 0.2, 0) },
};

// ---- the ground: fixed pieces, each placed from one corner of the window.
const svg = (w, h, body) => `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}">${body}</svg>\n`;
const face = (q, c, r, a, b, o) => fill(cut(q, o.seed, 1.6, 70), a) + fill(windows(q, c, r, o), b);
export const PIECES = {
  // top right, over the call column (226 px): x = 260 is the cross hair
  'city-top': svg(520, 280, face([[10, -30], [164, -60], [250, 150], [70, 214]], 7, 8, INK.grey, INK.black, { seed: 3, gx: 0.3, gy: 0.22, skip: 0.1 })
    + fill(windows([[200, -30], [526, -70], [526, 190], [280, 220]], 9, 9, { seed: 9, skip: 0.3, gx: 0.3 }), INK.grey)
    + fill(cut([[110, 220], [246, 176], [200, 236], [240, 268], [168, 262]], 4, 3, 30), INK.grey)),
  // the foot of the sidebar: city, then red across it into the chat
  'side-low': svg(330, 260, [
    fill(windows([[-20, 100], [200, 30], [234, 180], [-20, 246]], 8, 5, { seed: 6, skip: 0.22, gx: 0.26, gy: 0.2 }), INK.grey),
    fill(slash([150, 0], [10, 104], 5, 7), INK.grey),
    ...[[-30, 212, 320, 198, 26, 3], [30, 234, 270, 226, 9, 4], [-20, 180, 170, 168, 8, 5], [90, 202, 150, 116, 9, 6], [104, 202, 112, 92, 7, 8], [112, 204, 204, 142, 6, 9]].map(([a, b, c, d, w, s]) => fill(slash([a, b], [c, d], w, s), INK.red)),
  ].join('')),
  corner: svg(170, 72, fill(cut([[180, -10], [20, -10], [74, 30], [52, 38], [130, 66], [112, 40], [180, 58]], 5, 2, 30), INK.white)),
  // on a person: dark windows and one lighter blade while quiet, two red cuts while talking
  'tile-quiet': svg(96, 84, fill(windows([[14, 4], [88, -2], [92, 48], [26, 58]], 5, 3, { seed: 3, skip: 0.3 }), INK.black) + fill(slash([96, 60], [6, 78], 4, 11, 0.3, 0), INK.mid)),
  'tile-talk': svg(120, 60, fill(slash([4, 44], [122, 18], 10, 5), INK.red) + fill(slash([26, 56], [112, 42], 6, 9), INK.red)),
  // the word mark, and the two words' worth of room it needs
  mark: svg(150, 44, `<g fill="${INK.white}" transform="translate(2 4) scale(.36)">${wordPath('vesper')}</g>`),
};

// ---- the blade alphabet. Each stroke: x1 y1 x2 y2, width at the start, width at the end; 100 is the letter's height.
function glyphs() {
  return {
    A: [58, [32, -6, 0, 108, 6, 3], [29, -6, 51, 102, 13, 21], [-7, 74, 50, 64, 0, 10]], B: [50, [9, -4, 9, 104, 18, 17], [-6, 3, 46, 20, 8, 11], [46, 14, 14, 50, 14, 6], [12, 46, 48, 70, 8, 13], [50, 62, -8, 102, 17, 0]],
    C: [47, [60, -2, 2, 14, 0, 17], [9, 9, 9, 92, 19, 15], [2, 88, 62, 101, 17, 0]], D: [53, [9, -2, 9, 102, 18, 18], [-8, 3, 44, 22, 7, 14], [45, 16, 43, 74, 18, 15], [49, 68, -6, 103, 17, 0]],
    E: [45, [9, 2, 9, 98, 19, 18], [-9, 5, 60, -1, 15, 0], [6, 51, 46, 45, 14, 0], [-3, 93, 64, 101, 17, 0]], F: [43, [9, 2, 5, 112, 19, 2], [-9, 5, 60, -1, 15, 0], [6, 52, 46, 46, 14, 0]],
    G: [53, [62, -2, 2, 14, 0, 17], [9, 9, 9, 92, 19, 15], [2, 88, 52, 99, 17, 10], [47, 104, 47, 50, 15, 17], [24, 58, 60, 50, 0, 12]], H: [54, [9, -8, 9, 106, 19, 8], [46, -6, 46, 108, 8, 20], [-7, 58, 60, 44, 0, 11]],
    I: [20, [10, -8, 9, 108, 20, 7]], J: [41, [31, -8, 31, 90, 20, 16], [38, 84, -12, 103, 18, 0]], K: [54, [9, -6, 9, 106, 19, 12], [63, -10, 12, 56, 0, 13], [17, 42, 60, 112, 11, 17]],
    L: [43, [9, -10, 9, 98, 8, 20], [-3, 93, 64, 101, 17, 0]], M: [72, [9, 108, 11, -5, 4, 16], [8, -5, 38, 76, 18, 3], [63, -7, 36, 76, 12, 3], [61, -6, 64, 106, 13, 21]],
    N: [56, [9, 108, 9, -4, 4, 15], [5, -6, 51, 106, 20, 9], [50, -10, 50, 104, 4, 14]], O: [54, [9, 6, 9, 95, 19, 16], [-3, 11, 51, 2, 15, 11], [46, 0, 46, 92, 15, 19], [56, 88, 0, 100, 16, 9]],
    P: [50, [9, 0, 5, 112, 19, 2], [-9, 3, 50, 12, 8, 15], [45, 8, 43, 52, 18, 13], [49, 46, 6, 60, 15, 3]], Q: [54, [9, 6, 9, 95, 19, 16], [-3, 11, 51, 2, 15, 11], [46, 0, 46, 92, 15, 19], [56, 88, 0, 100, 16, 9], [28, 70, 68, 118, 14, 0]],
    R: [54, [9, 0, 6, 110, 19, 4], [-9, 3, 50, 12, 8, 15], [45, 8, 43, 46, 18, 11], [49, 42, 10, 58, 14, 4], [17, 52, 62, 112, 12, 17]], S: [47, [62, -3, 2, 13, 0, 16], [9, 8, 10, 46, 19, 14], [2, 38, 48, 60, 14, 15], [41, 54, 41, 90, 15, 19], [49, 86, -15, 102, 18, 0]],
    T: [48, [-10, 8, 62, 1, 4, 15], [26, 4, 22, 113, 20, 3]], U: [54, [9, -8, 9, 94, 20, 16], [0, 90, 50, 99, 16, 11], [46, -10, 46, 103, 8, 19]], V: [54, [3, -7, 27, 108, 21, 3], [64, -12, 25, 108, 3, 8]],
    W: [76, [4, -7, 22, 106, 20, 5], [39, 14, 21, 106, 3, 8], [37, 14, 55, 106, 12, 5], [82, -12, 54, 106, 3, 9]], X: [52, [0, -6, 55, 108, 20, 9], [62, -10, -8, 112, 2, 13]], Y: [50, [1, -7, 27, 56, 20, 12], [62, -12, 24, 58, 2, 11], [26, 48, 21, 113, 18, 3]],
    Z: [50, [-7, 10, 54, 1, 3, 15], [53, 3, 4, 96, 13, 12], [-3, 93, 64, 101, 17, 0]],
  };
}
/** One stroke's four corners (three where it ends in a point), leaning 12 degrees, y down. */
function stroke([x1, y1, x2, y2, a, b]) {
  const L = Math.hypot(x2 - x1, y2 - y1), ux = (x2 - x1) / L, uy = (y2 - y1) / L, nx = -uy, ny = ux, c = 0.32;
  const e = (x, y, w, s) => (w < 1 ? [[x, y]] : [[x + ((nx * w) / 2) * s + ux * w * c * s, y + ((ny * w) / 2) * s + uy * w * c * s], [x - ((nx * w) / 2) * s - ux * w * c * s, y - ((ny * w) / 2) * s - uy * w * c * s]]);
  return [...e(x1, y1, a, 1), ...e(x2, y2, b, -1)].map(([x, y]) => [x + (100 - y) * SKEW, y]);
}
function wordPath(s) {
  let x = 0, d = '';
  for (const ch of s.toUpperCase()) { const [adv, ...ks] = glyphs()[ch]; for (const k of ks) d += 'M' + stroke(k).map(([a, b]) => `${round(a + x)} ${round(b)}`).join('L') + 'Z'; x += adv + 12; }
  return `<path d="${d}"/>`;
}

/** The alphabet as a TrueType font in a WOFF wrapper: 1000 units an em, capitals 700 tall, small letters drawn as capitals. */
export function font() {
  const S = 7, u16 = (n) => { const b = Buffer.alloc(2); b.writeUInt16BE(n & 0xffff); return b; }, u32 = (n) => { const b = Buffer.alloc(4); b.writeUInt32BE(n >>> 0); return b; };
  const cat = (...a) => Buffer.concat(a.flat().map((x) => (typeof x === 'number' ? u16(x) : x)));
  const G = glyphs(), names = Object.keys(G);
  const made = names.map((n) => {
    const [adv, ...ks] = G[n];
    const cs = ks.map((k) => {
      const c = stroke(k).map(([x, y]) => [Math.round(x * S), Math.round((100 - y) * S)]);
      const area = c.reduce((s, [x, y], i) => { const [p, q] = c[(i + 1) % c.length]; return s + x * q - p * y; }, 0);
      return area > 0 ? c.reverse() : c; // every outline runs clockwise, so strokes that cross add up
    });
    const all = cs.flat(), X = all.map((p) => p[0]), Y = all.map((p) => p[1]);
    let px = 0, py = 0;
    const dx = [], dy = [];
    for (const [x, y] of all) { dx.push(x - px); dy.push(y - py); [px, py] = [x, y]; }
    const ends = []; let n0 = -1;
    for (const c of cs) ends.push((n0 += c.length));
    const box = [Math.min(...X), Math.min(...Y), Math.max(...X), Math.max(...Y)];
    let data = cat(cs.length, ...box, ...ends, 0, Buffer.from(all.map((_, i) => (i ? 1 : 0x41))), ...dx, ...dy); // on-curve points, 16-bit steps; 0x40: strokes overlap
    if (data.length % 4) data = Buffer.concat([data, Buffer.alloc(4 - (data.length % 4))]);
    return { adv: (adv + 12) * S, data, box, points: all.length, contours: cs.length };
  });
  const empty = { adv: 26 * S, data: Buffer.alloc(0), box: [0, 0, 0, 0], points: 0, contours: 0 };
  const list = [empty, empty, ...made]; // .notdef, space, A to Z
  const loca = [0]; for (const g of list) loca.push(loca.at(-1) + g.data.length);
  const all = made.map((g) => g.box), bbox = [Math.min(...all.map((b) => b[0])), Math.min(...all.map((b) => b[1])), Math.max(...all.map((b) => b[2])), Math.max(...all.map((b) => b[3]))];
  // cmap format 4: space, A to Z, a to z
  const seg = [[32, 32, 1], [65, 90, 2], [97, 122, 2], [0xffff, 0xffff, 0]], n = seg.length;
  const sub = cat(...seg.map((s) => s[1]), 0, ...seg.map((s) => s[0]), ...seg.map(([a, , g]) => (a === 0xffff ? 1 : g - a)), ...seg.map(() => 0));
  const cmap4 = cat(4, 14 + sub.length, 0, n * 2, 8, 2, n * 2 - 8, sub);
  const utf16 = (s) => Buffer.from(s, 'utf16le').swap16();
  const strings = [[1, 'Ink Blade'], [2, 'Regular'], [3, 'Ink Blade 1'], [4, 'Ink Blade'], [5, 'Version 1.0'], [6, 'InkBlade']].map(([id, s]) => [id, utf16(s)]);
  let at = 0;
  const records = strings.map(([id, b]) => { const r = cat(3, 1, 0x409, id, b.length, at); at += b.length; return r; });
  const tables = {
    'OS/2': cat(4, 550, 900, 5, 0, 650, 600, 0, 75, 650, 600, 0, 350, 50, 300, 0, Buffer.alloc(10), u32(1), u32(0), u32(0), u32(0), Buffer.from('NONE'), 0x40, 32, 122, 800, -200, 0, 900, 250, u32(1), u32(0), 700, 700, 0, 32, 1),
    cmap: cat(0, 1, 3, 1, u32(12), cmap4),
    glyf: Buffer.concat(list.map((g) => g.data)),
    head: cat(1, 0, 1, 0, u32(0), u32(0x5f0f3cf5), 3, 1000, Buffer.alloc(16), ...bbox, 0, 8, 2, 1, 0),
    hhea: cat(1, 0, 900, -250, 0, Math.max(...list.map((g) => g.adv)), bbox[0], 0, bbox[2], 1, 0, 0, 0, 0, 0, 0, 0, list.length),
    hmtx: cat(...list.flatMap((g) => [g.adv, g.box[0]])),
    loca: Buffer.concat(loca.map(u32)),
    maxp: cat(1, 0, list.length, Math.max(...list.map((g) => g.points)), Math.max(...list.map((g) => g.contours)), 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0),
    name: cat(0, records.length, 6 + records.length * 12, ...records, ...strings.map((s) => s[1])),
    post: cat(3, 0, 0, 0, -100, 50, u32(0), u32(0), u32(0), u32(0), u32(0)),
  };
  const pad = (b) => (b.length % 4 ? Buffer.concat([b, Buffer.alloc(4 - (b.length % 4))]) : b);
  const sum = (b) => { let s = 0; for (let i = 0; i < b.length; i += 4) s = (s + b.readUInt32BE(i)) >>> 0; return s; };
  const tags = Object.keys(tables).sort((a, b) => (a < b ? -1 : 1)), k = tags.length, pow = 2 ** Math.floor(Math.log2(k));
  // the whole-font checksum, over the plain TrueType file
  let off = 12 + 16 * k;
  const dir = cat(1, 0, k, pow * 16, Math.log2(pow), (k - pow) * 16, ...tags.map((t) => { const b = tables[t], r = cat(Buffer.from(t), u32(sum(pad(b))), u32(off), u32(b.length)); off += pad(b).length; return r; }));
  tables.head.writeUInt32BE((0xb1b0afba - sum(Buffer.concat([dir, ...tags.map((t) => pad(tables[t]))]))) >>> 0, 8);
  // WOFF 1.0: each table deflated where that helps
  let w = 44 + 20 * k;
  const packed = tags.map((t) => { const b = tables[t], z = deflateSync(b, { level: 9 }), body = z.length < b.length ? z : b, o = w; w += pad(body).length; return { t, b, body, o }; });
  // the directory's checksums are of the tables as first written (head with its adjustment at 0)
  const headSum = (t, b) => { if (t !== 'head') return sum(pad(b)); const c = Buffer.from(b); c.writeUInt32BE(0, 8); return sum(pad(c)); };
  return Buffer.concat([Buffer.from('wOFF'), u32(0x00010000), u32(w), cat(k, 0), u32(off), cat(1, 0), Buffer.alloc(20), ...packed.map((p) => cat(Buffer.from(p.t), u32(p.o), u32(p.body.length), u32(p.b.length), u32(headSum(p.t, p.b)))), ...packed.map((p) => pad(p.body))]);
}

/** shapes.css as text. `--ink-x` is the clip and `--ink-x-in` the inset of the pseudo-element that carries it. */
export const shapesCss = () => `/* Written by scripts/ink.mjs: change the shapes there and run it again. */
html[data-theme='ink'] {
${Object.entries(SHAPES).map(([n, s]) => `  --ink-${n}: ${polygon(s)};${s.pad ? ` --ink-${n}-in: ${s.pad.map((p) => (p ? `-${p}px` : 0)).join(' ')};` : ''}`).join('\n')}
}
`;

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const dir = new URL('../src/styles/ink/', import.meta.url);
  writeFileSync(new URL('shapes.css', dir), shapesCss());
  for (const [n, s] of Object.entries(PIECES)) writeFileSync(new URL(`${n}.svg`, dir), s);
  writeFileSync(new URL('blade.woff', dir), font());
}
