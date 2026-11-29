// Polls in real Chromium: alice makes one from the composer's poll button, bob sees the card live and votes, alice's bars
// move without a reload, bob changes his vote and takes it back, and a poll cannot be edited. Needs
// ../target/release/vesper-server and dist/ (npm run build). Run: node e2e/polls.mjs
import assert from 'node:assert/strict';
import { browser, cli, composer, cspViolations, openRoom, signup, startServer } from './lib.mjs';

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

  // Alice makes a poll: a question and three options (the third added with Add option).
  await a.getByRole('button', { name: 'New poll' }).click();
  const dlg = a.getByRole('dialog', { name: 'New poll' });
  await dlg.getByLabel('Question').fill('Which game tonight?');
  await dlg.getByRole('textbox', { name: 'Option 1' }).fill('The co-op one');
  await dlg.getByRole('textbox', { name: 'Option 2' }).fill('Racing');
  await dlg.getByRole('button', { name: 'Add option' }).click();
  await dlg.getByRole('textbox', { name: 'Option 3' }).fill('Something new');
  await dlg.getByRole('button', { name: 'Post poll' }).click();
  await dlg.waitFor({ state: 'hidden' });
  console.log('a poll from the composer: ok');

  // Bob sees the card and votes.
  const card = (p) => p.getByRole('group', { name: 'Poll: Which game tonight?' });
  const opt = (p, name) => card(p).getByRole('button', { name: new RegExp(`^${name}`) });
  await card(b).waitFor();
  await opt(b, 'Racing').click();
  await card(b).getByText('You voted. Click another to change.').waitFor();
  assert.equal(await opt(b, 'Racing').getAttribute('aria-pressed'), 'true', 'bob vote marked');
  // Alice's card moves live (poll_updated), with no vote of hers marked.
  await card(a).getByText('1 vote', { exact: true }).waitFor();
  await opt(a, 'Racing').getByText('1 · 100%').waitFor();
  assert.equal(await opt(a, 'Racing').getAttribute('aria-pressed'), 'false');
  console.log('vote, live bars on the other side: ok');

  // Alice votes too; bob changes his vote, then takes it back.
  await opt(a, 'The co-op one').click();
  await card(b).getByText('2 votes').waitFor();
  await opt(b, 'The co-op one').click();
  await opt(a, 'The co-op one').getByText('2 · 100%').waitFor();
  await opt(b, 'The co-op one').click();
  await opt(a, 'The co-op one').getByText('1 · 100%').waitFor();
  await card(b).getByText('Click an option to vote.').waitFor();
  console.log('change and take back: ok');

  // A poll has no Edit, and Up in an empty composer does not open it.
  const article = a.locator('article', { has: card(a) });
  await article.hover();
  await article.getByRole('button', { name: 'More', exact: true }).click();
  assert.equal(await a.getByRole('menuitem', { name: 'Edit', exact: true }).count(), 0, 'Edit on a poll');
  await a.keyboard.press('Escape');
  await composer(a).click();
  await composer(a).press('ArrowUp');
  assert.equal(await a.getByRole('textbox', { name: 'Edit message' }).count(), 0, 'Up edits a poll');
  console.log('a poll is not edited: ok');

  assert.deepEqual([...(await cspViolations(a)), ...(await cspViolations(b))], [], 'CSP violations');
  assert.deepEqual([...alice.errors, ...bob.errors], [], 'page errors');
  console.log('e2e polls: PASS');
} finally {
  await stop();
}
