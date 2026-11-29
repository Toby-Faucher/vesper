import type { DspOut } from './dsp-handler';
import type { PipelineStats } from './denoise-core';
import { isEngine, type DenoiseMode, type Engine } from './mode';
import type { AudioSettings } from './settings';
import { deviceGone } from '../devices';
import { captureContext } from './context';
import { SILENT_RMS } from './mic-silence';
import workletUrl from './denoise.worklet.ts?worker&url';

export interface CaptureDeps {
  getUserMedia(c: MediaStreamConstraints): Promise<MediaStream>;
  /** Called synchronously by createCapture, so call createCapture inside the user gesture. */
  createContext(): AudioContext;
  createWorkletNode(ctx: AudioContext): Promise<AudioWorkletNode>;
  createWorker(): Worker;
  readyTimeoutMs: number;
  /** Initial track state: false when PTT/mute must start silent. */
  startLive: boolean;
  now(): number;
  /** Called when the saved mic is gone and the default mic is used instead; the capture then forgets the saved id. */
  onMicFallback?(): void;
}

/** The mic passes through (with the browser's filter) while the model loads, and a slow first download can take longer than 5 s. */
export const READY_TIMEOUT_MS = 20_000;
/** The status while DeepFilterNet loads: the browser filter is on meanwhile, and goes off when the model takes over. */
export const LOADING = 'loading, browser filter until then';
/** The second, unfiltered track of the mic (Chromium) must answer within this, or the filtered one stays. */
export const REOPEN_TIMEOUT_MS = 3000;
/** The second track must show any sound above digital silence within this before the graph moves to it. */
export const CHECK_MS = 1500;
/** Worklet reports (500 ms each) of digital silence from the reopened mic before the filtered track comes back. */
export const SILENT_REPORTS = 4;
const SILENT_WHY = 'reopened mic was silent';
export const SWAP_SKIPPED = `swap skipped: ${SILENT_WHY}`;
const rmsOf = (b: Float32Array) => Math.sqrt(b.reduce((a, v) => a + v * v, 0) / b.length);
// Kept for the page session, so the swap is not tried again (and cannot ping-pong) once a reopened mic was silent.
let swapSkipped = false;
/** For tests. */
export const forgetSwapSkip = () => void (swapSkipped = false);

const modules = new WeakMap<BaseAudioContext, Promise<void>>();
const browserDeps: CaptureDeps = {
  getUserMedia: (c) => navigator.mediaDevices.getUserMedia(c),
  createContext: captureContext,
  createWorkletNode: async (ctx) => {
    if (!modules.has(ctx)) modules.set(ctx, ctx.audioWorklet.addModule(workletUrl));
    await modules.get(ctx);
    return new AudioWorkletNode(ctx, 'vesper-denoise', {
      numberOfInputs: 1, numberOfOutputs: 1, outputChannelCount: [1], channelCount: 1, channelCountMode: 'explicit',
    });
  },
  createWorker: () => new Worker(new URL('./dsp.worker.ts', import.meta.url), { type: 'module' }),
  readyTimeoutMs: READY_TIMEOUT_MS,
  startLive: true,
  now: () => performance.now(),
};

type Pipe = {
  mode: DenoiseMode; track: MediaStreamTrack; raw: MediaStreamTrack; stop(): void; set?(s: AudioSettings): void; status?: string;
  /** The denoised signal before the sent track's mute gate (deepfilter and rnnoise): what the muted speech check reads. */
  tap?: AudioNode;
  /** How the browser filter went off at ready: applied-constraints, reopened, or why it did not. */
  swap?: string;
  stats?: PipelineStats;
  statsAt?: number;
};
/** pipeline is null outside deepfilter and rnnoise mode or before the worklet's first report (every 500 ms). */
export interface CaptureStats {
  pipeline: PipelineStats | null;
  /** ms since that snapshot arrived; a growing age means the worklet stopped running. null with no pipeline. */
  ageMs: number | null;
  /** readyState and muted of the raw mic track; enabled is the sent track's mute gate. opens: getUserMedia calls that
   * answered with a mic in this capture. swap: how the browser filter went off at ready ('none' when not tried). */
  mic: { readyState: MediaStreamTrackState; muted: boolean; enabled: boolean; settings: MicSettings; opens: number; swap: string };
  context: { state: AudioContextState; sampleRate: number };
}
/** The raw track's getSettings() without deviceId (it identifies the hardware). */
export type MicSettings = Pick<MediaTrackSettings, 'sampleRate' | 'channelCount' | 'echoCancellation' | 'noiseSuppression' | 'autoGainControl'> & { latency?: number };
const MUTE_GRACE_MS = 3000;
const stopAll = (m: MediaStream) => m.getTracks().forEach((t) => t.stop());

/**
 * deepfilter and rnnoise: mic -> gain -> AudioWorklet <-MessageChannel-> DSP worker, gain -> worklet, worklet -> MediaStreamDestination.
 * Inside the worklet (dynamics.ts): a soft limiter on the boosted input (only with a boost) before the denoiser, and the optional noise gate
 * (settings.vad.gate, at the level marker) on the denoised output. Neither exists in browser or off mode.
 * The boost sits before the denoiser, so the model and the worklet's input meter (and the mic-silent banner) see the boosted signal.
 * Digital silence stays silent at any gain, so the banner means what it did.
 * browser/off: the raw mic track, so the fallback does not depend on the AudioContext or worklet.
 * `stream` is stable; its one track is swapped (and replaceTrack'd on the sender) when the mode changes.
 */
export async function createCapture(s: AudioSettings, deps: Partial<CaptureDeps> = {}) {
  const d = { ...browserDeps, ...deps };
  const ctx = d.createContext();
  void ctx.resume().catch(() => {}); // Firefox rejects it if close() comes first
  // The browser can suspend the context (device change, OS audio session): the graph would stop, so ask it to run again.
  ctx.onstatechange = () => {
    if (!closed && ctx.state !== 'running' && ctx.state !== 'closed') void ctx.resume().catch(() => {});
  };
  const stream = new MediaStream();
  const cbs: ((m: DenoiseMode, reason: string) => void)[] = [];
  const statCbs = new Set<(s: CaptureStats) => void>();
  let last: [DenoiseMode, string] | null = null; // replayed to late subscribers
  let pipe: Pipe | null = null;
  let sender: RTCRtpSender | null = null;
  let gen = 0;
  let closed = false;
  let live = d.startLive; // applied to every new track, so mute/PTT survive swaps and rebuilds
  let opens = 0;

  // deepfilter and rnnoise ask with the browser filter on (while the model loads); `deep` asks again without it once the model is ready.
  const ask = (mode: DenoiseMode, id: string | null, ns: ConstrainBoolean = mode !== 'off') =>
    d.getUserMedia({
      audio: {
        echoCancellation: true,
        noiseSuppression: ns,
        autoGainControl: s.autoGain,
        channelCount: 1,
        sampleRate: 48000,
        ...(id ? { deviceId: { exact: id } } : {}),
      },
    }).then((m) => (opens++, m));
  // A saved id can be gone (unplugged, another profile, Firefox new ids after a permission change): try the default mic
  // once. Any other error, a denial above all, is not retried.
  async function mic(mode: DenoiseMode) {
    const id = s.micId;
    if (!id) return ask(mode, null);
    try {
      return await ask(mode, id);
    } catch (e) {
      if (!deviceGone(e)) throw e;
      const m = await ask(mode, null);
      // Not when another mic was picked while this ran: that choice stands (and its own build follows).
      if (s.micId === id) {
        s = { ...s, micId: null };
        d.onMicFallback?.();
      }
      return m;
    }
  }

  /**
   * The raw mic can end under us (permission revoked, default device unplugged, OS reclaim): drop the pipe and
   * report it. A mute that outlasts MUTE_GRACE_MS is reported too but the pipe is kept, since it may come back.
   */
  function watch(raw: MediaStreamTrack, me: () => Pipe | undefined) {
    let t: ReturnType<typeof setTimeout> | undefined;
    let before: [DenoiseMode, string] | null = null;
    const current = () => !closed && !!me() && pipe === me();
    raw.onended = () => {
      if (!current()) return;
      pipe!.stop();
      pipe = null;
      notify('off', 'microphone lost: ended');
    };
    raw.onmute = () => {
      clearTimeout(t);
      t = setTimeout(() => {
        if (!raw.muted || !current()) return;
        before = last;
        notify(pipe!.mode, 'microphone lost: muted by the system');
      }, MUTE_GRACE_MS);
    };
    raw.onunmute = () => {
      clearTimeout(t);
      if (before && current()) notify(...before);
      before = null;
    };
    return () => {
      clearTimeout(t);
      raw.onended = raw.onmute = raw.onunmute = null;
    };
  }

  async function plain(mode: DenoiseMode): Promise<Pipe> {
    const m = await mic(mode);
    const unwatch = watch(m.getAudioTracks()[0], () => me);
    const t = m.getAudioTracks()[0];
    const me: Pipe = { mode, track: t, raw: t, stop: () => (unwatch(), stopAll(m)) };
    return me;
  }

  // RNNoise runs in the same graph, without the input boost, the limiter and the gate (DeepFilterNet only, like the UI says).
  async function deep(engine: Engine): Promise<Pipe> {
    if (ctx.sampleRate !== 48000) throw new Error(`AudioContext runs at ${ctx.sampleRate} Hz, the denoiser needs 48000`);
    const boost = (n: AudioSettings) => (engine === 'deepfilter' ? n.inputBoostDb : 0);
    let m = await mic(engine);
    let me: Pipe | undefined;
    let unwatch = watch(m.getAudioTracks()[0], () => me);
    let dead = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let node: AudioWorkletNode | undefined;
    let worker: Worker | undefined;
    let ready = false;
    let silent = -1; // silent reports since the reopen; -1 when not watching
    let held: { m: MediaStream; src: MediaStreamAudioSourceNode } | undefined; // the filtered track, kept running until the reopened one is proven
    const nodes: AudioNode[] = [];
    let out: MediaStreamAudioDestinationNode | undefined;
    const stop = () => {
      dead = true;
      clearTimeout(timer);
      unwatch();
      worker?.terminate();
      node?.port.postMessage({ type: 'stop' });
      nodes.forEach((n) => n.disconnect());
      stopAll(m);
      release();
      if (out) stopAll(out.stream);
    };
    function release() {
      held?.src.disconnect();
      if (held) stopAll(held.m);
      held = undefined;
    }
    const fail = (reason: string) => {
      if (dead) return;
      dead = true;
      void switchTo('browser', reason).catch(lost);
    };
    try {
      node = await d.createWorkletNode(ctx);
      let src = ctx.createMediaStreamSource(m);
      const gain = ctx.createGain();
      gain.gain.value = 10 ** (boost(s) / 20);
      out = ctx.createMediaStreamDestination();
      nodes.push(src, gain, node);
      src.connect(gain).connect(node).connect(out);
      const w = (worker = d.createWorker());
      const n = node;
      const set = () => w.postMessage({ type: 'set', atten: s.attenDb, beta: s.postFilter });
      // The limiter only with a boost: at 0 dB the default path stays bit-identical to the mic.
      const dyn = () => n.port.postMessage({ type: 'dynamics', limit: boost(s) > 0, gate: s.vad.gate && engine === 'deepfilter', thresholdDb: s.vad.thresholdDb });
      dyn(); // before the model is ready too: the passthrough is limited and the boost already applies
      timer = setTimeout(() => fail(`denoiser not ready after ${d.readyTimeoutMs / 1000} s`), d.readyTimeoutMs);
      w.onmessage = ({ data }: MessageEvent<DspOut>) => {
        if (data.type === 'error') return fail(`denoiser error: ${data.message}`);
        if (data.type !== 'ready' || ready) return;
        ready = true;
        clearTimeout(timer);
        const ch = new MessageChannel(); // audio frames flow worklet <-> worker, never via this thread
        w.postMessage({ type: 'port' }, [ch.port1]);
        n.port.postMessage({ type: 'port' }, [ch.port2]);
        set(); // settings may have changed while the model loaded
        me!.status = !s.noiseSuppression && swapSkipped ? SWAP_SKIPPED : '';
        if (me!.status) me!.swap = 'skipped: earlier this session';
        if (!s.noiseSuppression && !swapSkipped) void unfiltered().catch((e) => skip(msg(e)));
        if (pipe === me) notify(engine, me!.status);
      };
      const skip = (why: string) => {
        me!.status = `swap skipped: ${why}`;
        me!.swap = `skipped: ${why}`;
        if (pipe === me) notify(engine, me!.status);
      };
      // DeepFilterNet takes over at ready, so the browser filter goes off and the two never stack. Nothing depends on a
      // second getUserMedia working (Edge on Windows was seen to hand back a live track of zeros): the filtered track keeps
      // running and feeding the graph until the other one has shown sound, and comes back if it does not.
      const unfiltered = async () => {
        const t = m.getAudioTracks()[0];
        // Firefox applies this live. Chromium rejects an exact false (OverconstrainedError) or keeps the filter, tried 2026-11-02.
        const ok = await t.applyConstraints({ ...t.getConstraints(), noiseSuppression: { exact: false } }).then(() => true, () => false);
        if (dead) return;
        if (ok && t.getSettings().noiseSuppression !== true) return void (me!.swap = 'applied-constraints');
        const heard = (me!.stats?.inputRms ?? 1) >= SILENT_RMS; // no report yet counts as sound
        let next: MediaStream;
        try {
          next = await second();
        } catch (e) {
          return skip(`the mic did not reopen without the browser filter: ${msg(e)}`);
        }
        if (dead) return stopAll(next);
        const s2 = ctx.createMediaStreamSource(next);
        if (!(await loud(s2)) || dead) {
          s2.disconnect();
          stopAll(next);
          if (dead) return;
          if (heard) swapSkipped = true;
          return skip(SILENT_WHY);
        }
        s2.connect(gain);
        src.disconnect();
        held = { m, src };
        move(next, s2);
        me!.swap = 'reopened';
        if (heard) silent = 0; // the filtered track stays held until a worklet report has sound
        else release();
      };
      const move = (next: MediaStream, n: MediaStreamAudioSourceNode) => {
        nodes[0] = src = n;
        m = next;
        unwatch();
        unwatch = watch(next.getAudioTracks()[0], () => me);
        me!.raw = next.getAudioTracks()[0];
      };
      // Chromium gives a second track of the same mic its own unfiltered source while the first runs only for an exact false.
      const second = async () => {
        const id = m.getAudioTracks()[0].getSettings().deviceId ?? null;
        const asked = ask(engine, id, { exact: false });
        let timer: ReturnType<typeof setTimeout> | undefined;
        const late = new Promise<never>((_, no) => (timer = setTimeout(() => no(new Error(`no answer in ${REOPEN_TIMEOUT_MS / 1000} s`)), REOPEN_TIMEOUT_MS)));
        return Promise.race([asked, late]).catch((e) => {
          void asked.then(stopAll, () => {}); // a late answer is not used
          throw e;
        }).finally(() => clearTimeout(timer));
      };
      // Any level above digital silence within CHECK_MS: a real mic's own noise is enough, no speech needed. The longest
      // analyser window (0.68 s) polled every 100 ms misses nothing in between (Chromium's fake mic beeps between zeros).
      const loud = async (n: AudioNode) => {
        const a = ctx.createAnalyser();
        a.fftSize = 32768;
        n.connect(a);
        const b = new Float32Array(a.fftSize);
        let heard = false;
        for (let i = 0; i <= CHECK_MS / 100 && !dead && !heard; i++) {
          if (i) await new Promise((r) => setTimeout(r, 100));
          a.getFloatTimeDomainData(b);
          heard = rmsOf(b) >= SILENT_RMS;
        }
        n.disconnect(a);
        return heard;
      };
      // The reopened track went silent right after the move: the held filtered track feeds the graph again. No new getUserMedia.
      const silentCheck = (rms: number) => {
        if (silent < 0 || !held) return; // a late report after stop() finds nothing held
        if (rms >= SILENT_RMS) return void ((silent = -1), release());
        if (++silent < SILENT_REPORTS) return;
        silent = -1;
        swapSkipped = true;
        const h = held!;
        held = undefined;
        h.src.connect(gain);
        src.disconnect();
        stopAll(m);
        move(h.m, h.src);
        if (h.m.getAudioTracks()[0].readyState === 'ended') return fail('the reopened mic was silent and the first one ended');
        skip(SILENT_WHY);
      };
      w.onerror = (e) => fail(`denoiser worker failed: ${e.message ?? ''}`);
      n.port.onmessage = ({ data }: MessageEvent<{ type: 'error'; message: string } | ({ type: 'stats' } & PipelineStats)>) => {
        if (data.type !== 'stats') return fail(data.message);
        const { type: _, ...stats } = data;
        me!.stats = stats;
        silentCheck(stats.inputRms);
        me!.statsAt = d.now();
        const snap = pipe === me ? getStats() : null;
        if (snap) statCbs.forEach((cb) => cb(snap));
      };
      w.postMessage({ type: 'init', engine, modelUrl: '/dsp/model.tar.gz', atten: s.attenDb, beta: s.postFilter });
      me = {
        mode: engine,
        status: s.noiseSuppression ? 'loading' : LOADING, // with the filter on top it stays on after loading too
        track: out.stream.getAudioTracks()[0],
        raw: m.getAudioTracks()[0],
        tap: node,
        stop,
        set: (n) => {
          gain.gain.value = 10 ** (boost(n) / 20);
          dyn();
          if (ready) set();
        },
      };
      return me;
    } catch (e) {
      stop();
      throw e;
    }
  }

  // The muted speech check (muted-speech.ts) listens here, beside the sent path, so mute stays a plain mute gate and nothing
  // is sent. deepfilter and rnnoise: an analyser on the worklet's output, the denoised voice, which keeps running while
  // muted. browser and off send the raw track itself, which the mute gate silences, so a clone of it is measured.
  let ear: { pipe: Pipe; src?: AudioNode; clone?: MediaStreamTrack; a: AnalyserNode; buf: Float32Array<ArrayBuffer> } | null = null;
  function unhear() {
    if (!ear) return;
    (ear.src ?? ear.pipe.tap)?.disconnect(ear.a);
    ear.clone?.stop();
    ear = null;
  }
  /** The RMS of the last 85 ms of what the mic hears, or null without a mic. Starts listening; unhear() stops. */
  function hear(): number | null {
    if (!pipe || closed) return unhear(), null;
    if (ear?.pipe !== pipe) {
      unhear();
      const a = ctx.createAnalyser();
      a.fftSize = 4096;
      const clone = pipe.tap ? undefined : pipe.raw.clone();
      if (clone) clone.enabled = true; // a clone copies `enabled`, and the mute gate has turned the raw track off
      const src = clone ? ctx.createMediaStreamSource(new MediaStream([clone])) : undefined;
      (src ?? pipe.tap)!.connect(a);
      ear = { pipe, src, clone, a, buf: new Float32Array(a.fftSize) };
    }
    ear.a.getFloatTimeDomainData(ear.buf);
    return rmsOf(ear.buf);
  }

  function getStats(): CaptureStats | null {
    if (!pipe || closed) return null;
    const { raw, track } = pipe;
    return {
      pipeline: pipe.stats ?? null,
      ageMs: pipe.statsAt === undefined ? null : d.now() - pipe.statsAt,
      mic: {
        readyState: raw.readyState, muted: raw.muted, enabled: track.enabled, opens, swap: pipe.swap ?? 'none',
        settings: (({ sampleRate, channelCount, echoCancellation, noiseSuppression, autoGainControl, latency }) => ({
          sampleRate, channelCount, echoCancellation, noiseSuppression, autoGainControl, latency,
        }))(raw.getSettings() as MediaTrackSettings & { latency?: number }),
      },
      context: { state: ctx.state, sampleRate: ctx.sampleRate },
    };
  }

  const msg = (e: unknown) => (e instanceof Error ? e.message : String(e));
  const lost = (e: unknown) => notify('off', `microphone lost: ${(e as Error)?.name ?? 'Error'}: ${msg(e)}`);
  // The boost gain node exists only in the deepfilter graph.
  const note = (m: DenoiseMode, r: string) =>
    m !== 'deepfilter' && s.inputBoostDb > 0 ? (r ? `${r}; ` : '') + 'input boost applies only in deepfilter mode' : r;
  const notify = (m: DenoiseMode, reason: string) => {
    last = [m, reason];
    cbs.forEach((cb) => cb(m, note(m, reason)));
  };

  /** Rejects only when there is no current pipeline (initial start); later failures are surfaced via notify. */
  async function switchTo(mode: DenoiseMode, reason: string) {
    const g = ++gen;
    const stale = () => g !== gen || closed;
    let next: Pipe;
    try {
      try {
        next = isEngine(mode) ? await deep(mode) : await plain(mode);
      } catch (e) {
        if (!isEngine(mode)) throw e;
        reason = `denoiser unavailable: ${msg(e)}`;
        next = await plain('browser');
      }
    } catch (e) {
      if (!pipe) throw e;
      if (stale()) return;
      pipe.stop();
      pipe = null;
      return lost(e);
    }
    if (stale()) return next.stop();
    const prev = stream.getAudioTracks()[0];
    next.track.enabled = live;
    if (sender) {
      try {
        await sender.replaceTrack(next.track);
      } catch (e) {
        next.stop(); // the sender still uses the old track, so keep it running
        return notify(pipe?.mode ?? mode, `track swap failed: ${msg(e)}`);
      }
      if (stale()) return next.stop();
    }
    const old = pipe;
    pipe = next;
    if (prev) stream.removeTrack(prev);
    stream.addTrack(next.track);
    old?.stop();
    notify(next.mode, next.status ?? reason);
  }

  try {
    await switchTo(s.mode, '');
  } catch (e) {
    void ctx.close().catch(() => {});
    throw e;
  }

  return {
    stream,
    setSender(snd: RTCRtpSender) {
      sender = snd;
      const cur = stream.getAudioTracks()[0];
      if (snd.track !== cur) snd.replaceTrack(cur).catch((e) => notify(last?.[0] ?? s.mode, `track swap failed: ${msg(e)}`));
    },
    /** Mute / push-to-talk gate: applies to the current track and every future one. */
    setLive(v: boolean) {
      live = v;
      stream.getAudioTracks().forEach((t) => (t.enabled = v));
    },
    setSettings(n: AudioSettings) {
      const rebuild =
        !pipe || n.mode !== s.mode || n.micId !== s.micId || n.noiseSuppression !== s.noiseSuppression || n.autoGain !== s.autoGain;
      const boostChanged = n.inputBoostDb !== s.inputBoostDb;
      s = n;
      if (rebuild) void switchTo(n.mode, '').catch(lost);
      else pipe?.set?.(n);
      if (!rebuild && boostChanged && last) notify(...last);
    },
    /**
     * After the mic ended (or the system muted it): get the mic again and build the graph anew, in the same call (the
     * sender's track is replaced). A saved mic that is gone falls back to the default one, as at the start. A failure is
     * reported through onModeChange as `microphone lost: ...`. Resolves true when a mic runs again. skipSwap keeps the
     * browser filter on after the model loads, for the rest of the session.
     */
    async retry(skipSwap = false): Promise<boolean> {
      if (skipSwap) swapSkipped = true; // "no sound" in a call: the swap is the one known suspect
      // The old track goes first: while it runs, Chromium hands the new request the same (maybe silent) source.
      pipe?.stop();
      pipe = null;
      await switchTo(s.mode, '').catch(lost);
      return !!pipe;
    },
    /** The latest snapshot, or null when there is no pipeline. */
    getStats,
    hear,
    unhear,
    /** Called with each new snapshot from the worklet (deepfilter and rnnoise mode only). Returns an unsubscribe function. */
    onStats(cb: (s: CaptureStats) => void) {
      statCbs.add(cb);
      return () => void statCbs.delete(cb);
    },
    onModeChange(cb: (m: DenoiseMode, reason: string) => void) {
      cbs.push(cb);
      if (last) cb(last[0], note(...last));
    },
    close() {
      closed = true;
      gen++;
      unhear();
      pipe?.stop();
      pipe = null;
      void ctx.close().catch(() => {});
    },
  };
}

export type Capture = Awaited<ReturnType<typeof createCapture>>;
