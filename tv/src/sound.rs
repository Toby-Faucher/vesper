//! The sound: `parec` reads what the browser plays from the sound server's null sink, and it goes out as stereo Opus in
//! 20 ms packets.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::stage::pulse;

const RATE: u32 = 48_000;
/// 20 ms: samples of one channel.
const FRAME: usize = 960;
const FRAME_TIME: Duration = Duration::from_millis(20);
const KBPS: i32 = 128;
/// A frame this far from where the count of samples puts it means some went missing: count from it again.
const SLIP: Duration = Duration::from_millis(60);
/// Silent frames sent after a sound, before nothing is sent at all.
const TAIL: u32 = 25;

pub struct Packet {
    pub data: Vec<u8>,
    pub captured: Instant,
}

/// `parec`, ended with the reader.
struct Recorder(Child);

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// When each frame was heard: the count of samples since a start, which is steadier than when the pipe gives them.
struct Clock {
    next: Option<Instant>,
}

impl Clock {
    /// The capture time of the frame that was complete at `got`.
    fn stamp(&mut self, got: Instant) -> Instant {
        let heard = got.checked_sub(FRAME_TIME).unwrap_or(got);
        let at = match self.next {
            Some(n) if n.max(heard) - n.min(heard) < SLIP => n,
            _ => heard,
        };
        self.next = Some(at + FRAME_TIME);
        at
    }
}

/// Reads and encodes until `send` says no more or the sound server ends.
pub fn run(send: impl Fn(Packet) -> bool) -> Result<(), String> {
    let e = |e: std::io::Error| e.to_string();
    let mut rec = Recorder(
        Command::new("parec")
            .args(["--raw", "--format=s16le", "--rate=48000", "--channels=2"])
            .args([
                "--latency-msec=20",
                "--process-time-msec=20",
                "-d",
                "tv.monitor",
            ])
            .env("PULSE_SERVER", pulse())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(e)?,
    );
    let mut from = rec.0.stdout.take().ok_or("no pipe from parec")?;
    let mut opus = opus::Encoder::new(RATE, opus::Channels::Stereo, opus::Application::Audio)
        .map_err(|e| e.to_string())?;
    opus.set_bitrate(opus::Bitrate::Bits(KBPS * 1000))
        .map_err(|e| e.to_string())?;
    let mut raw = vec![0u8; FRAME * 4];
    let mut pcm = vec![0i16; FRAME * 2];
    let mut out = vec![0u8; 1500];
    let mut clock = Clock { next: None };
    let mut silent = TAIL;
    loop {
        from.read_exact(&mut raw).map_err(e)?;
        let captured = clock.stamp(Instant::now());
        for (s, b) in pcm.iter_mut().zip(raw.as_chunks::<2>().0) {
            *s = i16::from_le_bytes(*b);
        }
        silent = if pcm.iter().all(|s| *s == 0) {
            silent.saturating_add(1)
        } else {
            0
        };
        // Nothing plays: nothing to send. The viewers' own audio carries on with silence.
        if silent > TAIL {
            continue;
        }
        let n = opus.encode(&pcm, &mut out).map_err(|e| e.to_string())?;
        let data = out[..n].to_vec();
        if !send(Packet { data, captured }) {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_are_steady_and_follow_a_gap() {
        let ms = Duration::from_millis;
        let t = Instant::now() + ms(1000);
        let mut c = Clock { next: None };
        let first = c.stamp(t);
        assert_eq!(first, t - FRAME_TIME);
        assert_eq!(c.stamp(t + ms(33)), first + ms(20), "a late read");
        assert_eq!(c.stamp(t + ms(41)), first + ms(40));
        assert_eq!(c.stamp(t + ms(500)), t + ms(480), "a gap");
    }
}
