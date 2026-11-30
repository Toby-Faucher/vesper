// Custom emoji in real Chromium: a member adds one from the composer's picker, another person picks it from the "Ours"
// tab and sends it (the composer shows the picture as it is typed, and its undo, copy and paste keep the text), it shows inline as a picture, someone reacts with it, a moderator deletes it in Admin > Emoji, and
// the message and the reaction then show the name. Needs ../target/release/vesper-server and dist/ (npm run build).
// Run: node e2e/emoji.mjs
import assert from 'node:assert/strict';
import { boxText, ORIGIN, browser, cli, composer, cspViolations, openRoom, png1x1, signup, startServer } from './lib.mjs';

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
  assert.equal(await boxText(composer(a)), 'count me in :sambruh:', 'picked into the composer');
  // The composer holds the picture, one emoji wide, and reads back as `:sambruh:`. The layer under it keeps its place.
  const box = composer(a);
  const pic = box.locator('img[alt=":sambruh:"]');
  await pic.waitFor();
  await a.waitForFunction((el) => el.complete && el.naturalWidth > 0, await pic.elementHandle());
  const [w, gap] = await pic.evaluate((el) => {
    const blank = el.closest('.field').querySelector('.mirror .pic').getBoundingClientRect();
    const r = el.getBoundingClientRect();
    return [r.width, Math.abs(r.left - blank.left) + Math.abs(r.top - blank.top)];
  });
  assert.ok(w === 20 && gap < 1, `picture ${w}px wide, ${gap}px from its blank in the layer`);
  const pics = () => box.locator('img').count();
  // Typed: the closing colon makes the picture and the caret stays after it. Undo gives the text back, redo the picture.
  await box.fill('');
  await box.pressSequentially('hi :sambruh:');
  await pic.waitFor();
  await box.pressSequentially(' x');
  assert.equal(await boxText(box), 'hi :sambruh: x', 'typed after the picture');
  for (const k of ['Backspace', 'Backspace']) await box.press(k);
  // How many steps the typing and the Backspaces take depends on the browser's timing (CI needed more than three), so
  // undo until the picture is text again; it must come back as the text that made it.
  for (let i = 0; i < 6 && (await pics()) > 0; i++) await box.press('Control+z');
  assert.equal(await pics(), 0, 'undo did not give the text back');
  assert.equal(await boxText(box), 'hi :sambruh:');
  await box.press('Control+Shift+z');
  assert.equal(await pics(), 1, 'redo did not give the picture back');
  // One Backspace takes the whole emoji. An unknown name stays text.
  await box.press('End');
  await box.press('Backspace');
  assert.equal(await boxText(box), 'hi ');
  await box.pressSequentially(':nope: and :sambruh:');
  assert.equal(await pics(), 1, 'an unknown name became a picture');
  // Copy gives the text; a paste takes plain text only and makes its pictures; Ctrl+B adds no markup.
  const copied = await box.evaluate((el) => {
    getSelection().selectAllChildren(el);
    const dt = new DataTransfer();
    el.dispatchEvent(new ClipboardEvent('copy', { clipboardData: dt, bubbles: true, cancelable: true }));
    return dt.getData('text/plain');
  });
  assert.equal(copied, 'hi :nope: and :sambruh:', 'copy');
  await box.fill('');
  await box.evaluate((el) => {
    const dt = new DataTransfer();
    dt.setData('text/html', '<b>bold</b><img src="/api/emoji/sambruh">');
    dt.setData('text/plain', 'pasted :sambruh:\nline two');
    el.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }));
  });
  assert.equal(await boxText(box), 'pasted :sambruh:\nline two', 'paste');
  assert.equal(await pics(), 1, 'the paste made no picture');
  await box.press('Control+b');
  await box.pressSequentially('B');
  await box.press('Shift+Enter');
  await box.pressSequentially('end');
  assert.equal(await box.evaluate((el) => el.querySelectorAll(':not(img)').length), 0, 'markup in the box');
  assert.equal(await boxText(box), 'pasted :sambruh:\nline twoB\nend');
  await box.fill('count me in :sambruh:');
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
  // His own pick throws sparks from the pill once it shows (reaction-motion.ts); they are gone after the burst.
  const sparked = b.waitForFunction(() => document.querySelectorAll('.pill .spark').length === 5, null, { polling: 'raf', timeout: 10_000 });
  await b.getByRole('button', { name: 'React :sambruh:' }).click();
  const pill = a.locator('article', { hasText: 'count me in' }).getByRole('button', { name: 'React :sambruh:, 1' });
  await pill.locator('img').waitFor();
  await sparked;
  await b.waitForFunction(() => !document.querySelector('.spark'));
  assert.equal(await a.locator('.spark').count(), 0, 'sparks on a page that did not react');
  console.log('reaction with a custom emoji, sparks for the one who reacted: ok');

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
  assert.equal(await boxText(composer(b)), ':sambruh:');
  assert.equal(await composer(b).locator('img').count(), 0, 'a deleted emoji is a picture in the composer');
  console.log('deleted in Admin > Emoji, the name stays: ok');

  assert.deepEqual([...(await cspViolations(a)), ...(await cspViolations(b))], [], 'CSP violations');
  assert.deepEqual([...alice.errors, ...bob.errors], [], 'page errors');
  console.log('e2e emoji: PASS');
} finally {
  await stop();
}
