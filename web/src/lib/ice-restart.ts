// ICE restart: brings a call's media back after a network change (Wi-Fi to cellular, a VPN, a new address) or a lost
// connection, without a rejoin. The client asks with `restart_ice`; the SFU's next `offer` carries new ICE credentials,
// and answering it makes the browser gather its candidates again (RFC 8445 section 9). DTLS and the tracks stay.

/** While the media is down, ask again this often: an ask or its offer can be lost with the old network. */
export const RESTART_RETRY_MS = 5_000;
/** Restarts that have not brought the media back in this long give up: the caller joins the call again. */
export const RESTART_GIVE_UP_MS = 20_000;

type Pc = Pick<RTCPeerConnection, 'iceConnectionState' | 'addEventListener' | 'removeEventListener'>;
type Net = Pick<Window, 'addEventListener' | 'removeEventListener'>;

const up = (pc: Pc) => pc.iceConnectionState === 'connected' || pc.iceConnectionState === 'completed';
const down = (pc: Pc) => pc.iceConnectionState === 'disconnected' || pc.iceConnectionState === 'failed';

/**
 * Watches `pc` and asks for an ICE restart (`ask`) when ICE goes disconnected or failed, or the network comes back (the
 * window's `online` event). Asks again every RESTART_RETRY_MS while the media is down, and calls `lost` once if it is
 * not back within RESTART_GIVE_UP_MS of the first ask. `kick()` asks now if the media is down (a new socket after a
 * resume). `stop()` removes every listener and timer. `silent` is called once if ICE failed before it ever connected and
 * a restart then connected it.
 */
export function watchIce(
  pc: Pc,
  ask: () => void,
  lost: () => void,
  net: Net | undefined = globalThis.window,
  silent?: () => void,
): { stop: () => void; kick: () => void } {
  let connected = up(pc); // ICE has been connected at least once
  let failedFirst = false; // it was down before that
  let asking = false; // an ask of this outage went out
  let retry: ReturnType<typeof setTimeout> | undefined;
  let giveUp: ReturnType<typeof setTimeout> | undefined;
  let done = false;
  const clear = () => {
    clearTimeout(retry);
    clearTimeout(giveUp);
    retry = giveUp = undefined;
    asking = false;
  };
  const restart = () => {
    if (done) return;
    ask();
    clearTimeout(retry);
    retry = setTimeout(() => (up(pc) ? clear() : restart()), RESTART_RETRY_MS);
    if (!asking) {
      asking = true;
      giveUp = setTimeout(() => {
        if (up(pc) || done) return clear();
        stop();
        lost();
      }, RESTART_GIVE_UP_MS);
    }
  };
  const onState = () => {
    if (up(pc)) {
      const late = failedFirst && !connected;
      connected = true;
      clear();
      if (late) silent?.();
    } else if (down(pc)) {
      failedFirst ||= !connected;
      if (!asking) restart();
    }
  };
  // A new network: the old candidates may still look connected for seconds, so do not wait for ICE to notice.
  const onNetwork = () => restart();
  pc.addEventListener('iceconnectionstatechange', onState);
  net?.addEventListener('online', onNetwork);
  function stop() {
    done = true;
    clear();
    pc.removeEventListener('iceconnectionstatechange', onState);
    net?.removeEventListener('online', onNetwork);
  }
  return { stop, kick: () => down(pc) && restart() };
}
