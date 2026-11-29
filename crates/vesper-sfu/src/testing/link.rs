//! A slow link for tests: [`Link`] lets datagrams through at a set rate behind a router-like queue, and [`Relay`]
//! puts one between UDP peers on loopback, so a test can squeeze an upload or a download the way a real network
//! does, without root (tc netem needs it).

use std::collections::{HashMap, VecDeque};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// IPv4 and UDP headers: a datagram takes this much more of the link than its payload.
const HEADERS: usize = 28;

/// A bottleneck: datagrams leave in order at `kbps`, after waiting in a queue that holds at most `queue` of sending
/// time. One that would wait longer is dropped, as a router with a full buffer drops it. The queue's delay is what a
/// delay-based estimate (str0m's BWE, a browser's) sees first; the drops come after.
#[derive(Debug)]
pub struct Link {
    bps: u64,
    queue: Duration,
    /// When the last datagram in the queue has left.
    free_at: Option<Instant>,
    waiting: VecDeque<(Instant, Vec<u8>, SocketAddr)>,
    /// Datagrams dropped so far (queue full).
    pub dropped: u64,
    /// Datagrams through so far.
    pub passed: u64,
}

impl Link {
    pub fn new(kbps: u64, queue: Duration) -> Link {
        Link {
            bps: kbps.max(1) * 1000,
            queue,
            free_at: None,
            waiting: VecDeque::new(),
            dropped: 0,
            passed: 0,
        }
    }

    /// A new rate from now on; datagrams already queued keep their times.
    pub fn set_kbps(&mut self, kbps: u64) {
        self.bps = kbps.max(1) * 1000;
    }

    /// Queue a datagram for `to`; false if the queue is full and it was dropped.
    pub fn push(&mut self, now: Instant, data: Vec<u8>, to: SocketAddr) -> bool {
        let start = self.free_at.map_or(now, |f| f.max(now));
        if start - now > self.queue {
            self.dropped += 1;
            return false;
        }
        let bits = (data.len() + HEADERS) as u64 * 8;
        let left = start + Duration::from_nanos(bits * 1_000_000_000 / self.bps);
        self.free_at = Some(left);
        self.waiting.push_back((left, data, to));
        true
    }

    /// The next datagram that has left the link by `now`, with when it left.
    pub fn pop(&mut self, now: Instant) -> Option<(Instant, Vec<u8>, SocketAddr)> {
        if self.waiting.front()?.0 > now {
            return None;
        }
        self.passed += 1;
        self.waiting.pop_front()
    }

    /// When the next datagram leaves, if one waits.
    pub fn next_at(&self) -> Option<Instant> {
        self.waiting.front().map(|w| w.0)
    }
}

/// Rates a [`Relay`] applies, changeable while it runs. 0 is no limit.
#[derive(Debug, Default)]
struct Rates {
    up_kbps: AtomicU64,
    down_kbps: AtomicU64,
}

/// A UDP relay on loopback between clients and one server address (an SFU): clients send to [`Relay::addr`], and
/// each client gets its own socket towards the server, so the server sees one address per client. Traffic to the
/// server goes through one shared upload [`Link`], traffic back through a download one. Advertise `addr` as the
/// SFU's candidate (`SfuHandle::set_advertised`) to put it in the path.
pub struct Relay {
    pub addr: SocketAddr,
    rates: Arc<Rates>,
    stats: Arc<Mutex<[u64; 4]>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// The longest a datagram waits in a relay's link queue (a home router's buffer).
pub const RELAY_QUEUE: Duration = Duration::from_millis(200);

impl Relay {
    pub fn spawn(server: SocketAddr) -> std::io::Result<Relay> {
        let front = UdpSocket::bind("127.0.0.1:0")?;
        front.set_nonblocking(true)?;
        let addr = front.local_addr()?;
        let rates = Arc::new(Rates::default());
        let stats = Arc::new(Mutex::new([0; 4]));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (rates, stats, stop) = (rates.clone(), stats.clone(), stop.clone());
            std::thread::spawn(move || relay(front, server, &rates, &stats, &stop))
        };
        Ok(Relay {
            addr,
            rates,
            stats,
            stop,
            thread: Some(thread),
        })
    }

    /// The upload's rate (clients to the server) from now on, in kbps; 0 for no limit.
    pub fn set_up_kbps(&self, kbps: u64) {
        self.rates.up_kbps.store(kbps, Ordering::Relaxed);
    }

    /// The download's rate (server to clients) from now on, in kbps; 0 for no limit.
    pub fn set_down_kbps(&self, kbps: u64) {
        self.rates.down_kbps.store(kbps, Ordering::Relaxed);
    }

    /// Datagrams dropped so far by the upload and the download link.
    pub fn dropped(&self) -> (u64, u64) {
        let s = self.stats.lock().unwrap();
        (s[0], s[1])
    }

    /// Datagrams through so far, the upload's and the download's.
    pub fn passed(&self) -> (u64, u64) {
        let s = self.stats.lock().unwrap();
        (s[2], s[3])
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn relay(
    front: UdpSocket,
    server: SocketAddr,
    rates: &Rates,
    stats: &Mutex<[u64; 4]>,
    stop: &AtomicBool,
) {
    let mut buf = vec![0; 2048];
    // Each client's own socket towards the server, and back.
    let mut backs: HashMap<SocketAddr, UdpSocket> = HashMap::new();
    let (mut up, mut down) = (Link::new(1, RELAY_QUEUE), Link::new(1, RELAY_QUEUE));
    while !stop.load(Ordering::Relaxed) {
        let (up_kbps, down_kbps) = (
            rates.up_kbps.load(Ordering::Relaxed),
            rates.down_kbps.load(Ordering::Relaxed),
        );
        let unlimited = |kbps| if kbps == 0 { u64::MAX / 1000 } else { kbps };
        up.set_kbps(unlimited(up_kbps));
        down.set_kbps(unlimited(down_kbps));
        let now = Instant::now();
        // From clients: each datagram is queued with its client, so the upload knows whose socket sends it on.
        while let Ok((n, client)) = front.recv_from(&mut buf) {
            if let std::collections::hash_map::Entry::Vacant(e) = backs.entry(client) {
                let Ok(back) = UdpSocket::bind("127.0.0.1:0") else {
                    continue;
                };
                let _ = back.set_nonblocking(true);
                e.insert(back);
            }
            up.push(now, buf[..n].to_vec(), client);
        }
        for (client, back) in &backs {
            while let Ok((n, _)) = back.recv_from(&mut buf) {
                down.push(now, buf[..n].to_vec(), *client);
            }
        }
        while let Some((_, data, client)) = up.pop(Instant::now()) {
            if let Some(back) = backs.get(&client) {
                let _ = back.send_to(&data, server);
            }
        }
        while let Some((_, data, client)) = down.pop(Instant::now()) {
            let _ = front.send_to(&data, client);
        }
        *stats.lock().unwrap() = [up.dropped, down.dropped, up.passed, down.passed];
        std::thread::sleep(Duration::from_micros(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TO: SocketAddr = SocketAddr::V4(std::net::SocketAddrV4::new(
        std::net::Ipv4Addr::LOCALHOST,
        9,
    ));

    #[test]
    fn datagrams_leave_at_the_rate_and_a_full_queue_drops() {
        let t0 = Instant::now();
        // 972 + 28 bytes = 8000 bits: 8 ms each at 1 Mbps.
        let mut link = Link::new(1_000, Duration::from_millis(20));
        let sent: Vec<bool> = (0..5).map(|_| link.push(t0, vec![0; 972], TO)).collect();
        // Leaving at 8, 16, 24 ms: the 4th would start 24 ms out, over the 20 ms queue.
        assert_eq!(sent, [true, true, true, false, false]);
        assert_eq!(link.dropped, 2);
        assert!(link.pop(t0 + Duration::from_millis(7)).is_none());
        let (left, ..) = link.pop(t0 + Duration::from_millis(8)).unwrap();
        assert_eq!(left, t0 + Duration::from_millis(8));
        assert_eq!(link.next_at(), Some(t0 + Duration::from_millis(16)));
        // Once the queue has drained, a new datagram goes at once.
        let later = t0 + Duration::from_millis(100);
        while link.pop(later).is_some() {}
        assert!(link.push(later, vec![0; 972], TO));
        assert_eq!(link.next_at(), Some(later + Duration::from_millis(8)));
    }
}
