// A slow upload for the e2e tests, without root: a UDP relay between the browsers and the server's media port. The
// server advertises the relay (VESPER_PUBLIC_HOST, VESPER_UDP_PORT_PUBLIC), each client gets its own socket towards the
// server, and what the clients send goes through one link of a set rate behind a 200 ms queue (a router's buffer): a
// datagram that would wait longer is dropped. Traffic back to the clients is not limited. The same model as the Rust
// tests' relay (crates/vesper-sfu/src/testing/link.rs).
import { createSocket } from 'node:dgram';
import { performance } from 'node:perf_hooks';

const QUEUE_MS = 200;
const HEADERS = 28; // IPv4 and UDP

const bound = (s) => new Promise((r) => s.bind(0, '127.0.0.1', () => r(s.address().port)));

/** Starts a relay to the server's UDP port `target`. `setUpKbps(0)` is no limit. */
export async function relay(target) {
  const front = createSocket('udp4');
  const port = await bound(front);
  const backs = new Map(); // client "addr:port" -> its socket towards the server
  const queue = []; // { at, buf, back }, in order
  let kbps = 0;
  let freeAt = 0;
  const stats = { passed: 0, dropped: 0 };

  front.on('message', async (buf, from) => {
    const key = `${from.address}:${from.port}`;
    let back = backs.get(key);
    if (!back) {
      back = createSocket('udp4');
      backs.set(key, back);
      back.on('message', (b) => front.send(b, from.port, from.address));
      await bound(back);
    }
    const now = performance.now();
    if (kbps === 0) {
      stats.passed++;
      back.send(buf, target, '127.0.0.1');
      return;
    }
    const start = Math.max(now, freeAt);
    if (start - now > QUEUE_MS) {
      stats.dropped++;
      return;
    }
    freeAt = start + ((buf.length + HEADERS) * 8) / kbps; // ms, as kbps is bits per ms
    queue.push({ at: freeAt, buf, back });
  });
  const tick = setInterval(() => {
    const now = performance.now();
    while (queue.length && queue[0].at <= now) {
      const { buf, back } = queue.shift();
      stats.passed++;
      back.send(buf, target, '127.0.0.1');
    }
  }, 1);

  return {
    port,
    stats,
    setUpKbps(k) {
      kbps = k;
    },
    close() {
      clearInterval(tick);
      front.close();
      for (const b of backs.values()) b.close();
    },
  };
}
