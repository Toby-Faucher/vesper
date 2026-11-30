//! The fixed and the adaptive buffer on simulated networks, pulled the way the engine pulls them.
//!
//! Each path gives every 20 ms packet a one-way delay (30 ms plus jitter) or a loss, from a seeded generator, so a
//! run is the same every time. The sender talks in turns (0.8 to 3 s of speech, 0.3 to 1.5 s of silence). A DTX sender
//! (the web app's Opus) sends one packet every 400 ms after 200 ms of silence, instead of every 20 ms. Run with
//! `cargo test -p vesper-desktop jitter::sim -- --nocapture` for the table.
//!
//! - latency: how long after it was sent a packet plays, less the 30 ms base delay (the buffer's delay and the jitter).
//! - late loss: packets that came but never played (too late, or dropped as too old), of those sent.
//! - glitches: runs of ticks where speech was cut (concealed, skipped or silenced mid speech).

use std::time::{Duration, Instant};

use super::{Adaptive, Fixed, Jitter, Pop, Quiet, samples};

const BASE_MS: f64 = 30.0;
const TICK_MS: f64 = 20.0;
const SECONDS: usize = 300;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 11) as f64 / (1u64 << 53) as f64
    }

    fn exp(&mut self, mean: f64) -> f64 {
        -mean * (1.0 - self.next()).ln()
    }

    fn between(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.next()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Path {
    /// Wired: about 1 ms of jitter, no loss.
    Clean,
    /// 3% random loss and about 4 ms of jitter.
    Lossy,
    /// Wi-Fi under load: loss in bursts (Gilbert-Elliott), and 3 s of 25 ms jitter in every 8 s.
    Bursty,
    /// 2 ms of jitter, and every 2 to 6 s a stall of 150 to 350 ms whose packets then come at once.
    Spiky,
}

struct Packet {
    send: f64,
    arrive: Option<f64>,
    speech: bool,
}

/// The packets of one run. With `dtx`, after 200 ms of silence a packet goes only every 400 ms, as Opus DTX in WebRTC
/// does (it keeps one in 20).
fn network(path: Path, seed: u64, dtx: bool) -> Vec<Packet> {
    let mut r = Rng(seed);
    let n = SECONDS * 50;
    let (mut talking, mut turn_ends) = (true, 0.0);
    let mut bad = false;
    let mut silent = 0; // packets of silence in a row
    let mut stall = (r.between(2000.0, 6000.0), 0.0);
    stall.1 = stall.0 + r.between(150.0, 350.0);
    (0..n)
        .map(|i| {
            let send = i as f64 * 20.0;
            if send >= turn_ends {
                talking = !talking;
                turn_ends = send
                    + if talking {
                        r.between(800.0, 3000.0)
                    } else {
                        r.between(300.0, 1500.0)
                    };
            }
            let (lost, jitter) = match path {
                Path::Clean => (false, r.exp(1.0)),
                Path::Lossy => (r.next() < 0.03, r.exp(4.0)),
                Path::Bursty => {
                    bad = if bad { r.next() > 0.3 } else { r.next() < 0.01 };
                    let lost = bad && r.next() < 0.5;
                    let rough = send % 8000.0 < 3000.0;
                    (lost, r.exp(if rough { 25.0 } else { 3.0 }))
                }
                Path::Spiky => {
                    let mut j = r.exp(2.0);
                    if send >= stall.1 {
                        stall.0 = stall.1 + r.between(2000.0, 6000.0);
                        stall.1 = stall.0 + r.between(150.0, 350.0);
                    }
                    if send >= stall.0 {
                        j = j.max(stall.1 - send);
                    }
                    (false, j)
                }
            };
            silent = if talking { 0 } else { silent + 1 };
            let unsent = dtx && silent > 10 && silent % 20 != 1;
            Packet {
                send,
                arrive: (!lost && !unsent).then_some(send + BASE_MS + jitter),
                speech: talking,
            }
        })
        .collect()
}

#[derive(Debug, Default)]
pub struct Result {
    pub latency_ms: f64,
    pub latency_p95_ms: f64,
    pub late_pct: f64,
    pub glitches: u32,
    pub cut_ms: f64,
}

/// Plays `packets` through `j` as the engine would: a tick every 20 ms asks until it has 960 samples.
fn run(mut j: Jitter, packets: &[Packet]) -> Result {
    let t0 = Instant::now();
    let at = |ms: f64| t0 + Duration::from_micros((ms * 1000.0) as u64);
    let mut arrivals: Vec<(f64, usize)> = packets
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.arrive.map(|a| (a, i)))
        .collect();
    arrivals.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut played = vec![false; packets.len()];
    let mut latencies = vec![];
    let (mut quiet, mut was_cut, mut glitches, mut cut_ticks) = (Quiet::default(), false, 0, 0);
    let (mut next_arrival, mut ahead) = (0, 0usize);
    let end = packets.len() as f64 * 20.0 + 1000.0;
    // After the last packet the voice has stopped: silence then is not a cut.
    let talk_ends = packets.len() as f64 * 20.0 + BASE_MS;
    let mut speaking = false; // the last packet decoded was speech
    let mut now = 7.3; // the tick's phase against the sender's
    while now < end {
        while next_arrival < arrivals.len() && arrivals[next_arrival].0 <= now {
            let (a, i) = arrivals[next_arrival];
            let payload = vec![
                31 << 3,
                packets[i].speech as u8,
                (i >> 16) as u8,
                (i >> 8) as u8,
                i as u8,
            ];
            j.push(at(a), i as u64 * 960, payload);
            next_arrival += 1;
        }
        let mut cut = false;
        let mut guard = 0;
        while ahead < 960 && guard < 16 {
            guard += 1;
            // As in the engine: the buffer may move in a pause, and a skipped packet with speech is played after all.
            let pop = j.pop(at(now), quiet.pause());
            if let Pop::Frame(p) | Pop::Skip(p) = &pop {
                let i = (usize::from(p[2]) << 16) | (usize::from(p[3]) << 8) | usize::from(p[4]);
                played[i] = true;
                quiet.heard(960, p[1] == 0);
                if matches!(pop, Pop::Frame(_)) || quiet.sound() {
                    latencies.push(now - packets[i].send - BASE_MS);
                    ahead += samples(p).unwrap();
                }
                speaking = p[1] == 1;
            }
            match pop {
                Pop::Frame(_) | Pop::Skip(_) => {}
                // Concealment or silence in speech is heard as a cut; in silence it is not.
                Pop::Lost(n) => {
                    cut |= speaking;
                    ahead += n;
                }
                Pop::Silent => {
                    cut |= speaking && now < talk_ends;
                    break;
                }
            }
        }
        ahead = ahead.saturating_sub(960);
        if cut && now < talk_ends {
            cut_ticks += 1;
            if !was_cut {
                glitches += 1;
            }
        }
        was_cut = cut;
        now += TICK_MS;
    }
    // The last second may still be held when the run stops.
    let counted = packets.len() - 50;
    let unplayed = (0..counted)
        .filter(|&i| packets[i].arrive.is_some() && !played[i])
        .count();
    latencies.sort_by(f64::total_cmp);
    Result {
        latency_ms: latencies.iter().sum::<f64>() / latencies.len() as f64,
        latency_p95_ms: latencies[latencies.len() * 95 / 100],
        late_pct: 100.0 * unplayed as f64 / counted as f64,
        glitches,
        cut_ms: cut_ticks as f64 * TICK_MS,
    }
}

pub fn compare(path: Path, seed: u64, dtx: bool) -> (Result, Result) {
    let packets = network(path, seed, dtx);
    (
        run(Jitter::Fixed(Fixed::default()), &packets),
        run(Jitter::Adaptive(Adaptive::default()), &packets),
    )
}

/// Three runs a path, each 300 s on its own seed; the table sums them (latency is the mean of the three). Each path
/// runs with a sender that sends in silence (the desktop app) and with a DTX one (the web app).
#[test]
fn adaptive_beats_fixed_on_simulated_networks() {
    eprintln!(
        "| Path | Sender | Buffer | Latency, mean (ms) | Latency, p95 (ms) | Late loss | Glitches | Speech cut (s) |"
    );
    eprintln!("|---|---|---|---|---|---|---|---|");
    let mut all = vec![];
    for dtx in [false, true] {
        for path in [Path::Clean, Path::Lossy, Path::Bursty, Path::Spiky] {
            let mut sum = [Result::default(), Result::default()];
            for seed in [0x5eed_0001, 0x5eed_0002, 0x5eed_0003] {
                let (f, a) = compare(path, seed, dtx);
                for (s, r) in sum.iter_mut().zip([f, a]) {
                    s.latency_ms += r.latency_ms / 3.0;
                    s.latency_p95_ms += r.latency_p95_ms / 3.0;
                    s.late_pct += r.late_pct / 3.0;
                    s.glitches += r.glitches;
                    s.cut_ms += r.cut_ms;
                }
            }
            let sender = if dtx { "DTX" } else { "steady" };
            for (name, r) in [("fixed 60 ms", &sum[0]), ("adaptive", &sum[1])] {
                eprintln!(
                    "| {path:?} | {sender} | {name} | {:.1} | {:.1} | {:.2}% | {} | {:.1} |",
                    r.latency_ms,
                    r.latency_p95_ms,
                    r.late_pct,
                    r.glitches,
                    r.cut_ms / 1000.0
                );
            }
            all.push((path, dtx, sum));
        }
    }
    // A steady sender: no worse than fixed, give or take a packet in 10 000 and 1% of glitches (on Lossy both are mostly
    // the losses).
    for (path, dtx, [f, a]) in all.iter().filter(|r| !r.1) {
        assert!(
            a.late_pct <= f.late_pct + 0.01,
            "{path:?} dtx {dtx}: late loss {} > {}",
            a.late_pct,
            f.late_pct
        );
        assert!(
            a.glitches as f64 <= f.glitches as f64 * 1.01,
            "{path:?} dtx {dtx}: glitches {} > {}",
            a.glitches,
            f.glitches
        );
    }
    // A DTX sender: no worse than a steady one on the same path, within 5% of glitches. Fixed is no yardstick there: each
    // pause refills it from scratch, so it holds about 190 ms. In 3.0.0 the adaptive buffer waited out each pause as
    // a late packet, then skipped the next words to catch up.
    for (path, _, [_, a]) in all.iter().filter(|r| r.1) {
        let (_, _, [_, steady]) = all.iter().find(|r| r.0 == *path && !r.1).unwrap();
        assert!(
            a.late_pct <= steady.late_pct + 0.05,
            "{path:?} dtx: late loss {} > {}",
            a.late_pct,
            steady.late_pct
        );
        assert!(
            a.glitches as f64 <= steady.glitches as f64 * 1.05,
            "{path:?} dtx: glitches {} > {}",
            a.glitches,
            steady.glitches
        );
        // Each pause starts again at the target, which is a little higher after one: few packets in a pause.
        assert!(
            a.latency_ms <= steady.latency_ms + 10.0,
            "{path:?} dtx: latency {} vs {}",
            a.latency_ms,
            steady.latency_ms
        );
    }
    // Clean and Lossy, a steady sender: at most 45 ms, and 10 ms under fixed.
    for (path, dtx, [f, a]) in all
        .iter()
        .filter(|r| !r.1 && matches!(r.0, Path::Clean | Path::Lossy))
    {
        assert!(
            a.latency_ms < 45.0 && a.latency_ms < f.latency_ms - 10.0,
            "{path:?} dtx {dtx}: {} vs {}",
            a.latency_ms,
            f.latency_ms
        );
    }
    for (path, dtx, [_, a]) in all.iter().filter(|r| matches!(r.0, Path::Clean)) {
        assert_eq!(a.glitches, 0, "{path:?} dtx {dtx}: no glitch");
    }
}
