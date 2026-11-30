//! A jitter buffer per remote voice: Opus packets held by RTP time and played in order, after a delay that follows
//! the network ([ADR 0020](../../../docs/decisions/0020-adaptive-jitter-buffer.md)).
//!
//! The delay target is the 99th percentile of how late packets came over the last 5 s, plus 10 ms, kept between
//! 20 and 200 ms. It rises at once and falls by at most 5 ms a second. The buffer moves towards it only where nobody
//! hears it: it skips a packet or waits a packet's length only in a pause, after 200 ms of silence played ([`Quiet`]).
//! A missing packet is lost once it is due and something newer came; before that, or with nothing newer held, it is
//! waited for (concealed without moving on), as a late packet is more likely than a lost one. That is where a spike is
//! absorbed, and how the delay grows while someone talks.
//!
//! A sender that stops sending (Opus DTX in a pause, which the web app turns on, a mute, push to talk) leaves a gap
//! longer than any loss: the buffer starts again on the first packet after it, at the target, as at the start of a
//! call. Waiting out the gap would leave it that far behind, and it would skip the next words to catch up.
//!
//! Each packet's length comes from its Opus TOC byte, so 2.5 to 120 ms packets all play whole.
//! `VESPER_JITTER=fixed` brings back the 2.x buffer (`fixed.rs`) for one release.

mod fixed;
#[cfg(test)]
mod sim;

use std::collections::{BTreeMap, VecDeque};
use std::sync::OnceLock;
use std::time::Instant;

pub use fixed::Fixed;

/// 48 kHz ticks (Opus's RTP clock) in a millisecond.
const MS: i64 = 48;
/// A packet's length when its TOC byte cannot be read: 20 ms.
pub const DEFAULT_SAMPLES: usize = 960;
/// The longest Opus packet: 120 ms.
pub const MAX_SAMPLES: usize = 5760;
/// The target's bounds, and where it starts: it rises at once if the first packets need more.
pub const MIN_TARGET_MS: i64 = 20;
pub const MAX_TARGET_MS: i64 = 200;
pub const START_TARGET_MS: i64 = 40;
/// Concealment in a row past this is silence instead, while the buffer still waits. A hole this long or longer
/// before the next packet held is a gap in the stream (the sender stopped), not a loss.
const MAX_CONCEAL_MS: i64 = 100;
/// Silence played for this long (200 ms of 48 kHz samples) is a pause, where the delay may change unheard. A soft
/// sound inside a word is shorter.
pub const QUIET_HOLD: usize = 9600;
/// A missing packet with nothing newer held is waited for until it is this late; then the voice counts as stopped
/// (a mute, a long outage) and the buffer fills again.
const MAX_WAIT_MS: i64 = 400;
/// Past this much held audio the oldest packets are dropped, so the delay cannot build up without bound.
const MAX_HELD_MS: i64 = 500;
/// A packet this far from the last one (1 s) is a new stream (a rejoin, an unmute), not a late or early packet.
const RESET: u64 = 48_000;

#[derive(Debug, PartialEq, Eq)]
pub enum Pop {
    /// The next packet's Opus payload: decode and play it.
    Frame(Vec<u8>),
    /// The next packet, skipped to cut the delay in silence: decode it (the decoder stays in step) and do not play it.
    Skip(Vec<u8>),
    /// Conceal this many samples (Opus PLC): a lost packet, or a wait for a late one.
    Lost(usize),
    /// Nothing to play.
    Silent,
}

/// The number of 48 kHz samples in an Opus packet, from its TOC byte (RFC 6716, 3.1).
pub fn samples(packet: &[u8]) -> Option<usize> {
    let toc = *packet.first()?;
    let config = usize::from(toc >> 3);
    let per_frame = match config {
        0..=11 => [480, 960, 1920, 2880][config % 4], // SILK: 10, 20, 40, 60 ms
        12..=15 => [480, 960][config % 2],            // hybrid: 10, 20 ms
        _ => [120, 240, 480, 960][config % 4],        // CELT: 2.5, 5, 10, 20 ms
    };
    let frames = match toc & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => usize::from(*packet.get(1)? & 0x3f),
    };
    let n = per_frame * frames;
    (n > 0 && n <= MAX_SAMPLES).then_some(n)
}

/// How the target follows the network.
#[derive(Debug, Clone, Copy)]
pub struct Tuning {
    /// The target is this quantile of how late packets came, plus `margin_ms`.
    pub quantile: f64,
    pub margin_ms: i64,
    /// How long packets count for the estimate.
    pub window_ms: i64,
    /// How fast the target may fall.
    pub release_ms_per_s: i64,
}

impl Default for Tuning {
    fn default() -> Tuning {
        Tuning {
            quantile: 0.99,
            margin_ms: 10,
            window_ms: 5_000,
            release_ms_per_s: 5,
        }
    }
}

/// How late packets come, from their arrival and RTP times. A packet's offset is its arrival minus its RTP time;
/// the smallest offset in the window is the fastest path, and each packet's delay is its offset above that.
#[derive(Debug)]
pub struct Estimator {
    quantile: f64,
    window: i64,
    /// (arrival, offset) in ticks, oldest first.
    seen: VecDeque<(i64, i64)>,
    /// The last quantile worked out, until a packet comes.
    cached: Option<i64>,
}

impl Default for Estimator {
    fn default() -> Estimator {
        Estimator::new(&Tuning::default())
    }
}

impl Estimator {
    pub fn new(t: &Tuning) -> Estimator {
        Estimator {
            quantile: t.quantile,
            window: t.window_ms * MS,
            seen: VecDeque::new(),
            cached: None,
        }
    }

    pub fn add(&mut self, now: i64, rtp: u64) {
        self.seen.push_back((now, now - rtp as i64));
        while self.seen.front().is_some_and(|s| s.0 < now - self.window) {
            self.seen.pop_front();
        }
        self.cached = None;
    }

    /// The smallest offset in the window.
    pub fn base(&self) -> Option<i64> {
        self.seen.iter().map(|s| s.1).min()
    }

    /// The quantile of the packets' delays in the window, in ticks.
    pub fn jitter(&mut self) -> i64 {
        if let Some(j) = self.cached {
            return j;
        }
        let Some(base) = self.base() else {
            return 0;
        };
        let mut delays: Vec<i64> = self.seen.iter().map(|s| s.1 - base).collect();
        let i = ((delays.len() as f64 * self.quantile).ceil() as usize).clamp(1, delays.len()) - 1;
        let j = *delays.select_nth_unstable(i).1;
        self.cached = Some(j);
        j
    }

    fn clear(&mut self) {
        (self.seen, self.cached) = (VecDeque::new(), None);
    }
}

/// What the buffer did, for tests and the simulation.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    /// Packets that came after their turn.
    pub late: u64,
    /// Packets dropped unplayed: too much held, or too old when playing starts again.
    pub dropped: u64,
    /// Packets skipped in silence to cut the delay (the engine plays one that turns out to have sound).
    pub skipped: u64,
    /// Gaps in the stream (the sender stopped) started again after.
    pub gaps: u64,
}

#[derive(Debug)]
pub struct Adaptive {
    packets: BTreeMap<u64, Vec<u8>>,
    /// The RTP time to play next; `None` while filling.
    next: Option<u64>,
    /// The length of the last packet played, the step past a lost one.
    step: u64,
    /// Samples concealed since the last packet played.
    concealed: u64,
    /// The newest RTP time pushed, to tell a new stream.
    newest: Option<u64>,
    tuning: Tuning,
    estimator: Estimator,
    /// The delay target in ticks, and when it was last brought down.
    target: f64,
    released: Option<i64>,
    /// The first time seen: ticks count from here.
    epoch: Option<Instant>,
    pub stats: Stats,
}

impl Default for Adaptive {
    fn default() -> Adaptive {
        Adaptive::new(Tuning::default())
    }
}

impl Adaptive {
    pub fn new(tuning: Tuning) -> Adaptive {
        Adaptive {
            packets: BTreeMap::new(),
            next: None,
            step: DEFAULT_SAMPLES as u64,
            concealed: 0,
            newest: None,
            tuning,
            estimator: Estimator::new(&tuning),
            target: (START_TARGET_MS * MS) as f64,
            released: None,
            epoch: None,
            stats: Stats::default(),
        }
    }

    fn ticks(&mut self, at: Instant) -> i64 {
        let epoch = *self.epoch.get_or_insert(at);
        (at.saturating_duration_since(epoch).as_micros() as i64) * MS / 1000
    }

    /// The delay target in ms.
    pub fn target_ms(&self) -> f64 {
        self.target / MS as f64
    }

    /// A packet with RTP time `rtp` (48 kHz ticks, already unwrapped) that came at `at`.
    pub fn push(&mut self, at: Instant, rtp: u64, payload: Vec<u8>) {
        let now = self.ticks(at);
        if self.newest.is_some_and(|n| rtp.abs_diff(n) > RESET) {
            // A new stream: the old RTP times and offsets mean nothing now. The target stays: same network.
            (self.packets, self.next, self.newest) = (BTreeMap::new(), None, None);
            self.estimator.clear();
        }
        self.newest = Some(self.newest.map_or(rtp, |n| n.max(rtp)));
        // A late packet still tells how late packets come.
        self.estimator.add(now, rtp);
        if self.next.is_some_and(|n| rtp < n) {
            self.stats.late += 1;
            return; // its turn was played or concealed
        }
        self.packets.insert(rtp, payload);
        while let (Some((&first, _)), Some((&last, p))) = (
            self.packets.first_key_value(),
            self.packets.last_key_value(),
        ) {
            let from = self.next.unwrap_or(first).min(first);
            let end = last + samples(p).unwrap_or(DEFAULT_SAMPLES) as u64;
            if (end - from) as i64 <= MAX_HELD_MS * MS {
                break;
            }
            self.packets.pop_first();
            self.stats.dropped += 1;
            if self.next.is_some() {
                self.next = self.packets.keys().next().copied();
            }
        }
    }

    /// Starting again: what is well past the target is dropped, then the first packet waits for it.
    fn start(&mut self, now: i64, base: i64) -> Option<u64> {
        let delay = |rtp: u64| (now - (rtp as i64 + base)) as f64;
        while self.packets.len() > 1
            && self
                .packets
                .keys()
                .next()
                .is_some_and(|&f| delay(f) > self.target + DEFAULT_SAMPLES as f64)
        {
            self.packets.pop_first();
            self.stats.dropped += 1;
        }
        self.packets
            .keys()
            .next()
            .copied()
            .filter(|&f| delay(f) >= self.target)
    }

    /// Fast attack, slow release: the target goes up to the estimate at once and down by `release_ms_per_s`.
    fn retarget(&mut self, now: i64) {
        let want = (self.estimator.jitter() + self.tuning.margin_ms * MS)
            .clamp(MIN_TARGET_MS * MS, MAX_TARGET_MS * MS) as f64;
        let since = (now - self.released.unwrap_or(now)) as f64;
        self.released = Some(now);
        self.target = if want >= self.target {
            want
        } else {
            want.max(self.target - self.tuning.release_ms_per_s as f64 * since / 1000.0)
        };
    }

    /// The next packet's worth of audio at `at`. `quiet`: what played lately was a pause ([`Quiet::pause`]), so the
    /// delay may change unheard. The caller asks again until it has a tick's worth or gets `Silent`.
    pub fn pop(&mut self, at: Instant, quiet: bool) -> Pop {
        let now = self.ticks(at);
        self.retarget(now);
        let Some(base) = self.estimator.base() else {
            return Pop::Silent;
        };
        // How long after its fastest possible arrival a packet plays, if it plays now.
        let delay = |rtp: u64| now - (rtp as i64 + base);
        let n = match self.next {
            Some(n) => n,
            None => match self.start(now, base) {
                Some(f) => f,
                None => return Pop::Silent,
            },
        };
        let target = self.target.round() as i64;
        let off = delay(n) - target;
        let Some(p) = self.packets.remove(&n) else {
            let first = self.packets.range(n..).next().map(|(&f, _)| f);
            if first.is_some_and(|f| f - n >= (MAX_CONCEAL_MS * MS) as u64) {
                // A gap in the stream: the sender stopped. Start again on what came after it, at the target.
                (self.next, self.concealed) = (None, 0);
                self.stats.gaps += 1;
                return self.pop(at, quiet);
            }
            let newer = first.is_some();
            if !newer && delay(n) >= MAX_WAIT_MS * MS {
                (self.next, self.concealed) = (None, 0);
                return Pop::Silent;
            }
            // It is lost once it is due (the target has passed) and something newer came. Before that, or with
            // nothing newer held, it is probably late: wait for it. Waiting is also how the delay grows while
            // someone talks, when the target has just gone up.
            let lost = newer && off >= 0;
            self.next = Some(if lost { n + self.step } else { n });
            if self.concealed >= (MAX_CONCEAL_MS * MS) as u64 {
                return Pop::Silent; // concealment has faded out by now; silence until it comes
            }
            self.concealed += self.step;
            return Pop::Lost(self.step as usize);
        };
        self.concealed = 0;
        let len = samples(&p).unwrap_or(DEFAULT_SAMPLES) as u64;
        if quiet && off < -(len as i64) {
            // Too little held: wait one packet's length in silence.
            self.packets.insert(n, p);
            self.next = Some(n);
            return Pop::Lost(len as usize);
        }
        (self.next, self.step) = (Some(n + len), len);
        if quiet && off >= len as i64 && self.packets.contains_key(&(n + len)) {
            // Too much held: skip this one in silence.
            self.stats.skipped += 1;
            return Pop::Skip(p);
        }
        Pop::Frame(p)
    }
}

/// Whether what a voice played lately is a pause: [`QUIET_HOLD`] of decoded audio in a row under the speaking threshold.
/// Concealment does not count either way: it fades out whatever was said.
#[derive(Debug, Clone, Copy)]
pub struct Quiet {
    /// Quiet samples in a row; 0 after a packet with sound.
    samples: usize,
}

impl Default for Quiet {
    /// Nothing played yet counts as a pause.
    fn default() -> Quiet {
        Quiet {
            samples: QUIET_HOLD,
        }
    }
}

impl Quiet {
    /// A packet of `n` samples decoded: under the speaking threshold, or not.
    pub fn heard(&mut self, n: usize, quiet: bool) {
        self.samples = if quiet {
            self.samples.saturating_add(n)
        } else {
            0
        };
    }

    /// In a pause: the buffer may skip or wait.
    pub fn pause(&self) -> bool {
        self.samples >= QUIET_HOLD
    }

    /// The last packet decoded had sound. A skipped one that has is played after all.
    pub fn sound(&self) -> bool {
        self.samples == 0
    }
}

/// `VESPER_JITTER=fixed`: the 2.x buffer instead of the adaptive one, for one release.
pub fn fixed_from_env() -> bool {
    static FIXED: OnceLock<bool> = OnceLock::new();
    *FIXED.get_or_init(|| std::env::var("VESPER_JITTER").is_ok_and(|v| v == "fixed"))
}

#[derive(Debug)]
pub enum Jitter {
    Adaptive(Adaptive),
    Fixed(Fixed),
}

impl Default for Jitter {
    fn default() -> Jitter {
        if fixed_from_env() {
            Jitter::Fixed(Fixed::default())
        } else {
            Jitter::Adaptive(Adaptive::default())
        }
    }
}

impl Jitter {
    pub fn push(&mut self, at: Instant, rtp: u64, payload: Vec<u8>) {
        match self {
            Jitter::Adaptive(j) => j.push(at, rtp, payload),
            Jitter::Fixed(j) => j.push(rtp, payload),
        }
    }

    pub fn pop(&mut self, at: Instant, quiet: bool) -> Pop {
        match self {
            Jitter::Adaptive(j) => j.pop(at, quiet),
            Jitter::Fixed(j) => match j.pop() {
                fixed::Pop::Frame(p) => Pop::Frame(p),
                fixed::Pop::Lost => Pop::Lost(DEFAULT_SAMPLES),
                fixed::Pop::Silent => Pop::Silent,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A 20 ms CELT packet (config 31, one frame) carrying `i`.
    fn p20(i: u64) -> Vec<u8> {
        vec![31 << 3, i as u8]
    }

    /// A 10 ms CELT packet (config 30).
    fn p10(i: u64) -> Vec<u8> {
        vec![30 << 3, i as u8]
    }

    fn ms(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    /// What a pop gave: the packet's number, 254 skipped, 255 concealed, `None` silent.
    fn id(p: &Pop) -> Option<u8> {
        match p {
            Pop::Frame(f) => Some(f[1]),
            Pop::Skip(_) => Some(254),
            Pop::Lost(_) => Some(255),
            Pop::Silent => None,
        }
    }

    /// A network in time: each `(arrival ms, packet)` fed is pushed when its time comes (20 ms packets, sent every
    /// 20 ms), and `run` pops every 20 ms from `from` to `to`.
    struct Net {
        j: Adaptive,
        t0: Instant,
        arrivals: Vec<(u64, u64)>,
    }

    impl Net {
        fn new(j: Adaptive) -> Net {
            Net {
                j,
                t0: Instant::now(),
                arrivals: vec![],
            }
        }

        fn feed(&mut self, arrivals: &[(u64, u64)]) {
            self.arrivals.extend_from_slice(arrivals);
            self.arrivals.sort();
        }

        fn run(&mut self, (from, to): (u64, u64), quiet: bool) -> Vec<Option<u8>> {
            let mut got = vec![];
            for t in (from..to).step_by(20) {
                let due = self.arrivals.partition_point(|a| a.0 <= t);
                for (at, i) in self.arrivals.drain(..due) {
                    self.j.push(ms(self.t0, at), i * 960, p20(i));
                }
                got.push(id(&self.j.pop(ms(self.t0, t), quiet)));
            }
            got
        }
    }

    /// Packets `range` on time, with `late(i)` ms added (`None` lost).
    fn stream(range: std::ops::Range<u64>, late: impl Fn(u64) -> Option<u64>) -> Vec<(u64, u64)> {
        range
            .filter_map(|i| late(i).map(|l| (i * 20 + l, i)))
            .collect()
    }

    #[test]
    fn the_toc_byte_gives_the_packet_length() {
        assert_eq!(samples(&[31 << 3]), Some(960), "CELT 20 ms");
        assert_eq!(samples(&[30 << 3]), Some(480), "CELT 10 ms");
        assert_eq!(samples(&[16 << 3]), Some(120), "CELT 2.5 ms");
        assert_eq!(
            samples(&[(1 << 3) | 1]),
            Some(1920),
            "SILK 20 ms, two frames"
        );
        assert_eq!(samples(&[3 << 3]), Some(2880), "SILK 60 ms");
        assert_eq!(samples(&[14 << 3]), Some(480), "hybrid 10 ms");
        assert_eq!(
            samples(&[(31 << 3) | 3, 3]),
            Some(2880),
            "code 3: three 20 ms frames"
        );
        assert_eq!(samples(&[(31 << 3) | 3, 7]), None, "140 ms is too long");
        assert_eq!(samples(&[(31 << 3) | 3]), None, "code 3 without its count");
        assert_eq!(samples(&[]), None);
    }

    #[test]
    fn a_steady_stream_has_no_jitter() {
        let mut e = Estimator::default();
        for i in 0..200u64 {
            e.add(1000 + i as i64 * 960, i * 960);
        }
        assert_eq!(e.jitter(), 0);
        assert_eq!(e.base(), Some(1000));
    }

    #[test]
    fn the_estimate_is_the_99th_percentile_of_the_delays() {
        let mut e = Estimator::new(&Tuning {
            window_ms: 10_000,
            ..Tuning::default()
        });
        // 200 packets, packet i delayed by i ms: the 99th of 0 to 199 ms is 197 ms.
        for i in 0..200u64 {
            e.add(i as i64 * 960 + i as i64 * MS, i * 960);
        }
        assert_eq!(e.jitter(), 197 * MS);
    }

    #[test]
    fn old_packets_leave_the_estimate() {
        let mut e = Estimator::default();
        for i in 0..20u64 {
            e.add(i as i64 * 960 + 100 * MS, i * 960); // all 100 ms late, then
        }
        for i in 20..600u64 {
            e.add(i as i64 * 960, i * 960); // on time for 11.6 s
        }
        assert_eq!(e.base(), Some(0), "the late ones are gone");
        assert_eq!(e.jitter(), 0);
    }

    #[test]
    fn the_target_rises_at_once_and_falls_slowly() {
        let mut n = Net::new(Adaptive::default());
        assert_eq!(n.j.target_ms(), START_TARGET_MS as f64);
        // On time for 5 s: the target falls 5 ms a second to the floor.
        n.feed(&stream(0..250, |_| Some(0)));
        n.run((5, 5005), true);
        assert_eq!(n.j.target_ms(), MIN_TARGET_MS as f64);
        // Then every other packet 100 ms late: the target jumps once they are over 1% of the window.
        n.feed(&stream(250..300, |i| {
            Some(if i % 2 == 0 { 100 } else { 0 })
        }));
        n.run((5005, 6005), true);
        assert_eq!(n.j.target_ms(), 110.0, "99th percentile 100 ms, plus 10");
        // On time again: held while the late ones are in the 5 s window, then down 5 ms a second.
        n.feed(&stream(300..700, |_| Some(0)));
        n.run((6005, 11_005), true);
        assert_eq!(n.j.target_ms(), 110.0, "held");
        // The last late packet came at 6060 and leaves the window at 11060: 1.945 s of release by 13005.
        n.run((11_005, 13_005), true);
        assert!(
            (n.j.target_ms() - 100.3).abs() <= 0.5,
            "released: {}",
            n.j.target_ms()
        );
    }

    #[test]
    fn it_starts_after_the_target_then_plays_in_order() {
        let mut n = Net::new(Adaptive::default());
        n.feed(&stream(0..8, |_| Some(0)));
        let got = n.run((5, 165), false);
        // The first packet plays once it has waited 40 ms.
        assert_eq!(
            got,
            [
                None,
                None,
                Some(0),
                Some(1),
                Some(2),
                Some(3),
                Some(4),
                Some(5)
            ]
        );
    }

    #[test]
    fn ten_ms_packets_play_whole() {
        let t0 = Instant::now();
        let mut j = Adaptive::default();
        let mut got = vec![];
        for tick in 0..10u64 {
            for k in 0..2 {
                let i = tick * 2 + k;
                j.push(ms(t0, i * 10), i * 480, p10(i));
            }
            // As the engine does: ask until a tick's 960 samples are there.
            let mut have = 0;
            while have < 960 {
                let p = j.pop(ms(t0, tick * 20 + 15), false);
                match &p {
                    Pop::Frame(f) => have += samples(f).unwrap(),
                    Pop::Lost(n) => have += n,
                    _ => break,
                }
                got.push(id(&p));
            }
        }
        let played: Vec<u8> = got.into_iter().flatten().collect();
        assert_eq!(
            played,
            (0..played.len() as u8).collect::<Vec<_>>(),
            "every packet, in order, none lost"
        );
        assert!(played.len() >= 12);
    }

    #[test]
    fn a_late_packet_is_waited_for_when_nothing_newer_came() {
        let mut n = Net::new(Adaptive::default());
        // Packets 4 and 5 are 70 ms late.
        n.feed(&stream(0..6, |i| Some(if i >= 4 { 70 } else { 0 })));
        let got = n.run((45, 205), false);
        // Concealed twice without moving on, then played: nothing is lost.
        assert_eq!(
            got,
            [
                Some(0),
                Some(1),
                Some(2),
                Some(3),
                Some(255),
                Some(255),
                Some(4),
                Some(5)
            ]
        );
        assert_eq!(n.j.stats.late, 0);
    }

    #[test]
    fn a_gap_with_newer_packets_is_a_loss() {
        let mut n = Net::new(Adaptive::default());
        n.feed(&stream(0..6, |i| (i != 2).then_some(0)));
        let got = n.run((45, 145), false);
        assert_eq!(got, [Some(0), Some(1), Some(255), Some(3), Some(4)]);
        n.feed(&[(150, 2)]);
        n.run((165, 185), false);
        assert_eq!(n.j.stats.late, 1, "it came after its turn");
    }

    #[test]
    fn the_delay_is_cut_only_in_silence() {
        // A short window and a fast release, so the target is back down a second after the stall.
        let tuning = Tuning {
            window_ms: 1000,
            release_ms_per_s: 1000,
            ..Tuning::default()
        };
        let mut n = Net::new(Adaptive::new(tuning));
        // A stall: packets 0 to 9 come at once at 200 ms, then the stream goes on, on time.
        n.feed(&stream(0..200, |i| {
            Some(if i < 10 { 200 - i * 20 } else { 0 })
        }));
        let speech = n.run((205, 2205), false);
        assert_eq!(n.j.target_ms(), MIN_TARGET_MS as f64);
        assert_eq!(n.j.stats.skipped, 0, "nothing skipped while someone talks");
        assert_eq!(speech.last(), Some(&Some(99)), "still 200 ms behind");
        let quiet = n.run((2205, 2605), true);
        assert!(n.j.stats.skipped >= 7, "skipped in silence: {quiet:?}");
        let last = i64::from(quiet.last().unwrap().unwrap());
        assert!(
            (2585 - last * 20) <= 45,
            "then back near the target: {quiet:?}"
        );
    }

    #[test]
    fn the_delay_grows_in_silence() {
        let mut n = Net::new(Adaptive::default());
        // Half the packets 150 ms late from packet 10 on.
        n.feed(&stream(0..60, |i| {
            Some(if i >= 10 && i % 2 == 0 { 150 } else { 0 })
        }));
        n.run((45, 245), true);
        assert!(n.j.target_ms() < 41.0);
        let got = n.run((245, 945), true);
        assert_eq!(n.j.target_ms(), 160.0);
        let waits = got.iter().filter(|g| **g == Some(255)).count();
        assert!(waits >= 5, "it waited to grow: {got:?}");
        let last = i64::from(got.last().unwrap().unwrap());
        assert!(
            (925 - last * 20 - 160).abs() <= 20,
            "about 160 ms behind: {got:?}"
        );
    }

    #[test]
    fn a_pause_in_the_stream_starts_again_at_the_target() {
        // A DTX sender (the web app): it talks, sends one packet in its pause, then talks again from packet 50.
        let mut n = Net::new(Adaptive::default());
        n.feed(&stream(0..10, |_| Some(0)));
        n.feed(&[(600, 30)]);
        n.feed(&stream(50..70, |_| Some(0)));
        // Quiet all along: the buffer may skip whenever it likes, so a backlog would show as skips.
        let got = n.run((45, 1505), true);
        let played: Vec<u8> = got.iter().flatten().copied().filter(|&i| i < 254).collect();
        let want: Vec<u8> = (0..10).chain([30]).chain(50..70).collect();
        assert_eq!(played, want, "every packet played: {got:?}");
        assert_eq!(n.j.stats.skipped, 0, "nothing to catch up on: {got:?}");
        assert_eq!(n.j.stats.gaps, 2);
        // Packet 50 came at 1000 ms. It plays after the target, not after the pause it was waited through.
        let at = got.iter().position(|g| *g == Some(50)).unwrap() * 20 + 45;
        assert!(
            (1000 + MIN_TARGET_MS as usize..=1000 + START_TARGET_MS as usize + 20).contains(&at),
            "played at {at} ms: {got:?}"
        );
    }

    #[test]
    fn a_new_stream_starts_afresh_and_too_much_is_dropped() {
        let t0 = Instant::now();
        let mut j = Adaptive::default();
        for i in 0..4u64 {
            j.push(ms(t0, i * 20), 1_000_000 + i * 960, p20(i));
        }
        assert_eq!(id(&j.pop(ms(t0, 45), false)), Some(0));
        // A rejoin: the sender's clock starts somewhere else.
        j.push(ms(t0, 80), 7 * 960, p20(7));
        assert_eq!(j.pop(ms(t0, 85), false), Pop::Silent, "filling again");
        // A burst of 1 s: only the newest 500 ms are kept.
        for i in 8..58u64 {
            j.push(ms(t0, 90), i * 960, p20(i));
        }
        assert_eq!(j.stats.dropped, 26);
    }

    #[test]
    fn a_stopped_voice_is_concealed_then_silent_then_starts_again() {
        let mut n = Net::new(Adaptive::default());
        n.feed(&stream(0..4, |_| Some(0)));
        let got = n.run((45, 645), false);
        assert_eq!(got[..4], [Some(0), Some(1), Some(2), Some(3)]);
        let concealed = got.iter().filter(|g| **g == Some(255)).count();
        assert_eq!(concealed, 5, "100 ms of concealment, then silence: {got:?}");
        // The voice comes back (an unmute): it starts again after the target.
        n.feed(&stream(100..110, |_| Some(0)));
        let got = n.run((1985, 2165), false);
        assert_eq!(got.iter().flatten().next(), Some(&100));
    }

    #[test]
    fn fixed_mode_is_the_old_buffer() {
        let t0 = Instant::now();
        let mut j = Jitter::Fixed(Fixed::default());
        j.push(t0, 0, p20(0));
        assert_eq!(
            j.pop(t0, true),
            Pop::Silent,
            "waits for three frames whatever the time"
        );
        j.push(t0, 960, p20(1));
        j.push(t0, 1920, p20(2));
        assert_eq!(id(&j.pop(t0, true)), Some(0));
    }
}
