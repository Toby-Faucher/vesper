// Loading in real Chromium on a slow network (600 ms per request): an image takes its exact box before it loads, so
// nothing moves when it comes; rooms with unread messages load while the app is idle, at most 3, so opening one shows it
// at once; and none load during a call. Prints the numbers it measures. Needs ../target/release/vesper-server and dist/
// (npm run build). Run: node e2e/loading.mjs
import assert from 'node:assert/strict';
import { deflateSync, crc32 } from 'node:zlib';
import { browser, cli, cspViolations, inVoice, openRoom, roomLink, signup, sleep, startServer, until } from './lib.mjs';

const call = (page, method, path, body) =>
  page.evaluate(
    async ([method, path, body]) => {
      const r = await fetch(path, {
        method,
        headers: body === undefined ? undefined : { 'content-type': 'application/json' },
        body: body === undefined ? undefined : JSON.stringify(body),
      });
      if (!r.ok) throw new Error(`${method} ${path}: ${r.status}`);
      return r.status === 204 ? null : r.json();
    },
    [method, path, body],
  );

// A w x h PNG of one colour, built here so no binary is committed.
function png(w, h) {
  const chunk = (type, data) => {
    const body = Buffer.concat([Buffer.from(type, 'ascii'), data]);
    const out = Buffer.alloc(12 + data.length);
    out.writeUInt32BE(data.length, 0);
    body.copy(out, 4);
    out.writeUInt32BE(crc32(body), 8 + data.length);
    return out;
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr[8] = 8;
  ihdr[9] = 2; // RGB
  const row = Buffer.concat([Buffer.from([0]), Buffer.alloc(w * 3, 0x5a)]);
  const raw = Buffer.concat(Array.from({ length: h }, () => row));
  const signature = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  return Buffer.concat([signature, chunk('IHDR', ihdr), chunk('IDAT', deflateSync(raw)), chunk('IEND', Buffer.alloc(0))]);
}

// Bob posts `text` with a w x h picture in `room`; returns the upload id.
async function post(page, room, text, w = 1200, h = 600) {
  const id = await page.evaluate(
    async ([room, bytes]) => (await (await fetch(`/api/rooms/${room}/uploads?name=p.png`, { method: 'POST', body: new Uint8Array(bytes) })).json()).attachment.id,
    [room, [...png(w, h)]],
  );
  await call(page, 'POST', `/api/rooms/${room}/messages`, { body: text, attachments: [id] });
  return id;
}

const box = (page, id) =>
  page.locator(`img[src="/api/uploads/${id}"]`).evaluate((img) => {
    const r = img.closest('button').getBoundingClientRect();
    return { w: Math.round(r.width), h: Math.round(r.height), loaded: img.complete && img.naturalWidth > 0 };
  });
const loaded = (page, id) => page.waitForFunction((id) => {
  const img = document.querySelector(`img[src="/api/uploads/${id}"]`);
  return !!img && img.complete && img.naturalWidth > 0;
}, id, { timeout: 20000 });

const stop = await startServer();
try {
  const alice = await browser('alice');
  const bob = await browser('bob');
  const [a, b] = [alice.page, bob.page];
  await signup(a, await cli(['create-owner']), 'alice');
  const invite = await call(a, 'POST', '/api/invites', { role: 'member', max_uses: 1, expires_hours: 1 });
  await signup(b, invite.url, 'bob');
  const names = ['two', 'three', 'four', 'five', 'six', 'seven'];
  const rooms = {};
  for (const n of names) rooms[n] = (await call(a, 'POST', '/api/rooms', { name: n })).id;
  const general = (await call(a, 'GET', '/api/rooms')).find((r) => r.name === 'general').id;
  await openRoom(a, 'general');
  await openRoom(b, 'general');

  // A slow network for alice: every request waits 600 ms. (CDP throttling keeps the HTTP cache, which page.route would turn off.)
  const cdp = await a.context().newCDPSession(a);
  await cdp.send('Network.enable');
  await cdp.send('Network.emulateNetworkConditions', { offline: false, latency: 600, downloadThroughput: 2e6, uploadThroughput: 2e6 });
  const fetched = [];
  a.on('request', (r) => fetched.push(new URL(r.url()).pathname));

  // 1. The image's box is right before it loads: 1200 x 600 fits 360 x 180, and it stays that while and after it loads.
  const pic = await post(b, general, 'a wide picture');
  const article = a.locator('article', { hasText: 'a wide picture' });
  await article.waitFor();
  const first = await box(a, pic);
  await loaded(a, pic);
  const after = await box(a, pic);
  console.log(`image box before load ${first.w}x${first.h} (loaded: ${first.loaded}), after ${after.w}x${after.h}`);
  assert.equal(first.loaded, false, 'measured before the picture came');
  assert.deepEqual([first.w, first.h, after.w, after.h], [360, 180, 360, 180], 'no layout shift');
  console.log('image box before it loads: ok');

  // 2. Unread in four rooms: the first three in sidebar order load while alice idles in general; the fourth does not.
  const pics = {};
  for (const n of names.slice(0, 4)) pics[n] = await post(b, rooms[n], `news in ${n}`);
  await roomLink(a, 'five').getByText(/1/).first().waitFor().catch(() => {}); // the unread count came
  const pageOf = (n) => fetched.filter((p) => p === `/api/rooms/${rooms[n]}/messages`).length;
  const ms = await until('three rooms prefetched', 20000, () => ['two', 'three', 'four'].every((n) => pageOf(n) && fetched.includes(`/api/uploads/${pics[n]}`)));
  await sleep(3000);
  console.log(`prefetch of 3 rooms and their pictures done ${ms} ms after the last message`);
  assert.equal(pageOf('five'), 0, 'a fourth room is not prefetched');

  // Time to content: the message and its picture, from the click.
  const open = async (n) => {
    const t0 = Date.now();
    await roomLink(a, n).click();
    await a.locator('article', { hasText: `news in ${n}` }).waitFor();
    await loaded(a, pics[n]);
    return Date.now() - t0;
  };
  const warm = await open('three'); // not 'two': opening general already warms it (Timeline's Alt+Down neighbour)
  const cold = await open('five');
  console.log(`time to content: prefetched room ${warm} ms, room not prefetched ${cold} ms`);
  assert.ok(cold >= 1200, `the cold room waits for two round trips (${cold} ms)`);
  assert.ok(warm < cold - 600, `the prefetched room is faster (${warm} vs ${cold} ms)`);
  console.log('prefetch makes a room switch instant: ok');

  // 3. In a call nothing is prefetched. (Seven is no neighbour of an opened room: Timeline warms those for Alt+Up and Down.)
  await openRoom(a, 'general');
  await a.getByRole('button', { name: 'Join voice' }).click();
  await inVoice(a, 'alice').waitFor();
  await post(b, rooms.seven, 'news in seven');
  await sleep(6000);
  assert.equal(pageOf('seven'), 0, 'prefetched during a call');
  // Out of the call, the next change (a message) starts it again.
  await a.getByRole('button', { name: 'Leave' }).first().click();
  await inVoice(a, 'alice').waitFor({ state: 'detached' });
  await call(b, 'POST', `/api/rooms/${rooms.seven}/messages`, { body: 'still news' });
  await until('seven prefetched after the call', 20000, () => pageOf('seven') > 0);
  console.log('no prefetch in a call, and again after it: ok');

  assert.deepEqual([...(await cspViolations(a)), ...(await cspViolations(b))], [], 'CSP violations');
  assert.deepEqual([...alice.errors, ...bob.errors], [], 'page errors');
  console.log('e2e loading: PASS');
} finally {
  await stop();
}
