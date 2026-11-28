import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { RESTART_GIVE_UP_MS, RESTART_RETRY_MS, watchIce } from './ice-restart';

class FakePc extends EventTarget {
  iceConnectionState: RTCIceConnectionState = 'connected';
  set(s: RTCIceConnectionState) {
    this.iceConnectionState = s;
    this.dispatchEvent(new Event('iceconnectionstatechange'));
  }
}

function setup() {
  const pc = new FakePc();
  const net = new EventTarget();
  const ask = vi.fn();
  const lost = vi.fn();
  const w = watchIce(pc as unknown as RTCPeerConnection, ask, lost, net as unknown as Window);
  return { pc, net, ask, lost, w };
}

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

describe('watchIce', () => {
  it('asks for a restart when ICE goes disconnected, once', () => {
    const t = setup();
    t.pc.set('disconnected');
    t.pc.set('failed');
    expect(t.ask).toHaveBeenCalledTimes(1);
  });

  it('asks when the network comes back, even while ICE still looks connected', () => {
    const t = setup();
    t.net.dispatchEvent(new Event('online'));
    expect(t.ask).toHaveBeenCalledTimes(1);
  });

  it('asks again while the media is down, then gives up and calls lost once', () => {
    const t = setup();
    t.pc.set('disconnected');
    vi.advanceTimersByTime(RESTART_RETRY_MS);
    expect(t.ask).toHaveBeenCalledTimes(2);
    vi.advanceTimersByTime(RESTART_GIVE_UP_MS);
    expect(t.lost).toHaveBeenCalledTimes(1);
    const asked = t.ask.mock.calls.length;
    // Stopped after giving up: nothing more.
    t.pc.set('connected');
    t.pc.set('failed');
    vi.advanceTimersByTime(RESTART_GIVE_UP_MS * 2);
    expect(t.ask).toHaveBeenCalledTimes(asked);
    expect(t.lost).toHaveBeenCalledTimes(1);
  });

  it('stops asking once ICE is connected again, and a later outage starts afresh', () => {
    const t = setup();
    t.pc.set('disconnected');
    vi.advanceTimersByTime(RESTART_RETRY_MS / 2);
    t.pc.set('checking');
    t.pc.set('connected');
    vi.advanceTimersByTime(RESTART_GIVE_UP_MS * 2);
    expect(t.ask).toHaveBeenCalledTimes(1);
    expect(t.lost).not.toHaveBeenCalled();
    t.pc.set('disconnected');
    expect(t.ask).toHaveBeenCalledTimes(2);
  });

  it('kick asks only while the media is down', () => {
    const t = setup();
    t.w.kick();
    expect(t.ask).not.toHaveBeenCalled();
    t.pc.iceConnectionState = 'disconnected';
    t.w.kick();
    expect(t.ask).toHaveBeenCalledTimes(1);
  });

  it('stop removes the listeners and timers', () => {
    const t = setup();
    t.pc.set('disconnected');
    t.w.stop();
    t.pc.set('connected');
    t.pc.set('failed');
    t.net.dispatchEvent(new Event('online'));
    vi.advanceTimersByTime(RESTART_GIVE_UP_MS * 2);
    expect(t.ask).toHaveBeenCalledTimes(1);
    expect(t.lost).not.toHaveBeenCalled();
  });
});
