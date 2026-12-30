import { afterEach, describe, expect, it, vi } from 'vitest';
import { addShareSender, joinRoom } from './join';
import type { Signaling } from './signaling';
import type { ServerMsg } from './gen/ServerMsg';

const tick = () => new Promise((r) => setTimeout(r, 0));

class FakePC extends EventTarget {
  static last: FakePC;
  iceConnectionState = 'new';
  log: string[] = [];
  active = 0;
  maxActive = 0;
  failFirst = false;
  closed = false;
  ontrack: unknown;
  remotes: { type: string; sdp: string }[] = [];
  params: { encodings: RTCRtpEncodingParameters[] } = { encodings: [{}] };
  sender = {
    track: { kind: 'audio' },
    getParameters: () => this.params,
    setParameters: async (p: { encodings: RTCRtpEncodingParameters[] }) => { this.params = p; },
  };
  video = { track: null };
  added: unknown[][] = []; // addTrack and addTransceiver calls, in order
  offered: unknown[][] = []; // `added` when the offer was made
  constructor() { super(); FakePC.last = this; }
  getSenders() { return [this.sender, this.video]; }
  addTrack(t: { kind: string }) { this.added.push(['track', t.kind]); }
  addTransceiver(kind: string, init: unknown) { this.added.push(['transceiver', kind, init]); return { sender: this.video }; }
  close() { this.closed = true; }
  async createOffer() { this.offered = [...this.added]; return { type: 'offer', sdp: 'v=0' }; }
  async createAnswer() { return { type: 'answer', sdp: 'ans' }; }
  async setLocalDescription(d: { type: string; sdp: string }) { this.log.push(`local:${d.type}`); }
  async setRemoteDescription(d: { type: string; sdp: string }) {
    this.remotes.push(d);
    if (d.type !== 'offer') return;
    this.maxActive = Math.max(this.maxActive, ++this.active);
    this.log.push(`remote:${d.sdp}`);
    await tick();
    this.active--;
    if (this.failFirst && d.sdp === 'o1') throw new Error('boom');
  }
}

function setup() {
  vi.stubGlobal('RTCPeerConnection', FakePC);
  const sent: any[] = [];
  let msg: (m: ServerMsg) => void = () => {};
  let close: () => void = () => {};
  const sig = {
    send: (m: unknown) => sent.push(m),
    onMessage: (cb: (m: ServerMsg) => void) => ((msg = cb), () => (msg = () => {})),
    onClose: (cb: () => void) => ((close = cb), () => (close = () => {})),
  } as unknown as Signaling;
  const stop = vi.fn();
  const stream = { getAudioTracks: () => [], getTracks: () => [{ stop }] } as unknown as MediaStream;
  const onError = vi.fn();
  return { sent, sig, stream, onError, stop, emit: (m: ServerMsg) => msg(m), close: () => close() };
}
const joined: ServerMsg = { type: 'joined', user_id: 'u', answer: 'a', peers: [], session: 0, ice_restart: false };
afterEach(() => vi.unstubAllGlobals());

const str0mSdp = (dir: string) =>
  ['v=0', 's=-', 't=0 0', 'm=audio 9 UDP/TLS/RTP/SAVPF 111', 'a=mid:0', `a=${dir}`,
    'a=rtpmap:111 opus/48000/2', 'a=fmtp:111 minptime=10;useinbandfec=1', ''].join('\r\n');

describe('joinRoom', () => {
  for (const dtx of [true, false]) {
    it(`tunes the server answer and sets maxBitrate at join (dtx ${dtx})`, async () => {
      const t = setup();
      const p = joinRoom(t.sig, { roomId: 1, stream: t.stream, bitrateKbps: 96, dtx });
      await tick();
      t.emit({ ...joined, answer: str0mSdp('recvonly') } as ServerMsg);
      await p;
      const ans = FakePC.last.remotes.find((d) => d.type === 'answer')!.sdp;
      const fmtp = ans.split('\r\n').find((l) => l.startsWith('a=fmtp:111 '))!.slice(11).split(';');
      expect(fmtp).toEqual(expect.arrayContaining(['maxaveragebitrate=96000', 'useinbandfec=1', 'stereo=0']));
      expect(fmtp).toContain(dtx ? 'usedtx=1' : 'usedtx=0');
      expect(ans.match(/^a=ptime:20$/gm)).toHaveLength(1);
      expect(FakePC.last.params.encodings[0]).toMatchObject({ maxBitrate: 96000, priority: 'high', networkPriority: 'high' });
    });
  }
  it('a voice priority the browser refuses does not fail the join', async () => {
    const t = setup();
    const p = joinRoom(t.sig, { roomId: 1, stream: t.stream, bitrateKbps: 64, onError: t.onError });
    await tick();
    const set = FakePC.last.sender.setParameters;
    FakePC.last.sender.setParameters = async (x) => {
      if (x.encodings[0].priority) throw new Error('no priority');
      return set(x);
    };
    t.emit(joined);
    await expect(p).resolves.toBeTruthy();
    expect(FakePC.last.params.encodings[0].maxBitrate).toBe(64000);
    expect(t.onError).not.toHaveBeenCalled();
  });
  it('offers the audio track and one send-only video transceiver, and returns its sender', async () => {
    const t = setup();
    const mic = { kind: 'audio' };
    const stream = { ...t.stream, getAudioTracks: () => [mic] } as unknown as MediaStream;
    const p = joinRoom(t.sig, { roomId: 1, stream, bitrateKbps: 64 });
    await tick();
    expect(FakePC.last.offered).toEqual([
      ['track', 'audio'],
      ['transceiver', 'video', { direction: 'sendonly', sendEncodings: [{ scalabilityMode: 'L1T3' }] }],
    ]);
    t.emit(joined);
    expect((await p).video).toBe(FakePC.last.video);
  });
  it('with share sound: a second audio m-line after the video, stereo there and for others\' shares only', async () => {
    const t = setup();
    const mline = (kind: string, mid: string, extra: string[] = []) =>
      [`m=${kind} 9 UDP/TLS/RTP/SAVPF 111`, `a=mid:${mid}`, ...(kind === 'audio' ? ['a=rtpmap:111 opus/48000/2', 'a=fmtp:111 minptime=10'] : []), ...extra];
    const sdp = (...m: string[][]) => [...['v=0', 's=-', 't=0 0'], ...m.flat(), ''].join('\r\n');
    const own = [mline('audio', '0'), mline('video', '1'), mline('audio', '2')];
    const streams: [string, string][] = [];
    const createOffer = vi.spyOn(FakePC.prototype, 'createOffer').mockImplementation(async function (this: FakePC) {
      this.offered = [...this.added];
      return { type: 'offer', sdp: sdp(...own) };
    });
    const p = joinRoom(t.sig, { roomId: 1, stream: t.stream, bitrateKbps: 64, sound: true, onRemoteStream: (id, _s, kind) => streams.push([id, kind]) });
    const pc = FakePC.last;
    await tick();
    createOffer.mockRestore();
    expect(pc.offered.map((a) => a[1])).toEqual(['video', 'audio']);
    const stereo = (s: string) => s.split(/^(?=m=)/m).slice(1).filter((x) => x.includes('stereo=1')).map((x) => x.match(/a=mid:(\S+)/)![1]);
    expect(stereo(t.sent[0].offer)).toEqual(['2']);
    t.emit({ ...joined, answer: sdp(...own) } as ServerMsg);
    const r = await p;
    expect(stereo(pc.remotes[0].sdp)).toEqual(['2']);
    // Bob's voice, screen and its sound. The browser's answer has the mids only.
    pc.createAnswer = async () => ({ type: 'answer', sdp: sdp(...own, mline('audio', '3'), mline('video', '4'), mline('audio', '5')) });
    t.emit({ type: 'offer', sdp: sdp(...own, mline('audio', '3', ['a=msid:bob x']), mline('video', '4', ['a=msid:bob-share y']), mline('audio', '5', ['a=msid:bob-share z'])) });
    await tick(); await tick();
    expect(stereo(pc.remotes[1].sdp)).toEqual(['2', '5']);
    expect(stereo(t.sent.at(-1).sdp)).toEqual(['2', '5']);
    expect([...r.soundMids]).toEqual(expect.arrayContaining(['2', '5']));
    vi.stubGlobal('MediaStream', class {});
    const on = pc.ontrack as (e: unknown) => void;
    for (const [kind, id] of [['audio', 'bob'], ['video', 'bob-share'], ['audio', 'bob-share']])
      on({ track: { kind, id: 't', addEventListener: () => {} }, streams: [{ id }] });
    expect(streams).toEqual([['bob', 'audio'], ['bob', 'video'], ['bob', 'sound']]);
  });
  it('offers the gamepad\'s channel only when asked, and one that does not wait for what was lost', async () => {
    const t = setup();
    const made: unknown[][] = [];
    const channel = {};
    Object.assign(FakePC.prototype, { createDataChannel: (...a: unknown[]) => (made.push(a), channel) });
    for (const pad of [undefined, true]) {
      const p = joinRoom(t.sig, { roomId: 1, stream: t.stream, bitrateKbps: 64, pad });
      await tick();
      t.emit(joined);
      expect((await p).pad).toBe(pad && channel);
    }
    delete (FakePC.prototype as { createDataChannel?: unknown }).createDataChannel;
    expect(made).toEqual([['pad', { ordered: false, maxRetransmits: 0 }]]);
  });
  it('tunes SFU renegotiation offers before applying them', async () => {
    const t = setup();
    const p = joinRoom(t.sig, { roomId: 1, stream: t.stream, bitrateKbps: 64 });
    await tick();
    t.emit(joined);
    await p;
    t.emit({ type: 'offer', sdp: str0mSdp('sendrecv') });
    await tick(); await tick();
    const off = FakePC.last.remotes.find((d) => d.type === 'offer')!.sdp;
    expect(off).toContain('maxaveragebitrate=64000');
    expect(off).toContain('usedtx=1');
  });

  it('serializes offers; failure does not block the next', async () => {
    const t = setup();
    const p = joinRoom(t.sig, { roomId: 1, stream: t.stream, bitrateKbps: 64, onError: t.onError });
    await tick();
    FakePC.last.failFirst = true;
    t.emit(joined);
    await p;
    t.emit({ type: 'offer', sdp: 'o1' });
    t.emit({ type: 'offer', sdp: 'o2' });
    await tick(); await tick(); await tick();
    expect(FakePC.last.maxActive).toBe(1);
    expect(t.sent.filter((m) => m.type === 'answer')).toEqual([{ type: 'answer', sdp: 'ans' }]);
    expect(FakePC.last.log.filter((l) => l.startsWith('remote:'))).toEqual(['remote:o1', 'remote:o2']);
    expect(t.onError).toHaveBeenCalledOnce();
  });
  it('answers two good offers in order', async () => {
    const t = setup();
    const p = joinRoom(t.sig, { roomId: 1, stream: t.stream, bitrateKbps: 64 });
    await tick();
    t.emit(joined);
    await p;
    t.emit({ type: 'offer', sdp: 'o1' });
    t.emit({ type: 'offer', sdp: 'o2' });
    await tick(); await tick(); await tick();
    expect(FakePC.last.maxActive).toBe(1);
    expect(t.sent.filter((m) => m.type === 'answer')).toHaveLength(2);
  });
  it('rejoin_plays_the_new_track (#45): a new track for a known id is played, alone, and the old one ending does not drop it', async () => {
    vi.stubGlobal('MediaStream', class { id = crypto.randomUUID(); constructor(public tracks: unknown[]) {} });
    const track = () => {
      const t = { kind: 'audio', readyState: 'live', ends: [] as (() => void)[], addEventListener: (_: string, f: () => void) => t.ends.push(f) };
      return t;
    };
    const end = (t: ReturnType<typeof track>) => ((t.readyState = 'ended'), t.ends.forEach((f) => f()));
    const t = setup();
    const added: [string, unknown[]][] = [];
    const ended: string[] = [];
    const p = joinRoom(t.sig, { roomId: 1, stream: t.stream, bitrateKbps: 64,
      onRemoteStream: (id, s, kind) => kind === 'audio' && added.push([id, (s as unknown as { tracks: unknown[] }).tracks]),
      onRemoteStreamEnd: (id, kind) => kind === 'audio' && ended.push(id) });
    await tick();
    t.emit(joined);
    await p;
    const ontrack = FakePC.last.ontrack as (e: unknown) => void;
    // Firefox: one MediaStream per MSID id, and a stopped m-line's ended track stays in it with no removetrack.
    const bob = { id: 'b'.repeat(32), tracks: [] as unknown[], getTracks: () => bob.tracks };
    const old = track();
    bob.tracks.push(old);
    ontrack({ track: old, streams: [bob] });
    end(old); // bob left: the SFU stopped his m-line
    const fresh = track();
    bob.tracks.push(fresh);
    ontrack({ track: fresh, streams: [bob] }); // bob is back
    end(old); // a second, late end of the old track
    expect(added).toEqual([[bob.id, [old]], [bob.id, [fresh]]]);
    expect(ended).toEqual([bob.id]);
    end(fresh);
    expect(ended).toEqual([bob.id, bob.id]);
  });
  it('a video track and an audio track for one user are both live: neither ends the other', async () => {
    vi.stubGlobal('MediaStream', class { id = crypto.randomUUID(); constructor(public tracks: unknown[]) {} });
    const track = (kind: string) => {
      const t = { kind, ends: [] as (() => void)[], addEventListener: (_: string, f: () => void) => t.ends.push(f) };
      return t;
    };
    const t = setup();
    const added: [string, string, unknown[]][] = [];
    const ended: [string, string][] = [];
    const p = joinRoom(t.sig, { roomId: 1, stream: t.stream, bitrateKbps: 64,
      onRemoteStream: (id, s, kind) => added.push([id, kind, (s as unknown as { tracks: unknown[] }).tracks]),
      onRemoteStreamEnd: (id, kind) => ended.push([id, kind]) });
    await tick();
    t.emit(joined);
    await p;
    const ontrack = FakePC.last.ontrack as (e: unknown) => void;
    const u1 = { id: 'u1' };
    const [screen, voice] = [track('video'), track('audio')];
    ontrack({ track: screen, streams: [u1] });
    ontrack({ track: voice, streams: [u1] });
    expect(added).toEqual([['u1', 'video', [screen]], ['u1', 'audio', [voice]]]);
    expect(ended).toEqual([]);
    screen.ends.forEach((f) => f());
    expect(ended).toEqual([['u1', 'video']]);
    voice.ends.forEach((f) => f());
    expect(ended).toEqual([['u1', 'video'], ['u1', 'audio']]);
  });
  it('reports post-join errors; a close after the join leaves the call to its owner', async () => {
    const t = setup();
    const p = joinRoom(t.sig, { roomId: 1, stream: t.stream, bitrateKbps: 64, onError: t.onError });
    await tick();
    t.emit({ ...joined, session: 7 });
    const r = await p;
    expect(r.session).toBe(7);
    t.emit({ type: 'error', code: 'bad_message', message: 'x' });
    expect(t.onError).toHaveBeenCalledOnce();
    expect(t.onError.mock.calls[0][0].message).not.toMatch(/bad_message/);
    expect(t.onError.mock.calls[0][0]).toMatchObject({ said: 'x' }); // the TV shows the server's own words
    t.close();
    expect(FakePC.last.closed).toBe(false); // kept for a resume; the caller closes it if the call ends
    expect(t.stop).not.toHaveBeenCalled();
  });
  it('a close before the join is answered fails it and cleans up', async () => {
    const t = setup();
    const p = joinRoom(t.sig, { roomId: 1, stream: t.stream, bitrateKbps: 64 });
    await tick();
    t.close();
    await expect(p).rejects.toThrow('The connection to the server closed.');
    expect(FakePC.last.closed).toBe(true);
    expect(t.stop).toHaveBeenCalled();
  });
  it('rebind moves offers and answers to the new socket', async () => {
    const t = setup();
    const p = joinRoom(t.sig, { roomId: 1, stream: t.stream, bitrateKbps: 64, onError: t.onError });
    await tick();
    t.emit(joined);
    const r = await p;
    const t2 = setup();
    r.rebind(t2.sig);
    t.emit({ type: 'offer', sdp: str0mSdp('sendonly') }); // the old socket: no longer the call's
    t2.emit({ type: 'offer', sdp: str0mSdp('sendonly') });
    await vi.waitFor(() => expect(t2.sent.map((m) => m.type)).toEqual(['answer']));
    expect(t.sent.map((m) => m.type)).toEqual(['join']);
    t2.emit({ type: 'error', code: 'bad_message', message: 'x' });
    expect(t.onError).toHaveBeenCalledOnce();
  });
  const ice = (s: string) => {
    FakePC.last.iceConnectionState = s;
    FakePC.last.dispatchEvent(new Event('iceconnectionstatechange'));
  };
  it('asks for an ICE restart on the call socket when the media drops, only if the server takes it', async () => {
    const old = setup();
    const p0 = joinRoom(old.sig, { roomId: 1, stream: old.stream, bitrateKbps: 64 });
    await tick();
    old.emit(joined); // an older server: no ice_restart
    (await p0).off();
    ice('disconnected');
    expect(old.sent.map((m) => m.type)).toEqual(['join']);

    const t = setup();
    const p = joinRoom(t.sig, { roomId: 1, stream: t.stream, bitrateKbps: 64 });
    await tick();
    t.emit({ ...joined, ice_restart: true });
    const r = await p;
    ice('connected');
    ice('disconnected');
    expect(t.sent.map((m) => m.type)).toEqual(['join', 'restart_ice']);
    // The socket dropped meanwhile: the ask went out on the dead one, so the resumed socket asks again.
    const t2 = setup();
    r.rebind(t2.sig);
    expect(t2.sent).toEqual([]);
    t2.emit({ type: 'resumed', peers: [] });
    expect(t2.sent.map((m) => m.type)).toEqual(['restart_ice']);
    // off() (the call ended) stops watching.
    r.off();
    ice('connected');
    ice('failed');
    expect(t2.sent).toHaveLength(1);
  });
});

describe('a call whose first ICE attempt failed', () => {
  for (const [ua, calls] of [['Mozilla/5.0 Gecko/20100101 Firefox/160.0', 1], ['Mozilla/5.0 Chrome/158.0 Safari/537.36', 0]] as const) {
    it(`calls onSilent ${calls} times once a restart connects, on ${ua.split(' ')[1]}`, async () => {
      const t = setup();
      vi.stubGlobal('navigator', { userAgent: ua });
      const onSilent = vi.fn();
      const p = joinRoom(t.sig, { roomId: 1, stream: t.stream, bitrateKbps: 64, onSilent });
      await tick();
      t.emit({ ...joined, ice_restart: true });
      const r = await p;
      for (const s of ['failed', 'connected']) {
        FakePC.last.iceConnectionState = s;
        FakePC.last.dispatchEvent(new Event('iceconnectionstatechange'));
      }
      expect(onSilent).toHaveBeenCalledTimes(calls);
      r.off();
    });
  }
});

describe('addShareSender', () => {
  it('asks for three temporal layers, and one where the browser refuses them', () => {
    const asked: unknown[] = [];
    const pc = (refuse: boolean) =>
      ({
        addTransceiver(_kind: string, init: { sendEncodings?: unknown }) {
          asked.push(init);
          if (refuse && init.sendEncodings) throw new DOMException('no', 'OperationError');
          return { sender: 'sender' };
        },
      }) as unknown as RTCPeerConnection;
    expect(addShareSender(pc(false))).toBe('sender');
    expect(addShareSender(pc(true))).toBe('sender');
    expect(asked).toEqual([
      { direction: 'sendonly', sendEncodings: [{ scalabilityMode: 'L1T3' }] },
      { direction: 'sendonly', sendEncodings: [{ scalabilityMode: 'L1T3' }] },
      { direction: 'sendonly' },
    ]);
  });
});
