// Vesper TV in real Chromium (ADR 0022): alice turns the TV on, bob suggests, their votes open it, the countdown runs on
// both sides, bob has no controls until the remote is passed, and the TV goes off when the call empties.
// Needs ../target/release/vesper-server and dist/ (npm run build). TV_SHOTS=<dir> saves pictures. Run: node e2e/tv.mjs
import assert from 'node:assert/strict';
import { browser, cli, cspViolations, openRoom, signup, sleep, startServer } from './lib.mjs';

const shot = async (page, name) => process.env.TV_SHOTS && page.screenshot({ path: `${process.env.TV_SHOTS}/${name}.png` });
const stop = await startServer();
try {
  const viewport = { width: 1440, height: 900 };
  const [alice, bob] = await Promise.all([browser('alice', [], { viewport }), browser('bob', [], { viewport })]);
  const [a, b] = [alice.page, bob.page];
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
  const menu = async (p, item) => {
    await tv(p).getByRole('button', { name: 'More for the TV' }).click();
    await p.getByRole('menuitem', { name: item, exact: true }).click();
  };
  await a.getByRole('button', { name: 'Turn on the TV' }).click();
  await tv(a).getByText('You have the remote').waitFor();
  await tv(b).getByText('alice has the remote').waitFor();
  // Nothing sticks out of the pane, and it cannot be scrolled sideways (a focus or a click would do it).
  for (const p of [a, b]) {
    const pane = await p.locator('main').evaluate((m) => ({ over: m.scrollWidth - m.clientWidth, left: ((m.scrollLeft = 50), m.scrollLeft) }));
    assert.deepEqual(pane, { over: 0, left: 0 }, 'the pane scrolls sideways');
  }
  await shot(a, '01-tv-on');
  console.log('the TV comes on for both: ok');

  await tv(b).getByLabel('What to watch').fill('Big Buck Bunny');
  await tv(b).getByLabel('Link').fill('https://peach.blender.org/');
  await tv(b).getByRole('button', { name: 'Suggest' }).click();
  await tv(a).getByText('1 of 2 votes').waitFor();
  await tv(a).getByLabel('What to watch').fill('Sintel');
  await tv(a).getByRole('button', { name: 'Suggest' }).click();
  await tv(b).getByText('Sintel').waitFor();
  await shot(b, '02-suggestions-and-votes');
  await tv(a).getByRole('button', { name: 'Vote for Big Buck Bunny' }).click();
  // Both pages open it at the same moment: alice's must not lag behind bob's.
  const opened = (p) => p.evaluate(() => performance.timeOrigin + performance.now());
  const [ta, tb] = await Promise.all([
    tv(a).getByRole('button', { name: 'Start 3, 2, 1' }).waitFor().then(() => opened(a)),
    tv(b).getByText('alice starts the countdown.').waitFor().then(() => opened(b)),
  ]);
  console.log(`the card opened on both sides ${Math.round(Math.abs(ta - tb))} ms apart`);
  assert.ok(Math.abs(ta - tb) < 1000, 'one page lags behind the other');
  console.log('suggest, vote, more than half opens it: ok');

  // Only the holder has controls.
  assert.equal(await tv(b).getByRole('button', { name: /^Start/ }).count(), 0, 'bob has a start button without the remote');
  await shot(a, '03-countdown-ready');
  await tv(a).getByRole('button', { name: 'Start 3, 2, 1' }).click();
  await tv(b).getByText('Get ready to press play').waitFor();
  await shot(b, '04-countdown-running');
  await tv(b).getByText('Playing.').waitFor();
  const shown = (p) => tv(p).locator('.num').textContent();
  await tv(b).getByText('0:03', { exact: true }).waitFor();
  const [x, y] = await Promise.all([shown(a), shown(b)]);
  const secs = (t) => Number(t.split(':')[1]);
  assert.ok(Math.abs(secs(x) - secs(y)) <= 1, `the clocks differ: ${x} and ${y}`);
  console.log('the countdown runs on both sides: ok');

  await tv(a).getByLabel('Pass the remote to').selectOption({ label: 'bob' });
  await tv(a).getByRole('button', { name: 'Pass', exact: true }).click();
  await tv(b).getByText('You have the remote').waitFor();
  // Her page hears of it on its own socket, so it may be a moment behind bob's.
  await tv(a).getByText('bob has the remote').waitFor();
  assert.equal(await tv(a).getByRole('button', { name: 'Pause for everyone' }).count(), 0, 'alice has controls after passing');
  await tv(b).getByRole('button', { name: 'Pause for everyone' }).click();
  await tv(a).getByText('bob starts the countdown.').waitFor();
  await shot(b, '05-remote-passed');
  console.log('the remote is passed: ok');

  // Theater mode: the chat is tucked away, what arrives there is counted and stays unread, and the choice is kept.
  const box = (p) => p.getByRole('textbox', { name: 'Message', exact: true });
  const theater = tv(a).getByRole('button', { name: 'Theater mode' });
  const news = tv(a).getByRole('button', { name: '1 new in chat' });
  await theater.click();
  await box(a).waitFor({ state: 'hidden' });
  await box(b).fill('still there?');
  await box(b).press('Enter');
  await news.click();
  await box(a).waitFor();
  assert.equal(await theater.getAttribute('aria-pressed'), 'false');
  // Seen now, so it is read: nothing is new when the chat is tucked away again.
  await sleep(1000);
  await theater.click();
  await box(a).waitFor({ state: 'hidden' });
  assert.equal(await news.count(), 0, 'a message that was seen is counted as new');
  // Nor can the TV's panel be scrolled sideways: a tooltip at its edge would make room for that.
  for (const p of [a, b]) assert.equal(await tv(p).evaluate((el) => el.scrollWidth - el.clientWidth), 0, 'the TV panel scrolls sideways');
  console.log('theater mode tucks the chat away and keeps what arrives unread: ok');

  // Hidden, it is one row, and the chat is back; the call bar brings the TV back as it was.
  await menu(a, 'Hide the TV');
  await box(a).waitFor();
  await a.getByText('The TV is on: Big Buck Bunny').waitFor();
  await a.getByRole('button', { name: 'Show the TV' }).click();
  await tv(a).waitFor();
  await box(a).waitFor({ state: 'hidden' });

  // Bob leaves with the remote: it is free. Alice leaves too: the TV is off when she is back.
  await b.getByRole('button', { name: 'Leave' }).click();
  await tv(a).getByText('Nobody has the remote').waitFor();
  assert.equal(await tv(b).count(), 0, 'bob sees the TV after leaving');
  await a.getByRole('button', { name: 'Leave' }).click();
  await a.getByRole('button', { name: 'Join voice' }).click();
  await a.getByRole('button', { name: 'Turn on the TV' }).waitFor();
  assert.equal(await tv(a).count(), 0, 'the TV is on in an emptied call');
  // The next TV, also after a reload, is in theater mode still; Turn off is in the menu.
  await a.reload();
  await openRoom(a, 'general');
  await a.getByRole('button', { name: 'Join voice' }).click();
  await a.getByRole('button', { name: 'Turn on the TV' }).click();
  assert.equal(await theater.getAttribute('aria-pressed'), 'true', 'theater mode is forgotten');
  await menu(a, 'Turn off the TV');
  await tv(a).waitFor({ state: 'detached' });
  await box(a).waitFor();
  console.log('off when the call empties: ok');

  assert.deepEqual([...(await cspViolations(a)), ...(await cspViolations(b))], [], 'CSP violations');
  assert.deepEqual([...alice.errors, ...bob.errors], [], 'page errors');
  console.log('e2e tv: PASS');
} finally {
  await stop();
}
