// YouTube on the call's TV (ADR 0022) in real Chromium: the server looks the video up, each person loads their own player after
// saying so, and the players follow the holder. YouTube itself is two stand-ins here: its Data API on this machine, and its player
// (fixtures/youtube-player.html). YT_REAL=1 loads the real player and needs the internet; the lookup stays a stand-in. YouTube sends
// an automated browser the first part of a video and then nothing, so there the skips are short ones, inside that part.
// Needs ../target/release/vesper-server and dist/. TV_SHOTS=<dir> saves pictures. Run: node e2e/tv-youtube.mjs
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { browser, cli, cspViolations, openRoom, ORIGIN, signup, sleep, startServer } from './lib.mjs';

const REAL = !!process.env.YT_REAL;
const [FIRST, SECOND] = REAL ? [20, 30] : [120, 300]; // seconds to skip to
const ID = 'aqz-KE-bpKQ'; // Big Buck Bunny, CC BY 3.0
const shot = async (page, name) => process.env.TV_SHOTS && page.screenshot({ path: `${process.env.TV_SHOTS}/${name}.png` });

// What `fn` gives once it is something.
const value = async (fn, ms) => {
  for (const t0 = Date.now(); ; await sleep(100)) {
    const v = await fn();
    if (v) return v;
    if (Date.now() - t0 > ms) throw new Error(`not within ${ms} ms: ${fn}`);
  }
};

const clockText = (s) => `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;

const asked = [];
const api = createServer((req, res) => {
  asked.push({ url: req.url, key: req.headers['x-goog-api-key'] });
  const id = new URL(req.url, 'http://x').searchParams.get('id');
  const item = { id, snippet: { title: 'Big Buck Bunny', liveBroadcastContent: 'none' }, status: { embeddable: id === ID, madeForKids: false }, contentDetails: { contentRating: {} } };
  res.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify({ items: [item] }));
});
await new Promise((r) => api.listen(0, '127.0.0.1', r));
Object.assign(process.env, { VESPER_YOUTUBE_API_KEY: 'test-key-1', VESPER_YOUTUBE_API_STUB: `127.0.0.1:${api.address().port}` });

const stop = await startServer();
let last; // a page to take a picture of when a step fails
try {
  const viewport = { width: 1440, height: 900 };
  const [alice, bob] = await Promise.all([browser('alice', [], { viewport }), browser('bob', [], { viewport })]);
  const [a, b] = [alice.page, bob.page];
  last = b;
  const loads = [];
  const html = await readFile(new URL('./fixtures/youtube-player.html', import.meta.url), 'utf8');
  for (const [p, who] of [[a, 'alice'], [b, 'bob']]) {
    p.on('request', (r) => { if (r.url().startsWith(`https://www.youtube-nocookie.com/embed/${ID}`)) loads.push({ who, url: r.url(), referer: r.headers().referer }); });
    if (!REAL) await p.context().route('https://www.youtube-nocookie.com/**', (r) => r.fulfill({ contentType: 'text/html', body: html }));
  }
  await signup(a, await cli(['create-owner']), 'alice');
  const invite = await a.evaluate(() =>
    fetch('/api/invites', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ role: 'member', max_uses: 1, expires_hours: 1 }) }).then((r) => r.json()));
  await signup(b, invite.url, 'bob');
  for (const p of [a, b]) {
    await openRoom(p, 'general');
    await p.getByRole('button', { name: 'Join voice' }).click();
    await p.getByRole('region', { name: 'Call', exact: true }).waitFor();
  }
  const tv = (p) => p.getByRole('region', { name: 'Vesper TV' });
  await a.getByRole('button', { name: 'Turn on the TV' }).click();
  await tv(b).getByText('alice has the remote').waitFor();

  const suggest = async (p, link) => {
    await tv(p).getByLabel('Suggest a website, a YouTube link or a search').fill(link);
    await tv(p).getByRole('button', { name: 'Suggest' }).click();
  };
  await suggest(b, 'https://youtu.be/not-allowed');
  await tv(b).getByText('lets it play on YouTube only').waitFor();
  await suggest(b, 'https://www.youtube.com/@someone');
  await tv(b).getByText('Paste the link of one YouTube video.').waitFor();
  await suggest(b, `https://www.youtube.com/watch?v=${ID}`);
  await tv(a).getByRole('button', { name: 'Vote for Big Buck Bunny' }).click();
  for (const p of [a, b]) await tv(p).getByRole('button', { name: 'Watch with the call' }).waitFor();
  assert.ok(asked.every((x) => x.key === 'test-key-1' && !x.url.includes('test-key-1')), 'the key belongs in the header');
  assert.equal(loads.length, 0, 'the player loaded before anyone said so');
  await shot(b, '11-youtube-asks-first');
  console.log('looked up, voted for, and nothing of YouTube loads yet: ok');

  await tv(a).getByRole('button', { name: 'Watch with the call' }).click();
  const player = async (p) => (await value(() => p.frames().find((f) => f.url().startsWith('https://www.youtube-nocookie.com/')), 10000));
  const video = async (p) => {
    const f = await player(p);
    return REAL ? f.evaluate(() => { const v = document.querySelector('video'); return v && { t: v.currentTime, on: !v.paused && v.readyState > 2 }; }) : f.evaluate(() => ({ t: player.time(), on: player.state() === 1 }));
  };
  const plays = (p, want = true) => value(async () => { const v = await video(p).catch(() => null); return v && v.on === want && v; }, 20000);
  await plays(a);
  assert.ok(loads.every((l) => l.who === 'alice'), 'bob did not ask for the player');
  await sleep(4000);
  await tv(b).getByRole('button', { name: 'Watch with the call' }).click(); // late: jumps to where alice is
  await plays(b);
  const apart = async () => { const [x, y] = await Promise.all([video(a), video(b)]); return Math.abs(x.t - y.t); };
  const close = async (what) => {
    await Promise.all([plays(a), plays(b)]); // two that both stand still are not "together"
    await value(async () => (await apart()) < 1.6, 15000);
    const from = (await video(b)).t;
    const d = [];
    for (let i = 0; i < 6; i++) { d.push(await apart()); await sleep(500); }
    console.log(`${what}: ${Math.round(Math.max(...d) * 1000)} ms apart at most`);
    assert.ok(Math.max(...d) < 2, `${what}: apart ${d}`);
    assert.ok((await video(b)).t - from > 1.5, `${what}: the video stands still`);
  };
  await close('someone who starts late');
  assert.ok(loads.every((l) => l.referer === ORIGIN + '/'), `the player needs a Referer, our origin only: ${JSON.stringify(loads)}`);
  const box = await tv(b).locator('iframe').boundingBox();
  assert.ok(box.width >= 200 && box.height >= 200, 'the player is under 200 x 200');
  await shot(a, '12-youtube-playing');

  assert.equal(await tv(b).getByRole('button', { name: 'Pause for everyone' }).count(), 0, 'bob has controls without the remote');
  await tv(a).getByLabel('Time to go to').fill(clockText(FIRST));
  await tv(a).getByRole('button', { name: 'Go to time' }).click();
  await value(async () => (await video(b)).t >= FIRST - 1, 15000);
  await close('after a skip');
  await tv(a).getByRole('button', { name: 'Pause for everyone' }).click();
  await Promise.all([plays(a, false), plays(b, false)]);
  await tv(a).getByLabel('Time to go to').fill(clockText(SECOND));
  await tv(a).getByRole('button', { name: 'Go to time' }).click();
  await value(async () => (await video(b)).t >= SECOND - 1, 15000);
  await sleep(1500);
  assert.equal((await video(b)).on, false, 'a skip while paused started it');
  await tv(a).getByLabel('Pass the remote to').selectOption({ label: 'bob' });
  await tv(a).getByRole('button', { name: 'Pass', exact: true }).click();
  await tv(b).getByRole('button', { name: 'Play for everyone' }).click();
  await Promise.all([plays(a), plays(b)]);
  await close('after a pause and the remote passed');

  // Alice pauses in her own player: hers alone, and she can come back.
  await (await player(a)).evaluate((real) => (real ? document.querySelector('video').pause() : player.press(2)), REAL);
  await tv(a).getByText('You paused it for yourself.').waitFor();
  assert.equal((await video(b)).on, true, "alice's own pause stopped bob");
  await shot(a, '13-youtube-own-pause');
  await sleep(2500);
  await tv(a).getByRole('button', { name: 'Go on with the call' }).click();
  await plays(a);
  await close('after an own pause');

  // Too small a window to see half of it: nothing starts.
  await tv(b).getByRole('button', { name: 'Pause for everyone' }).click();
  await plays(a, false);
  await tv(a).evaluate((el) => { el.insertAdjacentHTML('afterbegin', '<div id="gap" style="height:3000px;flex:none"></div>'); el.scrollTop = 0; });
  await tv(b).getByRole('button', { name: 'Play for everyone' }).click();
  await plays(b);
  await sleep(2500);
  assert.equal((await video(a)).on, false, 'it started out of sight');
  await tv(a).evaluate((el) => el.querySelector('#gap').remove());
  await plays(a);
  console.log('it starts only in sight: ok');

  // Off the page there is no player.
  await tv(b).getByRole('button', { name: 'More for the TV' }).click();
  await b.getByRole('menuitem', { name: 'Turn off the TV' }).click();
  await value(async () => !(await a.locator('iframe').count()) && !(await b.locator('iframe').count()), 5000);
  assert.deepEqual([...(await cspViolations(a)), ...(await cspViolations(b))], [], 'CSP violations');
  assert.deepEqual([...alice.errors, ...bob.errors], [], 'page errors');
  console.log('e2e tv-youtube: PASS');
} catch (e) {
  if (process.env.TV_SHOTS) await last?.screenshot({ path: `${process.env.TV_SHOTS}/failed.jpg`, quality: 50 }).catch(() => {});
  throw e;
} finally {
  api.close();
  await stop();
}
