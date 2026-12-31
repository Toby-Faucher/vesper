// The Ink theme's switch in a real browser: off by default (and nothing of it loaded), on at once, still on after a reload,
// off in one click and off after a reload, with the person's own colour scheme back. Then, with it on in a call, nothing
// animates once the page is at rest. Needs ../target/release/vesper-server and dist/. Run: node e2e/theme.mjs
import assert from 'node:assert/strict';
import { ORIGIN, browser, cli, cspViolations, openRoom, signup, signedIn, sleep, startServer, until } from './lib.mjs';

const stop = await startServer();
const { page, errors } = await browser('alice', [], { viewport: { width: 1240, height: 800 } });
const loaded = [];
page.on('request', (r) => /\/assets\/(ink|blade|barlow|sofia)/.test(r.url()) && loaded.push(r.url()));
const look = () => page.evaluate(() => ({ theme: document.documentElement.dataset.theme ?? null, scheme: document.documentElement.dataset.scheme, saved: localStorage.getItem('vesper.theme') }));
const settings = async () => { await page.goto(`${ORIGIN}/settings/appearance`); await signedIn(page); };
const ink = page.getByRole('switch', { name: 'Ink' });

await signup(page, await cli(['create-owner']), 'alice');
await settings();
await page.getByRole('radio', { name: 'Light' }).check();
await until('light', 3000, async () => (await look()).scheme === 'light'); // it spreads in a view transition
assert.deepEqual(await look(), { theme: null, scheme: 'light', saved: null });
assert.equal(await ink.isChecked(), false);
assert.deepEqual(loaded, [], 'nothing of the theme loads while it is off');

await ink.click();
await until('Ink on', 3000, async () => (await look()).theme === 'ink');
assert.deepEqual(await look(), { theme: 'ink', scheme: 'dark', saved: 'ink' });
assert.ok(await page.getByRole('radio', { name: 'Light' }).isDisabled());
await settings();
assert.deepEqual(await look(), { theme: 'ink', scheme: 'dark', saved: 'ink' }, 'survives a reload');
assert.equal(await ink.isChecked(), true);
assert.ok(await page.evaluate(() => document.fonts.load("20px 'Ink Blade'").then((f) => f.length > 0)), 'the lettering loads under the CSP');

await openRoom(page, 'general');
await page.getByRole('button', { name: 'Join voice' }).click();
await page.getByRole('button', { name: 'Leave' }).waitFor();
await page.getByRole('button', { name: 'Mute', exact: true }).click();
await sleep(1500);
const moving = await page.evaluate(() => document.getAnimations().filter((a) => a.playState === 'running' && !a.effect.target.closest?.('.roll')).map((a) => a.animationName ?? 'script'));
assert.deepEqual(moving, [], 'nothing moves in a quiet call');
await page.getByRole('button', { name: 'Leave' }).click();

await settings();
await ink.click();
await until('Ink off', 3000, async () => (await look()).scheme === 'light');
assert.deepEqual(await look(), { theme: null, scheme: 'light', saved: null });
await settings();
assert.deepEqual(await look(), { theme: null, scheme: 'light', saved: null }, 'still off after a reload');

assert.deepEqual(await cspViolations(page), []);
assert.deepEqual(errors, []);
await stop();
console.log('theme: all steps passed');
process.exit(0);
