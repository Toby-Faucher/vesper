// What a screen share costs in the web app: CPU time of every process and thread per second of sharing, and the WebRTC
// figures. A real server, a sharer in a private headless sway on the real GPU (share-cost-session.sh), a real portal
// capture of its 1920x1200 screen, and one watcher. Linux only, wants a GPU (/dev/dri/renderD128).
// Needs ../target/release/vesper-server (or VESPER_SERVER_BIN) and dist/ (scripts/build-dsp.sh, then npm run build).
// The server's HTTP is on 127.0.0.1; its media port is open on the machine's own address while a run lasts.
// Run from web/:
//   node e2e/share-cost.mjs --side send|watch --preset sharp|smooth --content scroll|video|still|bursts|dot --seconds 30
// --browser firefox|chromium is the sharer (default firefox, driven over WebDriver BiDi; chromium over Playwright).
// side send: the watcher is a headless Chromium (cheapest). side watch: a headed Chromium (--watcher-browser firefox
// for Firefox) in a second session at 1440x900.
// More: --no-share (in the call, sharing nothing: the baseline), --watchers 0 (nobody watches),
//   --noise deepfilter|rnnoise|browser|off (the sharer's mic filter, fed with noise), --preview off (the sharer's own
//   preview detached), --tab hidden|shown|background (the sharer's Vesper window: behind the shared workspace, on a
//   second screen that is not shared, or a background tab there), --panel shown|hidden|background (the watcher),
//   --cpus 0-3,16-19 (pin every process to these, default: 2 performance and 4 efficiency cores of an i7-12700, the
//   shape of an i3-1315U; "all" leaves them free), --cores 8 (what the browsers are told the machine has, with a small
//   preloaded sysconf; libwebrtc picks the VP8 thread count from it, and affinity does not change it; 0 leaves it;
//   needs cc, or E2E_CC), --fps 30 (the share's frame rate; 60 for smooth and 15 for sharp otherwise), --inject file.js (an init script for both pages, for experiments),
//   --rewatch 4 (no CPU window: the watcher hides the screens and shows them again; prints the time from Show to the
//   first decoded picture, and the frames of each half second after it), --count-frames (frames the portal captured,
//   from its debug log), --warmup 12, --max-load 9, --json-only, --dump (raw stats).
// Programs: E2E_CHROMIUM, E2E_FIREFOX, E2E_FOOT, E2E_MPV (this dev machine's store paths otherwise).
// CPU is in percent of one core, and depends on the clock the core ran at (printed). "Gcyc/s" is the user-space cycles
// each group burns per second, which does not (needs perf, E2E_PERF). "content" (the terminal or video player on the
// shared screen) is not in any total.
// Content "dot" is a still screen with one small block moving. "bursts" is 4 s of scrolling, then still, every 14 s
// (Sharp: 30 s, as its picture takes longer to settle). With bursts the watcher records when each frame arrives, and
// "wake" says for each start of scrolling: the first frame, the longest gap, the frames of each 250 ms and fullMs (the
// first of five frames in a row at the preset's rate; a watcher that cannot decode scrolling that fast has no use for
// it, compare the counts).
import { spawnSync } from 'node:child_process';
import { createSocket } from 'node:dgram';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { availableParallelism as cpuCount, loadavg, tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { chromium } from 'playwright-core';
import { cli, sleep, startServer, track, until } from './lib.mjs';

const dsp = existsSync(fileURLToPath(new URL('../dist/dsp/vesper_dsp_bg.wasm', import.meta.url)));
const { values: opt } = parseArgs({
  options: {
    side: { type: 'string', default: 'send' },
    preset: { type: 'string', default: 'sharp' },
    content: { type: 'string', default: 'scroll' },
    seconds: { type: 'string', default: '30' },
    warmup: { type: 'string', default: '12' },
    browser: { type: 'string', default: 'firefox' },
    'watcher-browser': { type: 'string', default: 'chromium' },
    watchers: { type: 'string', default: '1' },
    noise: { type: 'string', default: dsp ? 'deepfilter' : 'browser' },
    preview: { type: 'string', default: 'on' },
    tab: { type: 'string', default: 'hidden' },
    panel: { type: 'string', default: 'shown' },
    'no-share': { type: 'boolean', default: false },
    inject: { type: 'string' },
    'count-frames': { type: 'boolean', default: false },
    cpus: { type: 'string', default: cpuCount() === 20 ? '0-3,16-19' : 'all' },
    cores: { type: 'string' },
    fps: { type: 'string' },
    rewatch: { type: 'string' },
    'max-load': { type: 'string', default: '9' },
    'json-only': { type: 'boolean', default: false },
    dump: { type: 'boolean', default: false },
  },
});
const oneOf = (name, list) => { if (!list.includes(opt[name])) throw new Error(`--${name} must be one of ${list.join(', ')}`); };
oneOf('side', ['send', 'watch']);
oneOf('preset', ['sharp', 'smooth']);
oneOf('content', ['scroll', 'video', 'still', 'bursts', 'dot']);
oneOf('browser', ['chromium', 'firefox']);
oneOf('watcher-browser', ['chromium', 'firefox']);
oneOf('watchers', ['0', '1']);
oneOf('noise', ['deepfilter', 'rnnoise', 'browser', 'off']);
oneOf('preview', ['on', 'off']);
oneOf('tab', ['hidden', 'shown', 'background']);
oneOf('panel', ['shown', 'hidden', 'background']);
const shareFps = Number(opt.fps ?? (opt.preset === 'sharp' ? 15 : 60));
const seconds = Number(opt.seconds), warmup = Number(opt.warmup), watchers = Number(opt.watchers);
const share = !opt['no-share'];
const log = (m) => opt['json-only'] || console.error(`# ${m}`);
if (loadavg()[0] > Number(opt['max-load'])) {
  console.error(`load ${loadavg()[0].toFixed(1)} is above --max-load ${opt['max-load']}: not measuring`);
  process.exit(3);
}

// Children inherit the affinity, so every process of the run is on the same cores and sizes its thread pools for them.
if (opt.cpus !== 'all' && spawnSync('taskset', ['-a', '-p', '-c', opt.cpus, String(process.pid)], { stdio: 'ignore' }).status !== 0) {
  throw new Error(`taskset -c ${opt.cpus} failed`);
}
const CPU_IDS = opt.cpus === 'all' ? [] : opt.cpus.split(',').flatMap((r) => {
  const [a, b = a] = r.split('-').map(Number);
  return Array.from({ length: b - a + 1 }, (_, i) => a + i);
});
const cores = Number(opt.cores ?? CPU_IDS.length);
let coresLib;
function fewerCores(env) {
  if (!cores) return env;
  if (!coresLib) {
    const c = join(scratch, 'cores.c');
    coresLib = join(scratch, 'cores.so');
    writeFileSync(c, `#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdlib.h>
#include <unistd.h>
long sysconf(int name) {
  static long (*real)(int);
  if (!real) real = (long (*)(int))dlsym(RTLD_NEXT, "sysconf");
  const char *n = getenv("FAKE_CORES");
  if (n && (name == _SC_NPROCESSORS_ONLN || name == _SC_NPROCESSORS_CONF)) return atol(n);
  return real(name);
}
`);
    const cc = spawnSync(process.env.E2E_CC || 'cc', ['-shared', '-fPIC', '-O2', '-o', coresLib, c, '-ldl'], { stdio: 'inherit' });
    if (cc.status !== 0) throw new Error('--cores needs a C compiler (E2E_CC), or pass --cores 0');
  }
  return { ...env, LD_PRELOAD: coresLib, FAKE_CORES: String(cores) };
}
// The clocks of those cores, for reading the CPU percentages: a slower clock makes the same work a bigger share.
const mhz = () => {
  const all = CPU_IDS.map((i) => { try { return Number(readFileSync(`/sys/devices/system/cpu/cpu${i}/cpufreq/scaling_cur_freq`, 'utf8')) / 1000; } catch { return 0; } });
  return all.length ? all.reduce((x, y) => x + y, 0) / all.length : 0;
};

const CHROMIUM = process.env.E2E_CHROMIUM || '/nix/store/54ws4g5cbz5vqwllpvyczbvz2cn4lx85-chromium-158.0.8127.36/bin/chromium';
const FIREFOX = process.env.E2E_FIREFOX || '/nix/store/r90ni8ms4ycbw3518syb7ixijdccwi9f-firefox-160.0.1/bin/firefox';
const FOOT = process.env.E2E_FOOT || '/nix/store/hnimfh8g262dmilnlybnm9wdb46lqp44-foot-1.27.0/bin/foot';
const MPV = process.env.E2E_MPV || '/nix/store/j0wm7yikhchwyi1h0k36p80aid42sghp-mpv-0.41.0/bin/mpv';
const VA = '/nix/store/2cfw9hm4l7cybvamrlgr46hzr968ag5r-intel-media-driver-26.1.6/lib/dri';
const PERF = process.env.E2E_PERF || '/nix/store/jj18bs67ix54xlcxqqw84cdqbdqp5qsr-perf-linux-7.3.5/bin/perf';
const SESSION = fileURLToPath(new URL('./share-cost-session.sh', import.meta.url));
const scratch = mkdtempSync(join(tmpdir(), 'vesper-share-cost-'));

// A share-cost-session.sh that only hands its environment out and then waits; browsers and content are started from
// here with it.
let sessions = 0;
async function session(size, extra = {}) {
  const file = join(scratch, `env-${++sessions}`);
  const child = track(SESSION, [size, 'sh', '-c', 'env -0 > "$ENVFILE.tmp" && mv "$ENVFILE.tmp" "$ENVFILE"; exec sleep 3600'], {
    env: { ...process.env, ...extra, ENVFILE: file }, stdio: 'ignore',
  });
  await until(`session ${size}`, 30000, () => existsSync(file));
  const env = Object.fromEntries(readFileSync(file, 'utf8').split('\0').filter(Boolean).map((l) => [l.slice(0, l.indexOf('=')), l.slice(l.indexOf('=') + 1)]));
  if (existsSync(VA)) env.LIBVA_DRIVERS_PATH ??= VA;
  const sway = (...args) => new Promise((ok, no) => {
    const c = track(env.SWAYMSG, args, { env, stdio: 'ignore' });
    c.once('exit', (code) => (code === 0 ? ok() : no(new Error(`swaymsg ${args.join(' ')}: ${code}`)))).once('error', no);
  });
  return { env, sway, pid: child.pid };
}

// Runs in every page before its scripts. Records the RTCPeerConnections, stands in for the microphone with quiet noise
// (the noise filter skips pure silence), picks the filter and the preset, and adds click and fill helpers.
const init = ([preset, noise, fps]) => {
  const Orig = window.RTCPeerConnection;
  window.__pcs = [];
  window.RTCPeerConnection = function (...a) {
    const pc = new Orig(...a);
    window.__pcs.push(pc);
    return pc;
  };
  window.RTCPeerConnection.prototype = Orig.prototype;
  if (navigator.mediaDevices) navigator.mediaDevices.getUserMedia = async () => {
    const ctx = new AudioContext({ sampleRate: 48000 });
    const buf = ctx.createBuffer(1, 48000 * 2, 48000);
    const d = buf.getChannelData(0);
    for (let i = 0, s = 1; i < d.length; i++) d[i] = ((s = (s * 48271) % 2147483647) / 2147483647 - 0.5) * 0.05;
    const src = ctx.createBufferSource();
    src.buffer = buf;
    src.loop = true;
    const dst = ctx.createMediaStreamDestination();
    src.connect(dst);
    src.start();
    window.__mic = ctx;
    return dst.stream;
  };
  try { // about:blank has no storage
    localStorage.setItem('vesper.audio', JSON.stringify({ mode: noise }));
    localStorage.setItem('vesper.share', JSON.stringify({ v: 2, prefer: preset, fps, size: preset === 'sharp' ? '1440' : '1080', kbps: null }));
  } catch { /* not the app's page */ }
  const label = (e) => (e.getAttribute('aria-label') ?? e.textContent).trim().replace(/\s+/g, ' ');
  const find = (name, scope) => {
    const els = [...document.querySelectorAll(scope ?? 'button')].filter((e) => !e.disabled && e.getClientRects().length);
    return els.find((e) => label(e) === name) ?? els.find((e) => label(e).startsWith(name));
  };
  window.__h = {
    click(name, scope) {
      const e = find(name, scope);
      e?.click();
      return !!e;
    },
    has: (name, scope) => !!find(name, scope),
    fill(name, value) {
      const l = [...document.querySelectorAll('label')].find((x) => x.textContent.trim().startsWith(name));
      const input = l && (l.control ?? l.querySelector('input'));
      if (!input) return false;
      input.value = value;
      input.dispatchEvent(new Event('input', { bubbles: true }));
      return true;
    },
  };
};

// ---- two drivers with one shape: goto, eval(fn, arg), background() ----
async function chromiumBrowser(name, { env, headless = false, viewport = null }) {
  const server = await chromium.launchServer({
    executablePath: CHROMIUM, headless, env: fewerCores(env ?? process.env),
    // A real browser throttles what is hidden; Playwright turns that off by default. --disable-dev-shm-usage would put
    // frame buffers in /tmp.
    ignoreDefaultArgs: ['--disable-background-timer-throttling', '--disable-backgrounding-occluded-windows', '--disable-renderer-backgrounding', '--disable-dev-shm-usage'],
    // Accept Chromium's own share dialog for it; the screen is still picked by the portal and captured over PipeWire.
    args: ['--autoplay-policy=no-user-gesture-required', ...(headless ? [] : ['--ozone-platform=wayland', '--use-fake-ui-for-media-stream'])],
  });
  const b = await chromium.connect(server.wsEndpoint());
  const ctx = await b.newContext({ viewport, permissions: ['microphone'] });
  const errors = [];
  ctx.on('page', (p) => p.on('pageerror', (e) => errors.push(`${name}: ${e.stack || e}`)));
  await ctx.addInitScript(init, [opt.preset, opt.noise, shareFps]);
  if (opt.inject) await ctx.addInitScript({ content: readFileSync(opt.inject, 'utf8') });
  const page = await ctx.newPage();
  return {
    engine: 'chromium', errors, pid: server.process().pid, version: b.version(),
    goto: (url) => page.goto(url),
    eval: (fn, arg) => page.evaluate(fn, arg),
    async background() {
      const other = await ctx.newPage();
      await other.goto('about:blank');
      await other.bringToFront();
    },
    async metrics() {
      this.cdp ??= await ctx.newCDPSession(page);
      await this.cdp.send('Performance.enable');
      return Object.fromEntries((await this.cdp.send('Performance.getMetrics')).metrics.map((m) => [m.name, m.value]));
    },
    close: () => server.close(),
  };
}

const freePort = () => new Promise((r) => {
  const s = createServer();
  s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => r(p)); });
});
// A stock Firefox over WebDriver BiDi, in a new profile. The prefs only skip prompts and first-run pages and let
// WebRTC use loopback; none changes how it captures or encodes.
async function firefoxBrowser(name, { env }) {
  const profile = mkdtempSync(join(scratch, 'ff-'));
  const prefs = {
    'media.navigator.permission.disabled': true, 'media.autoplay.default': 0, 'media.autoplay.block-webaudio': false,
    'media.peerconnection.ice.loopback': true, 'media.peerconnection.ice.obfuscate_host_addresses': false,
    'browser.shell.checkDefaultBrowser': false, 'browser.aboutwelcome.enabled': false,
    'datareporting.policy.dataSubmissionEnabled': false, 'toolkit.telemetry.reportingpolicy.firstRun': false,
    'browser.startup.homepage_override.mstone': 'ignore', 'app.update.disabledForTesting': true,
  };
  writeFileSync(join(profile, 'user.js'), Object.entries(prefs).map(([k, v]) => `user_pref(${JSON.stringify(k)}, ${JSON.stringify(v)});\n`).join(''));
  const port = await freePort();
  let err = '';
  const child = track(FIREFOX, ['--no-remote', '--profile', profile, '--remote-debugging-port', String(port), 'about:blank'], {
    env: fewerCores({ ...env, MOZ_ENABLE_WAYLAND: '1' }), stdio: ['ignore', 'pipe', 'pipe'],
  });
  const keep = (x) => (err = (err + x).slice(-20000));
  child.stderr.on('data', keep);
  child.stdout.on('data', keep);
  await until(`${name}: Firefox BiDi (${err.slice(-500)})`, 30000, () => err.includes('WebDriver BiDi listening'));
  const ws = new WebSocket(`ws://127.0.0.1:${port}/session`);
  await new Promise((r, j) => { ws.onopen = r; ws.onerror = () => j(new Error(`${name}: no BiDi socket`)); });
  let id = 0;
  const waiting = new Map();
  const errors = [];
  ws.onmessage = (m) => {
    const v = JSON.parse(m.data);
    if (v.method === 'log.entryAdded' && v.params.level === 'error' && v.params.type === 'javascript') errors.push(`${name}: ${v.params.text}`);
    waiting.get(v.id)?.(v);
  };
  const send = (method, params) => new Promise((r, j) => {
    const i = ++id;
    waiting.set(i, (v) => { waiting.delete(i); v.type === 'error' ? j(new Error(`${method}: ${v.message}`)) : r(v.result); });
    ws.send(JSON.stringify({ id: i, method, params }));
  });
  const session_ = await send('session.new', { capabilities: {} });
  await send('session.subscribe', { events: ['log.entryAdded'] });
  const context = (await send('browsingContext.getTree', {})).contexts[0].context;
  await send('script.addPreloadScript', { functionDeclaration: `() => (${init})(${JSON.stringify([opt.preset, opt.noise, shareFps])})` });
  if (opt.inject) await send('script.addPreloadScript', { functionDeclaration: `() => {\n${readFileSync(opt.inject, 'utf8')}\n}` });
  return {
    engine: 'firefox', errors, pid: child.pid, version: session_.capabilities.browserVersion,
    goto: (url) => send('browsingContext.navigate', { context, url, wait: 'complete' }),
    async eval(fn, arg) {
      const r = await send('script.callFunction', {
        functionDeclaration: `async (a) => JSON.stringify((await (${fn})(JSON.parse(a))) ?? null)`,
        arguments: [{ type: 'string', value: JSON.stringify(arg ?? null) }],
        awaitPromise: true, userActivation: true, target: { context },
      });
      if (r.type !== 'success') throw new Error(`${name}: ${r.exceptionDetails.text}`);
      return JSON.parse(r.result.value);
    },
    async background() {
      const other = (await send('browsingContext.create', { type: 'tab' })).context;
      await send('browsingContext.activate', { context: other });
    },
    metrics: async () => ({}),
    close: async () => { try { await send('browser.close', {}); } catch { /* gone */ } },
  };
}

// ---- the app, driven through its own buttons ----
const waitFor = (b, what, fn, arg, ms = 30000) => until(what, ms, () => b.eval(fn, arg));
const click = (b, name, scope) => waitFor(b, `click ${name}`, ([n, s]) => window.__h.click(n, s), [name, scope]).catch(async (e) => {
  const seen = await b.eval(() => [location.pathname, ...[...document.querySelectorAll('button, [role=alert], p')].map((x) => `${x.disabled ? '(off) ' : ''}${x.getAttribute('aria-label') ?? x.textContent.trim().slice(0, 80)}`)]).catch(String);
  throw new Error(`${e.message}; on the page: ${JSON.stringify(seen)} ${b.errors.slice(0, 3)}`);
});
const has = (b, name, scope, ms) => waitFor(b, `see ${name}`, ([n, s]) => window.__h.has(n, s), [name, scope], ms);
async function signup(b, link, name) {
  await b.goto(link);
  await waitFor(b, 'signup form', ([n]) => window.__h.fill('Username', n), [name]);
  await b.eval(([n]) => window.__h.fill('Display name', n) && window.__h.fill('Password', 'test-password-1'), [name]);
  await click(b, 'Create account');
  await click(b, 'Skip for now');
  await has(b, 'general', 'nav[aria-label="Rooms"] a');
}
async function joinCall(b) {
  await click(b, 'general', 'nav[aria-label="Rooms"] a');
  await click(b, 'Join voice');
  await has(b, 'Leave');
}

// ---- /proc ----
const HZ = 100;
function stat(path) {
  try {
    const s = readFileSync(path, 'utf8');
    const i = s.lastIndexOf(')');
    const f = s.slice(i + 2).split(' ');
    return { comm: s.slice(s.indexOf('(') + 1, i), ppid: Number(f[1]), ticks: Number(f[11]) + Number(f[12]) };
  } catch { return null; }
}
function tree(root) {
  const kids = new Map();
  for (const d of readdirSync('/proc')) {
    if (!/^\d+$/.test(d)) continue;
    const s = stat(`/proc/${d}/stat`);
    if (s) kids.set(s.ppid, [...(kids.get(s.ppid) ?? []), Number(d)]);
  }
  const out = [root];
  for (let i = 0; i < out.length; i++) out.push(...(kids.get(out[i]) ?? []));
  return out;
}
function label(pid, comm) {
  let cmd = '';
  try { cmd = readFileSync(`/proc/${pid}/cmdline`, 'utf8').replaceAll('\0', ' '); } catch { /* gone */ }
  const exe = cmd.split(' ')[0];
  if (/firefox|zen/i.test(exe)) return /-contentproc/.test(cmd) ? comm : 'parent';
  const type = cmd.match(/--type=([\w-]+)/)?.[1];
  const sub = cmd.match(/--utility-sub-type=([\w.]+)/)?.[1];
  if (type) return type === 'gpu-process' ? 'gpu' : sub ? `utility:${sub.split('.').pop()}` : type;
  if (/chrom/i.test(exe)) return 'browser';
  return exe.split('/').pop() || comm;
}
// GPU time the i915 driver charges each open DRM client (ns), from fdinfo.
function gpuClients(pid) {
  const out = new Map();
  let fds = [];
  try { fds = readdirSync(`/proc/${pid}/fdinfo`); } catch { return out; }
  for (const fd of fds) {
    let s;
    try { s = readFileSync(`/proc/${pid}/fdinfo/${fd}`, 'utf8'); } catch { continue; }
    const id = s.match(/^drm-client-id:\s*(\d+)/m)?.[1];
    if (!id) continue;
    out.set(id, Object.fromEntries([...s.matchAll(/^drm-engine-([\w-]+):\s*(\d+) ns/gm)].map((m) => [m[1], Number(m[2])])));
  }
  return out;
}
// User-space cycles of a group's processes (and the threads they start) over the window, in billions a second.
// perf_event_paranoid 2 allows this for one's own processes; null without perf.
function cycles(root) {
  if (!existsSync(PERF)) return Promise.resolve(null);
  return new Promise((r) => {
    const c = track(PERF, ['stat', '-x', ';', '-e', 'cycles:u', '-p', tree(root).join(','), '--', 'sleep', String(seconds)], { stdio: ['ignore', 'ignore', 'pipe'] });
    let out = '';
    c.stderr.on('data', (d) => (out += d));
    c.once('error', () => r(null));
    c.once('close', () => {
      const n = out.split('\n').map((l) => l.split(';')).filter((f) => f[2]?.includes('cycles')).reduce((sum, f) => sum + (Number(f[0]) || 0), 0);
      r(n ? Math.round((n / seconds) / 1e6) / 1000 : null);
    });
  });
}
// User-space instructions of each of a browser's processes, in billions a second. Unlike CPU time and cycles they hardly
// change with the machine's load. Performance cores only on a hybrid CPU: pin the run to those (--cpus 0-7).
async function instructions(root) {
  if (!existsSync(PERF)) return null;
  const event = existsSync('/sys/devices/cpu_core') ? 'cpu_core/instructions/u' : 'instructions:u';
  const out = {};
  await Promise.all(tree(root).map((pid) => new Promise((r) => {
    const name = label(pid, stat(`/proc/${pid}/stat`)?.comm ?? '');
    const c = track(PERF, ['stat', '-x', ';', '-e', event, '-p', String(pid), '--', 'sleep', String(seconds)], { stdio: ['ignore', 'ignore', 'pipe'] });
    let text = '';
    c.stderr.on('data', (d) => (text += d));
    c.once('error', r);
    c.once('close', () => {
      const n = Number(text.split('\n').find((l) => l.includes('instructions'))?.split(';')[0]);
      if (n) out[name] = Math.round(((out[name] ?? 0) + n / seconds / 1e9) * 1000) / 1000;
      r();
    });
  })));
  return out;
}
const busyTicks = () => {
  const f = readFileSync('/proc/stat', 'utf8').split('\n')[0].trim().split(/\s+/).slice(1).map(Number);
  return f[0] + f[1] + f[2] + f[5] + f[6] + f[7];
};
function snapshot(roots) {
  const procs = new Map();
  for (const [group, root] of Object.entries(roots)) {
    for (const pid of tree(root)) {
      const s = stat(`/proc/${pid}/stat`);
      if (!s || procs.has(pid)) continue;
      const threads = new Map();
      try {
        for (const tid of readdirSync(`/proc/${pid}/task`)) {
          const t = stat(`/proc/${pid}/task/${tid}/stat`);
          if (t) threads.set(tid, t);
        }
      } catch { /* gone */ }
      procs.set(pid, { group, name: label(pid, s.comm), ticks: s.ticks, threads, gpu: gpuClients(pid) });
    }
  }
  return { at: performance.now(), busy: busyTicks(), procs };
}
const r1 = (v) => Math.round(v * 10) / 10;
function cpu(a, b) {
  const secs = (b.at - a.at) / 1000;
  const pct = (ticks) => (100 * ticks) / HZ / secs;
  const groups = {};
  const seen = new Set();
  let ours = 0;
  for (const [pid, p] of b.procs) {
    const was = a.procs.get(pid);
    const g = (groups[p.group] ??= { total: 0, gpu: {}, procs: {} });
    const d = p.ticks - (was?.ticks ?? 0);
    const q = (g.procs[p.name] ??= { cpu: 0, threads: {} });
    q.cpu += pct(d);
    g.total += pct(d);
    ours += d;
    for (const [tid, t] of p.threads) {
      const name = t.comm.replace(/[\s#/]*\d+$/, '');
      q.threads[name] = (q.threads[name] ?? 0) + pct(t.ticks - (was?.threads.get(tid)?.ticks ?? 0));
    }
    for (const [id, engines] of p.gpu) {
      if (seen.has(id)) continue;
      seen.add(id);
      for (const [engine, ns] of Object.entries(engines)) {
        const used = ((ns - (was?.gpu.get(id)?.[engine] ?? 0)) / 1e9 / secs) * 100;
        if (used > 0) g.gpu[engine] = (g.gpu[engine] ?? 0) + used;
      }
    }
  }
  for (const g of Object.values(groups)) {
    g.total = r1(g.total);
    for (const e of Object.keys(g.gpu)) g.gpu[e] = r1(g.gpu[e]);
    for (const [name, q] of Object.entries(g.procs)) {
      q.cpu = r1(q.cpu);
      q.threads = Object.fromEntries(Object.entries(q.threads).filter(([, v]) => v >= 0.7).sort((x, y) => y[1] - x[1]).map(([k, v]) => [k, r1(v)]));
      if (q.cpu < 0.3) delete g.procs[name];
    }
  }
  return { secs, groups, otherCores: r1((b.busy - a.busy - ours) / HZ / secs) };
}

// ---- the page's own figures ----
const pageStats = (b) => b.eval(async () => {
  const out = { visibility: document.visibilityState };
  for (const pc of window.__pcs.filter((p) => p.connectionState !== 'closed')) {
    out.ice = pc.iceConnectionState;
    for (const r of (await pc.getStats()).values()) {
      if (r.kind !== 'video') continue;
      if (r.type === 'outbound-rtp') out.out = { ...r };
      if (r.type === 'media-source') out.src = { ...r };
      if (r.type === 'inbound-rtp' && !((out.in?.bytesReceived ?? -1) >= r.bytesReceived)) out.in = { ...r };
    }
    const sender = pc.getSenders().find((s) => s.track?.kind === 'video');
    if (sender) {
      const t = sender.track, s = t.stats, p = sender.getParameters();
      out.track = {
        settings: t.getSettings(), hint: 'contentHint' in t ? t.contentHint : null,
        stats: s && { total: s.totalFrames, delivered: s.deliveredFrames, discarded: s.discardedFrames },
      };
      out.params = { degradation: p.degradationPreference ?? null, ...p.encodings[0] };
    }
  }
  out.videos = [...document.querySelectorAll('video')].filter((v) => v.videoWidth).map((v) => {
    const q = v.getVideoPlaybackQuality?.();
    return { w: v.videoWidth, h: v.videoHeight, cw: v.clientWidth, ch: v.clientHeight, frames: q?.totalVideoFrames ?? 0, dropped: q?.droppedVideoFrames ?? 0, painted: v.mozPaintedFrames ?? null };
  });
  out.noise = document.querySelector('p[title^="Noise suppression"]')?.title.replace('Noise suppression: ', '') ?? null;
  out.mic = window.__mic?.state ?? null;
  out.idle = window.__idle ?? null; // an experiment's note
  return out;
});
function sendFigures(a, b, secs) {
  const d = (k) => (b.out?.[k] ?? 0) - (a.out?.[k] ?? 0);
  const frames = d('framesEncoded');
  const v = b.videos[0], w = a.videos[0];
  return {
    capture: b.track && { size: `${b.track.settings.width}x${b.track.settings.height}`, fps: b.track.settings.frameRate, hint: b.track.hint },
    capturedFps: b.track?.stats ? r1((b.track.stats.total - (a.track?.stats?.total ?? 0)) / secs) : null,
    sourceFps: b.src?.frames !== undefined ? r1((b.src.frames - (a.src?.frames ?? 0)) / secs) : null,
    sourceSize: b.src?.width ? `${b.src.width}x${b.src.height}` : null,
    encodedFps: r1(frames / secs),
    sentFps: r1(d('framesSent') / secs),
    encodeMs: frames && b.out?.totalEncodeTime !== undefined ? r1((d('totalEncodeTime') / frames) * 1000) : null,
    size: b.out?.frameWidth ? `${b.out.frameWidth}x${b.out.frameHeight}` : null,
    kbps: Math.round((d('bytesSent') * 8) / secs / 1000),
    keyFrames: d('keyFramesEncoded'),
    qp: frames && b.out?.qpSum !== undefined ? Math.round(d('qpSum') / frames) : null,
    encoder: b.out?.encoderImplementation ?? null,
    limitation: b.out?.qualityLimitationReason ?? null,
    layers: b.out?.scalabilityMode ?? b.params?.scalabilityMode ?? null,
    scaleDownBy: b.params?.scaleResolutionDownBy ?? null,
    maxFramerate: b.params?.maxFramerate ?? null,
    degradation: b.params?.degradation ?? null,
    previewFps: v && share ? r1((v.frames - (w?.frames ?? 0)) / secs) : null,
    previewPaintedFps: v?.painted != null ? r1((v.painted - (w?.painted ?? 0)) / secs) : null,
    visibility: b.visibility,
  };
}
function watchFigures(a, b, secs) {
  const d = (k) => (b.in?.[k] ?? 0) - (a.in?.[k] ?? 0);
  const frames = d('framesDecoded');
  const v = b.videos[0], w = a.videos[0];
  return {
    receivedFps: r1(d('framesReceived') / secs),
    decodedFps: r1(frames / secs),
    droppedFps: r1(d('framesDropped') / secs),
    presentedFps: v ? r1((v.frames - (w?.frames ?? 0)) / secs) : null,
    decodeMs: frames && b.in?.totalDecodeTime !== undefined ? r1((d('totalDecodeTime') / frames) * 1000) : null,
    size: b.in?.frameWidth ? `${b.in.frameWidth}x${b.in.frameHeight}` : null,
    shownAt: v ? `${v.cw}x${v.ch}` : null,
    kbps: Math.round((d('bytesReceived') * 8) / secs / 1000),
    freezes: b.in?.freezeCount !== undefined ? d('freezeCount') : null,
    decoder: b.in?.decoderImplementation ?? null,
    visibility: b.visibility,
  };
}
const metricFigures = (a, b, secs) => Object.fromEntries(
  [['TaskDuration', 1000], ['ScriptDuration', 1000], ['LayoutCount', 1], ['RecalcStyleCount', 1]]
    .filter(([k]) => k in b)
    .map(([k, f]) => [k.replace('Duration', 'MsPerS').replace('Count', 'PerS'), r1(((b[k] - a[k]) * f) / secs)]));

// ---- timings ----
// When each frame of the watched share reaches the screen, by the machine's clock (the content's clock too).
const recordFrames = (b) => b.eval(() => {
  window.__frames = [];
  const v = document.querySelector('video:not([aria-hidden])');
  const next = () => v.requestVideoFrameCallback(() => { window.__frames.push(Date.now()); next(); });
  next();
});
// For each start of scrolling: the frame interval just before it (how slow the share was), the first frame after it,
// and the first of five frames in a row at the preset's rate.
function wakeTimes(frames, fps, from, to, period) {
  const out = [];
  for (let t0 = Math.ceil(from / period) * period; t0 <= to - 3000; t0 += period) {
    const before = frames.filter((t) => t > t0 - 2000 && t <= t0);
    const after = frames.filter((t) => t > t0);
    const full = after.find((t, i) => after[i + 5] !== undefined && after[i + 5] - t <= 5 * 1.6 * (1000 / fps));
    out.push({
      gapBeforeMs: before.length > 1 ? Math.round((before.at(-1) - before[0]) / (before.length - 1)) : null,
      firstMs: after.length ? after[0] - t0 : null,
      fullMs: full === undefined ? null : full - t0,
      // The longest wait between two frames from 0.2 s before the start to 2 s after it.
      maxGapMs: Math.max(0, ...after.filter((t) => t < t0 + 2000).map((t, i, a) => t - (i ? a[i - 1] : before.at(-1) ?? t))),
      t0,
      // Frames shown in each 250 ms from 0.5 s before the start to 3 s after it.
      per250: Array.from({ length: 14 }, (_, i) => frames.filter((t) => t > t0 - 500 + i * 250 && t <= t0 - 250 + i * 250).length),
    });
  }
  return out;
}
// The watcher hides the screens, waits out the 10 s grace so the sharer stops, shows them again and times the picture.
async function rewatch(watcher, sharer, times) {
  const out = [];
  for (let i = 0; i < times; i++) {
    await click(watcher, 'Hide screens');
    await sleep(12500 + 370 * i); // not in step with a 1 fps capture
    const captureFps = await sharer.eval(() => window.__pcs.flatMap((p) => p.getSenders()).find((s) => s.track?.kind === 'video')?.track.getSettings().frameRate);
    const ms = await watcher.eval(async () => {
      const decoded = async () => {
        let n = 0;
        for (const pc of window.__pcs) for (const r of (await pc.getStats()).values()) if (r.type === 'inbound-rtp' && r.kind === 'video') n += r.framesDecoded ?? 0;
        return n;
      };
      const before = await decoded();
      const t0 = performance.now();
      window.__h.click('Show');
      while ((await decoded()) <= before && performance.now() - t0 < 10000) await new Promise((r) => setTimeout(r, 10));
      const ms = Math.round(performance.now() - t0);
      // How the picture goes on: frames decoded in each half second of the 3 s after the first.
      const per500 = [];
      for (let n = await decoded(), i = 0; i < 6; i++) {
        await new Promise((r) => setTimeout(r, 500));
        const now = await decoded();
        per500.push(now - n);
        n = now;
      }
      return { ms, per500 };
    });
    out.push({ ...ms, captureFps });
  }
  return out;
}

// ---- content on the shared screen ----
const PAGE = `
const words = 'let const fn pub impl match self return await async stream frame encode decode share screen voice room peer track layer bitrate buffer queue'.split(' ');
let n = 0, seed = 7;
const rnd = (m) => (seed = (seed * 48271) % 2147483647) % m;
const line = () => { n++; let s = String(n).padStart(6) + '  ' + ' '.repeat(rnd(5) * 2); while (s.length < 60 + rnd(120)) s += words[rnd(words.length)] + ' '; return '\\x1b[3' + (1 + rnd(7)) + 'm' + s + '\\x1b[0m'; };
process.stdout.write('\\x1b[?25l');
for (let i = 0; i < 90; i++) process.stdout.write(line() + '\\n');
// bursts: 4 s of scrolling, then still, and again every process.argv[3] ms.
const moving = () => process.argv[2] === 'scroll' || (process.argv[2] === 'bursts' && Date.now() % Number(process.argv[3]) < 4000);
let x = 0;
if (process.argv[2] === 'dot') setInterval(() => { process.stdout.write('\\x1b[20;' + (20 + x) + 'H ' + '\\x1b[20;' + (20 + (x = (x + 1) % 60)) + 'H\\u2588'); }, 1000 / 30);
setInterval(() => moving() && process.stdout.write(line() + '\\n'), 1000 / 60);
`;
const BURST_MS = opt.preset === 'sharp' ? 30000 : 14000;
function startContent(env) {
  if (opt.content === 'video') {
    return track(MPV, ['--no-config', '--fs', '--no-audio', '--no-osc', '--osd-level=0', '--vo=gpu', '--gpu-context=wayland',
      'av://lavfi:testsrc2=size=1920x1200:rate=30,scroll=h=0.002:v=0.001'], { env, stdio: 'ignore' });
  }
  const js = join(scratch, 'page.js');
  writeFileSync(js, PAGE);
  return track(FOOT, ['--fullscreen', process.execPath, js, opt.content, String(BURST_MS)], { env, stdio: 'ignore' });
}
const portalFrames = (env) => {
  try { return (readFileSync(join(env.SESSION_LOGS, 'xdpw'), 'utf8').match(/(ext|wlroots): ready event handler/g) ?? []).length; } catch { return 0; }
};

class Done extends Error {} // ends a run early, through the clean-up
// Media goes to this machine's own address, not 127.0.0.1: Firefox's first offer can hold only that address (seen with
// this harness's fake mic), so a server on loopback got no media from it. Connecting a UDP socket sends nothing.
const lanIp = () => new Promise((done) => {
  const s = createSocket('udp4');
  const end = (ip) => { s.close(); done(ip); };
  s.once('error', () => end('127.0.0.1'));
  s.connect(9, '192.0.2.1', (e) => end(e ? '127.0.0.1' : s.address().address));
});
const stop = await startServer({ udpIp: await lanIp() });
const browsers = [];
try {
  const ownerLink = await cli(['create-owner']);
  const desk = await session('1920x1200', opt['count-frames'] ? { XDPW_LOG: 'TRACE' } : {});
  const start = async (name, engine, o) => {
    const b = await (engine === 'firefox' ? firefoxBrowser(name, o) : chromiumBrowser(name, o));
    browsers.push(b);
    return b;
  };
  const sharer = await start('sharer', opt.browser, { env: desk.env });
  await signup(sharer, ownerLink, 'alice');

  let watcher = null, seat = null;
  if (watchers) {
    if (opt.side === 'watch' || opt['watcher-browser'] === 'firefox') seat = await session('1440x900');
    watcher = await start('watcher', opt['watcher-browser'], seat ? { env: seat.env } : { headless: true, viewport: { width: 800, height: 600 } });
    const url = await sharer.eval(async () => {
      const r = await fetch('/api/invites', {
        method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ role: 'member', max_uses: 1, expires_hours: 1 }),
      });
      if (!r.ok) throw new Error(`POST /api/invites: ${r.status}`);
      return (await r.json()).url;
    });
    await signup(watcher, url, 'bob');
  }
  // What draws WebGL says whether the browser is on the GPU or on software.
  const gl = await sharer.eval(() => {
    const g = document.createElement('canvas').getContext('webgl');
    return g ? g.getParameter(g.getExtension('WEBGL_debug_renderer_info')?.UNMASKED_RENDERER_WEBGL ?? g.RENDERER) : 'no WebGL';
  });

  await joinCall(sharer);
  if (watcher) await joinCall(watcher);

  if (share) {
    await click(sharer, 'Share screen');
    // Firefox ends the click's user gesture with the call that made it, and the app asks for the screen a moment later:
    // stay in the call until it has.
    await waitFor(sharer, 'click Start sharing', async () => {
      const ok = window.__h.click('Start sharing');
      await new Promise((r) => setTimeout(r, 1500));
      return ok;
    });
    await has(sharer, 'Stop sharing');
    log('sharing');
  }
  // The content goes on a workspace of its own, which is what is captured; the sharer's Vesper window stays behind it
  // (hidden) or moves to a second screen that is not shared (shown, background).
  if (opt.tab !== 'hidden') {
    await desk.sway('create_output');
    await desk.sway('workspace 1; move workspace to output HEADLESS-2');
    await desk.sway('focus output HEADLESS-1');
  }
  await desk.sway('workspace 2');
  const content = startContent(desk.env);
  if (opt.tab === 'background') await sharer.background();
  if (share && watcher) await waitFor(watcher, 'watcher gets frames', async () => {
    for (const pc of window.__pcs) for (const r of (await pc.getStats()).values()) if (r.type === 'inbound-rtp' && r.kind === 'video' && r.framesDecoded > 0) return true;
    return false;
  }).catch(async (e) => {
    const seen = await watcher.eval(async () => ({
      visibility: document.visibilityState, pcs: window.__pcs.map((p) => `${p.connectionState}/${p.iceConnectionState}`),
      buttons: [...document.querySelectorAll('button, [role=alert]')].map((x) => x.getAttribute('aria-label') ?? x.textContent.trim().slice(0, 40)),
    })).catch(String);
    const rtp = (b) => b.eval(async () => {
      const out = [];
      for (const pc of window.__pcs) for (const r of (await pc.getStats()).values()) if (/(in|out)bound-rtp/.test(r.type) && r.kind === 'video') out.push(r);
      return out;
    }).catch(String);
    throw new Error(`${e.message}. The watcher has: ${JSON.stringify(seen)} ${JSON.stringify(await rtp(watcher))}. The sharer: ${JSON.stringify(await rtp(sharer))}`);
  });
  await sleep(warmup * 1000);
  if (share && opt.preview === 'off') await sharer.eval(() => document.querySelectorAll('video[aria-hidden]').forEach((v) => (v.srcObject = null)));
  if (opt.rewatch) {
    if (!share || !watcher) throw new Error('--rewatch needs a share and a watcher');
    const times = await rewatch(watcher, sharer, Number(opt.rewatch));
    console.log(JSON.stringify({ rewatch: { browser: `${opt.browser} ${sharer.version}`, preset: opt.preset, content: opt.content, times } }));
    if (opt.dump) console.log(JSON.stringify({ idleCapture: await sharer.eval(() => window.__idle ?? null) }));
    throw new Done();
  }
  if (watcher && opt.panel !== 'shown') {
    if (opt.panel === 'hidden') await click(watcher, 'Hide screens');
    else await watcher.background();
    await sleep(15000); // the 10 s watch grace, then the sharer stops encoding
  }

  const measured = opt.side === 'send' ? sharer : watcher;
  if (!measured) throw new Error('--side watch needs a watcher');
  const roots = {
    sharer: sharer.pid, sharerDesk: desk.pid, content: content.pid,
    ...(watcher && { watcher: watcher.pid }), ...(seat && { watcherDesk: seat.pid }),
  };
  const s0 = await pageStats(sharer), w0 = watcher && (await pageStats(watcher)), m0 = await measured.metrics();
  const p0 = opt['count-frames'] ? portalFrames(desk.env) : 0;
  if (opt.content === 'bursts' && watcher) await recordFrames(watcher);
  const from = Date.now();
  const a = snapshot(roots);
  const counting = Object.entries(roots).filter(([g]) => g !== 'content').map(([g, pid]) => [g, cycles(pid)]);
  const instr = instructions(measured.pid);
  const clocks = [];
  for (let i = 0; i < seconds; i++) {
    await sleep(1000);
    clocks.push(mhz());
  }
  const b = snapshot(roots);
  const wake = opt.content === 'bursts' && watcher ? wakeTimes(await watcher.eval(() => window.__frames), shareFps, from, Date.now(), BURST_MS) : null;
  const p1 = opt['count-frames'] ? portalFrames(desk.env) : 0;
  const s1 = await pageStats(sharer), w1 = watcher && (await pageStats(watcher)), m1 = await measured.metrics();
  if (opt.dump) console.error(JSON.stringify({ sharer: s1, watcher: w1 }, null, 1));

  const { secs, groups, otherCores } = cpu(a, b);
  for (const [g, n] of counting) if (groups[g]) groups[g].gcyc = await n;
  const sum = (...keys) => r1(keys.reduce((n, k) => n + (groups[k]?.total ?? 0), 0));
  const result = {
    case: {
      side: opt.side, browser: `${opt.browser} ${sharer.version}`, preset: share ? opt.preset : null, content: opt.content, share, watchers,
      cpus: opt.cpus, cores, noise: opt.noise, preview: opt.preview, tab: opt.tab, panel: opt.panel, inject: opt.inject ?? null, seconds,
    },
    sharerTotal: sum('sharer', 'sharerDesk'),
    watcherTotal: watcher ? sum('watcher', 'watcherDesk') : null,
    sharerGcyc: groups.sharer?.gcyc == null ? null : Math.round((groups.sharer.gcyc + (groups.sharerDesk?.gcyc ?? 0)) * 1000) / 1000,
    cpu: groups,
    ginst: await instr,
    send: share ? sendFigures(s0, s1, secs) : null,
    watch: share && watcher ? watchFigures(w0, w1, secs) : null,
    portalFps: opt['count-frames'] ? r1((p1 - p0) / secs) : null,
    page: metricFigures(m0, m1, secs),
    noiseMode: s1.noise, mic: s1.mic, ice: s1.ice, idleCapture: s1.idle,
    load: r1(loadavg()[0]),
    mhz: Math.round(clocks.reduce((x, y) => x + y, 0) / clocks.length),
    otherCores,
    gl,
    wake,
    errors: [...sharer.errors, ...(watcher?.errors ?? [])],
  };
  // A share that barely sent anything is not a result.
  const least = ['still', 'bursts', 'dot'].includes(opt.content) ? 0 : (opt.content === 'video' ? Math.min(30, shareFps) : shareFps) * 0.6;
  result.suspect = !!(share && watchers && opt.panel === 'shown' && result.send.encodedFps < least);

  if (!opt['json-only']) {
    console.log(`\n${opt.side} side, ${result.case.browser}, ${share ? opt.preset : 'no share'}, ${opt.content}, ${watchers} watching, noise ${s1.noise} (mic ${s1.mic}), preview ${opt.preview}, tab ${opt.tab}, panel ${opt.panel}, ${secs.toFixed(0)} s, load ${result.load}, cpus ${opt.cpus} at ${result.mhz} MHz, browsers told ${cores || 'the real number of'} cores`);
    console.log(`${'group'.padEnd(12)}${'process'.padEnd(26)}${'CPU %'.padStart(7)}  busy threads`);
    for (const [group, g] of Object.entries(groups)) {
      const engines = Object.entries(g.gpu).map(([k, v]) => `${k} ${v}%`).join(' ');
      console.log(`${group.padEnd(12)}${'all'.padEnd(26)}${String(g.total).padStart(7)}  ${g.gcyc == null ? '' : `${g.gcyc} Gcyc/s  `}${engines ? `GPU ${engines}` : ''}`);
      for (const [name, q] of Object.entries(g.procs).sort((x, y) => y[1].cpu - x[1].cpu)) {
        if (q.cpu < 0.7) continue;
        console.log(`${''.padEnd(12)}${name.padEnd(26)}${String(q.cpu).padStart(7)}  ${Object.entries(q.threads).slice(0, 8).map(([k, v]) => `${k} ${v}`).join(', ')}`);
      }
    }
    console.log(`sharer total ${result.sharerTotal} (${result.sharerGcyc} Gcyc/s)  watcher total ${result.watcherTotal ?? '-'}  other load ${otherCores} cores${result.suspect ? '  SUSPECT: too few frames' : ''}`);
    if (result.send) console.log(`send  ${JSON.stringify(result.send)}`);
    if (result.watch) console.log(`watch ${JSON.stringify(result.watch)}`);
    if (result.wake) console.log(`wake  ${JSON.stringify(result.wake)}`);
    if (result.portalFps !== null) console.log(`portal frames/s ${result.portalFps}`);
    if (Object.keys(result.page).length) console.log(`page  ${JSON.stringify(result.page)}`);
    if (result.ginst) console.log(`${opt.side} side, G instructions/s ${JSON.stringify(result.ginst)}`);
    console.log(`gl    ${gl}`);
    if (result.errors.length) console.log(`errors ${result.errors.slice(0, 5).join(' | ')}`);
  }
  console.log(JSON.stringify(result));
} catch (e) {
  if (!(e instanceof Done)) throw e;
} finally {
  await Promise.race([Promise.all(browsers.map((b) => b.close().catch(() => {}))), sleep(8000)]);
  await stop();
}
process.exit(0);
