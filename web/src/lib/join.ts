// Joins a voice room over the shared socket: the WebRTC offer and answer, renegotiation and the remote tracks.
// Its own file (not signaling.ts), so the socket in the first load does not carry the call code.
import type { Peer } from './gen/Peer';
import { tuneOpus, type OpusOpts } from './audio/opus';
import { applyBitrate } from './devices';
import type { ServerMsg } from './gen/ServerMsg';
import { SIGNAL_MESSAGES, type Signaling } from './signaling';
import { watchIce } from './ice-restart';
import { engineOf } from './share/ceiling';
import { SOUND_KBPS } from './share/sound';

/** A remote track: a voice, a screen, or a screen's sound. */
export type Kind = 'audio' | 'video' | 'sound';
/** The SFU gives a screen and its sound the MSID stream id `<user_id>-share`, so the browser plays the two in sync. */
const SHARE = '-share';

export async function joinRoom(
  sig: Signaling,
  opts: {
    roomId: number;
    /** Run the connectivity check (a hidden room) instead of joining `roomId`. */
    check?: boolean;
    stream: MediaStream;
    bitrateKbps: number;
    dtx?: boolean;
    /** Offer an m-line for a share's sound, which also gets us others'. Only where `hello.features` has `share_sound`. */
    sound?: boolean;
    /** Offer the data channel a gamepad goes out on (ADR 0026). Only where `hello.features` has `game`. */
    pad?: boolean;
    onError?: (e: Error) => void;
    /** `id` is the sender's user_id: their voice, their screen and its sound share it, told apart by kind. */
    onRemoteStream?: (id: string, s: MediaStream, kind: Kind) => void;
    onRemoteStreamEnd?: (id: string, kind: Kind) => void;
    /** ICE restarts did not bring the media back (see ice-restart.ts): the caller joins the call again. */
    onLost?: () => void;
    /**
     * Firefox only: the first ICE attempt failed and a restart connected it. Firefox then sends no audio or video,
     * though the call shows as connected. The caller leaves and joins again.
     */
    onSilent?: () => void;
  },
): Promise<{
  pc: RTCPeerConnection; peers: Peer[]; userId: string; off: () => void; video: RTCRtpSender;
  /** The sender of my share's sound, with `opts.sound`. */
  sound?: RTCRtpSender;
  /** The gamepad's channel, with `opts.pad`. */
  pad?: RTCDataChannel;
  /** The mids of share sound, mine and others': their stats are not a voice's. */
  soundMids: ReadonlySet<string>;
  /** The call's number for `resume` (0 from an older server: no resume). */
  session: number;
  /** Moves the call's handlers (SFU offers, errors) to a new socket, for a resume. */
  rebind: (s: Signaling) => void;
}> {
  // Browsers configure their Opus encoder from the REMOTE description, and str0m's carries only
  // minptime/useinbandfec, so remote SDP is tuned before it is applied. The local offer is tuned too
  // (cheap; it states what we want to receive).
  const voiceOpus: OpusOpts = { bitrateKbps: opts.bitrateKbps, dtx: opts.dtx ?? true, fec: true };
  const soundOpus: OpusOpts = { bitrateKbps: SOUND_KBPS, dtx: false, fec: true, stereo: true };
  const soundMids = new Set<string>();
  // The SFU's offers name each of its tracks; its answers and the browser's own SDP have only the mids.
  const tune = (sdp: string) => tuneOpus(sdp, (lines) => {
    const value = (k: string) => lines.find((l) => l.startsWith(k))?.slice(k.length);
    const mid = value('a=mid:') ?? '';
    const stream = value('a=msid:')?.split(' ')[0];
    if (stream?.endsWith(SHARE)) soundMids.add(mid);
    else if (stream && mid !== mySound) soundMids.delete(mid); // a stopped m-line can come back as a voice
    return soundMids.has(mid) ? soundOpus : voiceOpus;
  });
  let mySound: string | undefined; // my own share sound's mid
  const report = (e: unknown) => opts.onError?.(e instanceof Error ? e : new Error(String(e)));
  const pc = new RTCPeerConnection();
  opts.stream.getAudioTracks().forEach((t) => pc.addTrack(t, opts.stream));
  // The screen share's sender, with no track: a share is replaceTrack, so it never renegotiates. VP8 in three temporal
  // layers (L1T3), so the SFU can send a viewer on a slow link a half or a quarter of the frames (ADR 0016). A browser
  // without that mode refuses it: one layer, as before.
  const video = addShareSender(pc);
  // Its sound's, after it: the second audio m-line is what makes it that. Also with no track until a share has sound.
  const sound = opts.sound ? pc.addTransceiver('audio', { direction: 'sendonly' }).sender : undefined;

  // A late state of the pad is worth nothing: lost ones are not sent again, and none waits for one before it.
  const pad = opts.pad ? pc.createDataChannel('pad', { ordered: false, maxRetransmits: 0 }) : undefined;

  // Each sender's current track per kind, keyed `kind:user_id` (the SFU labels MSID with the user_id). Every new track gets
  // a stream of its own: after a rejoin Firefox reuses the MediaStream with that id and keeps the old, ended track in it.
  const live = new Map<string, MediaStreamTrack>();
  const drop = (key: string) => {
    const i = key.indexOf(':');
    if (live.delete(key)) opts.onRemoteStreamEnd?.(key.slice(i + 1), key.slice(0, i) as Kind);
  };
  pc.ontrack = (e) => {
    const t = e.track;
    const stream = e.streams[0]?.id ?? t.id;
    const share = stream.endsWith(SHARE);
    const id = share ? stream.slice(0, -SHARE.length) : stream;
    const kind: Kind = t.kind === 'video' ? 'video' : share ? 'sound' : 'audio';
    const key = `${kind}:${id}`;
    live.set(key, t);
    opts.onRemoteStream?.(id, new MediaStream([t]), kind);
    t.addEventListener('ended', () => live.get(key) === t && drop(key)); // a late end of the old track keeps the new one
  };

  let cur = sig; // the socket of the call: a resume moves it to a new one
  let chain = Promise.resolve(); // renegotiation offers must run one at a time
  const handleOffer = async (sdp: string) => {
    await pc.setRemoteDescription({ type: 'offer', sdp: tune(sdp) });
    const a = await pc.createAnswer();
    const ans = tune(a.sdp ?? '');
    await pc.setLocalDescription({ type: 'answer', sdp: ans });
    cur.send({ type: 'answer', sdp: ans });
  };

  let settled = false;
  // The socket outlives the call: off() drops this call's handlers.
  const offs: (() => void)[] = [];
  const off = () => offs.splice(0).forEach((f) => f());
  const joined = new Promise<{ answer: string; peers: Peer[]; user_id: string; session?: number; ice_restart?: boolean }>((resolve, reject) => {
    // Before the join is answered a close fails it. After, the call outlives the socket (the caller resumes it or ends it).
    offs.push(sig.onClose(() => {
      if (settled) return;
      pc.close();
      opts.stream.getTracks().forEach((t) => t.stop());
      [...live.keys()].forEach(drop);
      settled = true;
      reject(new Error('The connection to the server closed.'));
    }));
    offs.push(sig.onMessage((m) => {
      if (m.type === 'joined') {
        settled = true;
        resolve(m);
      } else if (m.type === 'error') {
        const err = Object.assign(new Error(SIGNAL_MESSAGES[m.code] ?? 'The server refused that. Try again.'), { code: m.code, said: m.message });
        if (settled) report(err);
        else {
          settled = true;
          reject(err);
        }
      } else if (m.type === 'offer') {
        chain = chain.then(() => handleOffer(m.sdp)).catch(report);
      }
    }));
  });
  joined.catch(() => {}); // surfaced by the await below

  const offer = await pc.createOffer();
  if (sound) {
    const audio = (offer.sdp ?? '').split(/^(?=m=)/m).filter((s) => s.startsWith('m=audio '));
    mySound = audio[1]?.match(/^a=mid:(\S+)/m)?.[1];
    if (mySound) soundMids.add(mySound);
  }
  const sdp = tune(offer.sdp ?? '');
  await pc.setLocalDescription({ type: 'offer', sdp });
  sig.send(opts.check ? { type: 'check', offer: sdp } : { type: 'join', room_id: opts.roomId, offer: sdp });

  const onCall = (m: ServerMsg) => {
    if (m.type === 'error') report(Object.assign(new Error(SIGNAL_MESSAGES[m.code] ?? 'The server refused that. Try again.'), { code: m.code, said: m.message }));
    else if (m.type === 'offer') chain = chain.then(() => handleOffer(m.sdp)).catch(report);
    else if (m.type === 'resumed') ice?.kick(); // an ask that went out on the dead socket is lost
  };
  let ice: ReturnType<typeof watchIce> | undefined; // set once the server says it takes restart_ice
  const rebind = (s: Signaling) => {
    off();
    cur = s;
    offs.push(s.onMessage(onCall));
  };

  try {
    const { answer, peers, user_id, session = 0, ice_restart = false } = await joined;
    await pc.setRemoteDescription({ type: 'answer', sdp: tune(answer) });
    const silent = engineOf(navigator.userAgent) === 'firefox' ? opts.onSilent : undefined;
    if (ice_restart) ice = watchIce(pc, () => cur.send({ type: 'restart_ice' }), () => opts.onLost?.(), undefined, silent);
    const audio = pc.getSenders().find((x) => x.track?.kind === 'audio');
    if (audio) {
      await applyBitrate(audio, opts.bitrateKbps).catch(report); // the SDP value is only a hint
      // Voice before a screen share on a busy link. Best effort: not every browser takes it.
      const p = audio.getParameters();
      p.encodings?.forEach((e) => (e.priority = e.networkPriority = 'high'));
      await audio.setParameters(p).catch(() => {});
    }
    const end = () => {
      ice?.stop();
      off();
    };
    return { pc, peers, userId: user_id, off: end, video, sound, pad, soundMids, session, rebind };
  } catch (e) {
    ice?.stop();
    off();
    pc.close();
    throw e;
  }
}

/** The share's send-only video transceiver, in L1T3 where the browser takes it. */
export function addShareSender(pc: RTCPeerConnection): RTCRtpSender {
  try {
    // TypeScript's DOM types do not have scalabilityMode yet (WebRTC-SVC).
    const l1t3 = { scalabilityMode: 'L1T3' } as RTCRtpEncodingParameters;
    return pc.addTransceiver('video', { direction: 'sendonly', sendEncodings: [l1t3] }).sender;
  } catch {
    return pc.addTransceiver('video', { direction: 'sendonly' }).sender;
  }
}
