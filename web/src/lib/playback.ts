import { effectiveGain, isSpeaking, shareVolumeKey } from './volume';
import type { LevelState } from './level';

type Node = { gain?: GainNode; level?: GainNode; limit?: DynamicsCompressorNode; ls?: LevelState; analyser: AnalyserNode; src: MediaStreamAudioSourceNode; el?: HTMLAudioElement };

// Chrome only pulls remote WebRTC audio when the stream is also attached to a media element.
function pulled(stream: MediaStream): HTMLAudioElement {
  const el = new Audio();
  el.muted = true;
  el.srcObject = stream;
  void el.play().catch(() => {});
  return el;
}
function unpull(el: HTMLAudioElement): void {
  el.pause();
  el.srcObject = null;
}

/**
 * One AudioContext; per stream: source -> level -> gain -> limit -> destination, plus an analyser for the speaking ring. `level` is
 * the "Even out voices" gain (1 when off), under the manual volume in `gain`. `limit` keeps a loud word at a high volume from
 * clipping.
 */
export class Playback {
  private ctx: AudioContext;
  private nodes = new Map<string, Node>();
  private volumes = new Map<string, number>();
  private shares = new Map<string, { src: MediaStreamAudioSourceNode; gain: GainNode; el: HTMLAudioElement }>();
  private quiet: ReadonlySet<string> = new Set();
  private deafened = false;
  private buf = new Float32Array(1024);
  private levelling = false;
  private lv?: typeof import('./level'); // the levelling math, loaded when it is first turned on
  private lastTick = 0;
  private clips = new WeakMap<ArrayBuffer, Promise<AudioBuffer>>(); // decoded soundboard clips, per file

  constructor(volumes: Map<string, number>, ctx: AudioContext = new AudioContext()) {
    this.volumes = volumes;
    this.ctx = ctx;
    // Firefox rejects a pending resume when the context closes first (a join that fails at once): nothing to do then.
    void ctx.resume().catch(() => {});
  }

  private tap(stream: MediaStream) {
    const src = this.ctx.createMediaStreamSource(stream);
    const analyser = this.ctx.createAnalyser();
    analyser.fftSize = 1024;
    src.connect(analyser);
    return { src, analyser };
  }

  /** Local mic: analysed only, never played back. */
  addLocal(id: string, stream: MediaStream) {
    this.nodes.set(id, this.tap(stream));
    void this.ctx.resume().catch(() => {});
  }

  addRemote(id: string, stream: MediaStream) {
    this.remove(id);
    const gain = this.ctx.createGain();
    const level = this.ctx.createGain();
    const limit = this.ctx.createDynamicsCompressor();
    limit.threshold.value = -3; // dBFS: speech at a normal volume stays below it, so only boosted peaks are touched
    limit.knee.value = 0;
    limit.ratio.value = 20;
    limit.attack.value = 0.002;
    limit.release.value = 0.1;
    const n = { ...this.tap(stream), gain, level, limit } as Node;
    n.src.connect(level).connect(gain).connect(limit).connect(this.ctx.destination);
    n.el = pulled(stream);
    this.nodes.set(id, n);
    this.apply(id);
    void this.ctx.resume().catch(() => {});
  }

  /** A share's sound: stereo, as it was sent, at its own volume. No levelling, no limiter, and it is nobody's voice. */
  addShare(id: string, stream: MediaStream) {
    this.removeShare(id);
    const src = this.ctx.createMediaStreamSource(stream);
    const gain = this.ctx.createGain();
    src.connect(gain).connect(this.ctx.destination);
    const el = pulled(stream);
    this.shares.set(id, { src, gain, el });
    this.applyShare(id);
    void this.ctx.resume().catch(() => {});
  }

  removeShare(id: string) {
    const n = this.shares.get(id);
    if (!n) return;
    n.src.disconnect();
    n.gain.disconnect();
    unpull(n.el);
    this.shares.delete(id);
  }

  private applyShare(id: string) {
    const g = this.shares.get(id)?.gain;
    if (g) g.gain.value = this.quiet.has(id) ? 0 : effectiveGain(this.volumes.get(shareVolumeKey(id)) ?? 100, this.deafened);
  }

  setShareVolume(id: string, v: number) {
    this.volumes.set(shareVolumeKey(id), v);
    this.applyShare(id);
  }
  /** Whose share sound is muted. */
  setQuiet(ids: ReadonlySet<string>) {
    this.quiet = ids;
    this.shares.forEach((_, id) => this.applyShare(id));
  }

  remove(id: string) {
    const n = this.nodes.get(id);
    if (!n) return;
    n.src.disconnect();
    n.gain?.disconnect();
    n.level?.disconnect();
    n.limit?.disconnect();
    if (n.el) unpull(n.el);
    this.nodes.delete(id);
  }

  private apply(id: string) {
    const g = this.nodes.get(id)?.gain;
    if (g) g.gain.value = effectiveGain(this.volumes.get(id) ?? 100, this.deafened);
  }

  setVolume(id: string, v: number) {
    this.volumes.set(id, v);
    this.apply(id);
  }
  /**
   * A soundboard clip (ADR 0018): straight to the output at `gain`, apart from every voice, so the voices' volume and levelling
   * never touch it. Resolves with its length in seconds once it starts.
   */
  async clip(data: ArrayBuffer, gain: number): Promise<number> {
    let p = this.clips.get(data);
    if (!p) this.clips.set(data, (p = this.ctx.decodeAudioData(data.slice(0)))); // decodeAudioData takes the buffer it is given
    const buf = await p;
    const src = this.ctx.createBufferSource();
    const g = this.ctx.createGain();
    src.buffer = buf;
    g.gain.value = gain;
    src.connect(g).connect(this.ctx.destination);
    src.onended = () => g.disconnect();
    void this.ctx.resume().catch(() => {});
    src.start();
    return buf.duration;
  }
  /** AudioContext.setSinkId is Chrome only; elsewhere the OS default output is used. */
  async setSink(id: string | null): Promise<boolean> {
    const c = this.ctx as AudioContext & { setSinkId?: (id: string) => Promise<void> };
    if (!c.setSinkId) return false;
    await c.setSinkId(id ?? '');
    return true;
  }
  setDeafened(d: boolean) {
    this.deafened = d;
    this.nodes.forEach((_, id) => this.apply(id));
    this.shares.forEach((_, id) => this.applyShare(id));
  }
  /** Off resets every person's levelling, so turning it on again starts from 0 dB. */
  setLevelling(on: boolean) {
    this.levelling = on;
    if (on && !this.lv) void import('./level').then((m) => (this.lv = m), () => {});
    for (const n of this.nodes.values()) {
      if (!n.level) continue;
      n.ls = undefined;
      n.level.gain.cancelScheduledValues(this.ctx.currentTime);
      n.level.gain.setTargetAtTime(1, this.ctx.currentTime, 0.05); // a ramp: a jump of up to 10 dB mid-call would click
    }
  }
  /** Who is speaking now. Called every 100 ms; with levelling on it also steps each person's level from the same frame. */
  speaking(): Set<string> {
    const out = new Set<string>();
    const t = this.ctx.currentTime;
    const dt = Math.min(0.2, t - this.lastTick); // a throttled background tab adapts slower, not in jumps
    this.lastTick = t;
    for (const [id, n] of this.nodes) {
      n.analyser.getFloatTimeDomainData(this.buf);
      if (isSpeaking(this.buf)) out.add(id);
      const m = this.lv;
      if (!this.levelling || !n.level || !m) continue;
      const ls = n.ls ?? m.LEVEL_START;
      const next = m.stepLevel(ls, m.rmsDb(this.buf), dt);
      if (next.gainDb !== ls.gainDb) n.level.gain.setTargetAtTime(m.dbToGain(next.gainDb), t, 0.05); // 50 ms: no zipper noise
      n.ls = next;
    }
    return out;
  }
  /** The levelling gain in dB per person, for tests. */
  levelDb(id: string): number | undefined {
    const n = this.nodes.get(id);
    return n?.level ? (n.ls?.gainDb ?? 0) : undefined;
  }
  close() {
    [...this.nodes.keys()].forEach((id) => this.remove(id));
    [...this.shares.keys()].forEach((id) => this.removeShare(id));
    void this.ctx.close().catch(() => {});
  }
}
