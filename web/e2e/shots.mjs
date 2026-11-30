// Screenshot scenes for review: node e2e/shots.mjs [names...] (npm run shots -- login room). All scenes when none are named.
// SHOTS_SCHEME=light writes the light scheme's pictures to e2e/shots/light/ instead.
// Starts the release server like the e2e tests (needs ../target/release/vesper-server and dist/), signs up the owner alice
// and the member bob, then writes e2e/shots/<name>.png at 1440x900, full page. Scenes that need content call seed() (two more
// rooms and 40 messages in general), so shell-empty runs before it; reconnecting restarts the server, so it runs last.
// The `tokens` and `gallery` scenes shoot /_gallery from a Vite dev server on a spare port, since the build leaves it out.
import { mkdir } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { ORIGIN, devServer, inVoice, openRoom, signedIn, signup, sleep, startServer } from './lib.mjs';
import { LINES, LONG_ROOM, SCHEME, VIEWPORT, api, backdate, cast, home, photosRoom, plans, png, rest, shotBrowser, speech } from './shotlib.mjs';

const out = fileURLToPath(new URL(SCHEME ? `shots/${SCHEME}/` : 'shots/', import.meta.url));

const scenes = new Map();
// fn({ alice, bob, api, open, shot, seed, server }) returns the page to shoot. alice and bob are signed-in { page, errors }; api(page, method,
// path, body) calls the API from that page (cookie and Origin as the app sends them); open(url) is a fresh signed-out page.
// A scene that takes more than one picture calls shot(page, name, { fullPage }) itself and returns nothing.
const scene = (name, fn) => scenes.set(name, fn);


async function joinVoice(page) {
  await page.getByRole('button', { name: 'Join' }).click();
  await page.getByRole('button', { name: 'Leave' }).waitFor();
}

scene('tokens', async ({ open }) => {
  const page = await open(`${await devServer()}/_gallery`);
  await page.getByRole('heading', { name: 'Tokens' }).waitFor();
  return page;
});

// The primitives (their keyboard checks are in e2e/primitives.mjs, run by ui.mjs). Forces :hover and :focus-visible on the [data-force] examples and takes `gallery`, then opens a dialog with a menu inside
// it and takes `gallery-open`, then a dialog on top of it and takes `gallery-nested`.
scene('gallery', async ({ open, shot }) => {
  const page = await open(`${await devServer()}/_gallery?primitives`);
  await page.getByRole('heading', { name: 'Primitives' }).waitFor();
  const must = (ok, what) => { if (!ok) throw new Error(`gallery: ${what}`); };
  const focused = () => page.evaluate(() => { const a = document.activeElement; return a?.getAttribute('aria-label') || a?.textContent?.trim() || a?.tagName; });
  const expectFocus = async (name, what) => { const f = await focused(); must(f === name, `${what}: focus on ${JSON.stringify(f)}, want ${JSON.stringify(name)}`); };
  const opener = page.getByRole('button', { name: 'Create invite' });
  const dialog = page.getByRole('dialog', { name: 'Create an invite' });
  const revoke = page.getByRole('dialog', { name: 'Revoke all invite links?' });

  // Closed layers, with hover and focus forced on the [data-force] examples.
  await page.evaluate(() => { document.activeElement?.blur(); scrollTo(0, 0); });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('DOM.enable');
  await cdp.send('CSS.enable');
  const { root } = await cdp.send('DOM.getDocument', { depth: -1 });
  for (const kind of ['hover', 'focus-visible']) {
    const { nodeIds } = await cdp.send('DOM.querySelectorAll', { nodeId: root.nodeId, selector: `[data-force="${kind}"]` });
    for (const nodeId of nodeIds) await cdp.send('CSS.forcePseudoState', { nodeId, forcedPseudoClasses: [kind] });
  }
  await sleep(700); // the tooltip shows after 400 ms
  await shot(page, 'gallery');

  // Open layers: the dialog with its presets menu open inside it.
  await opener.click();
  await dialog.waitFor();
  await page.getByRole('button', { name: 'Presets' }).click();
  await page.getByRole('menu', { name: 'Presets' }).waitFor();
  await sleep(300); // the enter motion
  await shot(page, 'gallery-open', { fullPage: false }); // a full-page capture stretches the page under the fixed backdrop
  await page.keyboard.press('End');
  await page.keyboard.press('Enter');
  await page.getByRole('menu', { name: 'Presets' }).waitFor({ state: 'hidden' });
  must(await dialog.isVisible(), 'choosing in the inner menu closed the dialog');
  await expectFocus('Presets', 'after the inner menu');
  await page.getByRole('button', { name: 'Revoke all links' }).click();
  await revoke.waitFor();
  await sleep(300);
  await shot(page, 'gallery-nested', { fullPage: false });
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  await dialog.waitFor({ state: 'hidden' });
});

// Sign in: empty, a wrong password, the rate limit (faked), and the narrow window.
// 3.0 motion, ideas 2 and 8, in the gallery (a Vite dev server of this checkout): the light under the pointer on a primary
// and a secondary button, a switch held down (its knob stretched), and a check part way through drawing itself.
scene('buttons-toggles', async ({ open }) => {
  const page = await open(`${await devServer()}/_gallery?primitives`);
  await page.getByRole('heading', { name: 'Primitives' }).waitFor();
  await page.evaluate(() => (document.documentElement.style.zoom = '3')); // small controls, readable pictures
  const cut = async (name, box, pad = 24) => {
    await page.screenshot({ path: `${out}${name}.png`, clip: { x: box.x - pad, y: box.y - pad, width: box.width + 2 * pad, height: box.height + 2 * pad } });
    console.log(`${out}${name}.png`);
  };
  for (const v of ['primary', 'secondary']) {
    const b = page.locator(`button.btn.${v}.md:not([data-force]):enabled`).first();
    await b.scrollIntoViewIfNeeded();
    const r = await b.boundingBox();
    await page.mouse.move(r.x + r.width * 0.3, r.y + r.height * 0.4);
    await sleep(400);
    await cut(`button-${v}-hover`, r);
  }
  const sw = page.getByRole('switch', { name: 'Push to talk' });
  await sw.scrollIntoViewIfNeeded();
  const r = await sw.boundingBox();
  await page.mouse.move(r.x + r.width / 2, r.y + r.height / 2);
  await page.mouse.down();
  await sleep(300);
  await cut('switch-held', r, 16);
  await page.mouse.up();
  await sleep(500);
  await cut('switch-on', r, 16);
  const ck = page.getByRole('checkbox', { name: /A check/ });
  if (await ck.count()) {
    await ck.scrollIntoViewIfNeeded();
    const c = await ck.boundingBox();
    const cdp = await page.context().newCDPSession(page);
    await cdp.send('Animation.enable');
    await cdp.send('Animation.setPlaybackRate', { playbackRate: 0.1 });
    await ck.click();
    await sleep(2200); // a tenth of the speed: 100 ms delay, then about half of the 220 ms draw
    await cut('check-drawing', c, 12);
    await cdp.send('Animation.setPlaybackRate', { playbackRate: 1 });
    await sleep(500);
    await page.mouse.move(0, 0);
    await cut('check-on', c, 12);
  }
  return null;
});

scene('login', async ({ open, shot }) => {
  const page = await open(`${ORIGIN}/login`);
  await page.getByRole('button', { name: 'Sign in', exact: true }).waitFor();
  await rest(page);
  await shot(page, 'login');
  await page.getByLabel('Username').fill('alice');
  await page.getByLabel('Password', { exact: true }).fill('test-password-9');
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page.getByText('Wrong username or password.').waitFor();
  await shot(page, 'login-error'); // focus stays on the error, as a person sees it
  await page.route('**/api/login', (r) => r.fulfill({ status: 429, contentType: 'application/json', body: '{"code":"rate_limited"}' }));
  await page.getByLabel('Password', { exact: true }).fill('test-password-9');
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page.getByText('Too many tries. Wait a minute and try again.').waitFor();
  await shot(page, 'login-429');
  await page.setViewportSize({ width: 1024, height: 640 });
  await rest(page);
  await shot(page, 'login-narrow');
});

scene('signup', async ({ alice, open, shot }) => {
  const { url } = await api(alice.page, 'POST', '/api/invites', { role: 'member', max_uses: 1, expires_hours: 1 });
  const page = await open(url);
  await page.getByRole('button', { name: 'Create account' }).waitFor();
  await rest(page);
  await shot(page, 'signup');
  await page.goto(`${ORIGIN}/invite#not-a-code`);
  await page.getByText('This invite link does not work.', { exact: false }).waitFor();
  await rest(page);
  await shot(page, 'signup-bad-link');
});

// The welcome steps of a new account whose fake mic plays speech: step 3 runs the mic check so the bars light.
scene('welcome', async ({ alice, shot }) => {
  const { url } = await api(alice.page, 'POST', '/api/invites', { role: 'member', max_uses: 1, expires_hours: 1 });
  const { page } = await shotBrowser('welcome', [`--use-file-for-fake-audio-capture=${speech}`], { viewport: VIEWPORT });
  await page.addInitScript(() => Object.defineProperty(Notification, 'permission', { get: () => 'default' })); // headless says 'denied'
  await page.goto(url);
  await page.getByLabel('Username').fill('wren');
  await page.getByLabel('Display name').fill('Wren Okafor');
  await page.getByLabel('Password', { exact: true }).fill('test-password-1');
  await page.getByRole('button', { name: 'Create account' }).click();
  await page.getByRole('heading', { name: 'What should friends call you?' }).waitFor();
  await rest(page);
  await shot(page, 'welcome-1');
  await page.getByRole('button', { name: 'Next' }).click();
  await page.getByRole('radio', { name: 'Sky' }).check();
  await rest(page);
  await shot(page, 'welcome-2');
  // Mid slide (animations at a tenth of the speed), then the mic check while it listens.
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Animation.enable');
  await cdp.send('Animation.setPlaybackRate', { playbackRate: 0.1 });
  await page.getByRole('button', { name: 'Next' }).click();
  await sleep(1400);
  await shot(page, 'welcome-sliding');
  await cdp.send('Animation.setPlaybackRate', { playbackRate: 1 });
  await page.getByRole('button', { name: 'Say something' }).click();
  await page.waitForFunction(() => Number(document.querySelector('[role=meter]')?.getAttribute('aria-valuenow')) > -40);
  await rest(page);
  await shot(page, 'welcome-3');
  await page.getByText(/^(Sounds good|We heard very little)/).waitFor({ timeout: 10000 });
  await page.getByRole('button', { name: 'Next' }).click();
  await rest(page);
  await shot(page, 'welcome-4');
  await page.setViewportSize({ width: 1024, height: 640 });
  await page.getByRole('button', { name: 'Back' }).click();
  await rest(page);
  await shot(page, 'welcome-narrow');
  await page.context().browser().close();
});

// One room, nobody in voice, no messages: what a new owner sees first.
scene('shell-empty', async ({ alice }) => {
  await home(alice.page);
  await rest(alice.page);
  return alice.page;
});

// Five people in voice in music (two speaking, one muted, one deafened, one with a long name), unread and mention pills
// on the other rooms, and a long room name. Alice is in the call and reads general.
let house;
let extra = []; // carol, dave and Bartholomew, in the music call with alice and bob
function fullHouse({ alice, bob, api, seed }) {
  house ??= (async () => {
    await seed();
    const rooms = await api(alice.page, 'GET', '/api/rooms');
    const id = (name) => rooms.find((r) => r.name === name).id;
    for (const [name, display] of [['carol', 'carol'], ['dave', 'dave'], ['bart', 'Bartholomew Featherstonehaugh']]) {
      const { url } = await api(alice.page, 'POST', '/api/invites', { role: 'member', max_uses: 1, expires_hours: 1 });
      const b = await shotBrowser(name, [], { viewport: VIEWPORT });
      await signup(b.page, url, name, display);
      extra.push(b);
    }
    await home(alice.page);
    for (const p of [alice.page, bob.page, ...extra.map((b) => b.page)]) {
      if (p !== alice.page) await home(p);
      await openRoom(p, 'music');
      await joinVoice(p);
    }
    await extra[0].page.getByRole('button', { name: 'Mute', exact: true }).click();
    await extra[1].page.getByRole('button', { name: 'Deafen', exact: true }).click();
    await openRoom(alice.page, 'general');
    for (const body of ['set list for friday is up', 'who has the good speaker cable']) await api(bob.page, 'POST', `/api/rooms/${id('music')}/messages`, { body });
    for (const body of ['saturday works for me', '@alice can you book the room?', 'I will bring snacks'])
      await api(bob.page, 'POST', `/api/rooms/${id(LONG_ROOM)}/messages`, { body });
    for (const n of ['carol', 'dave', 'Bartholomew']) await inVoice(alice.page, n).waitFor();
    await alice.page.locator('li.speaking[data-speaking]').first().waitFor({ timeout: 10000 }).catch(() => console.warn('shell: nobody seen speaking'));
  })();
  return house;
}
scene('shell', async (ctx) => {
  await fullHouse(ctx);
  const page = ctx.alice.page;
  await rest(page);
  await ctx.shot(page, 'shell');
  // Folded into the avatar stack (automatic above five people, or with the chevron).
  await page.getByRole('button', { name: 'Hide people in voice in music' }).click();
  await rest(page);
  await ctx.shot(page, 'shell-folded');
  await page.getByRole('button', { name: 'Show people in voice in music' }).click();
  // The minimum supported window.
  await page.setViewportSize({ width: 1024, height: 640 });
  await rest(page);
  await ctx.shot(page, 'shell-narrow', { fullPage: false });
  await page.setViewportSize(VIEWPORT);
});
scene('shell-collapsed', async (ctx) => {
  await fullHouse(ctx);
  const page = ctx.alice.page;
  await page.getByRole('button', { name: 'Hide sidebar' }).click();
  await rest(page);
  await ctx.shot(page, 'shell-collapsed');
  await page.getByRole('button', { name: 'Show sidebar' }).click();
});

// Motion poses: each animation is frozen half way (Web Animations API) and shot, then let go. A message arriving, a room
// switch with the sidebar glide, a reaction popping in, the account menu opening, and a person leaving voice.
scene('motion', async (ctx) => {
  await fullHouse(ctx);
  const page = ctx.alice.page;
  const rooms = await ctx.api(page, 'GET', '/api/rooms');
  const id = (name) => rooms.find((r) => r.name === name).id;
  await rest(page);
  const freeze = () => page.evaluate(() => {
    window.__half = true;
    const animate = Element.prototype.animate;
    Element.prototype.animate = function (k, o) {
      const a = animate.call(this, k, o);
      const d = Number(a.effect?.getTiming().duration);
      if (window.__half && d > 0) { a.pause(); a.currentTime = d / 2; }
      return a;
    };
  });
  const thaw = () => page.evaluate(() => { window.__half = false; for (const a of document.getAnimations()) a.play(); });
  const pose = async (name, act) => {
    await freeze();
    await act();
    await sleep(150);
    await ctx.shot(page, name);
    await thaw();
    await sleep(400);
  };
  let msg;
  await pose('motion-arrive', async () => {
    msg = await ctx.api(ctx.bob.page, 'POST', `/api/rooms/${id('general')}/messages`, { body: 'the new message, half way in', reply_to: null, attachments: [] });
    await page.locator('article').filter({ hasText: 'the new message, half way in' }).waitFor();
  });
  await pose('motion-react', async () => {
    await ctx.api(ctx.bob.page, 'PUT', `/api/messages/${msg.id}/reaction`, { emoji: '👍', on: true });
    await page.getByRole('button', { name: /^React 👍/ }).first().waitFor({ timeout: 3000 }).catch(() => console.warn('motion: no reaction seen'));
  });
  await pose('motion-room-switch', async () => {
    await page.getByRole('navigation', { name: 'Rooms' }).getByRole('link', { name: /^music/ }).click();
    await page.getByRole('heading', { level: 1, name: 'music' }).waitFor();
  });
  await pose('motion-menu', async () => {
    await page.getByRole('button', { name: /^Account/ }).click();
    await page.getByRole('menu', { name: 'Account' }).waitFor();
  });
  await page.keyboard.press('Escape');
  await sleep(400);
  // The sidebar sliding out (the main pane follows its edge) and back in, and the switcher popping open.
  await pose('motion-sidebar-hide', () => page.getByRole('button', { name: 'Hide sidebar' }).click());
  await pose('motion-sidebar-show', () => page.getByRole('button', { name: 'Show sidebar' }).click());
  await pose('motion-switcher', async () => {
    await page.keyboard.press('Control+k');
    await page.getByRole('combobox', { name: 'Switch to' }).waitFor();
  });
  await page.keyboard.press('Escape');
  await sleep(400);
  // The hover highlight crossing from one message to the next: a CSS transition, so frozen through getAnimations().
  await openRoom(page, 'general');
  await sleep(400);
  const rows = page.locator('article');
  await rows.nth(-3).hover();
  await sleep(400);
  await rows.nth(-2).hover();
  await page.evaluate(() => { for (const a of document.getAnimations()) { a.pause(); a.currentTime = 80; } });
  await ctx.shot(page, 'motion-hover');
  await page.evaluate(() => { for (const a of document.getAnimations()) a.play(); });
  await page.mouse.move(1, 1);
  await sleep(400);
  // The sidebar slide: rAF gaps and the layouts (CDP LayoutCount) over a hide and a show. Only transforms move, so the
  // layout count stays a handful per toggle, not one per frame.
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Performance.enable');
  const layouts = async () => (await cdp.send('Performance.getMetrics')).metrics.find((m) => m.name === 'LayoutCount').value;
  await page.evaluate(() => {
    window.__frames = [];
    let last = performance.now();
    const tick = (t) => { window.__frames.push(t - last); last = t; if (window.__frames.length < 120) requestAnimationFrame(tick); };
    requestAnimationFrame(tick);
  });
  const i0 = await layouts();
  await sleep(1000);
  const idle = (await layouts()) - i0;
  const l0 = await layouts();
  await page.getByRole('button', { name: 'Hide sidebar' }).click();
  await sleep(400);
  await page.getByRole('button', { name: 'Show sidebar' }).click();
  await sleep(400);
  const l1 = await layouts();
  const sf = (await page.evaluate(() => window.__frames)).slice(1).sort((a, b) => a - b);
  console.log(`sidebar slide frames: ${sf.length}, p50 ${sf[sf.length >> 1].toFixed(1)} ms, max ${sf.at(-1).toFixed(1)} ms, layouts over a hide and a show: ${l1 - l0} (idle for the same time: ${idle})`);
  await pose('motion-leave', async () => {
    await extra[2].page.getByRole('button', { name: 'Leave' }).click();
    await sleep(300);
  });
  // Frame timing in the busiest case: five in the call, a room switch, two arrivals and a reaction, unfrozen. rAF gaps over
  // 1.5 s, printed (headless Chromium paces frames itself, so read it as a rough check, not a measure of a real screen).
  await openRoom(page, 'general');
  await sleep(500);
  await page.evaluate(() => {
    window.__frames = [];
    let last = performance.now();
    const tick = (t) => { window.__frames.push(t - last); last = t; if (window.__frames.length < 600) requestAnimationFrame(tick); };
    requestAnimationFrame(tick);
  });
  await page.getByRole('navigation', { name: 'Rooms' }).getByRole('link', { name: /^music/ }).click();
  for (const body of ['one more', 'and another']) await ctx.api(ctx.bob.page, 'POST', `/api/rooms/${id('music')}/messages`, { body, reply_to: null, attachments: [] });
  const last = await ctx.api(ctx.bob.page, 'POST', `/api/rooms/${id('music')}/messages`, { body: 'react to this', reply_to: null, attachments: [] });
  await ctx.api(ctx.bob.page, 'PUT', `/api/messages/${last.id}/reaction`, { emoji: '👍', on: true });
  await sleep(1500);
  const f = (await page.evaluate(() => window.__frames)).slice(1).sort((a, b) => a - b);
  const at = (q) => f[Math.min(f.length - 1, Math.floor(q * f.length))].toFixed(1);
  console.log(`motion frames: ${f.length} in 1.5 s, p50 ${at(0.5)} ms, p95 ${at(0.95)} ms, max ${f.at(-1).toFixed(1)} ms, over 25 ms: ${f.filter((x) => x > 25).length}`);
  await openRoom(page, 'general');
});

// The call bar: alice reads general while in the music call with four others (two muted or deafened, one speaking).
const bar = (page) => page.getByRole('region', { name: 'Call' });
scene('call-bar', async (ctx) => {
  await fullHouse(ctx);
  const page = ctx.alice.page;
  await bar(page).locator('[data-speaking]').first().waitFor({ timeout: 10000 }).catch(() => console.warn('call-bar: nobody seen speaking'));
  await rest(page);
  await ctx.shot(page, 'call-bar');
  await page.getByRole('button', { name: 'Mute', exact: true }).click();
  await page.getByRole('button', { name: 'Deafen', exact: true }).click();
  await rest(page);
  await ctx.shot(page, 'call-muted-deafened');
  // Undeafen first: Unmute while deafened would undeafen too.
  await page.getByRole('button', { name: 'Undeafen' }).click();
  await page.getByRole('button', { name: 'Unmute' }).click();
  // The narrowest main pane: 1024 px wide with the sidebar open.
  await page.setViewportSize({ width: 1024, height: 640 });
  await rest(page);
  await ctx.shot(page, 'call-narrow');
  await page.setViewportSize(VIEWPORT);
});
// Push to talk on (from Settings), first idle, then with the key held.
scene('call-ptt', async (ctx) => {
  await fullHouse(ctx);
  const page = ctx.alice.page;
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByLabel('Push to talk').check();
  await page.goBack();
  await page.getByText('Push to talk: hold Space').waitFor();
  await rest(page);
  await ctx.shot(page, 'call-ptt-idle');
  await page.keyboard.down('Space');
  await bar(page).getByText('Talking').waitFor();
  await sleep(300);
  await ctx.shot(page, 'call-ptt');
  await page.keyboard.up('Space');
  // The widest row at the narrowest main pane: the room block shrinks, nothing overflows.
  await page.setViewportSize({ width: 1024, height: 640 });
  await rest(page);
  await ctx.shot(page, 'call-ptt-narrow');
  const over = await bar(page).evaluate((e) => e.scrollWidth > e.clientWidth || e.getBoundingClientRect().right > innerWidth);
  if (over) throw new Error('call-ptt-narrow: the bar overflows');
  await page.setViewportSize(VIEWPORT);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByLabel('Push to talk').uncheck();
  await page.goBack();
});
// Bob is muted by the owner: Mute is disabled and the notice is in the status line.
scene('call-force-muted', async (ctx) => {
  await fullHouse(ctx);
  const me = await api(ctx.bob.page, 'GET', '/api/me');
  await api(ctx.alice.page, 'POST', `/api/users/${me.user.user_id}/force-mute`, { muted: true });
  await ctx.bob.page.getByText('A moderator muted you.').waitFor();
  await rest(ctx.bob.page);
  await ctx.shot(ctx.bob.page, 'call-force-muted');
  await api(ctx.alice.page, 'POST', `/api/users/${me.user.user_id}/force-mute`, { muted: false });
});
// A weak connection: alice's stats report 420 ms round trip (getStats is wrapped through the window.__pcs hook).
scene('call-weak', async (ctx) => {
  await fullHouse(ctx);
  const page = ctx.alice.page;
  await page.evaluate(() => {
    const pc = window.__pcs.at(-1);
    const get = pc.getStats.bind(pc);
    pc.getStats = async () => new Map([...(await get()).entries()].map(([k, v]) => [k, v.type === 'candidate-pair' ? { ...v, currentRoundTripTime: 0.42 } : v]));
  });
  await bar(page).getByText('Weak connection: 420 ms delay').waitFor({ timeout: 10000 });
  await rest(page);
  await ctx.shot(page, 'call-weak');
});
// The mic ended mid-call (browser mode: the sent track is the mic itself), then a refused retry.
scene('call-mic-lost', async (ctx) => {
  await fullHouse(ctx);
  const page = ctx.alice.page;
  await page.evaluate(() => {
    const t = window.__pcs.at(-1).getSenders().find((x) => x.track?.kind === 'audio').track;
    t.stop();
    t.dispatchEvent(new Event('ended'));
  });
  await bar(page).getByRole('button', { name: 'Retry microphone' }).waitFor();
  await rest(page);
  await ctx.shot(page, 'call-mic-lost');
  await bar(page).getByRole('button', { name: 'Retry microphone' }).click();
  await bar(page).getByText('Noise suppression: browser', { exact: true }).waitFor();
});
// Your recent calls in Settings > Account, from summaries posted as the client does at leave.
scene('recent-calls', async (ctx) => {
  const page = ctx.alice.page;
  await home(page);
  const base = { fallback_reason: '', loss_pct: 0.4, jitter_ms: 9, concealed_pct: 0.3, rtt_ms: 38, browser_ns_loading: false };
  for (const c of [
    { ...base, duration_s: 2710, mode: 'deepfilter', browser_ns_loading: true },
    { ...base, duration_s: 640, mode: 'browser', fallback_reason: 'denoiser too slow for real time', loss_pct: 3.2, jitter_ms: 41 },
    { ...base, duration_s: 45, mode: 'deepfilter', concealed_pct: null },
  ]) await ctx.api(page, 'POST', '/api/me/calls', c);
  await settingsPage(page, 'Account');
  const list = page.getByRole('list', { name: 'Your recent calls' });
  await list.waitFor();
  await list.scrollIntoViewIfNeeded();
  await rest(page);
  await ctx.shot(page, 'recent-calls', { fullPage: false });
});
// Person cards. A member (bob) opens alice from the call bar and turns her up past 100 %; a moderator (dave) opens carol
// from the sidebar and sees the voice actions, then the Disconnect confirm. Dave on alice (the owner) gets no actions.
scene('person-card', async (ctx) => {
  await fullHouse(ctx);
  const page = ctx.bob.page;
  await bar(page).getByRole('button', { name: 'alice' }).click();
  const card = page.getByRole('dialog', { name: 'alice' });
  await card.getByRole('slider', { name: 'Volume for alice' }).fill('140');
  await card.getByText('Can distort').waitFor();
  await page.mouse.move(1439, 899);
  await sleep(300);
  await ctx.shot(page, 'person-card');
  await card.getByRole('button', { name: 'Reset' }).click();
  await page.keyboard.press('Escape');
});
// Connection quality per person (#56): the graded icons on the voice rows in the sidebar, then alice's card with the figures.
scene('voice-quality', async (ctx) => {
  await fullHouse(ctx);
  const page = ctx.alice.page;
  for (const n of ['bob', 'carol', 'dave']) await inVoice(page, n).getByRole('img', { name: /^Connection to .*: (good|fair|poor)$/ }).waitFor({ timeout: 15000 });
  await rest(page);
  await ctx.shot(page, 'voice-quality');
  await inVoice(page, 'bob').getByRole('button').click();
  await page.getByRole('dialog', { name: 'bob' }).getByText(/^Connection (good|fair|poor)\./).waitFor();
  await rest(page);
  await ctx.shot(page, 'voice-quality-card');
  await page.keyboard.press('Escape');
});
scene('person-card-mod', async (ctx) => {
  await fullHouse(ctx);
  const users = await api(ctx.alice.page, 'GET', '/api/users');
  const dave = users.find((u) => u.username === 'dave');
  await api(ctx.alice.page, 'PATCH', `/api/users/${dave.user_id}/role`, { role: 'moderator' });
  const page = extra[1].page; // dave's tab learns the new role from user_updated
  await inVoice(page, 'carol').getByRole('button').click();
  const card = page.getByRole('dialog', { name: 'carol' });
  await card.getByRole('button', { name: 'Remove from voice' }).waitFor();
  await page.mouse.move(1439, 899);
  await sleep(300);
  await ctx.shot(page, 'person-card-mod');
  await card.getByRole('button', { name: 'Disconnect' }).click();
  await page.getByRole('dialog', { name: 'Disconnect carol?' }).waitFor();
  await sleep(300);
  await ctx.shot(page, 'person-card-confirm', { fullPage: false });
  await page.getByRole('button', { name: 'Cancel' }).click();
  await page.keyboard.press('Escape');
  await card.waitFor({ state: 'hidden' });
  await inVoice(page, 'alice').getByRole('button').click();
  const owner = page.getByRole('dialog', { name: 'alice' });
  await owner.getByText('Owner').waitFor();
  if (await owner.getByRole('button', { name: 'Disconnect' }).count()) throw new Error('person-card-mod: a moderator sees actions on the owner');
  await page.keyboard.press('Escape');
});

// A restricted room: alice (owner) sees it with its label; bob (member) opening its address gets the plain missing state.
// The Ctrl+K switcher on the full house: empty (unread rooms first, then people in voice, then actions), "gen" (rooms and
// actions mixed), scoped to actions with "> ", no match, and the shortcuts list opened from it.
async function switcher(ctx, query) {
  await fullHouse(ctx);
  const page = ctx.alice.page;
  await rest(page);
  await page.keyboard.press('Control+k');
  const box = page.getByRole('combobox', { name: 'Switch to' });
  await box.fill(query);
  await sleep(700); // past the results count delay
  return page;
}
const closeSwitcher = (page) => page.keyboard.press('Escape');
for (const [name, query] of [['switcher-empty', ''], ['switcher-query', 'gen'], ['switcher-actions', '> '], ['switcher-none', 'zzq']])
  scene(name, async (ctx) => {
    const page = await switcher(ctx, query);
    await ctx.shot(page, name);
    await closeSwitcher(page);
  });
// The switcher's dialog before its chunk has loaded (held back, then let through), and after a failed load.
for (const [name, fail] of [['switcher-loading', false], ['switcher-failed', true]])
  scene(name, async (ctx) => {
    await fullHouse(ctx);
    const page = ctx.alice.page;
    const chunk = '**/assets/switcher-chunk-*.js';
    let release;
    const held = new Promise((r) => (release = r));
    await page.route(chunk, async (r) => (fail ? r.abort() : (await held, r.continue().catch(() => {})))); // the unroute below can win the race
    await page.reload();
    await rest(page);
    await page.keyboard.press('Control+k');
    await page.keyboard.type('mus');
    await page.getByText(fail ? 'Could not load the switcher.' : 'Loading...').waitFor();
    await sleep(200);
    await ctx.shot(page, name);
    release();
    await page.unroute(chunk);
    await closeSwitcher(page);
  });
scene('shortcuts', async (ctx) => {
  const page = await switcher(ctx, '> keyboard');
  await page.keyboard.press('Enter');
  await page.getByRole('dialog', { name: 'Keyboard shortcuts' }).waitFor();
  await page.mouse.move(1439, 899);
  await sleep(300);
  await ctx.shot(page, 'shortcuts');
  await page.keyboard.press('Escape');
});
scene('hidden-room', async ({ alice, bob, api, seed, shot }) => {
  await seed();
  const staff = await api(alice.page, 'POST', '/api/rooms', { name: 'staff' });
  await api(alice.page, 'PATCH', `/api/rooms/${staff.id}`, { restricted: true });
  await home(alice.page);
  await openRoom(alice.page, 'staff');
  await alice.page.getByText('Restricted').waitFor();
  await rest(alice.page);
  await shot(alice.page, 'room-restricted');
  await bob.page.goto(`${ORIGIN}/r/${staff.id}`);
  await bob.page.getByText('This room is not here.').waitFor();
  await rest(bob.page);
  await shot(bob.page, 'hidden-room');
});

scene('not-found', async ({ alice }) => {
  await alice.page.goto(`${ORIGIN}/no/such/page`);
  await alice.page.getByText('There is no page at this address.').waitFor();
  await rest(alice.page);
  return alice.page;
});

// The first Tab stop from the top of the page is the skip link, shown over the sidebar; Enter moves focus to the main pane.
// A room open puts focus in the composer, so the scene moves the start of Tab to the body first.
// 3.0 motion, ideas 4 and 15: the amber face on the empty states (the pointer to its left, so it looks that way) and the
// drawn doorway for a bad link (the pointer to the right, so the sign swings).
scene('empty-faces', async ({ alice, api, open }) => {
  const page = alice.page;
  const look = async (x, y) => { await page.mouse.move(x, y, { steps: 4 }); await sleep(900); };
  const save = async (p, name) => { await p.screenshot({ path: `${out}${name}.png` }); console.log(`${out}${name}.png`); };
  await page.goto(`${ORIGIN}/no/such/page`);
  await page.getByText('There is no page at this address.').waitFor();
  await sleep(500);
  await look(1300, 300);
  await save(page, 'gone-page');
  await page.goto(`${ORIGIN}/r/99999`);
  await page.getByText('This room is not here.').waitFor();
  await sleep(500);
  await look(500, 300);
  await save(page, 'gone-room');
  await api(page, 'POST', '/api/rooms', { name: 'empty' });
  await page.goto(`${ORIGIN}/`);
  await signedIn(page);
  await openRoom(page, 'empty');
  await page.getByText('No messages yet.').waitFor();
  await look(900, 200);
  await save(page, 'empty-room');
  await page.getByRole('button', { name: 'Search', exact: true }).click();
  await page.getByLabel('Search messages').fill('zebra crossing');
  await page.getByText('No messages found.').waitFor({ timeout: 10000 });
  await look(300, 700);
  await save(page, 'empty-search');
  await page.keyboard.press('Escape');
  const inv = await open(`${ORIGIN}/invite#not-a-real-code`);
  await inv.getByText('You cannot sign up with this link').waitFor();
  await inv.mouse.move(1200, 150, { steps: 4 });
  await sleep(900);
  await save(inv, 'empty-invite');
});

scene('skip-link', async ({ alice, shot }) => {
  await home(alice.page);
  await alice.page.mouse.move(1439, 899);
  await alice.page.evaluate(() => { const b = document.body; b.tabIndex = -1; b.focus(); b.removeAttribute('tabindex'); }); // start at the top
  await alice.page.keyboard.press('Tab');
  const link = alice.page.getByRole('link', { name: 'Skip to main content' });
  if (!(await link.evaluate((el) => el === document.activeElement))) throw new Error('skip-link: not the first Tab stop');
  await sleep(300);
  await shot(alice.page, 'skip-link', { fullPage: false });
  await alice.page.keyboard.press('Enter');
  if (!(await alice.page.evaluate(() => document.activeElement?.id === 'main'))) throw new Error('skip-link: focus did not move to main');
});

async function openPlans(ctx, opts, page = ctx.alice.page) {
  await ctx.seed();
  const { shift } = await plans(ctx);
  await backdate(page, shift, opts);
  await page.goto(`${ORIGIN}/`);
  await signedIn(page);
  await openRoom(page, 'plans');
  await page.locator('article').first().waitFor();
  return page;
}
scene('timeline', async (ctx) => {
  const page = await openPlans(ctx);
  await page.mouse.move(1439, 899);
  await sleep(400);
  await ctx.shot(page, 'timeline');
  // The New row is in the last screenful, so the room opens at the bottom: no "Jump to latest".
  if (await page.getByRole('button', { name: 'Jump to latest' }).count()) throw new Error('timeline: "Jump to latest" shows at the bottom');
  // Read: the New row fades, then folds away with no gap left, and the view stays at the bottom.
  await page.waitForFunction(() => document.querySelector('[data-timeline] > .new')?.getBoundingClientRect().height === 0, null, { timeout: 10_000 });
  await sleep(400);
  const gap = await page.locator('[data-timeline]').evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight);
  if (gap >= 8) throw new Error(`timeline-read: ${gap} px from the bottom after the New row folded`);
  await ctx.shot(page, 'timeline-read');
  // The toolbar on hover over a grouped message, and on keyboard focus (Tab into the row) with its More menu open.
  await page.locator('article', { hasText: 'after dinner works better' }).hover();
  await sleep(200);
  await ctx.shot(page, 'timeline-hover');
  const own = page.locator('article', { hasText: 'I fixed my mic' });
  await own.getByRole('button', { name: 'More', exact: true }).focus();
  await page.mouse.move(1439, 899);
  await page.keyboard.press('Enter');
  await page.getByRole('menuitem', { name: 'Edit', exact: true }).waitFor();
  await sleep(300);
  await ctx.shot(page, 'timeline-menu');
  await page.keyboard.press('Escape');
  // Down from the toolbar: the next row takes focus (its ring and its toolbar show).
  await page.keyboard.press('ArrowDown');
  await sleep(300);
  await ctx.shot(page, 'timeline-row-focus');
  // A copy with no clipboard at all: the plain note at the bottom left.
  await page.evaluate(() => {
    Object.defineProperty(navigator, 'clipboard', { value: undefined });
    document.execCommand = () => false;
  });
  await own.getByRole('button', { name: 'More', exact: true }).click();
  await page.getByRole('menuitem', { name: 'Copy text', exact: true }).click();
  await page.getByText('Could not copy.', { exact: false }).waitFor();
  await page.mouse.move(1439, 899);
  await sleep(300);
  await ctx.shot(page, 'timeline-copy-failed');
  // The long message expanded, scrolled into view.
  const long = page.locator('article', { hasText: 'packing list' });
  await long.evaluate((el) => (el.parentElement.scrollTop = el.offsetTop - 8)); // the list only, not the page
  await page.mouse.move(1439, 899);
  await sleep(300);
  await ctx.shot(page, 'timeline-collapsed');
  await long.getByRole('button', { name: 'Show more' }).click();
  await page.mouse.move(1439, 899);
  await sleep(300);
  await ctx.shot(page, 'timeline-expanded');
  // A reply quote jumps to the original and flashes it: the frame just after the click.
  await page.getByRole('button', { name: /^Reply to alice/ }).click();
  await page.mouse.move(1439, 899);
  await sleep(120);
  await ctx.shot(page, 'timeline-jump');
  await page.unrouteAll({ behavior: 'wait' }); // let a page in flight finish first
});
// A name in a message opens the person card next to it, with the bio.
scene('person-card-message', async (ctx) => {
  const page = await openPlans(ctx);
  await ctx.api(ctx.bob.page, 'PATCH', '/api/me', { bio: 'Plays bass on Sundays. Ask me about the setlist.' });
  await page.getByRole('main').getByRole('button', { name: /^Open profile of bob/i }).last().click();
  await page.getByRole('dialog').getByText('Plays bass on Sundays', { exact: false }).waitFor();
  await page.mouse.move(1439, 899);
  await sleep(300);
  await ctx.shot(page, 'person-card-message');
  await page.keyboard.press('Escape');
  await ctx.api(ctx.bob.page, 'PATCH', '/api/me', { bio: '' });
});
// Small pages: the room opens at the bottom with "N new messages. Show the first", and scrolling up shows the older
// page loading (held back until the picture is taken).
scene('timeline-older', async (ctx) => {
  // bob has never opened plans, so all of alice's messages there are unread for him.
  let release;
  const holdOlder = new Promise((r) => (release = r));
  const page = await openPlans(ctx, { limit: 6, holdOlder }, ctx.bob.page);
  await page.getByRole('button', { name: /new messages\. Show the first/ }).waitFor();
  await page.mouse.move(1439, 899);
  await sleep(300);
  await ctx.shot(page, 'timeline-unread-pill');
  await page.getByRole('button', { name: 'Load older messages' }).click(); // six short messages do not fill the pane
  await page.locator('[aria-busy="true"]', { hasText: 'Load older messages' }).waitFor();
  await sleep(200);
  await ctx.shot(page, 'timeline-older');
  release();
  await page.unrouteAll({ behavior: 'wait' }); // let a page in flight finish first
});
scene('timeline-empty', async ({ alice, api }) => {
  await api(alice.page, 'POST', '/api/rooms', { name: 'quiet' });
  await alice.page.goto(`${ORIGIN}/`);
  await signedIn(alice.page);
  await openRoom(alice.page, 'quiet');
  await alice.page.getByText('No messages yet.').waitFor();
  await alice.page.mouse.move(1439, 899);
  await sleep(300);
  return alice.page;
});

// The composer in general, above the call bar (alice is in the music call): empty, a multi-line draft, the @ list with
// three people, the reply bar, Up editing the last message, two people typing, the formatting help, a failed send and
// the counter past the limit.
scene('composer', async (ctx) => {
  await fullHouse(ctx);
  const page = ctx.alice.page;
  const box = page.getByRole('textbox', { name: 'Message', exact: true });
  const still = async () => { await page.mouse.move(1439, 899); await sleep(300); };
  await openRoom(page, 'general');
  await rest(page);
  await ctx.shot(page, 'composer-empty');
  await box.fill('## three things for friday\nbring the **good** cable, *please*\nsomeone check the `deepfilter` mode\n> last time it crackled\n- and ~~chips~~ snacks');
  await still();
  await ctx.shot(page, 'composer-multiline');
  await box.fill('');
  await box.pressSequentially('can someone check @a');
  await page.getByRole('option').nth(2).waitFor();
  await still();
  await ctx.shot(page, 'composer-mention');
  await box.press('Escape');
  await box.fill('sure, I can bring it');
  const theirs = page.locator('article', { hasText: 'sounds fine to me' }).last();
  await theirs.hover();
  await theirs.getByRole('button', { name: 'Reply', exact: true }).click();
  await still();
  await ctx.shot(page, 'composer-reply');
  await box.press('Escape');
  await box.fill('');
  await box.press('ArrowUp');
  await page.getByLabel('Edit message').waitFor();
  await still();
  await ctx.shot(page, 'composer-edit-last');
  await page.getByLabel('Edit message').press('Escape');
  for (const p of [ctx.bob.page, extra[0].page]) {
    await openRoom(p, 'general');
    await p.getByRole('textbox', { name: 'Message', exact: true }).pressSequentially('on my way');
  }
  await page.getByText('bob and carol are typing').waitFor({ timeout: 10000 });
  await rest(page);
  await ctx.shot(page, 'composer-typing');
  for (const p of [ctx.bob.page, extra[0].page]) await p.getByRole('textbox', { name: 'Message', exact: true }).fill('');
  await page.getByRole('button', { name: 'Formatting help' }).click();
  await still();
  await ctx.shot(page, 'composer-help');
  await page.keyboard.press('Escape');
  await page.route('**/api/rooms/*/messages', (r) => r.request().method() === 'POST' ? r.fulfill({ status: 429, json: { code: 'rate_limited', message: 'slow down' } }) : r.fallback());
  await box.fill('see you at nine');
  await box.press('Enter');
  await page.getByRole('alert').filter({ hasText: 'Too many tries' }).waitFor();
  await still();
  await ctx.shot(page, 'composer-error');
  await page.unrouteAll({ behavior: 'wait' });
  await box.fill('a long story. '.repeat(287)); // 4018 characters, 4017 after the trim
  await still();
  await ctx.shot(page, 'composer-limit');
  await box.fill('');
});
// The header's pins list with three pins in plans, then a room with none.
scene('pins', async (ctx) => {
  await ctx.seed();
  const { room } = await plans(ctx);
  // Pinned before the room opens: a pin pushes the message with its real time, which would undo the harness's backdating.
  const msgs = (await ctx.api(ctx.alice.page, 'GET', `/api/rooms/${room.id}/messages?limit=50`)).messages;
  for (const body of ['anyone up for a game tonight?', 'I can do 9']) {
    const m = msgs.find((x) => x.body === body);
    if (!m.pinned) await ctx.api(ctx.alice.page, 'PUT', `/api/messages/${m.id}/pin`, { on: true });
  }
  const page = await openPlans(ctx);
  await page.getByRole('button', { name: 'Pins', exact: true }).click();
  await page.getByRole('dialog', { name: 'Pinned messages' }).getByText('of 50 pins').waitFor();
  await page.mouse.move(1439, 899);
  await sleep(300);
  await ctx.shot(page, 'pins');
  await page.keyboard.press('Escape');
  await page.unrouteAll({ behavior: 'wait' });
  const rooms = await ctx.api(page, 'GET', '/api/rooms');
  if (!rooms.some((r) => r.name === 'nopins')) await ctx.api(page, 'POST', '/api/rooms', { name: 'nopins' });
  await openRoom(page, 'nopins');
  await page.getByRole('button', { name: 'Pins', exact: true }).click();
  await page.getByText('Nothing is pinned yet.').waitFor();
  await page.mouse.move(1439, 899);
  await sleep(300);
  await ctx.shot(page, 'pins-empty');
  await page.keyboard.press('Escape');
});

async function openPhotos(ctx) {
  await photosRoom(ctx);
  const page = ctx.alice.page;
  await page.goto(`${ORIGIN}/`);
  await signedIn(page);
  await openRoom(page, 'photos');
  await page.locator('article', { hasText: 'great, thanks' }).waitFor();
  return page;
}
// The timeline while the images are still on their way (the boxes are kept), then loaded (the view did not move), the
// viewer on the panorama, then the next image with the arrow key.
scene('message-image', async (ctx) => {
  const page = ctx.alice.page;
  let release;
  const gate = new Promise((r) => (release = r));
  await page.route('**/api/uploads/*', async (r) => { await gate; await r.continue(); });
  await openPhotos(ctx);
  await rest(page);
  const top = () => page.locator('article', { hasText: 'great, thanks' }).evaluate((el) => el.getBoundingClientRect().top);
  const before = await top();
  await ctx.shot(page, 'message-image-loading');
  release();
  await page.waitForFunction(() => [...document.querySelectorAll('article button img')].every((i) => i.complete && i.naturalWidth));
  await sleep(300);
  await page.unrouteAll({ behavior: 'wait' });
  console.log(`message-image: the last row moved ${(await top()) - before} px (at the bottom, so it follows the bottom)`);
  await ctx.shot(page, 'message-image');
  await page.getByRole('button', { name: 'Open image summit-panorama-saturday-evening.png' }).click();
  await page.getByRole('dialog').getByText('1 of 2').waitFor();
  await page.mouse.move(1439, 899);
  await sleep(400);
  await ctx.shot(page, 'image-viewer');
  await page.keyboard.press('ArrowRight');
  await page.getByRole('dialog').getByText('2 of 2').waitFor();
  await sleep(300);
  await ctx.shot(page, 'image-viewer-next');
  await page.keyboard.press('Escape');
});
// Files dragged over the room.
scene('drop-overlay', async (ctx) => {
  const page = await openPhotos(ctx);
  const dt = await page.evaluateHandle(() => { const d = new DataTransfer(); d.items.add(new File(['x'], 'a.png', { type: 'image/png' })); return d; });
  await page.getByRole('region', { name: 'Chat' }).dispatchEvent('dragenter', { dataTransfer: dt });
  await page.getByText('Drop to attach').waitFor();
  await rest(page);
  await ctx.shot(page, 'drop-overlay');
  await page.getByRole('region', { name: 'Chat' }).dispatchEvent('dragleave', { dataTransfer: dt });
});
// The upload tray with a fake XMLHttpRequest: a 5 MB file at 40 percent alone, then the mix (one failed with Retry, three
// uploading, one waiting), then the failures (too large, quota, rate limit, network).
async function fakeUploads(page) {
  await page.evaluate(() => {
    const at = { 'clip.mp4': 0.4, 'photo.png': 0.72, 'scan.png': 0.15 };
    const fail = { 'backup.zip': [507, 'quota_full'], 'scan-2.png': [429, 'rate_limited'] };
    window.XMLHttpRequest = class {
      upload = {};
      open(_m, url) { this.name = new URL(url, location.href).searchParams.get('name'); }
      abort() { this.onabort?.(); }
      send() {
        setTimeout(() => {
          if (this.name === 'notes.txt') return this.onerror?.();
          if (fail[this.name]) {
            [this.status, this.responseText] = [fail[this.name][0], JSON.stringify({ code: fail[this.name][1] })];
            return this.onload?.();
          }
          this.upload.onprogress?.({ lengthComputable: true, loaded: (at[this.name] ?? 0.5) * 100, total: 100 });
        }, 30);
      }
    };
  });
}
scene('upload-tray', async (ctx) => {
  const page = await openPhotos(ctx);
  await fakeUploads(page);
  const input = page.getByLabel('Attach a file');
  const f = (name, buffer, mimeType = 'application/octet-stream') => ({ name, mimeType, buffer });
  await input.setInputFiles([f('clip.mp4', Buffer.alloc(5 * 1024 * 1024), 'video/mp4')]);
  await page.getByRole('progressbar').waitFor();
  await sleep(300);
  await rest(page);
  await ctx.shot(page, 'upload-progress');
  await page.getByRole('button', { name: 'Cancel clip.mp4' }).click();
  await input.setInputFiles([f('backup.zip', Buffer.alloc(180 * 1024))]);
  await page.getByRole('alert').filter({ hasText: 'no room for more files' }).waitFor();
  await input.setInputFiles([
    f('clip.mp4', Buffer.alloc(5 * 1024 * 1024), 'video/mp4'),
    f('photo.png', png(64, 48, [214, 140, 72], [40, 52, 84]), 'image/png'),
    f('scan.png', png(48, 64, [92, 110, 96], [230, 230, 220]), 'image/png'),
    f('song-with-a-rather-long-file-name-for-the-tray.flac', Buffer.alloc(2 * 1024 * 1024), 'audio/flac'),
  ]);
  await page.getByText('Waiting', { exact: true }).waitFor();
  await sleep(300);
  await rest(page);
  await ctx.shot(page, 'upload-tray');
  await page.setViewportSize({ width: 1024, height: 900 });
  await sleep(300);
  await ctx.shot(page, 'upload-tray-narrow');
  await page.setViewportSize(VIEWPORT);
  // Another room while they upload: its composer says where the uploads are, and the files are there on the way back.
  await openRoom(page, 'general');
  await page.getByText('Uploading in photos').waitFor();
  await rest(page);
  await ctx.shot(page, 'upload-elsewhere');
  await openRoom(page, 'photos');
  await page.getByText('Waiting', { exact: true }).waitFor();
  for (const name of ['backup.zip', 'clip.mp4', 'photo.png', 'scan.png', 'song-with-a-rather-long-file-name-for-the-tray.flac']) {
    await page.getByRole('button', { name: new RegExp(`^(Cancel|Remove) ${name.replace('.', '\\.')}$`) }).click();
  }
  await input.setInputFiles([
    f('raw-footage.mov', Buffer.alloc(25 * 1024 * 1024 + 1), 'video/quicktime'),
    f('backup.zip', Buffer.alloc(180 * 1024)),
    f('scan-2.png', png(48, 64, [92, 110, 96], [230, 230, 220]), 'image/png'),
    f('notes.txt', Buffer.from('some notes'), 'text/plain'),
  ]);
  await page.getByRole('alert').filter({ hasText: 'connection' }).waitFor();
  await sleep(300);
  await rest(page);
  await ctx.shot(page, 'upload-errors');
  await page.reload(); // the real XMLHttpRequest again
  await signedIn(page);
});

// The search dialog over plans (search hits get the same day shift as the timeline, so they group by day).
// `answer` fakes the server's reply: 'hold' keeps it pending (the loading line), 429 is the rate limit (busy after the
// one retry a second later).
async function openSearch(ctx, text, { answer } = {}) {
  const page = await openPlans(ctx);
  const { shift } = await plans(ctx);
  let release;
  const held = new Promise((r) => (release = r));
  await page.route('**/api/search?*', async (route) => {
    if (answer === 429) return route.fulfill({ status: 429, json: { code: 'rate_limited' } });
    if (answer === 'hold') await held;
    const res = await route.fetch();
    const body = await res.json();
    for (const h of body.hits) h.message.created_at -= (shift.get(h.message.id) ?? 0) * 86_400_000;
    body.hits.sort((x, y) => y.message.created_at - x.message.created_at); // newest first, as the server's ids would be
    await route.fulfill({ response: res, json: body });
  });
  await rest(page);
  await page.keyboard.press('Control+Shift+F');
  const box = page.getByRole('combobox', { name: 'Search messages' });
  await box.waitFor();
  if (text) await box.fill(text);
  await sleep(answer === 429 ? 2000 : 900); // past the debounce and the answer (and the 429's retry)
  return { page, release };
}
const day2 = new Date(Date.now() - 2 * 86_400_000);
const iso = (d) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
for (const [name, text, answer] of [
  ['search-empty', ''],
  ['search-results', 'patch'],
  ['search-filters', `from:bob in:plans after:${iso(day2)} the`],
  ['search-suggest', 'from:b'],
  ['search-none', 'zebra'],
  ['search-unknown', 'from:carl hello'],
  ['search-hint', 'p'],
  ['search-busy', 'patch', 429],
  ['search-dates', `after:${iso(new Date())} before:${iso(day2)} patch`],
  ['search-long', 'patch ' + 'plans for the weekend '.repeat(500)],
  ['search-loading', 'patch', 'hold'],
])
  scene(name, async (ctx) => {
    const { page, release } = await openSearch(ctx, text, { answer });
    await ctx.shot(page, name);
    release();
    await page.keyboard.press('Escape');
    await page.unrouteAll({ behavior: 'wait' });
  });
// A hit focused from the keyboard (Down from the box): its row and the Jump hint show.
scene('search-focus', async (ctx) => {
  const { page } = await openSearch(ctx, 'game');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  await sleep(200);
  await ctx.shot(page, 'search-focus');
  await page.keyboard.press('Escape');
  await page.unrouteAll({ behavior: 'wait' });
});
scene('room', async ({ alice, bob, seed }) => {
  await seed();
  for (const p of [alice.page, bob.page]) {
    await home(p);
    await openRoom(p, 'general'); // `/` opens the last room, which an earlier scene may have changed
    await joinVoice(p);
  }
  await inVoice(alice.page, 'bob').waitFor();
  await sleep(1000);
  return alice.page;
});

// Each Settings page at 1440x900; Voice also whole (a tall window, as the page scrolls inside the pane) and at 1024x640.
async function settingsPage(page, name) {
  const nav = page.getByRole('navigation', { name: 'Settings sections' });
  if (!(await nav.count())) await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await nav.getByRole('link', { name }).click();
  await page.locator('#main').getByRole('heading', { level: 2, name }).waitFor();
}
async function tall(page, ctx, name) {
  const h = await page.locator('main .max-w-160').evaluate((e) => e.scrollHeight + 200);
  await page.setViewportSize({ width: VIEWPORT.width, height: Math.max(VIEWPORT.height, h) });
  await rest(page);
  await ctx.shot(page, name);
  await page.setViewportSize(VIEWPORT);
}
scene('settings', async (ctx) => {
  const page = ctx.alice.page;
  await home(page);
  await settingsPage(page, 'Voice');
  await page.getByLabel('Push to talk').check();
  await page.getByRole('button', { name: 'Mic test (hear yourself)' }).click();
  await page.waitForFunction(() => Number(document.querySelector('[role=meter]')?.getAttribute('aria-valuenow')) > -60);
  await rest(page);
  await ctx.shot(page, 'settings-voice');
  await tall(page, ctx, 'settings-voice-full');
  await page.setViewportSize({ width: 1024, height: 640 });
  await rest(page);
  await ctx.shot(page, 'settings-voice-narrow');
  await page.setViewportSize(VIEWPORT);
  await page.getByRole('button', { name: 'Stop mic test' }).click();
  // The key capture: waiting, then a refused Control.
  const key = page.getByRole('button', { name: /^Key:/ });
  await key.scrollIntoViewIfNeeded();
  await key.click();
  await page.mouse.move(1439, 899);
  await sleep(200);
  await ctx.shot(page, 'settings-ptt-capturing', { fullPage: false });
  await page.keyboard.press('Control');
  await page.getByText('Pick a key that is not Ctrl, Alt, Shift or Meta.').waitFor();
  await ctx.shot(page, 'settings-ptt-refused', { fullPage: false });
  await page.keyboard.press('Escape');
  // The reset confirm for Talk mode; Cancel keeps the setting.
  await page.getByRole('group', { name: 'Talk mode' }).getByRole('button', { name: 'Reset to defaults' }).click();
  await page.getByRole('dialog').waitFor();
  await sleep(300);
  await ctx.shot(page, 'settings-reset-confirm', { fullPage: false });
  await page.getByRole('button', { name: 'Cancel' }).click();
  await page.getByLabel('Push to talk').uncheck();
  // Headless Chromium answers 'denied' without asking: show the not-asked state with the getter overridden on this page.
  await page.evaluate(() => Object.defineProperty(Notification, 'permission', { get: () => 'default', configurable: true }));
  for (const [name, file] of [['Notifications', 'settings-notifications'], ['Appearance', 'settings-appearance']]) {
    await settingsPage(page, name);
    await rest(page);
    await ctx.shot(page, file);
  }
  // Notifications allowed (the browser grants here without a prompt), then a mention from bob for the title count.
  await page.evaluate(() => delete Notification.permission);
  await page.context().grantPermissions(['notifications'], { origin: ORIGIN });
  await settingsPage(page, 'Notifications');
  await page.getByRole('switch', { name: 'Notify me when someone mentions me' }).check();
  await page.getByRole('status').filter({ hasText: 'Allowed' }).waitFor();
  await rest(page);
  await ctx.shot(page, 'settings-notifications-allowed');
  const general = (await ctx.api(page, 'GET', '/api/rooms')).find((r) => r.name === 'general');
  await ctx.api(ctx.bob.page, 'POST', `/api/rooms/${general.id}/messages`, { body: '@alice can you check this' });
  await ctx.api(ctx.bob.page, 'POST', `/api/rooms/${general.id}/messages`, { body: '@alice and this one' });
  await page.waitForFunction(() => document.title === '(2) Vesper');
  console.log(`title-count: document.title is "${await page.evaluate(() => document.title)}"`);
  await page.getByRole('switch', { name: 'Notify me when someone mentions me' }).uncheck();
  await page.context().clearPermissions();
  // Account, whole page, with a second device (a fresh browser signed in as alice) and a wrong current password.
  const second = await ctx.open(`${ORIGIN}/login`);
  await second.getByLabel('Username').fill('alice');
  await second.getByLabel('Password', { exact: true }).fill('test-password-1');
  await second.getByRole('button', { name: 'Sign in', exact: true }).click();
  await signedIn(second);
  await settingsPage(page, 'Account');
  await page.getByRole('list', { name: 'Signed-in devices' }).getByRole('listitem').nth(1).waitFor();
  await page.getByLabel('Current password', { exact: true }).fill('test-password-9');
  await page.getByLabel('New password', { exact: true }).fill('test-password-2');
  await page.getByLabel('Confirm new password', { exact: true }).fill('test-password-2');
  await page.getByRole('button', { name: 'Change password' }).click();
  await page.getByText('Your current password is not right.').waitFor();
  await tall(page, ctx, 'settings-account');
  await page.getByRole('list', { name: 'Signed-in devices' }).getByRole('listitem').filter({ hasNotText: 'This device' }).getByRole('button', { name: 'Sign out' }).click();
  await second.getByText('Your session ended. Sign in again.').waitFor();
});
// Account with a profile picture (a gradient drawn in the page), a bio, then the error for a file that is not a picture.
scene('settings-picture', async (ctx) => {
  const page = ctx.alice.page;
  await home(page);
  await settingsPage(page, 'Account');
  const data = await page.evaluate(() => {
    const c = document.createElement('canvas');
    [c.width, c.height] = [600, 400];
    const g = c.getContext('2d');
    const grad = g.createLinearGradient(0, 0, 600, 400);
    grad.addColorStop(0, 'teal');
    grad.addColorStop(1, 'orange');
    g.fillStyle = grad;
    g.fillRect(0, 0, 600, 400);
    return c.toDataURL('image/png').split(',')[1];
  });
  await page.locator('input[type=file]').setInputFiles({ name: 'me.png', mimeType: 'image/png', buffer: Buffer.from(data, 'base64') });
  await page.getByText('Picture saved.').waitFor();
  await page.getByLabel('Bio').fill('Plays bass on Sundays. Ask me about synths.');
  await rest(page);
  await ctx.shot(page, 'settings-picture', { fullPage: false });
  await page.locator('input[type=file]').setInputFiles({ name: 'x.svg', mimeType: 'image/svg+xml', buffer: Buffer.from('<svg/>') });
  await page.getByRole('alert').filter({ hasText: 'Pick a PNG' }).waitFor();
  await ctx.shot(page, 'settings-picture-error', { fullPage: false });
  await page.getByRole('button', { name: 'Save', exact: true }).click();
  await page.getByText('Saved.').waitFor();
  await home(page);
  await ctx.shot(page, 'shell-picture', { fullPage: false });
});
// The accent: Appearance with Rose chosen, a refused custom colour, then a room with three accents (the Join primary, a
// mention, the selected room and a focus ring on the composer). Back to amber at the end for the other scenes.
scene('accent', async (ctx) => {
  const page = ctx.alice.page;
  await ctx.seed();
  await home(page);
  await settingsPage(page, 'Appearance');
  await page.getByRole('radio', { name: 'Rose' }).check();
  await rest(page);
  await ctx.shot(page, 'settings-accent', { fullPage: false });
  await page.getByLabel('Custom colour', { exact: true }).fill('#3050a0');
  await page.getByText(/^Not allowed/).waitFor();
  await rest(page);
  await ctx.shot(page, 'settings-accent-refused', { fullPage: false });
  for (const key of ['rose', 'sky', 'lime']) {
    await ctx.api(page, 'PATCH', '/api/me', { ui_accent: key });
    await home(page);
    await openRoom(page, 'general');
    await page.getByRole('textbox', { name: 'Message', exact: true }).focus();
    await page.keyboard.press('Shift+Tab');
    await page.keyboard.press('Tab'); // keyboard focus, so the ring shows
    await page.mouse.move(1439, 899);
    await sleep(300);
    await ctx.shot(page, `accent-${key}`, { fullPage: false });
    // The sign in page of the next visit: no account yet, the logo in the cached accent from the first paint.
    const out = await ctx.open(`${ORIGIN}/login`);
    await out.evaluate((k) => localStorage.setItem('vesper.accent', k), key);
    await out.reload();
    await out.getByRole('button', { name: 'Sign in', exact: true }).waitFor();
    await rest(out);
    await ctx.shot(out, `accent-login-${key}`, { fullPage: false });
  }
  await ctx.api(page, 'PATCH', '/api/me', { ui_accent: 'amber' });
});
// The meter at three levels, from the primitives gallery.
scene('settings-meter', async ({ open }) => {
  const page = await open(`${await devServer()}/_gallery?primitives`);
  const m = page.locator('[data-meters]');
  await m.scrollIntoViewIfNeeded();
  await m.screenshot({ path: `${out}settings-meter.png` });
  console.log(`${out}settings-meter.png`);
});
scene('settings-voice-in-call', async (ctx) => {
  const page = ctx.alice.page;
  await home(page);
  await joinVoice(page);
  await settingsPage(page, 'Voice');
  await page.waitForFunction(() => Number(document.querySelector('[role=meter]')?.getAttribute('aria-valuenow')) > -100);
  await page.getByRole('switch', { name: 'Even out voices' }).check();
  await tall(page, ctx, 'settings-voice-in-call');
  await page.getByRole('switch', { name: 'Even out voices' }).uncheck();
  await settingsPage(page, 'Diagnostics');
  await sleep(2500); // the stats refresh
  await rest(page);
  await ctx.shot(page, 'settings-diagnostics');
  await page.getByRole('button', { name: 'Close' }).click();
  await page.getByRole('button', { name: 'Leave' }).click();
});

// Admin. The account menu opens it; the sections are links in its nav.
async function adminPage(page, name) {
  const nav = page.getByRole('navigation', { name: 'Admin sections' });
  if (!(await nav.count())) {
    await page.getByRole('button', { name: /^Account, / }).click();
    await page.getByRole('menuitem', { name: 'Admin' }).click();
  }
  await nav.getByRole('link', { name }).click();
  await page.locator('#main').getByRole('heading', { level: 2, name }).waitFor();
}
async function narrow(page, ctx, name) {
  await page.setViewportSize({ width: 1024, height: 640 });
  await rest(page);
  await ctx.shot(page, name, { fullPage: false });
  await page.setViewportSize(VIEWPORT);
}
// The list with every status: a 5-use moderator invite, one revoked, one used up (bob's), plus whatever earlier scenes made.
scene('admin-invites', async (ctx) => {
  const page = ctx.alice.page;
  await home(page);
  await ctx.api(page, 'POST', '/api/invites', { role: 'moderator', max_uses: 5, expires_hours: 720 });
  const gone = await ctx.api(page, 'POST', '/api/invites', { role: 'member', max_uses: 1, expires_hours: 24 });
  await ctx.api(page, 'DELETE', `/api/invites/${gone.info.id}`);
  await ctx.api(page, 'POST', '/api/invites', { role: 'member', max_uses: 3, expires_hours: 1 });
  await adminPage(page, 'Invites');
  await page.locator('tr[data-invite]').first().waitFor();
  await rest(page);
  await ctx.shot(page, 'admin-invites');
  await narrow(page, ctx, 'admin-invites-narrow');
});
// The link panel right after Create invite. The real link never reaches a picture: the response is swapped for a fake.
scene('admin-invite-created', async (ctx) => {
  const page = ctx.alice.page;
  await home(page);
  await adminPage(page, 'Invites');
  await page.route('**/api/invites', async (route) => {
    if (route.request().method() !== 'POST') return route.continue();
    const res = await route.fetch();
    const json = await res.json();
    await route.fulfill({ response: res, json: { ...json, url: `${ORIGIN}/invite#example-not-a-real-code` } });
  });
  await page.getByLabel('Uses').fill('5');
  await page.getByLabel('Role').selectOption('moderator');
  await page.getByRole('button', { name: 'Create invite' }).click();
  await page.getByText('This link is shown only now.', { exact: false }).waitFor();
  await page.unroute('**/api/invites');
  await rest(page);
  await ctx.shot(page, 'admin-invite-created');
  await narrow(page, ctx, 'admin-invite-created-narrow');
});
// The owner's members table: bob in voice, erin banned, the ban confirm, and erin's card from her name.
scene('admin-members', async (ctx) => {
  const page = ctx.alice.page;
  const b = ctx.bob.page;
  const { url } = await ctx.api(page, 'POST', '/api/invites', { role: 'member', max_uses: 1, expires_hours: 1 });
  const erin = await ctx.open(`${ORIGIN}/login`); // a fresh browser for the third person
  await signup(erin, url, 'erin', 'Erin Example');
  const erinId = (await ctx.api(erin, 'GET', '/api/me')).user.user_id;
  await ctx.api(page, 'POST', `/api/users/${erinId}/ban`);
  const joined = !(await b.getByRole('button', { name: 'Leave' }).count());
  if (joined) { await home(b); await joinVoice(b); }
  await home(page);
  await adminPage(page, 'Members');
  await page.locator('tr[data-user="erin"]').getByText('Banned').waitFor();
  await rest(page);
  await ctx.shot(page, 'admin-members');
  await narrow(page, ctx, 'admin-members-narrow');
  await page.getByRole('button', { name: 'Ban bob' }).click();
  await page.getByRole('dialog', { name: 'Ban bob?' }).waitFor();
  await sleep(300);
  await ctx.shot(page, 'admin-members-ban-confirm', { fullPage: false });
  await page.getByRole('button', { name: 'Cancel' }).click();
  await page.getByRole('button', { name: 'Open profile of Erin Example' }).click();
  await page.getByRole('dialog', { name: 'Erin Example' }).getByText(/Banned/).waitFor();
  await rest(page);
  await sleep(300);
  await ctx.shot(page, 'admin-members-card', { fullPage: false });
  await page.keyboard.press('Escape');
  if (joined) await b.getByRole('button', { name: 'Leave' }).click();
});
// The reset link confirm for bob and the link panel. The real link never reaches a picture: the response is swapped.
scene('admin-reset', async (ctx) => {
  const page = ctx.alice.page;
  await home(page);
  await adminPage(page, 'Members');
  await page.route('**/api/users/*/reset', async (route) => {
    const res = await route.fetch();
    await route.fulfill({ response: res, json: { ...(await res.json()), url: `${ORIGIN}/reset#example-not-a-real-code` } });
  });
  await page.getByRole('button', { name: 'Create reset link for bob' }).click();
  await page.getByRole('dialog', { name: 'Create a reset link for bob?' }).waitFor();
  await page.getByLabel('Your password', { exact: true }).fill('test-password-1');
  await sleep(300);
  await ctx.shot(page, 'admin-reset-confirm', { fullPage: false });
  await page.getByRole('button', { name: 'Create link' }).click();
  await page.getByText('This link is shown only now.', { exact: false }).waitFor();
  await page.unroute('**/api/users/*/reset');
  await rest(page);
  await ctx.shot(page, 'admin-reset-created');
  await narrow(page, ctx, 'admin-reset-created-narrow');
  await page.getByRole('button', { name: 'Done' }).click();
  // The notice on bob's next sign in (sign in and notices faked, so no real reset is used).
  const me = await ctx.api(ctx.bob.page, 'GET', '/api/me');
  const login = await ctx.open(`${ORIGIN}/login`);
  await login.route('**/api/login', (r) => r.fulfill({ json: me }));
  await login.route('**/api/me/reset-notices', (r) => r.fulfill({ json: [{ by: 'alice', at: Date.now() - 3_600_000 }] }));
  await login.getByLabel('Username').fill('bob');
  await login.getByLabel('Password', { exact: true }).fill('test-password-1');
  await login.getByRole('button', { name: 'Sign in', exact: true }).click();
  await login.getByRole('button', { name: 'Continue' }).waitFor();
  await rest(login);
  await ctx.shot(login, 'login-reset-notice');
});
// The reset page with a made-up code, its done state (the answer is faked) and a bad link.
scene('reset', async ({ open, shot }) => {
  const page = await open(`${ORIGIN}/reset#${'ab'.repeat(32)}`);
  await page.getByRole('button', { name: 'Set password' }).waitFor();
  await rest(page);
  await shot(page, 'reset');
  await page.route('**/api/reset', (r) => r.fulfill({ status: 204 }));
  await page.getByLabel('New password', { exact: true }).fill('test-password-4');
  await page.getByRole('button', { name: 'Set password' }).click();
  await page.getByRole('heading', { name: 'Your password is set' }).waitFor();
  await rest(page);
  await shot(page, 'reset-done');
  await page.goto(`${ORIGIN}/reset#not-a-code`);
  await page.getByText('This reset link does not work.', { exact: false }).waitFor();
  await rest(page);
  await shot(page, 'reset-bad-link');
});
// bob as a moderator: no role or ban controls, the note that says why, and no Rooms or Disk use sections.
scene('admin-members-moderator-view', async (ctx) => {
  const bobId = (await ctx.api(ctx.bob.page, 'GET', '/api/me')).user.user_id;
  await ctx.api(ctx.alice.page, 'PATCH', `/api/users/${bobId}/role`, { role: 'moderator' });
  const page = ctx.bob.page;
  await home(page);
  await adminPage(page, 'Members');
  await page.locator('tr[data-user]').first().waitFor();
  await rest(page);
  await ctx.shot(page, 'admin-members-moderator-view');
  await adminPage(page, 'Invites');
  await rest(page);
  await ctx.shot(page, 'admin-invites-moderator-view');
  await ctx.api(ctx.alice.page, 'PATCH', `/api/users/${bobId}/role`, { role: 'member' });
  // A member at /admin: the not-allowed page.
  await page.goto(`${ORIGIN}/admin/invites`);
  await page.getByText('You do not have access to admin pages.').waitFor();
  await rest(page);
  await ctx.shot(page, 'admin-denied');
});

// The owner's room list: the seeded rooms plus one restricted to bob, then the same at 1024 and a name being renamed.
async function roomsPage(ctx) {
  await ctx.seed();
  const page = ctx.alice.page;
  const rooms = await ctx.api(page, 'GET', '/api/rooms');
  let crew = rooms.find((r) => r.name === 'crew');
  if (!crew) {
    crew = await ctx.api(page, 'POST', '/api/rooms', { name: 'crew' });
    const bobId = (await ctx.api(ctx.bob.page, 'GET', '/api/me')).user.user_id;
    await ctx.api(page, 'PATCH', `/api/rooms/${crew.id}`, { restricted: true });
    await ctx.api(page, 'PUT', `/api/rooms/${crew.id}/members`, { user_ids: [bobId] });
  }
  await home(page);
  await adminPage(page, 'Rooms');
  await page.locator('tr[data-room]').first().waitFor();
  return page;
}
scene('admin-rooms', async (ctx) => {
  const page = await roomsPage(ctx);
  await rest(page);
  await ctx.shot(page, 'admin-rooms');
  await narrow(page, ctx, 'admin-rooms-narrow');
  await page.getByRole('button', { name: 'Rename music' }).click();
  await page.getByLabel('Name for music').fill('');
  await page.keyboard.press('Enter');
  await page.getByRole('alert').waitFor();
  await ctx.shot(page, 'admin-rooms-rename', { fullPage: false });
  await page.keyboard.press('Escape');
});
// An archived room (dimmed, with Unarchive) and the Archive confirm. The room is unarchived again for later scenes.
scene('admin-rooms-archive', async (ctx) => {
  const page = await roomsPage(ctx);
  const crew = (await ctx.api(page, 'GET', '/api/rooms')).find((r) => r.name === 'crew');
  await ctx.api(page, 'PATCH', `/api/rooms/${crew.id}`, { archived: true });
  await page.getByRole('button', { name: 'Unarchive crew' }).waitFor();
  await rest(page);
  await ctx.shot(page, 'admin-rooms-archived');
  await narrow(page, ctx, 'admin-rooms-archived-narrow');
  await page.getByRole('button', { name: 'Archive music' }).click();
  await page.getByRole('dialog', { name: 'Archive music?' }).waitFor();
  await sleep(300);
  await ctx.shot(page, 'admin-rooms-archive-confirm', { fullPage: false });
  await page.keyboard.press('Escape');
  await ctx.api(page, 'PATCH', `/api/rooms/${crew.id}`, { archived: false });
});
scene('admin-room-members', async (ctx) => {
  const page = await roomsPage(ctx);
  await page.getByRole('button', { name: 'Members of crew' }).click();
  await page.getByRole('dialog', { name: 'Who can see crew?' }).getByRole('checkbox').first().waitFor();
  await sleep(300);
  await ctx.shot(page, 'admin-room-members', { fullPage: false });
  await page.getByRole('button', { name: 'Cancel' }).click();
});
async function diskPage(page) {
  await home(page);
  await adminPage(page, 'Disk use');
  await page.getByRole('meter', { name: 'Uploads' }).waitFor();
  await rest(page);
}
scene('admin-disk', async (ctx) => {
  await diskPage(ctx.alice.page);
  await ctx.shot(ctx.alice.page, 'admin-disk');
  await narrow(ctx.alice.page, ctx, 'admin-disk-narrow');
});
scene('admin-server', async (ctx) => {
  const page = ctx.alice.page;
  await home(page);
  await adminPage(page, 'Server');
  await page.getByText('Running for').waitFor();
  await rest(page);
  await ctx.shot(page, 'admin-server');
});
// A 1 MiB quota and a 900 KB upload: the warn line. The server is started again without the quota after.
scene('admin-disk-warn', async (ctx) => {
  const page = ctx.alice.page;
  await ctx.server.restart(async () => {}, { VESPER_UPLOAD_QUOTA_MB: '1' });
  await home(page);
  const general = (await ctx.api(page, 'GET', '/api/rooms')).find((r) => r.name === 'general');
  const status = await page.evaluate(async (id) => (await fetch(`/api/rooms/${id}/uploads?name=big.bin`, { method: 'POST', body: new Uint8Array(900 * 1024) })).status, general.id);
  if (status !== 201) throw new Error(`upload: ${status}`);
  await diskPage(page);
  await page.getByText('over 80 % full', { exact: false }).waitFor();
  await ctx.shot(page, 'admin-disk-warn');
  await ctx.server.restart(async () => {}, { VESPER_UPLOAD_QUOTA_MB: '' });
  await home(page);
});

// Main-thread CPU on bob's page in a two-person call: CDP TaskDuration over 10 s, printed, no picture. Run it three times
// and take the median (docs/dev.md has the baseline).
// cpu-level is the same with "Even out voices" on for bob (one remote track levelled).
const cpu = (name, levelling) => scene(name, async ({ alice, bob }) => {
  await bob.page.evaluate((on) => localStorage.setItem('vesper.level', on ? 'on' : 'off'), levelling);
  for (const p of [alice.page, bob.page]) {
    await home(p);
    await openRoom(p, 'general'); // `/` opens the last room, which an earlier scene may have changed
    await joinVoice(p);
  }
  await inVoice(bob.page, 'alice').waitFor();
  await sleep(2000); // let the call settle
  const cdp = await bob.page.context().newCDPSession(bob.page);
  await cdp.send('Performance.enable');
  const task = async () => (await cdp.send('Performance.getMetrics')).metrics.find((m) => m.name === 'TaskDuration').value;
  const t0 = await task();
  await sleep(10000);
  console.log(`${name}: ${Math.round((await task() - t0) * 1000)} ms per 10 s`);
  await bob.page.evaluate(() => localStorage.removeItem('vesper.level'));
});
cpu('cpu-baseline', false);
cpu('cpu-level', true);

// Offline: the composer keeps the draft and says Send waits for the connection. Restarts the server like reconnecting.
scene('composer-offline', async ({ alice, server, shot }) => {
  await home(alice.page);
  const box = alice.page.getByRole('textbox', { name: 'Message', exact: true });
  await box.fill('is the server down again?');
  await server.restart(async () => {
    await alice.page.getByText(/You are offline. Your text is kept here/).waitFor({ timeout: 10000 });
    await alice.page.mouse.move(1439, 899);
    await sleep(300);
    await shot(alice.page, 'composer-offline');
  });
  await alice.page.getByRole('button', { name: 'Try now' }).click().catch(() => {});
  await alice.page.getByText('Connection lost').waitFor({ state: 'detached', timeout: 30000 });
  await box.fill('');
});

// The server goes away: the banner counts down to the next try; it comes back and the banner goes. Runs last.
scene('reconnecting', async ({ alice, server, shot }) => {
  await home(alice.page);
  await server.restart(async () => {
    await alice.page.getByText(/Connection lost\. Trying again in \d+ s\./).waitFor({ timeout: 10000 });
    await rest(alice.page);
    await shot(alice.page, 'reconnecting');
  });
  await alice.page.getByRole('button', { name: 'Try now' }).click().catch(() => {}); // it may have reconnected already
  await alice.page.getByText('Connection lost').waitFor({ state: 'detached', timeout: 30000 });
});


// Motion B (3.0): the call connecting, mute and deafen, talking while muted, and the speaking marks. Close-ups (clip) as
// well as the whole page. `call-connect` needs alice out of any call, so it runs before the full house.
const clipShot = async (page, name, clip) => {
  const path = `${out}${name}.png`;
  await page.screenshot({ path, clip });
  console.log(path);
};
scene('call-connect', async ({ alice, seed, shot }) => {
  await seed();
  const page = alice.page;
  await home(page);
  // Joining takes 1.5 s (a slow microphone), and animations play at a quarter speed, so the frames are readable. The
  // microphone is a steady tone, so talking while muted is heard for sure.
  await page.evaluate(() => {
    const real = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices);
    navigator.mediaDevices.getUserMedia = async (c) => {
      await new Promise((r) => setTimeout(r, 1500));
      if (!c?.audio) return real(c);
      const ac = new AudioContext();
      const o = ac.createOscillator();
      const g = ac.createGain();
      g.gain.value = 0.3;
      const d = ac.createMediaStreamDestination();
      o.connect(g).connect(d);
      o.start();
      return d.stream;
    };
  });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Animation.enable');
  await cdp.send('Animation.setPlaybackRate', { playbackRate: 0.25 });
  await page.getByRole('button', { name: 'Join' }).click();
  await page.mouse.move(1439, 899);
  await sleep(900);
  await shot(page, 'call-connecting', { fullPage: false });
  await page.getByRole('button', { name: 'Leave' }).waitFor();
  await sleep(1700); // about the top of the rise (600 ms of 1200, at a quarter speed)
  await shot(page, 'call-sunrise', { fullPage: false });
  await cdp.send('Animation.setPlaybackRate', { playbackRate: 1 });
  await sleep(2000);
  await shot(page, 'call-connected', { fullPage: false });
  // Mute, then deafen: the slash drawn over each icon. Then talking while muted (alice's fake mic plays speech).
  const tray = async (name) => { await rest(page); const b = await bar(page).boundingBox(); await clipShot(page, name, { x: b.x, y: b.y - 40, width: 560, height: b.height + 40 }); };
  await tray('tray-live');
  await page.getByRole('button', { name: 'Mute', exact: true }).click();
  await tray('tray-muted');
  await page.getByRole('button', { name: 'Deafen', exact: true }).click();
  await tray('tray-muted-deafened');
  await page.getByRole('button', { name: 'Undeafen' }).click();
  await page.locator('.bub.on, [role="status"]:has-text("You are muted")').first().waitFor({ timeout: 15000 }).catch(() => console.warn('call-connect: no muted hint'));
  await sleep(400);
  await tray('tray-muted-talking');
  await page.getByRole('button', { name: 'Unmute' }).click();
  await page.getByRole('button', { name: 'Leave' }).click();
});
scene('speaking-marks', async (ctx) => {
  await fullHouse(ctx);
  const page = ctx.alice.page;
  // The sidebar: alice (her fake mic plays speech) speaking in music, the others quiet.
  await page.locator('li[data-speaking="true"]').first().waitFor({ timeout: 10000 }).catch(() => console.warn('speaking-marks: nobody speaking'));
  await rest(page);
  const side = await page.locator('#sidebar').boundingBox();
  await clipShot(page, 'speaking-sidebar', { x: side.x, y: side.y, width: side.width, height: 360 });
  // The call grid: erin (a steady tone for a mic, so she speaks the whole time) shares a screen in music, and alice sees
  // her tile.
  const { url } = await ctx.api(page, 'POST', '/api/invites', { role: 'member', max_uses: 1, expires_hours: 1 });
  const erin = await shotBrowser('erin', [], { viewport: VIEWPORT });
  extra.push(erin);
  const dp = erin.page;
  await dp.addInitScript(() => {
    navigator.mediaDevices.getUserMedia = async () => {
      const ac = new AudioContext();
      const o = ac.createOscillator();
      const g = ac.createGain();
      g.gain.value = 0.3;
      const d = ac.createMediaStreamDestination();
      o.connect(g).connect(d);
      o.start();
      return d.stream;
    };
    navigator.mediaDevices.getDisplayMedia = async () => {
      const c = Object.assign(document.createElement('canvas'), { width: 1280, height: 720 });
      const g = c.getContext('2d');
      setInterval(() => { g.fillStyle = 'hsl(210 30% 22%)'; g.fillRect(0, 0, 1280, 720); g.fillStyle = 'hsl(40 80% 60%)'; g.font = '96px sans-serif'; g.fillText('set list', 420, 380); }, 100);
      return c.captureStream(10);
    };
  });
  await signup(dp, url, 'erin');
  await openRoom(dp, 'music');
  await joinVoice(dp);
  await dp.getByRole('button', { name: 'Share screen' }).click();
  await dp.getByRole('button', { name: 'Start sharing' }).click();
  const bp = page;
  await openRoom(bp, 'music');
  const tile = bp.getByRole('group', { name: /erin/i }).first();
  await tile.waitFor({ timeout: 15000 });
  await bp.locator('.tile[data-speaking="true"]').waitFor({ timeout: 15000 }).catch(() => console.warn('speaking-marks: tile not speaking'));
  await rest(bp);
  await bp.locator('.tile[data-speaking="true"]').waitFor({ timeout: 15000 }).catch(() => {});
  await tile.screenshot({ path: `${out}speaking-tile.png` });
  console.log(`${out}speaking-tile.png`);
  await dp.getByRole('button', { name: /Stop/ }).first().click().catch(() => {});
  await openRoom(bp, 'general');
});

// The soundboard's pads (3.0 motion, idea 10): six clips of different lengths, one playing (its LED lit and its bar
// part way), then one held down by the pointer.
const toneWav = (secs, rate = 16000) => {
  const n = Math.round(secs * rate);
  const b = Buffer.alloc(44 + n * 2);
  b.write('RIFF', 0); b.writeUInt32LE(36 + n * 2, 4); b.write('WAVEfmt ', 8); b.writeUInt32LE(16, 16);
  b.writeUInt16LE(1, 20); b.writeUInt16LE(1, 22); b.writeUInt32LE(rate, 24); b.writeUInt32LE(rate * 2, 28);
  b.writeUInt16LE(2, 32); b.writeUInt16LE(16, 34); b.write('data', 36); b.writeUInt32LE(n * 2, 40);
  for (let i = 0; i < n; i++) b.writeInt16LE(Math.round(4000 * Math.sin((i * 440 * 2 * Math.PI) / rate)), 44 + i * 2);
  return [...b];
};
scene('soundboard', async ({ alice }) => {
  const page = alice.page;
  await home(page);
  for (const [name, secs] of [['airhorn', 0.9], ['rimshot', 1.4], ['sad trombone', 4.5], ['boop', 0.7], ['crickets', 1.8], ['gg', 1.1]]) {
    await page.evaluate(async ([name, bytes]) => {
      const r = await fetch(`/api/sounds?name=${encodeURIComponent(name)}`, { method: 'POST', headers: { 'content-type': 'application/octet-stream' }, body: new Uint8Array(bytes) });
      if (!r.ok) throw new Error(`POST /api/sounds: ${r.status}`);
    }, [name, toneWav(secs)]);
  }
  await joinVoice(page);
  await page.getByRole('button', { name: 'Sounds' }).click();
  const board = page.getByRole('dialog', { name: 'Sounds' });
  await board.getByRole('button', { name: /sad trombone/ }).waitFor();
  await rest(page);
  const shoot = async (name) => { const b = await board.boundingBox(); await page.screenshot({ path: `${out}${name}.png`, clip: { x: b.x - 16, y: b.y - 16, width: b.width + 32, height: b.height + 32 } }); console.log(`${out}${name}.png`); };
  await shoot('pads');
  await board.getByRole('button', { name: /sad trombone/ }).click();
  await page.mouse.move(1439, 899);
  await sleep(1800); // part way through the 4.5 s clip
  await shoot('pads-playing');
  const gg = await board.getByRole('button', { name: /^.*gg/ }).boundingBox();
  await page.mouse.move(gg.x + gg.width / 2, gg.y + gg.height / 2);
  await page.mouse.down();
  await sleep(200);
  await shoot('pads-pressed');
  await page.mouse.up();
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'Leave' }).click();
});

// npm run shots -- uploads, -- admin, or -- all (every scene in order)
const GROUPS = {
  all: [...scenes.keys()],
  uploads: ['message-image', 'drop-overlay', 'upload-tray'],
  admin: ['admin-invites', 'admin-invite-created', 'admin-members', 'admin-members-moderator-view', 'admin-rooms', 'admin-room-members', 'admin-disk', 'admin-disk-warn', 'admin-server'],
};
const names = process.argv.slice(2).flatMap((n) => GROUPS[n] ?? [n]);
for (const n of names) if (!scenes.has(n)) throw new Error(`unknown scene ${n}; known: ${[...scenes.keys()].join(' ')}`);
const run = names.length ? names : [...scenes.keys()];

const stop = await startServer();
let failed = false;
try {
  await mkdir(out, { recursive: true });
  const { alice, bob, open, seed, fresh } = await cast();

  const shot = async (page, name, { fullPage = true } = {}) => {
    const path = `${out}${name}.png`;
    await page.screenshot({ path, fullPage });
    console.log(path);
  };
  for (const name of run) {
    const page = await scenes.get(name)({ alice, bob, api, open, shot, seed, server: stop });
    if (page) await shot(page, name);
  }
  const errors = [alice, bob, ...fresh].flatMap((b) => b.errors);
  if (errors.length) {
    console.error('page errors:\n' + errors.join('\n'));
    failed = true;
  }
} finally {
  await stop();
}
process.exit(failed ? 1 : 0);
