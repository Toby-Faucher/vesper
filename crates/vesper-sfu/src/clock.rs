//! When the frames of a share were captured, on the SFU's own clock.
//!
//! A viewer's browser lines up a share's picture and sound with the sender reports it gets, and those are the SFU's: they
//! say when each frame was "made" by the time given to str0m's `Writer::write`. The arrival time is the wrong answer: a
//! picture takes longer to encode and send than 20 ms of sound, so the two would be shown that much apart. The sender's own
//! reports say when each was captured, on one clock for both. [`ShareClock`] moves that clock onto ours.

use std::time::{Duration, Instant, SystemTime};

use str0m::media::MediaTime;

use crate::offer::Role;

/// How long the fastest trip seen counts. The sender's clock runs a little faster or slower than ours, so an old one goes stale.
const WINDOW: Duration = Duration::from_secs(10);
/// A capture time this far before the arrival is not believed (a sender's clock that jumped, or a made up report).
const MAX_AGE: Duration = Duration::from_secs(1);

/// A browser drops a sender report whose RTP time is over 2^25 ticks from the last one. Twice that, to be clear of it.
const NEAR_ZERO: u32 = 1 << 26;
/// What a share's RTP times are moved by when they start near 0.
const SHIFT: u64 = 1 << 30;

/// The ticks to add to every RTP time of a share track for one viewer, from its `first` frame.
///
/// Before that frame str0m already sends the viewer sender reports, all with RTP time 0. A browser takes them for true when
/// the media's own times are near 0 too, reckons with a wrong clock rate and holds the picture back further and further. The
/// desktop app's times start at 0. Far from 0, the browser drops those reports.
pub(crate) fn shift_from_zero(first: MediaTime) -> u64 {
    let t = first.numer() as u32; // on the wire
    if t.min(t.wrapping_neg()) < NEAR_ZERO {
        SHIFT
    } else {
        0
    }
}

#[derive(Debug, Default)]
pub(crate) struct ShareClock {
    /// One moment on the sender's clock and on ours, from the first frame with a report. Where it lies does not matter.
    anchor: Option<(SystemTime, Instant)>,
    /// The least time (seconds, on the anchor) from capture to arrival in this window and in the one before.
    least: f64,
    least_before: f64,
    since: Option<Instant>,
    /// The last time given for the picture and for the sound: a track's times never go back.
    last: [Option<Instant>; 2],
}

/// Seconds from `a` to `b`, negative when `b` is earlier.
fn secs(a: SystemTime, b: SystemTime) -> f64 {
    match b.duration_since(a) {
        Ok(d) => d.as_secs_f64(),
        Err(e) => -e.duration().as_secs_f64(),
    }
}

impl ShareClock {
    /// When the frame at RTP time `time` was captured. It reached us at `arrived`. `report` is the NTP and RTP time of the
    /// track's last sender report; until one is in, the arrival has to do.
    pub fn captured(
        &mut self,
        role: Role,
        time: MediaTime,
        report: Option<(SystemTime, MediaTime)>,
        arrived: Instant,
    ) -> Instant {
        let at = report
            .and_then(|r| self.on_our_clock(time, r, arrived))
            .unwrap_or(arrived);
        let last = &mut self.last[usize::from(role == Role::ShareSound)];
        let at = last.map_or(at, |l| at.max(l));
        *last = Some(at);
        at
    }

    fn on_our_clock(
        &mut self,
        time: MediaTime,
        (ntp, rtp): (SystemTime, MediaTime),
        arrived: Instant,
    ) -> Option<Instant> {
        // The two RTP times are extended to 64 bits apart from each other: only their low 32 bits compare.
        let ticks = (time.numer() as u32).wrapping_sub(rtp.numer() as u32) as i32;
        let after_report = f64::from(ticks) / f64::from(time.denom());
        let (ntp0, at0) = *self.anchor.get_or_insert((ntp, arrived));
        let made = secs(ntp0, ntp) + after_report;
        let came = arrived.saturating_duration_since(at0).as_secs_f64();
        let trip = came - made;
        match self.since {
            Some(s) if arrived.saturating_duration_since(s) < WINDOW => {
                self.least = self.least.min(trip);
            }
            Some(_) => {
                (self.least_before, self.least) = (self.least, trip);
                self.since = Some(arrived);
            }
            None => {
                (self.least_before, self.least) = (trip, trip);
                self.since = Some(arrived);
            }
        }
        // The fastest frame counts as no time under way, so nothing is captured after it arrived.
        let age = Duration::try_from_secs_f64(trip - self.least.min(self.least_before)).ok()?;
        (age <= MAX_AGE).then(|| arrived.checked_sub(age)).flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use str0m::media::Frequency;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }
    fn video(at_ms: u64) -> MediaTime {
        MediaTime::new(at_ms * 90, Frequency::NINETY_KHZ)
    }
    fn sound(at_ms: u64) -> MediaTime {
        // An RTP time that starts near the 32 bit end, so it wraps within the test.
        MediaTime::new(
            u64::from(u32::MAX) - 4_800 + at_ms * 48,
            Frequency::FORTY_EIGHT_KHZ,
        )
    }

    #[test]
    fn times_near_zero_are_moved_and_no_others() {
        let far = |t: u64| {
            let first = MediaTime::new(t, Frequency::NINETY_KHZ);
            let on_wire = (t + shift_from_zero(first)) as u32;
            assert!(on_wire.min(on_wire.wrapping_neg()) >= NEAR_ZERO, "{t}");
            on_wire
        };
        // Zero, a minute on either clock, just before the 32 bits wrap, and just after.
        for near in [0, 60 * 48_000, 60 * 90_000, (1 << 32) - 1, (1 << 32) + 5] {
            far(near);
        }
        for t in [1 << 27, 1 << 31, 3_000_000_000] {
            assert_eq!(u64::from(far(t)), t, "left alone");
        }
    }

    /// Sound takes 25 ms to reach us and a picture 80: frames captured together get the same time.
    #[test]
    fn frames_captured_together_get_one_time() {
        let (t0, ntp0) = (Instant::now() + ms(5_000), SystemTime::UNIX_EPOCH + ms(77));
        let mut c = ShareClock::default();
        for n in 0..2_000u64 {
            let at = n * 20;
            // A report a second for each, sent at its own moment.
            let r = |f: fn(u64) -> MediaTime| {
                let last = at / 1_000 * 1_000;
                // On the wire the RTP time has 32 bits.
                let t = f(last);
                Some((
                    ntp0 + ms(last),
                    MediaTime::new(t.numer() & 0xffff_ffff, t.frequency()),
                ))
            };
            let a = c.captured(Role::ShareSound, sound(at), r(sound), t0 + ms(at + 25));
            let v = c.captured(Role::Screen, video(at), r(video), t0 + ms(at + 80));
            let apart = v.max(a) - v.min(a);
            assert!(apart < Duration::from_micros(200), "{n}: {apart:?}");
            assert!(a <= t0 + ms(at + 25));
        }
    }

    #[test]
    fn without_a_report_the_arrival_counts() {
        let t = Instant::now();
        let mut c = ShareClock::default();
        assert_eq!(c.captured(Role::Screen, video(0), None, t), t);
    }

    /// A clock that jumps, or a made up report, moves no frame by more than [`MAX_AGE`] and never back or into the future.
    #[test]
    fn a_wild_report_is_not_believed() {
        let t0 = Instant::now() + ms(5_000);
        let epoch = SystemTime::UNIX_EPOCH;
        let mut c = ShareClock::default();
        let mut last = None;
        for (n, ntp) in [0, 20, 4_000_000_000, 60, 9_000, 100]
            .into_iter()
            .enumerate()
        {
            let arrived = t0 + ms(n as u64 * 20);
            let at = c.captured(
                Role::Screen,
                video(n as u64 * 20),
                Some((epoch + ms(ntp), video(n as u64 * 20))),
                arrived,
            );
            assert!(at <= arrived && arrived - at <= MAX_AGE, "{n}");
            assert!(last.is_none_or(|l| at >= l), "{n}");
            last = Some(at);
        }
    }

    /// The sender's clock runs 200 ppm slow for an hour: the times stay near the arrivals.
    #[test]
    fn a_drifting_clock_does_not_pull_the_times_away() {
        let t0 = Instant::now() + ms(5_000);
        let mut c = ShareClock::default();
        for s in 0..3_600u64 {
            let arrived = t0 + ms(s * 1_000);
            let made = SystemTime::UNIX_EPOCH + Duration::from_micros(s * 999_800);
            let at = c.captured(
                Role::Screen,
                video(s * 1_000),
                Some((made, video(s * 1_000))),
                arrived,
            );
            assert!(arrived - at < ms(10), "{s}");
        }
    }
}
