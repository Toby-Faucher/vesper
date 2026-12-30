// What counts as read while a screen share fills the room. Bob watches alice's screen. In Grid and Focus the chat is a drawer:
// shut, nothing that arrives is marked read, also after going to another room or to Settings and back. Opening it, the Dock layout and
// hiding the screens each put the chat in sight, and then it is read.
// Needs ../target/release/vesper-server and dist/ (npm run build). Run: node e2e/share-chat.mjs
import assert from 'node:assert/strict';
import { browser, cli, composer, openRoom, roomLink, signup, sleep, startServer, until } from './lib.mjs';

const fakeScreen = () => {
  navigator.mediaDevices.getDisplayMedia = async () => {
    const c = document.createElement('canvas');
    c.width = 640;
    c.height = 360;
    const g = c.getContext('2d');
    let n = 0;
    setInterval(() => {
      g.fillStyle = `hsl(${(n++ * 7) % 360} 60% 40%)`;
      g.fillRect(0, 0, 640, 360);
    }, 100);
    return c.captureStream(10);
  };
};

const join = async (page) => {
  await openRoom(page, 'general');
  await page.getByRole('button', { name: 'Join' }).click();
  await page.getByRole('button', { name: 'Leave' }).waitFor();
};

const stop = await startServer();
try {
  const ownerLink = await cli(['create-owner']);
  const alice = await browser('alice', [], { viewport: { width: 1440, height: 900 } });
  const bob = await browser('bob', [], { viewport: { width: 1440, height: 900 } });
  const [a, b] = [alice.page, bob.page];
  await a.addInitScript(fakeScreen);
  await signup(a, ownerLink, 'alice');
  const post = (path, body) => a.evaluate(async ([path, body]) => {
    const r = await fetch(path, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
    if (!r.ok) throw new Error(`POST ${path}: ${r.status}`);
    return r.json();
  }, [path, body]);
  await signup(b, (await post('/api/invites', { role: 'member', max_uses: 1, expires_hours: 1 })).url, 'bob');
  await post('/api/rooms', { name: 'other' });
  await join(a);
  await join(b);

  // Every "read up to here" bob's page sends.
  let reads = 0;
  b.on('request', (r) => { if (r.method() === 'PUT' && /\/api\/rooms\/\d+\/read$/.test(r.url())) reads++; });
  const say = async (text) => {
    await composer(a).fill(text);
    await composer(a).press('Enter');
  };
  const general = (name) => b.getByRole('navigation', { name: 'Rooms' }).getByRole('link', { name, exact: true });
  const unread = async (n, what) => {
    await until(`${what}: ${n} unread`, 5000, () => general(`general, ${n} unread, 2 in voice`).isVisible());
    await sleep(500); // nothing to wait for: a wrong "read" comes right after the message
    assert.equal(await general(`general, ${n} unread, 2 in voice`).isVisible(), true, `${what}: marked read`);
  };
  const read = async (what) => until(`${what}: not marked read`, 5000, () => general('general, 2 in voice').isVisible());

  await say('before the share');
  await b.getByText('before the share', { exact: true }).waitFor();
  await read('no share');

  await a.getByRole('button', { name: 'Share screen' }).click();
  await a.getByRole('dialog', { name: 'Share your screen' }).getByRole('button', { name: 'Start sharing' }).click();
  await b.getByLabel("alice's screen").waitFor();
  const chat = b.getByRole('button', { name: 'Chat', exact: true });
  assert.equal(await chat.getAttribute('aria-expanded'), 'false', 'the drawer is not shut to start with');
  assert.equal(await composer(b).isVisible(), false, 'the chat shows beside a shut drawer');

  // The drawer is shut: what arrives stays unread.
  reads = 0;
  await say('nobody sees this');
  await unread(1, 'shut drawer');
  assert.equal(reads, 0, 'bob told the server he read a chat he cannot see');
  console.log('shut drawer keeps what arrives unread: ok');

  // Also after going away and back, when the room is shown from what the page already holds.
  await openRoom(b, 'other');
  await say('nor this');
  await openRoom(b, 'general');
  await unread(2, 'back in the room');
  assert.equal(reads, 0, 'bob told the server he read a chat he cannot see');
  console.log('back in the room with the drawer shut, still unread: ok');

  // And from Settings, which builds the room's page anew.
  await b.getByRole('button', { name: 'Settings', exact: true }).click();
  await b.getByRole('navigation', { name: 'Settings sections' }).waitFor();
  await say('nor from settings');
  await openRoom(b, 'general');
  await unread(3, 'back from settings');
  assert.equal(reads, 0, 'bob told the server he read a chat he cannot see');
  console.log('back from Settings with the drawer shut, still unread: ok');

  // Opening the drawer reads it, and what arrives while it is open.
  await chat.click();
  await read('drawer opened');
  await say('seen in the drawer');
  await b.getByText('seen in the drawer', { exact: true }).waitFor();
  await read('open drawer');
  console.log('opening the drawer marks it read: ok');

  // Shut again, then the Dock layout: the chat is a column there, and in sight.
  await chat.click();
  await say('waits for the dock');
  await unread(1, 'drawer shut again');
  await b.getByRole('button', { name: 'Dock', exact: true }).click();
  await read('dock');
  await b.getByRole('button', { name: 'Grid', exact: true }).click();
  console.log('the Dock column counts as in sight: ok');

  // Hiding the screens gives the chat the whole room.
  await say('waits for hide');
  await unread(1, 'grid again');
  await b.getByRole('button', { name: 'Hide screens' }).click();
  await read('screens hidden');
  console.log('with the screens hidden it is read: ok');

  assert.ok(await roomLink(b, 'other').isVisible());
  for (const [n, e] of [['alice', alice.errors], ['bob', bob.errors]]) assert.deepEqual(e, [], `${n} page errors`);
  console.log('share-chat: ok');
} finally {
  await stop();
}
