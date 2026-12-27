// A slow link for the e2e tests, without root: a UDP relay between the browsers and the server's media port. The
// server advertises the relay (VESPER_PUBLIC_HOST, VESPER_UDP_PORT_PUBLIC), each client gets its own socket towards the
// server, and what the clients send goes through one link of a set rate behind a 200 ms queue (a router's buffer): a
// datagram that would wait longer is dropped. Traffic back to the clients goes through such a link per client, free
// until `setDownKbps`. The same model as the Rust tests' relay (crates/vesper-sfu/src/testing/link.rs).
import { createSocket } from 'node:dgram';
import { performance } from 'node:perf_hooks';

const QUEUE_MS = 200;
const HEADERS = 28; // IPv4 and UDP

const bound = (s) => new Promise((r) => s.bind(0, '127.0.0.1', () => r(s.address().port)));

// One direction of a link: `take` a datagram now, `send` it when its turn comes, or drop it. 0 kbps is no limit.
function pipe(stats) {
  const queue = []; // { at, buf, send }, in order
  let freeAt = 0;
  return {
    take(buf, kbps, send) {
      const now = performance.now();
      if (kbps === 0 && queue.length === 0) {
        stats.passed++;
        send(buf);
        return;
      }
      const start = Math.max(now, freeAt);
      if (start - now > QUEUE_MS) {
        stats.dropped++;
        return;
      }
      freeAt = kbps === 0 ? start : start + ((buf.length + HEADERS) * 8) / kbps; // ms, as kbps is bits per ms
      queue.push({ at: freeAt, buf, send });
    },
    flush(now) {
      while (queue.length && queue[0].at <= now) {
        const { buf, send } = queue.shift();
        stats.passed++;
        send(buf);
      }
    },
  };
}

/** Starts a relay to the server's UDP port `target`. `setUpKbps(0)` and `setDownKbps(0)` are no limit. */
export async function relay(target) {
  const front = createSocket('udp4');
  const port = await bound(front);
  const clients = new Map(); // client "addr:port" -> { back: its socket towards the server, down: its download }
  const stats = { passed: 0, dropped: 0 }; // uploads
  const down = { passed: 0, dropped: 0 }; // downloads
  const up = pipe(stats);
  let upKbps = 0;
  let downKbps = 0;

  front.on('message', async (buf, from) => {
    const key = `${from.address}:${from.port}`;
    let c = clients.get(key);
    if (!c) {
      const back = createSocket('udp4');
      c = { back, down: pipe(down) };
      clients.set(key, c);
      back.on('message', (b) => c.down.take(b, downKbps, (x) => front.send(x, from.port, from.address)));
      await bound(back);
    }
    up.take(buf, upKbps, (x) => c.back.send(x, target, '127.0.0.1'));
  });
  const tick = setInterval(() => {
    const now = performance.now();
    up.flush(now);
    for (const c of clients.values()) c.down.flush(now);
  }, 1);

  return {
    port,
    stats,
    down,
    setUpKbps(k) {
      upKbps = k;
    },
    setDownKbps(k) {
      downKbps = k;
    },
    close() {
      clearInterval(tick);
      front.close();
      for (const c of clients.values()) c.back.close();
    },
  };
}
