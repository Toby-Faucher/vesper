// The browser TV end to end (ADR 0023): two people in real Chromium, the TV's machine, and a page that says what reached it.
// Checks the vote, that both see and hear the page, that only the holder's mouse and keyboard arrive, that the remote passes,
// a video file, and that the TV's browser ends with the call. Prints the delays of picture, sound and remote.
//
// The TV's machine is started here (Linux: Xvfb, pulseaudio, parec and chromium on PATH, and the built tv/ program), or with
// TV_MACHINE=1 is one that connects by itself: tv/nix/test.nix, which gives it the token and the address.
// TV_ONLY=attack leaves out the other steps with tabs.
// TV_OLD=1: the machine's program is one from before tabs (3.3.0).
// Needs dist/ and a server like the other tests. TV_SHOTS=<dir> saves pictures and the frames of a recording. Run: node e2e/tv-browser.mjs
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { chmod, mkdir, mkdtemp, readdir, readFile, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { connect, createServer as createTcp } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { hostile } from './fixtures/tv-hostile.mjs';
import { browser, cli, cspViolations, openRoom, ORIGIN, signup, sleep, startServer, track, until } from './lib.mjs';

const { TV_MACHINE, TV_OLD, TV_ONLY, TV_PAGE, TV_SHOTS, TV_BIN = fileURLToPath(new URL('../../tv/target/release/vesper-tv', import.meta.url)) } = process.env;
const FILE = process.env.TV_FILE; // a video in the TV's folder, for example Big Buck Bunny
const shot = async (page, name) => TV_SHOTS && page.screenshot({ path: `${TV_SHOTS}/${name}.png` });
const med = (a) => [...a].sort((x, y) => x - y)[a.length >> 1];
const p95 = (a) => [...a].sort((x, y) => x - y)[Math.floor(a.length * 0.95)];

// The page the TV opens, and what it told us.
const said = [];
const html = await readFile(new URL('./fixtures/tv-page.html', import.meta.url));
// A page that opens others: a link, a window with a size, and thirty windows on one click. Each is as big as half the screen.
const links = `<!doctype html><title>Links</title><style>body { margin: 0; background: #216; } a, button { position: absolute; top: 0; height: 1080px; width: 640px; font: 60px sans-serif; color: #fff; background: #428; border: 4px solid #fff; }</style>
<a href="/two" target="_blank">A link</a><button style="left: 640px" onclick="open('/three', '', 'width=500,height=400')">A window</button>
<button style="left: 1280px" onclick="for (let i = 0; i < 30; i++) open('/many' + i, '', 'width=500,height=400')">Many</button>`;
const plain = (path) => `<!doctype html><title>Page ${path}</title><body style="background: #261; color: #fff; font: 80px sans-serif">${path}</body>`;
const reached = []; // whom the TV's browser asked, and for what
const elsewhere = () => (TV_MACHINE ? 'http://203.0.113.10' : `http://localhost:${site.address().port}`); // the same server under another name
const site = createServer((req, res) => {
  reached.push(req.headers.host + req.url);
  const bad = hostile[req.url.split('?')[0]];
  if (bad) return res.writeHead(200, { 'content-type': 'text/html' }).end(bad.replace("src = '/", `src = '${elsewhere()}/`));
  if (req.url === '/time') return res.end(String(Date.now()));
  if (req.method !== 'POST') return res.writeHead(200, { 'content-type': 'text/html' }).end(req.url === '/' ? html : req.url === '/links' ? links : plain(req.url));
  let body = '';
  req.on('data', (d) => (body += d)).on('end', () => { said.push({ at: Date.now(), ...JSON.parse(body) }); res.end(); });
});
await new Promise((r) => site.listen(TV_MACHINE ? 80 : 0, TV_MACHINE ? '0.0.0.0' : '127.0.0.1', r));
const page = TV_PAGE ?? `http://127.0.0.1:${site.address().port}/`;

const token = TV_MACHINE ? (await readFile(process.env.TV_TOKEN_FILE, 'utf8')).trim() : randomBytes(32).toString('hex');
process.env.VESPER_TV_TOKEN_SHA256 = createHash('sha256').update(token).digest('hex');
const dir = await mkdtemp(join(tmpdir(), 'vesper-tv-'));
const stop = await startServer(TV_MACHINE ? { udpIp: process.env.TV_SERVER_IP } : {});
// Another machine reaches the server here, which itself listens on 127.0.0.1.
const door = createTcp((c) => { const to = connect(new URL(ORIGIN).port, '127.0.0.1'); c.pipe(to).pipe(c); c.on('error', () => to.destroy()); to.on('error', () => c.destroy()); });
if (TV_MACHINE) await new Promise((r) => door.listen(443, process.env.TV_DOOR_IP, r));
let stage;
if (!TV_MACHINE) {
  await writeFile(join(dir, 'token'), token, { mode: 0o600 });
  await mkdir(join(dir, 'run'));
  await chmod(join(dir, 'run'), 0o700);
  const env = {
    ...process.env, VESPER_TV_DIR: join(dir, 'run'), VESPER_TV_SERVER: ORIGIN.replace('http', 'ws') + '/ws/tv', VESPER_TV_TOKEN_FILE: join(dir, 'token'), VESPER_TV_STATS: '1',
  };
  stage = track(TV_BIN, ['stage'], { env, stdio: ['ignore', 'inherit', process.env.TV_LOUD ? 'inherit' : 'ignore'] });
  await sleep(300);
  track(TV_BIN, ['agent'], { env, stdio: ['ignore', 'inherit', 'inherit'] });
}

// The viewer's side of the clock, the tone and the press block, for `secs` seconds. Times are Date.now(), as the page's.
const watch = (p, secs) => p.evaluate(async (secs) => {
  const video = document.querySelector('[aria-label="Vesper TV"] video');
  const c = Object.assign(document.createElement('canvas'), { width: 1920, height: 740 });
  const g = c.getContext('2d', { willReadFrequently: true });
  const wall = (t) => performance.timeOrigin + t;
  const ages = [], flashes = [], tones = [];
  let lit = true, loud = true, done = false, frames = 0;
  const on = (x, y) => g.getImageData(x, y, 1, 1).data[1] > 128;
  const frame = (now, meta) => {
    frames++;
    g.drawImage(video, 0, 0);
    let t = 0;
    for (let i = 0; i < 42; i++) if (on(i * 45 + 22, 30)) t += 2 ** i;
    const age = wall(meta.expectedDisplayTime) - t;
    if (Math.abs(age) < 5000) ages.push(age);
    const f = on(950, 370);
    if (f && !lit) flashes.push(wall(meta.expectedDisplayTime));
    lit = f;
    if (!done) video.requestVideoFrameCallback(frame);
  };
  video.requestVideoFrameCallback(frame);
  const out = window.__out.find((x) => x.ctx.state === 'running');
  const an = new AnalyserNode(out.ctx, { fftSize: 512, smoothingTimeConstant: 0 });
  window.__skip = true;
  out.an.connect(an);
  const b = new Float32Array(an.fftSize);
  const t0 = performance.now();
  while (performance.now() - t0 < secs * 1000) {
    an.getFloatTimeDomainData(b);
    const l = b.some((x) => Math.abs(x) > 0.1);
    if (l && !loud) tones.push(wall(performance.now()));
    loud = l;
    await new Promise((r) => setTimeout(r, 2));
  }
  done = true;
  const late = (a) => a.map((t) => t % 1000).map((t) => (t > 900 ? t - 1000 : t)); // from the full second it was made at
  const s = [...(await window.__pcs.find((x) => x.connectionState === 'connected').getStats()).values()].find((x) => x.type === 'inbound-rtp' && x.kind === 'video' && x.bytesReceived > 0);
  const each = (total, n) => Math.round((1000 * (total ?? 0)) / Math.max(1, n));
  // Where a frame's time goes in this browser, in ms: waiting for its turn, decoding, both and all between.
  const inside = { buffer: each(s.jitterBufferDelay, s.jitterBufferEmittedCount), decode: each(s.totalDecodeTime, s.framesDecoded), all: each(s.totalProcessingDelay, s.framesDecoded), lost: s.packetsLost, dropped: s.framesDropped, freezes: s.freezeCount };
  // The two tracks of the TV: what each waits in the buffer, how many reports it got, and which moment plays now.
  const all = [...(await window.__pcs.find((x) => x.connectionState === 'connected').getStats()).values()];
  for (const r of all.filter((x) => x.type === 'inbound-rtp' && x.packetsReceived > 50)) {
    const o = all.find((x) => x.type === 'remote-outbound-rtp' && x.ssrc === r.ssrc);
    inside[r.kind + r.mid] = { buffer: each(r.jitterBufferDelay, r.jitterBufferEmittedCount), target: each(r.jitterBufferTargetDelay, r.jitterBufferEmittedCount), min: each(r.jitterBufferMinimumDelay, r.jitterBufferEmittedCount), reports: o?.reportsSent, playing: r.estimatedPlayoutTimestamp };
  }
  return { ages, flashes: late(flashes), tones: late(tones), fps: frames / secs, inside, size: `${video.videoWidth}x${video.videoHeight}` };
}, secs);

// How long a press of the holder takes to show in the holder's own picture.
const press = async (p) => {
  await p.evaluate(() => {
    const video = document.querySelector('[aria-label="Vesper TV"] video');
    const g = Object.assign(document.createElement('canvas'), { width: 192, height: 108 }).getContext('2d', { willReadFrequently: true });
    window.__press = new Promise((r) => addEventListener('pointerdown', () => {
      const t0 = performance.now();
      const frame = (_, meta) => {
        g.drawImage(video, 0, 0, 192, 108);
        if (g.getImageData(31, 37, 1, 1).data[1] > 128) r(meta.expectedDisplayTime - t0);
        else video.requestVideoFrameCallback(frame);
      };
      video.requestVideoFrameCallback(frame);
    }, { once: true, capture: true }));
  });
  await p.mouse.down();
  const ms = await Promise.race([p.evaluate(() => window.__press), sleep(5000)]);
  await p.mouse.up();
  await sleep(300 + Math.random() * 100);
  return ms;
};

// Frames of what `page` shows until the returned function is called, with a list for ffmpeg's concat.
const record = async (page, name) => {
  if (!TV_SHOTS) return async () => {};
  const to = join(TV_SHOTS, name);
  await mkdir(to, { recursive: true });
  const cdp = await page.context().newCDPSession(page);
  const frames = [];
  cdp.on('Page.screencastFrame', ({ data, metadata, sessionId }) => {
    frames.push([Buffer.from(data, 'base64'), metadata.timestamp]);
    void cdp.send('Page.screencastFrameAck', { sessionId });
  });
  await cdp.send('Page.startScreencast', { format: 'jpeg', quality: 80 });
  return async () => {
    await cdp.send('Page.stopScreencast');
    const file = (i) => `${String(i).padStart(5, '0')}.jpg`;
    await Promise.all(frames.map(([data], i) => writeFile(join(to, file(i)), data)));
    await writeFile(join(to, 'list.txt'), frames.map(([, t], i) => `file ${file(i)}\nduration ${((frames[i + 1]?.[1] ?? t + 0.04) - t).toFixed(4)}\n`).join(''));
  };
};

// What the page plays, as in share-sound.mjs; and its sockets, to send what the page itself would not.
const tap = () => {
  window.__out = [];
  const connect = AudioNode.prototype.connect;
  AudioNode.prototype.connect = function (to, ...a) {
    if (to instanceof AudioDestinationNode && !window.__skip) {
      let t = window.__out.find((x) => x.ctx === this.context);
      if (!t) window.__out.push((t = { ctx: this.context, an: new AnalyserNode(this.context, { fftSize: 2048 }) }));
      connect.call(this, t.an);
    }
    return connect.call(this, to, ...a);
  };
  const send = WebSocket.prototype.send;
  WebSocket.prototype.send = function (...a) { window.__ws = this; return send.apply(this, a); };
};

let last; // a page to take a picture of when a step fails
try {
  const viewport = { width: 1440, height: 900 };
  const [alice, bob] = await Promise.all([browser('alice', [], { viewport }), browser('bob', [], { viewport })]);
  const [a, b] = [alice.page, bob.page];
  last = b;
  for (const p of [a, b]) await p.addInitScript(tap);
  await signup(a, await cli(['create-owner']), 'alice');
  const invite = await a.evaluate(() =>
    fetch('/api/invites', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ role: 'member', max_uses: 1, expires_hours: 1 }) }).then((r) => r.json()));
  await signup(b, invite.url, 'bob');
  for (const p of [a, b]) {
    await openRoom(p, 'general');
    await p.getByRole('button', { name: 'Join voice' }).click();
    await p.getByRole('region', { name: 'Call', exact: true }).waitFor();
    await p.getByRole('button', { name: 'Mute', exact: true }).click(); // the fake mic beeps
  }
  const tv = (p) => p.getByRole('region', { name: 'Vesper TV' });
  const hands = (p) => tv(p).getByRole('application');
  await a.getByRole('button', { name: 'Turn on the TV' }).click();
  const suggestion = (p) => tv(p).getByLabel('Suggest a website, a YouTube link or a search');
  const address = (p) => tv(p).getByLabel('Search or type an address');
  await suggestion(b).waitFor({ timeout: 90000 }); // the TV's machine connects
  await suggestion(b).fill(page);
  await tv(b).getByRole('button', { name: 'Suggest' }).click();
  const t0 = Date.now();
  await tv(a).getByRole('button', { name: `Vote for ${page}` }).click();
  const playing = (p) => p.waitForFunction(() => document.querySelector('[aria-label="Vesper TV"] video')?.videoWidth === 1920, null, { timeout: 30000 });
  await Promise.all([playing(a), playing(b)]);
  console.log(`the vote opens the page, both see it: ok, ${((Date.now() - t0) / 1000).toFixed(1)} s after the last vote`);
  await until('the page itself runs', 10000, async () => (await watch(b, 0.5)).ages.length > 5);
  await sleep(2000);
  await shot(a, '06-browser-tv-with-the-remote');

  const [wa, wb] = await Promise.all([watch(a, 15), watch(b, 15)]);
  for (const [n, w] of [['alice', wa], ['bob', wb]]) {
    console.log(`${n}: ${w.size} at ${w.fps.toFixed(1)} fps; picture ${med(w.ages)?.toFixed(0)} ms old (p95 ${p95(w.ages)?.toFixed(0)}); sound ${med(w.tones)?.toFixed(0)} ms late, flash ${med(w.flashes)?.toFixed(0)} ms, over ${w.tones.length} seconds`);
    console.log(`  in ${n}'s browser: ${JSON.stringify(w.inside)}`);
    assert.ok(w.ages.length > 100 && w.tones.length >= 8 && w.flashes.length >= 8, `${n} does not see and hear it: ${JSON.stringify({ ages: w.ages.length, tones: w.tones.length, flashes: w.flashes.length })}`);
    const apart = med(w.tones) - med(w.flashes);
    assert.ok(Math.abs(apart) < 150, `${n}: picture and sound are apart`);
  }
  console.log('both see and hear it: ok');

  // Theater mode gives the picture the room of the chat, and it stays all on the screen.
  const size = () => b.evaluate(() => {
    const [v, tv] = ['video', ''].map((s) => document.querySelector(`[aria-label="Vesper TV"] ${s}`.trim()).getBoundingClientRect());
    return { w: v.width, h: v.height, inside: v.top >= tv.top && v.bottom <= tv.bottom && v.left >= tv.left && v.right <= tv.right };
  });
  const small = await size();
  await tv(b).getByRole('button', { name: 'Theater mode' }).click();
  await sleep(300);
  const big = await size();
  console.log(`theater mode: the picture goes from ${Math.round(small.w)}x${Math.round(small.h)} to ${Math.round(big.w)}x${Math.round(big.h)}`);
  assert.ok(small.inside && big.inside, 'the picture sticks out of the panel');
  assert.ok(big.w * big.h > 1.4 * small.w * small.h, 'theater mode did not make the picture much larger');
  assert.ok(Math.abs(big.w / big.h - 16 / 9) < 0.02, 'the picture is not 16:9');
  await tv(b).getByRole('button', { name: 'Theater mode' }).click();

  // The holder's mouse and keyboard.
  const spot = async (p, x, y) => {
    const r = await hands(p).boundingBox();
    const s = Math.min(r.width / 1920, r.height / 1080);
    return [r.x + (r.width - 1920 * s) / 2 + x * s, r.y + (r.height - 1080 * s) / 2 + y * s];
  };
  said.length = 0;
  await a.mouse.move(...(await spot(a, 310, 370)));
  const delays = [];
  for (let i = 0; i < 12; i++) delays.push(await press(a));
  assert.ok(delays.every(Boolean), `a press did not show: ${delays}`);
  console.log(`a press shows on the holder's screen after ${med(delays).toFixed(0)} ms (${Math.min(...delays).toFixed(0)} to ${Math.max(...delays).toFixed(0)})`);
  const hit = said.find((s) => s.down === 0);
  assert.ok(Math.abs(hit.x - 310) < 4 && Math.abs(hit.y - 370) < 4, `the click landed at ${hit.x}, ${hit.y}`);
  const cut = await record(a, 'recording-remote');
  await a.mouse.wheel(0, 200);
  await until('the wheel arrives', 3000, () => said.some((s) => s.wheel === 1));
  await a.mouse.click(...(await spot(a, 400, 780)));
  // Playwright has only the US keys: the two others are key events as a layout that has them sends.
  const other = (key) => a.evaluate((key) => { for (const t of ['keydown', 'keyup']) document.activeElement.dispatchEvent(new KeyboardEvent(t, { key, bubbles: true, cancelable: true })); }, key);
  await a.keyboard.type('Hello, Zo', { delay: 60 });
  await other('ë');
  await a.keyboard.type(' & 10');
  await other('€');
  await other('ж');
  await a.keyboard.type('! (test)', { delay: 60 });
  await until('the keys arrive', 5000, () => said.findLast((s) => s.typed)?.typed === 'Hello, Zoë & 10€ж! (test)').catch((e) => { throw new Error(`${e.message}: got ${said.findLast((s) => s.typed)?.typed}`); });
  await shot(a, '07-the-holder-types-in-the-tvs-browser');
  await cut();
  console.log("the holder's mouse, wheel and keyboard: ok");

  // Bob has no remote: no controls, and what his page would not send is refused by the server.
  assert.equal(await hands(b).count(), 0, 'bob has the mouse without the remote');
  said.length = 0;
  await b.evaluate(() => {
    for (const input of [{ type: 'move', x: 0.2, y: 0.3 }, { type: 'button', button: 0, down: true }, { type: 'button', button: 0, down: false }, { type: 'key', key: 'x', down: true }]) window.__ws.send(JSON.stringify({ type: 'tv_input', input }));
  });
  await sleep(1000);
  assert.deepEqual(said, [], 'the TV obeyed someone without the remote');
  console.log('someone without the remote cannot control it: ok');

  await a.keyboard.down('Shift'); // held while it passes: the TV must let go of it
  const passing = tv(a).getByRole('group', { name: 'Pass the remote' }).getByRole('button');
  assert.deepEqual(await passing.evaluateAll((all) => all.map((b) => b.getAttribute('aria-label'))), ['Pass the remote to bob'], 'the TV itself can get the remote');
  await passing.click();
  await hands(b).waitFor();
  await hands(a).waitFor({ state: 'detached' });
  await b.mouse.click(...(await spot(b, 400, 780)));
  await b.keyboard.press('End'); // the click put the caret inside alice's text
  await b.keyboard.type(' bob');
  await until("bob's keys arrive", 5000, () => said.findLast((s) => s.typed)?.typed.endsWith(' bob'));
  await a.keyboard.up('Shift');
  await shot(b, '08-the-remote-passed-to-bob');
  console.log('the remote is passed: ok');

  // Bob floods it with characters that no keyboard has, which are slow to type, and passes on: none of what waits is typed.
  const typed = () => said.findLast((s) => s.typed)?.typed;
  await b.evaluate(async () => {
    const send = (m) => window.__ws.send(JSON.stringify(m));
    for (let i = 0; i < 240; i++) {
      for (const down of [true, false]) send({ type: 'tv_input', input: { type: 'key', key: String.fromCodePoint(0x4e00 + i), down } });
      await new Promise((r) => setTimeout(r, 1000 / 45));
    }
  });
  const flood = typed();
  await tv(b).getByRole('button', { name: 'Pass the remote to alice' }).click();
  await hands(a).waitFor();
  await sleep(400); // what was typed before the pass is told by now
  const after = typed();
  await sleep(2500);
  assert.ok(flood.length > 20, 'the flood never came: this proves nothing');
  assert.equal(typed(), after, 'what the last holder sent was typed after the pass');
  console.log(`a former holder's flood ends with the pass (${[...after].length} of 240 characters typed): ok`);
  await tv(a).getByRole('button', { name: 'Pass the remote to bob' }).click();
  await hands(b).waitFor();

  // Tabs, and the one field (ADR 0024). Bob has the remote.
  const tabs = tv(b).getByRole('list', { name: 'Tabs' });
  // As a pattern, which tells 'Links' from the address /links that a tab is named by until it has a title.
  const front = (name, timeout = 8000) => tabs.locator('[aria-current]', { hasText: new RegExp(name.replaceAll('?', '\\?')) }).waitFor({ timeout });
  const names = () => tabs.getByRole('button', { name: /^(?!Close )/ }).allTextContents();
  const add = async (text) => {
    await tv(b).getByRole('button', { name: 'New tab' }).click();
    await b.keyboard.type(text);
    await b.keyboard.press('Enter');
  };
  const steer = async () => {
    await front('TV test page');
    assert.equal(await address(b).inputValue(), page, 'the field shows where the TV is');
    assert.equal(await tabs.count(), 1);
    assert.equal(await tv(a).getByRole('list', { name: 'Tabs' }).count(), 0, 'alice has tabs without the remote');
    await add(`${page}links`);
    await front('Links');
    await sleep(1000);
    const hidden = await watch(b, 3);
    assert.deepEqual([hidden.tones.length, hidden.ages.length], [0, 0], 'a tab behind another is seen or heard');
    console.log('a new tab with an address, and the one behind it is silent: ok');
    await b.mouse.click(...(await spot(b, 300, 500)));
    await front('Page /two');
    await tabs.getByRole('button', { name: 'Links', exact: true }).click();
    await front('Links');
    await sleep(500);
    await b.mouse.click(...(await spot(b, 900, 500)));
    await front('Page /three');
    assert.deepEqual(await names(), ['TV test page', 'Links', 'Page /two', 'Page /three']);
    await sleep(700);
    await shot(b, '17-tabs-and-an-address-bar');
    await tv(a).getByLabel('Suggest a website, a YouTube link or a search').fill('big buck bunny');
    await shot(a, '18-suggesting-without-the-remote');
    await tv(a).getByLabel('Suggest a website, a YouTube link or a search').fill('');
    // Full screen is the whole panel: the holder keeps the tabs and the field, and both see who has the remote.
    const message = (p) => p.getByRole('textbox', { name: 'Message', exact: true });
    const fill = async (p) => {
      await tv(p).getByRole('button', { name: 'Full screen', exact: true }).click();
      await tv(p).getByRole('button', { name: 'Leave full screen' }).waitFor();
      assert.equal(await p.evaluate(() => document.fullscreenElement?.getAttribute('aria-label')), 'Vesper TV');
    };
    const left = (p) => until('out of full screen', 5000, () => p.evaluate(() => !document.fullscreenElement));
    let moved = 0;
    const rouse = (p) => p.mouse.move(600 + 40 * (++moved % 2), 300);
    await fill(a);
    await message(b).fill('in full screen?');
    await message(b).press('Enter');
    await rouse(a);
    await tv(a).getByRole('button', { name: '1 new in chat' }).click();
    await left(a);
    await suggestion(a).fill('big buck bunny');
    await suggestion(a).press('Enter');
    await tv(b).getByRole('list', { name: 'Suggestions' }).waitFor();
    for (const p of [b, a]) await fill(p);
    await tv(b).getByText('You have the remote').waitFor();
    await tv(a).getByText('bob has the remote').waitFor();
    assert.ok((await size()).inside, 'in full screen the picture sticks out of the panel');
    await hands(b).focus();
    await b.keyboard.press('Control+l');
    assert.ok(await address(b).evaluate((e) => e === document.activeElement && e.getBoundingClientRect().height > 0), 'no address field in full screen');
    await tabs.waitFor();
    await shot(b, '18b-full-screen-holder');
    // Without the remote it is a film: the picture is as large as the screen takes, and the row goes after a quiet moment.
    const fills = () => a.evaluate(() => {
      const r = document.querySelector('[aria-label="Vesper TV"] video').getBoundingClientRect();
      return Math.abs(r.width - Math.min(innerWidth, (innerHeight * 16) / 9)) < 1 && Math.abs(r.height - Math.min(innerHeight, (innerWidth * 9) / 16)) < 1;
    });
    const leave = tv(a).getByRole('button', { name: 'Leave full screen' });
    const seen = () => leave.evaluate((e) => {
      let o = 1;
      for (let n = e; n; n = n.parentElement) o *= Number(getComputedStyle(n).opacity);
      return o;
    });
    const gone = () => until('the row goes', 8000, async () => (await seen()) === 0);
    const back = (by) => until(`the row comes back for ${by}`, 2000, async () => (await seen()) === 1);
    assert.ok(await fills(), 'without the remote the picture does not fill the screen');
    await rouse(a);
    await back('the mouse');
    await shot(a, '18c-full-screen-without-the-remote');
    await gone();
    await shot(a, '18d-full-screen-the-row-gone');
    await rouse(a);
    await back('the mouse again');
    // A finger on the faded row brings it back and presses nothing.
    const spotOfTake = await tv(a).getByRole('button', { name: 'Take the remote' }).boundingBox();
    const touch = await a.context().newCDPSession(a);
    await touch.send('Emulation.setTouchEmulationEnabled', { enabled: true });
    await gone();
    await touch.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x: spotOfTake.x + spotOfTake.width / 2, y: spotOfTake.y + spotOfTake.height / 2 }] });
    await touch.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
    await back('a finger');
    await sleep(1000);
    assert.equal(await tv(a).getByText('bob has the remote').count(), 1, 'a touch on the faded row pressed what was under it');
    await touch.send('Emulation.setTouchEmulationEnabled', { enabled: false });
    // The keyboard: a key brings it back, and it stays while the focus is in it.
    await gone();
    await a.keyboard.press('Tab');
    await back('a key');
    await sleep(4000);
    assert.equal(await seen(), 1, 'the row faded from under the keyboard');
    await a.evaluate(() => document.activeElement.blur());
    await gone();
    // The remote passed to someone in full screen gives them the holder's layout, and takes it from the other.
    await tv(b).getByRole('button', { name: 'Pass the remote to alice' }).click();
    await address(a).waitFor();
    assert.equal(await seen(), 1, 'the holder has a faded row');
    assert.ok(!(await fills()), 'the holder has the film');
    await tv(a).getByRole('button', { name: 'Pass the remote to bob' }).click();
    await hands(b).waitFor();
    await until('the film again', 5000, fills);
    await rouse(a);
    await leave.click();
    await left(a);
    await tv(b).getByRole('button', { name: '1 suggestion' }).click();
    await left(b);
    await tv(b).getByRole('button', { name: 'Remove big buck bunny' }).click();
    await tv(b).getByRole('list', { name: 'Suggestions' }).waitFor({ state: 'detached' });
    console.log('full screen keeps the tabs, the field and who has the remote: ok');
    await b.getByRole('button', { name: 'Hide sidebar' }).click();
    await b.setViewportSize({ width: 390, height: 844 });
    await sleep(500);
    await shot(b, '19-at-phone-width');
    // The tabs scroll in their row; all the rest is on the screen.
    const off = await tv(b).evaluate((el) => [...el.querySelectorAll(':is(button, input, select, video):not(li *)')].map((e) => [e.getAttribute('aria-label') ?? e.textContent, e.getBoundingClientRect()]).filter(([, r]) => r.left < 0 || r.right > innerWidth).map(([name]) => name));
    await b.setViewportSize(viewport);
    await b.getByRole('button', { name: 'Show sidebar' }).click();
    assert.deepEqual(off, [], 'the TV sticks out of a phone');
    // A window of its own is a tab like the others: it gets the keyboard's shortcuts, and it closes to the one beside it.
    await tabs.getByRole('button', { name: 'Close Page /three' }).click();
    await front('Page /two');
    await tabs.getByRole('button', { name: 'Close Page /two' }).click();
    await front('Links');
    console.log('a link and a window become tabs: ok');
    await sleep(500);
    await b.mouse.click(...(await spot(b, 1500, 500)));
    await sleep(2500);
    while (await tv(b).getByRole('button', { name: 'New tab' }).isEnabled().catch(() => false)) {
      const n = (await names()).length;
      await add(`${page}more${n}`);
      await until('one more tab', 5000, async () => (await names()).length > n);
    }
    const cap = (await names()).length;
    assert.ok(await tv(b).getByRole('button', { name: `${cap} tabs at most. Close one first` }).isDisabled());
    await tabs.getByRole('button', { name: 'Links', exact: true }).click();
    await front('Links');
    await sleep(500);
    await b.mouse.click(...(await spot(b, 300, 500)));
    await sleep(1500);
    assert.equal((await names()).length, cap, 'a link got past the cap');
    await front('Links');
    console.log(`no more than ${cap} tabs, whoever opens them: ok`);
    // The keyboard gets from the picture to the field, and out of it without a change.
    await hands(b).focus();
    await b.keyboard.press('Control+l');
    assert.ok(await address(b).evaluate((e) => e === document.activeElement), 'Ctrl+L');
    await b.keyboard.type('nonsense');
    await b.keyboard.press('Escape');
    assert.equal(await address(b).inputValue(), `${page}links`);
    for (const [text, why] of [['file:///etc/passwd', 'not the address of a website'], ['chrome://settings', 'not the address of a website'], ['netflix.com', 'does not play here'], ['https://youtu.be/aqz-KE-bpKQ', 'YouTube is switched off']]) {
      await address(b).fill(text);
      await b.keyboard.press('Enter');
      await tv(b).getByText(why).waitFor();
      assert.equal(await address(b).inputValue(), text, 'a refused address stays, to be corrected');
    }
    assert.equal(await tv(a).getByText('switched off').count(), 0);
    await address(b).fill(`${page}typed`);
    await b.keyboard.press('Enter');
    await front('Page /typed');
    await tv(b).getByRole('button', { name: 'Back' }).click();
    await front('Links');
    console.log('the field: its key, what it refuses, an address in the same tab, and back: ok');
    await tabs.getByRole('button', { name: 'TV test page', exact: true }).click();
    await front('TV test page');
    await until('it is seen again', 8000, async () => (await watch(b, 1)).ages.length > 10);
    assert.ok((await watch(b, 3)).tones.length >= 2, 'it is heard again');
    console.log('back on the first tab, it goes on: ok');
  };
  // Ends the processes of extensions below `pid`, and says how many.
  const endWorker = (pid) => {
    const all = execFileSync('ps', ['-eo', 'pid=,ppid=,args='], { encoding: 'utf8', maxBuffer: 1e8 }).split('\n').map((l) => l.trim().split(/\s+/));
    const below = (p) => all.filter((l) => l[1] === String(p)).flatMap((l) => [l, ...below(l[0])]);
    const ours = below(pid).filter((l) => l.includes('--extension-process'));
    for (const [p] of ours) process.kill(Number(p), 'SIGKILL');
    return ours.length;
  };
  // Pages that try to be heard behind another tab, to be taken for another page, or to end the TV.
  const loud = (p) => p.evaluate(async () => {
    const out = window.__out.find((x) => x.ctx.state === 'running');
    const an = new AnalyserNode(out.ctx, { fftSize: 2048 });
    window.__skip = true;
    out.an.connect(an);
    const b = new Float32Array(an.fftSize);
    let most = 0;
    for (const t0 = performance.now(); performance.now() - t0 < 1200; await new Promise((r) => setTimeout(r, 20))) {
      an.getFloatTimeDomainData(b);
      most = Math.max(most, ...b.map(Math.abs));
    }
    return most > 0.05;
  });
  const show = async (name) => { await tabs.getByRole('button', { name, exact: true }).click(); await front(name); };
  const only = async (name) => {
    await until('the others are closed', 15000, async () => {
      const all = await names();
      const other = all.find((n) => n !== name);
      // One that is closing already may go before the click.
      if (other) await tabs.getByRole('button', { name: `Close ${other}`, exact: true }).first().click({ timeout: 1000 }).catch(() => {});
      await sleep(200);
      return all.length === 1;
    });
    await front(name).catch(async (e) => { throw new Error(`the tabs are ${await names()}`, { cause: e }); });
  };
  const press1 = async (x = 300) => { await b.mouse.click(...(await spot(b, x, 300))); await sleep(1200); };
  const attack = async () => {
    await only('Links');
    for (const [path, title] of [['pip', 'Video'], ['pip-frame', 'Framed'], ['doc-pip', 'Document'], ['busy', 'Busy'], ['busy-frame', 'Holds busy']]) {
      await add(page + path);
      await front(title);
      await until(`${path} is heard in front`, 5000, () => loud(b));
      if (path === 'doc-pip') await press1();
      // So soon that the small window is still open when the tab goes behind another: it takes no freeze then.
      else if (path.startsWith('pip')) await b.mouse.click(...(await spot(b, 300, 300))).then(() => sleep(100));
      await show('Links');
      await sleep(1500);
      assert.equal(await loud(b), false, `${path} is heard behind another tab`);
      if (path.startsWith('pip')) {
        const beats = () => reached.filter((r) => r.endsWith('/beat')).length;
        assert.ok(beats() > 4, 'its scripts never ran: this proves nothing');
        await sleep(1500);
        const n = beats();
        await sleep(1500);
        assert.equal(beats(), n, `${path} goes on behind another tab`);
        reached.length = 0;
      }
      await tabs.getByRole('button', { name: `Close ${(await names()).at(-1)}`, exact: true }).click();
    }
    console.log('small windows and busy pages are silent behind another tab: ok');
    await only('Links');
    await add(`${page}named`);
    await front('Named');
    await sleep(500);
    await press1();
    await front('Noise');
    await show('Named');
    await sleep(1500);
    assert.equal(await loud(b), false, 'a named window is heard behind another tab');
    await press1();
    await front('Noise');
    assert.equal(await address(b).inputValue(), `${page}noise`, 'the field names the page on the screen');
    await until('it is heard in front', 4000, () => loud(b));
    await show('Links');
    await sleep(1500);
    assert.equal(await loud(b), false, 'a named window that came back is heard behind another tab');
    console.log('a named window comes to the front and the field says so, and is silent behind: ok');
    await only('Links');
    await add(`${page}trust`);
    await front('Trust');
    await sleep(500);
    await press1();
    await front('Stuck');
    await show('Trust');
    await press1();
    await until('the page goes where it is trusted', 5000, () => reached.some((r) => r.endsWith('/bank')));
    await sleep(2000);
    for (let i = 0; i < 5; i++, await sleep(500)) assert.equal(await address(b).inputValue(), '', 'the field names a page that is not on the screen');
    await front('Stuck', 20000).catch(async (e) => { throw new Error(`the tabs are ${await names()}`, { cause: e }); });
    assert.match(await address(b).inputValue(), /\/stuck\?1$/);
    console.log('the field does not name a page behind a busy one: ok');
    await only('Links');
    await add(`${page}to?${encodeURIComponent(page.replace('//', '//bank.test:x@') + 'who')}`);
    await front('To');
    await sleep(500);
    await press1();
    await front('Page /who');
    assert.equal(await address(b).inputValue(), `${page}who`, 'a name before the site is told');
    console.log('a name before the site is left out: ok');
    if (!TV_MACHINE) {
      // The kernel may end what mutes the tabs when the memory runs out.
      await only('Links');
      await add(`${page}busy`);
      await front('Busy');
      await add(`${page}noise`);
      await front('Noise');
      await until('it is heard', 4000, () => loud(b));
      await show('Links');
      await show('Noise');
      assert.ok(endWorker(stage.pid) > 0, 'there is no such process: this proves nothing');
      await until('one tab is left, of a new browser', 20000, async () => (await names()).length === 1);
      await front('Noise');
      await until('it is heard again', 10000, () => loud(b));
      await until('a second tab can be opened', 10000, () => tv(b).getByRole('button', { name: 'New tab' }).isEnabled());
      await add(`${page}links`);
      await front('Links');
      await sleep(1500);
      assert.equal(await loud(b), false, 'the new browser does not mute');
      console.log('a browser that cannot mute any more is started again at the same page: ok');
    }
    await only('Links');
    await add(`${page}long`);
    await front('Long');
    await sleep(4000);
    await front('Long');
    assert.equal((await names()).length, 2, 'the browser was started again');
    assert.equal(await address(b).inputValue(), page, 'of an address without end the site is left');
    console.log('an address without end ends nothing: ok');
    await only('Links');
  };
  // Behind the machine's walls and the browser's policy: there each of these addresses is answered by the server here.
  const blocked = async () => {
    const no = ['http://youtube.com/no', 'http://www.netflix.com/no', 'http://10.77.0.1/no', 'http://172818433/no', 'http://[::ffff:10.77.0.1]/no', 'http://inside.test/no', 'file:///etc/passwd', 'chrome://version/', 'data:text/html,<title>no</title>'];
    const to = async (url, x) => {
      await address(b).fill(`${page}to?${encodeURIComponent(url)}`);
      await b.keyboard.press('Enter');
      await front('To');
      await sleep(400);
      await press1(x);
    };
    // Not at the cap, which would close a window too.
    const one = async () => {
      for (let n; (n = (await names()).length) > 1; ) {
        await tabs.getByRole('button', { name: /^Close / }).last().click();
        await until('one tab less', 5000, async () => (await names()).length < n);
      }
    };
    for (const url of no) {
      await one();
      await to(url, 300);
      await to(url, 1000);
    }
    await one();
    await to('http://youtube.com/no', 1000);
    await tv(b).getByRole('button', { name: 'Back' }).click();
    await front('To');
    await tv(b).getByRole('button', { name: 'Forward' }).click();
    await sleep(1500);
    await address(b).fill('http://[::ffff:10.77.0.1]/no');
    await b.keyboard.press('Enter');
    await sleep(1500);
    assert.deepEqual(reached.filter((r) => r.endsWith('/no')), [], 'a page gets to what is blocked');
    for (const x of [300, 1000]) await to(`${page}yes${x}`, x);
    assert.equal(reached.filter((r) => /\/yes/.test(r)).length, 2, 'these buttons go nowhere: this proves nothing');
    console.log('windows, links, back and forward to what is blocked: ok');
    // More memory than the browser may have, in every tab, and one more window with each press.
    await address(b).fill(`${page}heavy`);
    await b.keyboard.press('Enter');
    for (let i = 0; i < 12; i++) {
      await press1(); // one more window, if the page is still there
      const more = tv(b).getByRole('button', { name: 'New tab' });
      if (await more.count()) await more.click();
      await address(b).fill(`${page}heavy`);
      await b.keyboard.press('Enter');
      await sleep(1000);
    }
    const n = reached.filter((r) => r.endsWith('/heavy')).length;
    assert.ok(n > 5, `only ${n} heavy pages were opened: this proves nothing`);
    await address(b).fill(page);
    await b.keyboard.press('Enter');
    await front('TV test page');
    await until('the TV is seen again', 15000, async () => (await watch(b, 1)).ages.length > 5);
    console.log(`${n} pages of 400 MB do not end the TV: ok`);
  };
  if (TV_OLD) {
    // A machine from before tabs: the address bar opens each page in place of the last.
    assert.equal(await tabs.count(), 0);
    await address(b).fill(`${page}typed`);
    await b.keyboard.press('Enter');
    await sleep(5000);
    await playing(b);
    assert.equal(await address(b).inputValue(), `${page}typed`);
    assert.equal((await watch(b, 1)).ages.length, 0, 'the first page is still there');
    await tv(b).getByRole('button', { name: 'More for the TV' }).click();
    await b.getByRole('menuitem', { name: /^Close "/ }).click();
    await tv(b).getByText('Nothing is on.').waitFor();
    console.log('a machine from before tabs: ok');
  } else {
    if (TV_ONLY !== 'attack') await steer();
    else await add(`${page}links`).then(() => front('Links'));
    await attack();
    if (TV_MACHINE) await blocked();
  }

  if (FILE) {
    const cut = await record(b, 'recording-film');
    await address(b).fill(FILE);
    await b.keyboard.press('Enter');
    await sleep(10000);
    await cut();
    const n = await b.evaluate(async () => {
      const get = async () => [...(await window.__pcs.find((x) => x.connectionState === 'connected').getStats()).values()].find((x) => x.type === 'inbound-rtp' && x.kind === 'video' && x.bytesReceived > 0);
      const x = await get();
      await new Promise((r) => setTimeout(r, 15000));
      const y = await get();
      const s = (y.timestamp - x.timestamp) / 1000;
      return { fps: (y.framesDecoded - x.framesDecoded) / s, kbps: ((y.bytesReceived - x.bytesReceived) * 8) / 1000 / s };
    });
    console.log(`a 1080p film: ${n.fps.toFixed(1)} fps, ${n.kbps.toFixed(0)} kbps at the viewer`);
    assert.ok(n.fps > 20, 'the film does not play');
    await shot(b, '09-a-video-file-big-buck-bunny');
  }

  if (!TV_OLD) {
    // The last tab closes the browser.
    while ((await names()).length > 1) {
      const n = (await names()).length;
      await tabs.getByRole('button', { name: /^Close / }).last().click();
      await until('one tab less', 5000, async () => (await names()).length < n);
    }
    await tabs.getByRole('button', { name: /^Close / }).click();
    await tv(b).getByText('Nothing is on.').waitFor();
    await shot(b, '20-nothing-on');
    console.log('the last tab closes the browser: ok');
    // The start screen: the field has the focus, and what bob typed before is one press away, for bob only.
    assert.ok(await address(b).evaluate((e) => e === document.activeElement), 'the field has no focus on the start screen');
    const again = tv(b).getByRole('list', { name: 'Go there again' });
    // The last tab of what was just opened goes, and the start screen is back.
    const shut = async () => {
      await tabs.getByRole('button', { name: /^Close / }).click();
      await tv(b).getByText('Nothing is on.').waitFor();
    };
    await address(b).fill(`${page}again`);
    await b.keyboard.press('Enter');
    await front('Page /again');
    await shut();
    const offered = (await again.getByRole('button').allTextContents()).map((t) => t.trim());
    assert.ok(offered[0].endsWith('/again') && offered.every((t) => t.includes('.') && !t.includes('netflix') && !t.startsWith('file:')), `offered: ${offered}`);
    assert.ok(!(await tv(a).getByRole('list', { name: 'Suggest again' }).allTextContents()).join().includes('/again'), 'alice sees what bob typed');
    await again.getByRole('button').first().click();
    await front('Page /again');
    await shut();
    await tv(b).getByRole('button', { name: 'Forget these' }).click();
    assert.equal(await again.count(), 0);
    console.log('the start screen: focus, going there again, and forgetting: ok');
    await address(b).fill(page);
    await b.keyboard.press('Enter');
    await playing(b);
  }

  // Everyone leaves: the browser goes.
  for (const p of [b, a]) await p.getByRole('button', { name: 'Leave' }).click();
  if (!TV_MACHINE) await until('the screen is gone', 8000, async () => !(await readdir(join(dir, 'run'))).includes('Xvfb_screen0') || !(await fetchX()));
  await a.getByRole('button', { name: 'Join voice' }).click();
  await a.getByRole('button', { name: 'Turn on the TV' }).waitFor();
  console.log('off when the call empties: ok');
  assert.deepEqual([...(await cspViolations(a)), ...(await cspViolations(b))], [], 'CSP violations');
  assert.deepEqual([...alice.errors, ...bob.errors], [], 'page errors');
  console.log('e2e tv-browser: PASS');
} catch (e) {
  if (TV_SHOTS) await last?.screenshot({ path: `${TV_SHOTS}/failed.jpg`, quality: 50 }).catch(() => {});
  throw e;
} finally {
  await stop();
  site.close();
  door.close();
  await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 }); // the browser is still writing
}

// Whether the TV's X server is still there.
async function fetchX() {
  return (await readFile('/proc/net/unix', 'utf8')).includes('/tmp/.X11-unix/X7');
}
