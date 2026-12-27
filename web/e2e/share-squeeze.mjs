// What a web sender does when its upload is squeezed, and what the viewer sees. Alice shares a fake 1280x720 screen that
// changes every frame, bob watches. Alice's upload goes through a relay (relay.mjs): free for 10 s, 1 Mbps for 15 s,
// free again for 15 s. Once with the Sharp preset and once with Smooth (presets.ts). Every second it prints alice's
// encoder (target bitrate, what was sent, frames, size, what limits the quality, keyframes) and bob's decoder (frames,
// freezes, keyframe requests, keyframes, QP as a measure of blockiness, size), then a summary of each stretch.
// A measurement: it fails only if no video gets through at all. Needs ../target/release/vesper-server and dist/.
// Run: node e2e/share-squeeze.mjs. PRESETS=smooth runs only those presets (comma-separated); KBPS=4000 moves the bitrate
// slider there instead of keeping the preset's bitrate. LINK=down squeezes each viewer's download instead, to 2.5 Mbps
// (SQUEEZE_KBPS=n: another rate, in either direction), and then runs 40 s free: the SFU takes bob's temporal layers away
// and has to give them back. Only the web sender's own keyframes and bob's requests may help it, so both are printed.
import assert from 'node:assert/strict';
import { browser, cli, openRoom, signup, sleep, startServer, udpPort, until } from './lib.mjs';
import { relay } from './relay.mjs';

const DOWN = process.env.LINK === 'down';
const SQUEEZE_KBPS = Number(process.env.SQUEEZE_KBPS ?? (DOWN ? 2500 : 1000));
const STRETCHES = process.env.QUICK
  ? [['free', 4, 0], ['squeezed', 4, SQUEEZE_KBPS]]
  : [
      ['free', 10, 0],
      ['squeezed', 15, SQUEEZE_KBPS],
      ['free again', DOWN ? 40 : 15, 0],
    ];

// A 1280x720 canvas that redraws 30 times a second, so the encoder always has new content (as share.mjs). SCREEN=1920x1080@60
// draws another size and rate.
const [, W, H, FPS] = (process.env.SCREEN ?? '1280x720@30').match(/^(\d+)x(\d+)@(\d+)$/).map(Number);
const fakeScreen = ([w, h, fps]) => {
  navigator.mediaDevices.getDisplayMedia = async () => {
    const c = document.createElement('canvas');
    c.width = w;
    c.height = h;
    const g = c.getContext('2d');
    let n = 0;
    setInterval(() => {
      n++;
      g.fillStyle = `hsl(${(n * 7) % 360} 60% 40%)`;
      g.fillRect(0, 0, w, h);
      g.fillStyle = '#fff';
      g.font = '120px monospace';
      g.fillText(String(n), 100 + (n % 600), 300 + (n % 200));
      for (let i = 0; i < 200; i++) {
        g.fillStyle = `rgb(${(i * 37 + n * 11) % 256} ${(i * 91 + n * 5) % 256} ${(i * 53 + n * 3) % 256})`;
        g.fillRect((i * 97 + n * 13) % (w - 40), (i * 53 + n * 7) % (h - 40), 40, 40);
      }
    }, 1000 / fps);
    return c.captureStream(fps);
  };
};

// The server must reach the browsers only through the relay. The first offer goes out before the browser has gathered
// candidates, but its answers to the SFU's later offers carry them, and str0m's own checks then find the direct path past
// the relay. Without its candidates the server learns each browser's address from the browser's checks, which go to the
// advertised address: the relay.
const noCandidates = () => {
  const strip = (d) =>
    d && { type: d.type, sdp: d.sdp.split('\r\n').filter((l) => !l.startsWith('a=candidate') && l !== 'a=end-of-candidates').join('\r\n') };
  for (const m of ['createOffer', 'createAnswer']) {
    const orig = RTCPeerConnection.prototype[m];
    RTCPeerConnection.prototype[m] = async function (...a) {
      return strip(await orig.apply(this, a));
    };
  }
};

// The video outbound-rtp (alice), inbound-rtp (bob) and the nominated candidate pair of the open connections.
const video = (page) =>
  page.evaluate(async () => {
    const out = {};
    for (const pc of window.__pcs.filter((p) => p.connectionState !== 'closed')) {
      for (const r of (await pc.getStats()).values()) {
        if (r.type === 'outbound-rtp' && r.kind === 'video') out.out = r;
        if (r.type === 'inbound-rtp' && r.kind === 'video') out.in = r;
        if (r.type === 'candidate-pair' && r.nominated && r.availableOutgoingBitrate !== undefined) out.pair = r;
      }
    }
    return JSON.parse(JSON.stringify(out));
  });

const join = async (page) => {
  await openRoom(page, 'general');
  await page.getByRole('button', { name: 'Join' }).click();
  await page.getByRole('button', { name: 'Leave' }).waitFor();
};

const link = await relay(udpPort);
const squeeze = (kbps) => (DOWN ? link.setDownKbps(kbps) : link.setUpKbps(kbps));
const passage = DOWN ? link.down : link.stats;
process.env.VESPER_PUBLIC_HOST = '127.0.0.1';
process.env.VESPER_UDP_PORT_PUBLIC = String(link.port);
const stop = await startServer();
try {
  const ownerLink = await cli(['create-owner']);
  // SENDER=firefox: alice shares from Playwright's Firefox (CI installs only Chromium).
  const alice = await browser('alice', [], { firefox: process.env.SENDER === 'firefox' });
  const bob = await browser('bob');
  await alice.page.addInitScript(fakeScreen, [W, H, FPS]);
  for (const p of [alice.page, bob.page]) await p.addInitScript(noCandidates);
  await signup(alice.page, ownerLink, 'alice');
  const invite = await alice.page.evaluate(async () => {
    const r = await fetch('/api/invites', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ role: 'member', max_uses: 1, expires_hours: 1 }),
    });
    return (await r.json()).url;
  });
  await signup(bob.page, invite, 'bob');
  await join(alice.page);
  await join(bob.page);

  for (const preset of (process.env.PRESETS ?? 'sharp,smooth').split(',')) {
    await alice.page.getByRole('button', { name: 'Share screen' }).click();
    const dialog = alice.page.getByRole('dialog', { name: 'Share your screen' });
    await dialog.waitFor();
    await dialog.getByRole('combobox').first().selectOption(preset);
    if (process.env.KBPS) await dialog.getByRole('slider').fill(process.env.KBPS);
    await dialog.getByRole('button', { name: 'Start sharing' }).click();
    await until('bob gets frames', 15000, async () => ((await video(bob.page)).in?.framesDecoded ?? 0) > 30);
    squeeze(0);
    await sleep(8000); // let the start (and the estimate after the last squeeze) settle: the first stretch is the steady state
    if (DOWN) {
      // Full bitrate first: a sender still climbing sends less than the squeezed link takes, and changes size with a keyframe.
      // Firefox has no targetBitrate: nothing to wait for.
      let steady = 0;
      await until('alice sends at a steady full bitrate', 90000, async () => {
        steady = ((await video(alice.page)).out?.targetBitrate ?? Infinity) > SQUEEZE_KBPS * 1400 ? steady + 1 : 0;
        return steady >= 30;
      });
    }

    console.log(`\n== ${preset}: ${DOWN ? "bob's download" : "alice's upload"} free, then ${SQUEEZE_KBPS} kbps, then free`);
    console.log('  s  link    | alice: target kbps sent fps size     limit      keyfr | bob: fps freezes(ms) pli keyfr  qp  size');
    let prev = { a: await video(alice.page), b: await video(bob.page) };
    const summary = [];
    let t = 0;
    for (const [name, secs, kbps] of STRETCHES) {
      squeeze(kbps);
      const rows = [];
      const [dropped0, passed0] = [passage.dropped, passage.passed];
      for (let i = 0; i < secs; i++) {
        await sleep(1000); // one sample a second: a rate over a fixed window
        t++;
        const a = await video(alice.page);
        const b = await video(bob.page);
        const o = a.out ?? {}, po = prev.a.out ?? {};
        const n = b.in ?? {}, pn = prev.b.in ?? {};
        const d = (x, y, k) => (x[k] ?? 0) - (y[k] ?? 0);
        const decoded = d(n, pn, 'framesDecoded');
        const row = {
          sentKbps: Math.round((d(o, po, 'bytesSent') * 8) / 1000),
          target: Math.round((o.targetBitrate ?? 0) / 1000),
          encFps: d(o, po, 'framesEncoded'),
          size: `${o.frameWidth ?? 0}x${o.frameHeight ?? 0}`,
          limit: o.qualityLimitationReason ?? '-',
          keyEnc: d(o, po, 'keyFramesEncoded'),
          fps: decoded,
          freezes: d(n, pn, 'freezeCount'),
          freezeMs: Math.round(d(n, pn, 'totalFreezesDuration') * 1000),
          pli: d(n, pn, 'pliCount'),
          keyDec: d(n, pn, 'keyFramesDecoded'),
          qp: decoded ? Math.round(d(n, pn, 'qpSum') / decoded) : null,
          inSize: `${n.frameWidth ?? 0}x${n.frameHeight ?? 0}`,
        };
        rows.push(row);
        console.log(
          `${String(t).padStart(3)}  ${(kbps ? `${kbps}k` : 'free').padEnd(7)} |        ${String(row.target).padStart(5)} ${String(row.sentKbps).padStart(5)} ${String(row.encFps).padStart(3)} ${row.size.padEnd(9)} ${row.limit.padEnd(10)} ${String(row.keyEnc).padStart(2)}    |      ${String(row.fps).padStart(3)} ${String(row.freezes).padStart(2)}(${String(row.freezeMs).padStart(5)}) ${String(row.pli).padStart(3)} ${String(row.keyDec).padStart(5)} ${String(row.qp ?? '-').padStart(3)}  ${row.inSize}`,
        );
        prev = { a, b };
      }
      const sum = (k) => rows.reduce((s, r) => s + (r[k] ?? 0), 0);
      const qps = rows.filter((r) => r.qp !== null).map((r) => r.qp);
      // Seconds until bob's frame rate is back to 80 % of the free stretch's, counted from the start of this stretch.
      const base = summary[0]?.fps ?? 0;
      const back = base ? rows.findIndex((r) => r.fps >= base * 0.8) : -1;
      const s = {
        stretch: name,
        secs,
        sentKbps: Math.round(sum('sentKbps') / secs),
        fps: +(sum('fps') / secs).toFixed(1),
        lowestFps: Math.min(...rows.map((r) => r.fps)),
        freezes: sum('freezes'),
        freezeMs: sum('freezeMs'),
        pli: sum('pli'),
        keyframes: sum('keyDec'),
        qp: qps.length ? Math.round(qps.reduce((x, y) => x + y, 0) / qps.length) : null,
        linkPassed: passage.passed - passed0,
        linkDropped: passage.dropped - dropped0,
        lastFps: +(rows.slice(-5).reduce((n, r) => n + r.fps, 0) / Math.min(5, rows.length)).toFixed(1),
        fpsBackAfterS: name === 'free' ? null : back < 0 ? 'not within the stretch' : back + 1,
      };
      summary.push(s);
    }
    console.log(`\n${preset} summary:`);
    console.table(summary);
    assert.ok(summary[0].fps > 0, `${preset}: no video got through while the link was free`);

    await alice.page.getByRole('button', { name: 'Stop sharing', exact: true }).click();
    await bob.page.getByLabel("alice's screen").waitFor({ state: 'detached', timeout: 5000 });
  }
  for (const [n, e] of [['alice', alice.errors], ['bob', bob.errors]]) assert.deepEqual(e, [], `${n} page errors`);
  console.log('share-squeeze: ok');
} finally {
  await stop();
  link.close();
}
