// Custom emoji in real Chromium: a member adds one from the composer's picker, another person picks it from the "Ours"
// tab and sends it (the composer draws the picture over its `:name:` as it is typed), it shows inline as a picture, someone reacts with it, a moderator deletes it in Admin > Emoji, and
// the message and the reaction then show the name. Needs ../target/release/vesper-server and dist/ (npm run build).
// Run: node e2e/emoji.mjs
import assert from 'node:assert/strict';
import { ORIGIN, browser, cli, composer, cspViolations, openRoom, png1x1, signup, startServer } from './lib.mjs';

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

const stop = await startServer();
try {
  const alice = await browser('alice');
  const bob = await browser('bob');
  const [a, b] = [alice.page, bob.page];
  await signup(a, await cli(['create-owner']), 'alice');
  const invite = await call(a, 'POST', '/api/invites', { role: 'member', max_uses: 1, expires_hours: 1 });
  await signup(b, invite.url, 'bob');
  await openRoom(a, 'general');
  await openRoom(b, 'general');

  // Bob, a member, adds one from the picker's foot. The picture is scaled in the page and sent as a small still file.
  await b.getByRole('button', { name: 'Emoji', exact: true }).click();
  const picker = b.getByRole('dialog', { name: 'Emoji' });
  await picker.getByRole('tab', { name: 'Ours' }).waitFor();
  await picker.getByText('No emoji of your own yet.').waitFor();
  await picker.getByRole('button', { name: 'Add emoji' }).click();
  const add = b.getByRole('dialog', { name: 'Add emoji' });
  await add.locator('input[type=file]').setInputFiles({ name: 'Sam Bruh.png', mimeType: 'image/png', buffer: png1x1() });
  await add.locator('img').waitFor(); // the picture is scaled in the page first
  assert.equal(await add.getByLabel('Name').inputValue(), 'sam_bruh', 'name from the file name');
  await add.getByLabel('Name').fill('sambruh');
  await add.getByRole('button', { name: 'Add', exact: true }).click();
  await add.waitFor({ state: 'hidden' });
  console.log('a member adds an emoji from the picker: ok');

  // Alice gets it live (emoji_changed), picks it from Ours and sends it.
  await composer(a).fill('count me in');
  await a.getByRole('button', { name: 'Emoji', exact: true }).click();
  await a.getByRole('dialog', { name: 'Emoji' }).getByRole('button', { name: ':sambruh:' }).click();
  assert.equal(await composer(a).inputValue(), 'count me in :sambruh:', 'picked into the composer');
  // The text box keeps the name; its layer draws the picture over it, centred on the name, and an unknown name stays text.
  const drawn = a.locator('[data-composer] .mirror img');
  await drawn.waitFor();
  await a.waitForFunction((el) => el.complete && el.naturalWidth > 0, await drawn.elementHandle());
  const [pic, name] = await drawn.evaluate((el) => [el.getBoundingClientRect(), el.parentElement.getBoundingClientRect()].map((r) => r.left + r.width / 2));
  assert.ok(Math.abs(pic - name) < 1, `picture on its name: ${pic} vs ${name}`);
  await composer(a).pressSequentially(' :nope:');
  assert.equal(await a.locator('[data-composer] .mirror img').count(), 1, 'an unknown name stays text');
  await composer(a).fill('count me in :sambruh:');
  console.log('the composer draws a known emoji as its picture: ok');
  await composer(a).press('Enter');
  const msg = b.locator('article', { hasText: 'count me in' });
  const inline = msg.locator('img[alt=":sambruh:"]');
  await inline.waitFor();
  const h = await inline.evaluate((el) => el.getBoundingClientRect().height);
  assert.ok(h >= 16 && h <= 26, `inline at text height, got ${h}px`);
  console.log('picked from Ours, sent, shown inline: ok');

  // A standard emoji is its Twemoji picture (scripts/fetch-twemoji.sh), with the character as its alt.
  await composer(a).fill('nice 👍🏽');
  await composer(a).press('Enter');
  const thumb = b.locator('article', { hasText: 'nice' }).locator('img[alt="👍🏽"]');
  await thumb.waitFor();
  assert.match(await thumb.getAttribute('src'), /\/twemoji\/1f44d-1f3fd\.svg$/);
  await b.waitForFunction((el) => el.complete && el.naturalWidth > 0, await thumb.elementHandle());
  console.log('a standard emoji as its Twemoji picture: ok');

  // Bob reacts with it: the pill shows the picture.
  await msg.hover();
  await msg.getByRole('button', { name: 'Add reaction' }).click();
  await b.getByRole('button', { name: 'React :sambruh:' }).click();
  const pill = a.locator('article', { hasText: 'count me in' }).getByRole('button', { name: 'React :sambruh:, 1' });
  await pill.locator('img').waitFor();
  console.log('reaction with a custom emoji: ok');

  // Alice (the owner) deletes it in Admin > Emoji. The message and the reaction keep the name as text.
  await a.goto(`${ORIGIN}/admin/emoji`);
  await a.getByRole('cell', { name: ':sambruh:' }).waitFor();
  await a.getByRole('button', { name: 'Delete' }).click();
  await a.getByRole('dialog', { name: 'Delete :sambruh:?' }).getByRole('button', { name: 'Delete' }).click();
  await a.getByText('No emoji yet. Add the first one.').waitFor();
  await inline.waitFor({ state: 'detached' });
  await msg.getByText('count me in :sambruh:').waitFor();
  await msg.getByRole('button', { name: 'React :sambruh:, 1' }).getByText(':sambruh:').waitFor();
  await composer(b).fill(':sambruh:');
  await b.locator('[data-composer] .mirror').getByText(':sambruh:').waitFor();
  assert.equal(await b.locator('[data-composer] .mirror img').count(), 0, 'a deleted emoji is text in the composer');
  console.log('deleted in Admin > Emoji, the name stays: ok');

  assert.deepEqual([...(await cspViolations(a)), ...(await cspViolations(b))], [], 'CSP violations');
  assert.deepEqual([...alice.errors, ...bob.errors], [], 'page errors');
  console.log('e2e emoji: PASS');
} finally {
  await stop();
}
