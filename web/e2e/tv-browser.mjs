// The browser TV end to end (ADR 0023): two people in real Chromium, the TV's machine, and a page that says what reached it.
// Checks the vote, that both see and hear the page, that only the holder's mouse and keyboard arrive, that the remote passes,
// a video file, and that the TV's browser ends with the call. Prints the delays of picture, sound and remote.
//
// The TV's machine is started here (Linux: Xvfb, pulseaudio, parec and chromium on PATH, and the built tv/ program), or with
// TV_MACHINE=1 is one that connects by itself: tv/nix/test.nix, which gives it the token and the address.
// Needs dist/ and a server like the other tests. TV_SHOTS=<dir> saves pictures and the frames of a recording. Run: node e2e/tv-browser.mjs
import assert from 'node:assert/strict';
import { createHash, randomBytes } from 'node:crypto';
import { chmod, mkdir, mkdtemp, readdir, readFile, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { connect, createServer as createTcp } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { browser, cli, cspViolations, openRoom, ORIGIN, signup, sleep, startServer, track, until } from './lib.mjs';

const { TV_MACHINE, TV_PAGE, TV_SHOTS, TV_BIN = fileURLToPath(new URL('../../tv/target/release/vesper-tv', import.meta.url)) } = process.env;
const FILE = process.env.TV_FILE; // a video in the TV's folder, for example Big Buck Bunny
const shot = async (page, name) => TV_SHOTS && page.screenshot({ path: `${TV_SHOTS}/${name}.png` });
const med = (a) => [...a].sort((x, y) => x - y)[a.length >> 1];
const p95 = (a) => [...a].sort((x, y) => x - y)[Math.floor(a.length * 0.95)];

// The page the TV opens, and what it told us.
const said = [];
const html = await readFile(new URL('./fixtures/tv-page.html', import.meta.url));
const site = createServer((req, res) => {
  if (req.url === '/time') return res.end(String(Date.now()));
  if (req.method !== 'POST') return res.writeHead(200, { 'content-type': 'text/html' }).end(html);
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
if (!TV_MACHINE) {
  await writeFile(join(dir, 'token'), token, { mode: 0o600 });
  await mkdir(join(dir, 'run'));
  await chmod(join(dir, 'run'), 0o700);
  const env = {
    ...process.env, VESPER_TV_DIR: join(dir, 'run'), VESPER_TV_SERVER: ORIGIN.replace('http', 'ws') + '/ws/tv', VESPER_TV_TOKEN_FILE: join(dir, 'token'), VESPER_TV_STATS: '1',
  };
  track(TV_BIN, ['stage'], { env, stdio: ['ignore', 'inherit', process.env.TV_LOUD ? 'inherit' : 'ignore'] });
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
  if (TV_MACHINE) await until("the TV's machine connects", 90000, () => tv(b).getByLabel('What it is').locator('option', { hasText: 'Website' }).count());
  await tv(b).getByLabel('What it is').selectOption('web');
  await tv(b).getByLabel('Link', { exact: true }).fill(page);
  await tv(b).getByLabel('What to watch').fill('The test page');
  await tv(b).getByRole('button', { name: 'Suggest' }).click();
  const t0 = Date.now();
  await tv(a).getByRole('button', { name: 'Vote for The test page' }).click();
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
  await tv(a).getByLabel('Pass the remote to').selectOption({ label: 'bob' });
  assert.deepEqual(await tv(a).getByLabel('Pass the remote to').locator('option').allTextContents(), ['bob'], 'the TV itself can get the remote');
  await tv(a).getByRole('button', { name: 'Pass', exact: true }).click();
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
  await tv(b).getByRole('button', { name: 'Pass', exact: true }).click();
  await hands(a).waitFor();
  await sleep(400); // what was typed before the pass is told by now
  const after = typed();
  await sleep(2500);
  assert.ok(flood.length > 20, 'the flood never came: this proves nothing');
  assert.equal(typed(), after, 'what the last holder sent was typed after the pass');
  console.log(`a former holder's flood ends with the pass (${[...after].length} of 240 characters typed): ok`);
  await tv(a).getByLabel('Pass the remote to').selectOption({ label: 'bob' });
  await tv(a).getByRole('button', { name: 'Pass', exact: true }).click();
  await hands(b).waitFor();

  if (FILE) {
    await tv(b).getByLabel('What it is').selectOption('file');
    await tv(b).getByLabel('File', { exact: true }).selectOption(FILE);
    await tv(b).getByLabel('What to watch').fill('Big Buck Bunny');
    await tv(b).getByRole('button', { name: 'Suggest' }).click();
    const cut = await record(b, 'recording-film');
    await tv(b).getByRole('button', { name: 'Open Big Buck Bunny' }).click();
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
  await rm(dir, { recursive: true, force: true });
}

// Whether the TV's X server is still there.
async function fetchX() {
  return (await readFile('/proc/net/unix', 'utf8')).includes('/tmp/.X11-unix/X7');
}
