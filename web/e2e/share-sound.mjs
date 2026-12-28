// A share with sound between browsers. Alice shares a fake tab whose sound is 440 Hz on the left and 880 Hz on the right, and
// which flashes white with a click once a second. Checks that bob, who watches, gets the two tones on their own sides (stereo
// all the way), that his volume and mute change the share and not alice's voice, that the
// sound stops with the share, that alice gets nothing back, that a browser which cannot share sound says so, and prints how far bob's picture and sound are apart. `--shots DIR` also writes pictures.
// Needs a release server and dist/ (npm run build). Run: node e2e/share-sound.mjs
import assert from 'node:assert/strict';
import { browser, cli, openRoom, signup, sleep, startServer, until } from './lib.mjs';

const shots = process.argv[2] === '--shots' ? process.argv[3] : null;
const LEFT = 440, RIGHT = 880, CLICK = 3000;

const fakeTab = ([LEFT, RIGHT, CLICK]) => {
  navigator.mediaDevices.getDisplayMedia = async (o) => {
    window.__asked = o;
    const c = Object.assign(document.createElement('canvas'), { width: 1280, height: 720 });
    const g = c.getContext('2d');
    const ctx = new AudioContext();
    await ctx.resume();
    const out = ctx.createMediaStreamDestination();
    const merge = ctx.createChannelMerger(2);
    merge.connect(out);
    [LEFT, RIGHT].forEach((f, side) => {
      const osc = new OscillatorNode(ctx, { frequency: f });
      osc.connect(new GainNode(ctx, { gain: 0.2 })).connect(merge, 0, side);
      osc.start();
    });
    // Once a second, for 100 ms: a white picture and a third tone, from one clock.
    const beat = new OscillatorNode(ctx, { frequency: CLICK });
    const gate = new GainNode(ctx, { gain: 0 });
    beat.connect(gate).connect(merge, 0, 0);
    beat.start();
    const t0 = Math.ceil(ctx.currentTime) + 1;
    for (let i = 0; i < 600; i++) {
      gate.gain.setValueAtTime(0.3, t0 + i);
      gate.gain.setValueAtTime(0, t0 + i + 0.1);
    }
    let n = 0;
    setInterval(() => {
      const t = ctx.currentTime - t0;
      const on = t >= 0 && t % 1 < 0.1;
      g.fillStyle = on ? '#fff' : '#203040';
      g.fillRect(0, 0, 1280, 720);
      if (!on) { g.fillStyle = '#9ab'; g.font = '64px sans-serif'; g.fillText(`Demo tab ${n++}`, 100, 360); }
    }, 16);
    const s = c.captureStream(60);
    const v = s.getVideoTracks()[0];
    const real = v.getSettings.bind(v);
    v.getSettings = () => ({ ...real(), displaySurface: 'browser' });
    if (o.audio) s.addTrack(out.stream.getAudioTracks()[0]);
    return s;
  };
};

// The level (dB) of each tone on each side of the inbound track that has them, as it arrives, and of the page's own output.
const tones = (page) => page.evaluate(async ([L, R]) => {
  const pc = window.__pcs.find((p) => p.connectionState === 'connected');
  const ctx = (window.__ctx ??= new AudioContext());
  await ctx.resume();
  const all = [];
  for (const t of pc.getTransceivers()) {
    const track = t.receiver.track;
    if (track.kind !== 'audio' || track.muted || !/recv/.test(t.currentDirection ?? '')) continue;
    const src = ctx.createMediaStreamSource(new MediaStream([track]));
    const split = ctx.createChannelSplitter(2);
    src.connect(split);
    const side = [0, 1].map((i) => { const a = new AnalyserNode(ctx, { fftSize: 8192 }); split.connect(a, i); return a; });
    await new Promise((r) => setTimeout(r, 500));
    const at = (a, f) => { const b = new Float32Array(a.frequencyBinCount); a.getFloatFrequencyData(b); return Math.round(b[Math.round((f * a.fftSize) / ctx.sampleRate)]); };
    all.push({ mid: t.mid, left: [at(side[0], L), at(side[0], R)], right: [at(side[1], L), at(side[1], R)] });
    src.disconnect();
  }
  return all;
}, [LEFT, RIGHT]);

// Each AudioContext destination's input is tapped, so the test hears what the page plays: the RMS of the last 40 ms.
const tapOutput = () => {
  const Real = window.AudioContext;
  window.__out = [];
  const connect = AudioNode.prototype.connect;
  AudioNode.prototype.connect = function (to, ...a) {
    if (to instanceof AudioDestinationNode && !window.__skip) {
      let tap = window.__out.find((x) => x.ctx === this.context);
      if (!tap) window.__out.push((tap = { ctx: this.context, an: new AnalyserNode(this.context, { fftSize: 2048 }) }));
      connect.call(this, tap.an);
    }
    return connect.call(this, to, ...a);
  };
  window.__level = () => Math.max(0, ...window.__out.map(({ an }) => {
    const b = new Float32Array(an.fftSize);
    an.getFloatTimeDomainData(b);
    return Math.sqrt(b.reduce((s, x) => s + x * x, 0) / b.length);
  }));
  void Real;
};
const level = async (page) => { let m = 0; for (let i = 0; i < 8; i++) { m = Math.max(m, await page.evaluate(() => window.__level())); await sleep(30); } return m; };

// Bob's side of the flash and the click: when each starts, in ms of the page's clock, for `secs` seconds.
const sync = (page, secs) => page.evaluate(async ([secs, CLICK]) => {
  const pc = window.__pcs.find((p) => p.connectionState === 'connected');
  const video = document.querySelector('[aria-label="alice\'s screen"] video');
  const out = window.__out.find((x) => x.an);
  const an = new AnalyserNode(out.ctx, { fftSize: 512, smoothingTimeConstant: 0 }); // 11 ms of what is played
  window.__skip = true;
  out.an.connect(an);
  const bin = Math.round((CLICK * an.fftSize) / out.ctx.sampleRate);
  const f = new Float32Array(an.frequencyBinCount);
  const g = Object.assign(document.createElement('canvas'), { width: 8, height: 8 }).getContext('2d', { willReadFrequently: true });
  const flashes = [], clicks = [];
  let white = true, loud = true, done = false;
  const onFrame = (now, meta) => {
    g.drawImage(video, 0, 0, 8, 8);
    const w = g.getImageData(4, 4, 1, 1).data[0] > 200;
    if (w && !white) flashes.push(meta.expectedDisplayTime);
    white = w;
    if (!done) video.requestVideoFrameCallback(onFrame);
  };
  video.requestVideoFrameCallback(onFrame);
  const end = performance.now() + secs * 1000;
  while (performance.now() < end) {
    an.getFloatFrequencyData(f);
    const l = f[bin] > -45;
    if (l && !loud) clicks.push(performance.now());
    loud = l;
    await new Promise((r) => setTimeout(r, 2));
  }
  done = true;
  void pc;
  return { flashes, clicks, latency: (out.ctx.outputLatency || 0) * 1000 };
}, [secs, CLICK]);

// A picture, once what fades in has done so. A click by Playwright can leave the main pane scrolled sideways.
const shot = async (page, name) => {
  if (!shots) return;
  await sleep(500);
  await page.evaluate(() => (document.querySelector('main').scrollLeft = 0));
  await page.screenshot({ path: `${shots}/${name}.png` });
};
const join = async (page) => {
  await openRoom(page, 'general');
  await page.getByRole('button', { name: 'Join' }).click();
  await page.getByRole('button', { name: 'Leave' }).waitFor();
};
const stop = await startServer();
try {
  const ownerLink = await cli(['create-owner']);
  const view = { viewport: { width: 1280, height: 800 } };
  const alice = await browser('alice', [], view);
  const bob = await browser('bob', [], view);
  await alice.page.addInitScript(fakeTab, [LEFT, RIGHT, CLICK]);
  for (const p of [alice.page, bob.page]) await p.addInitScript(tapOutput);
  await signup(alice.page, ownerLink, 'alice');
  const invite = await alice.page.evaluate(async () => {
    const r = await fetch('/api/invites', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ role: 'member', max_uses: 1, expires_hours: 1 }) });
    return (await r.json()).url;
  });
  await signup(bob.page, invite, 'bob');
  await join(alice.page);
  await join(bob.page);
  await alice.page.getByRole('button', { name: 'Mute', exact: true }).click(); // the fake mic beeps
  await bob.page.getByRole('button', { name: 'Mute', exact: true }).click();

  await alice.page.getByRole('button', { name: 'Share screen' }).click();
  const dialog = alice.page.getByRole('dialog', { name: 'Share your screen' });
  await dialog.getByLabel('What are you sharing?').selectOption('smooth');
  const choice = dialog.getByRole('switch', { name: 'Share sound' });
  assert.ok(await choice.isChecked(), 'Share sound is not on by default');
  await shot(alice.page, '01-share-dialog-with-share-sound');
  await dialog.getByRole('button', { name: 'Start sharing' }).click();

  await until('bob has a volume for the share', 10000, () => bob.page.getByLabel("Volume of alice's screen").count());
  const got = () => tones(bob.page).then((all) => all.find((t) => t.left[0] > -60));
  await until('the sound reaches bob', 15000, got);
  await sleep(1500);
  const t = await got();
  console.log(`bob gets, in dB [${LEFT} Hz, ${RIGHT} Hz]: left ${t.left}, right ${t.right}`);
  assert.ok(t.left[0] > t.left[1] + 20 && t.right[1] > t.right[0] + 20, 'the sides are mixed: not stereo');
  assert.ok((await tones(alice.page)).every((t) => Math.max(...t.left, ...t.right) < -90), 'alice gets her share back');

  // How far the click is from the flash, as bob sees and hears them.
  const { flashes, clicks, latency } = await sync(bob.page, 12);
  const apart = flashes.map((at) => clicks.map((c) => c - at).sort((a, b) => Math.abs(a) - Math.abs(b))[0]).filter((d) => d !== undefined && Math.abs(d) < 500).sort((a, b) => a - b);
  const mid = apart[apart.length >> 1];
  console.log(`sound after picture: median ${mid?.toFixed(0)} ms, ${apart[0]?.toFixed(0)} to ${apart.at(-1)?.toFixed(0)} ms over ${apart.length} flashes (the output adds ${latency.toFixed(0)} ms)`);
  console.log(`each: ${apart.map((d) => d.toFixed(0)).join(" ")}`);
  assert.ok(apart.length >= 6, `too few flashes and clicks seen: ${flashes.length}, ${clicks.length}`);
  assert.ok(Math.abs(mid) < 120, `picture and sound are ${mid} ms apart`);

  // The volume and the mute are the share's own.
  const full = await level(bob.page);
  assert.ok(full > 0.05, `bob hears nothing (${full})`);
  const tile = bob.page.getByLabel("alice's screen", { exact: true });
  await tile.hover();
  await shot(bob.page, '02-viewer-volume-and-mute');
  await bob.page.getByLabel("Volume of alice's screen").fill('50');
  await sleep(200);
  const half = await level(bob.page);
  assert.ok(half > full * 0.15 && half < full * 0.4, `50 % is not a quarter of the gain: ${half} of ${full}`);
  await tile.getByRole('button', { name: 'Mute the sound of this screen' }).click();
  await sleep(200);
  assert.ok((await level(bob.page)) < full * 0.01, 'muted, and still heard');
  await shot(bob.page, '03-viewer-share-muted');
  await tile.getByRole('button', { name: 'Mute the sound of this screen' }).click();
  const vols = await bob.page.evaluate(() => new Promise((r) => setTimeout(() => r(JSON.parse(localStorage.getItem('vesper.volumes'))), 400)));
  assert.deepEqual(Object.values(vols), [50], 'the volume of a voice changed');
  assert.ok(Object.keys(vols)[0].startsWith('share:'));

  // Stop: the sound ends with the share.
  await alice.page.getByRole('button', { name: 'Stop sharing', exact: true }).click();
  await tile.waitFor({ state: 'detached', timeout: 5000 });
  await until('silence after the stop', 3000, async () => (await level(bob.page)) < 0.001);

  // A browser that gives no sound with a screen, as Firefox: the dialog says so and has no switch.
  await bob.page.evaluate(() => (navigator.mediaDevices.getSupportedConstraints = () => ({ echoCancellation: true })));
  await bob.page.getByRole('button', { name: 'Share screen' }).click();
  await bob.page.getByText('This browser cannot share sound.').waitFor();
  assert.equal(await bob.page.getByRole('switch', { name: 'Share sound' }).count(), 0, 'a switch that does nothing');
  await shot(bob.page, '04-browser-cannot-share-sound');
  for (const [n, e] of [['alice', alice.errors], ['bob', bob.errors]]) assert.deepEqual(e, [], `${n} page errors`);
  console.log('share-sound: ok');
} finally {
  await stop();
}
