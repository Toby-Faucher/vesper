// A share in H.264 (ADR 0027) with three browsers and VESPER_SHARE_H264=1. Alice's browser is made to say that it encodes H.264 in
// hardware (a headless one never does; it encodes in software here). Checks that bob gets H.264 and a picture; that everyone gets
// VP8 while carol watches, whose browser says it cannot show H.264; that it is H.264 again when she left; and that alice goes
// back to VP8 on her own, in the same share, when the encoder turns out to be software.
// Needs ../target/release/vesper-server and dist/ (npm run build). Run: node e2e/share-h264.mjs
import assert from 'node:assert/strict';
import { browser, cli, openRoom, signup, startServer, until } from './lib.mjs';

const sharer = () => {
  navigator.mediaDevices.getDisplayMedia = async () => {
    const c = Object.assign(document.createElement('canvas'), { width: 1280, height: 720 });
    const g = c.getContext('2d');
    let n = 0;
    setInterval(() => {
      g.fillStyle = `hsl(${(++n * 7) % 360} 60% 40%)`;
      g.fillRect(0, 0, 1280, 720);
      g.fillStyle = '#fff';
      g.font = '120px monospace';
      g.fillText(String(n), 100 + (n % 600), 300);
    }, 33);
    return c.captureStream(30);
  };
  window.__hardware = true;
  navigator.mediaCapabilities.encodingInfo = async () => ({ supported: true, smooth: true, powerEfficient: window.__hardware });
  const stats = RTCRtpSender.prototype.getStats;
  RTCRtpSender.prototype.getStats = async function () {
    const all = new Map(await stats.call(this));
    for (const [id, r] of all) if (r.type === 'outbound-rtp') all.set(id, { ...r, powerEfficientEncoder: window.__hardware });
    return all;
  };
};
const vp8Only = () => {
  const all = RTCRtpReceiver.getCapabilities.bind(RTCRtpReceiver);
  RTCRtpReceiver.getCapabilities = (k) => ({ ...all(k), codecs: all(k).codecs.filter((c) => !/h264/i.test(c.mimeType)) });
};
const join = async (page) => {
  await openRoom(page, 'general');
  await page.getByRole('button', { name: 'Join' }).click();
  await page.getByRole('button', { name: 'Leave' }).waitFor();
};
// The codec and the frames of the page's video, sent ('outbound-rtp') or watched ('inbound-rtp').
const video = (page, type) => page.evaluate(async (type) => {
  for (const pc of window.__pcs.filter((p) => p.connectionState !== 'closed')) {
    const all = await pc.getStats();
    for (const r of all.values())
      if (r.type === type && r.kind === 'video' && all.get(r.codecId))
        return { codec: all.get(r.codecId).mimeType, frames: r.framesDecoded ?? r.framesEncoded, mode: r.scalabilityMode };
  }
  return { codec: '', frames: 0 };
}, type);
// Until `page` shows new pictures in `codec`.
const shows = async (page, who, codec) => {
  let seen = null;
  const ms = await until(`${who} watches ${codec}`, 15000, async () => {
    const v = await video(page, 'inbound-rtp');
    if (v.codec !== `video/${codec}`) return void (seen = null);
    seen ??= v.frames;
    return v.frames > seen + 10;
  });
  console.log(`${who}: ${codec} after ${ms} ms`);
};

process.env.VESPER_SHARE_H264 = '1';
const stop = await startServer();
try {
  const owner = await cli(['create-owner']);
  const [alice, bob, carol] = [await browser('alice'), await browser('bob'), await browser('carol')];
  await alice.page.addInitScript(sharer);
  await carol.page.addInitScript(vp8Only);
  await signup(alice.page, owner, 'alice');
  await signup(bob.page, await cli(['invite']), 'bob');
  await signup(carol.page, await cli(['invite']), 'carol');
  await join(alice.page);
  await join(bob.page);
  await alice.page.getByRole('button', { name: 'Share screen' }).click();
  await alice.page.getByRole('button', { name: 'Start sharing' }).click();
  await shows(bob.page, 'bob', 'H264');
  console.log(`alice sends ${JSON.stringify(await video(alice.page, 'outbound-rtp'))}`);

  await join(carol.page);
  await shows(carol.page, 'carol', 'VP8');
  await shows(bob.page, 'bob', 'VP8');
  await carol.page.getByRole('button', { name: 'Leave' }).click();
  await shows(bob.page, 'bob', 'H264');

  // Now the browser still promises hardware, and then encodes in software: H.264 comes and goes again on its own.
  await alice.page.evaluate(() => {
    navigator.mediaCapabilities.encodingInfo = async () => ({ supported: true, smooth: true, powerEfficient: true });
    window.__hardware = false;
  });
  await join(carol.page);
  await shows(bob.page, 'bob', 'VP8');
  await carol.page.getByRole('button', { name: 'Leave' }).click();
  await shows(bob.page, 'bob', 'H264');
  await shows(bob.page, 'bob', 'VP8');
  await alice.page.getByRole('button', { name: 'Stop sharing', exact: true }).waitFor(); // the share never ended

  for (const [n, e] of [['alice', alice.errors], ['bob', bob.errors], ['carol', carol.errors]]) assert.deepEqual(e, [], `${n} page errors`);
  console.log('share-h264: ok');
} finally {
  await stop();
}
