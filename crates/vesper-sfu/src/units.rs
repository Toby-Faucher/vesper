//! How many packets an H.264 frame may become. str0m puts a frame together from the packets that came and sends each of its
//! NAL units in a packet of its own, to each viewer. Hundreds of units of a byte or two fit in one packet, so a sender could
//! make the relay send hundreds of packets for one of theirs, and a limit on bytes does not see that.

use std::time::{Duration, Instant};

/// Units a frame may have over one for each packet it came in. An encoder cuts a picture into a few slices and puts a few
/// small units before them (parameter sets, a delimiter, SEI). WebRTC packs small ones together.
const PER_FRAME: usize = 16;
/// The same over all frames of a second: about twice what 60 frames of 16 come to, as frames can come late and at once.
const PER_SECOND: usize = 2_000;

/// The units of one sender's H.264.
#[derive(Debug, Default)]
pub(crate) struct Units {
    second: Option<Instant>,
    over: usize,
}

impl Units {
    /// Whether `frame` (Annex B), which came in `packets`, may go out.
    pub fn take(&mut self, frame: &[u8], packets: usize, now: Instant) -> bool {
        let over = count(frame).saturating_sub(packets);
        if over > PER_FRAME {
            return false;
        }
        let second = *self.second.get_or_insert(now);
        if now.saturating_duration_since(second) >= Duration::from_secs(1) {
            (self.second, self.over) = (Some(now), 0);
        }
        self.over += over;
        self.over <= PER_SECOND
    }
}

/// The units str0m's packetizer finds in `frame`: it cuts at each start code, also at one that a sender hid inside a unit.
fn count(frame: &[u8]) -> usize {
    frame.windows(3).filter(|w| *w == [0, 0, 1]).count()
}

#[cfg(test)]
mod tests {
    use str0m::unversioned::{H264Packetizer, Packetizer};

    use super::*;

    fn frame(units: usize, bytes: usize) -> Vec<u8> {
        let unit = [&[0, 0, 0, 1, 0x41][..], &vec![0x55; bytes - 1]].concat();
        unit.repeat(units)
    }

    /// The count is never under what goes out, for frames whose units fit in a packet.
    #[test]
    fn each_start_code_is_a_packet() {
        let hidden = [0, 0, 1, 0x41].repeat(300);
        let zeros = [0, 0, 0, 0, 0, 1, 0x65, 0, 0, 0, 1, 0x41, 0, 0].to_vec();
        for f in [frame(1, 900), frame(40, 1), hidden, zeros] {
            let out = H264Packetizer::default().packetize(1100, &f).unwrap();
            assert_eq!(count(&f), out.len());
        }
        assert_eq!(count(&[]), 0);
    }

    #[test]
    fn what_encoders_make_passes() {
        let now = Instant::now();
        let mut u = Units::default();
        // Eight slices, parameter sets, a delimiter and SEI in one packet (a still screen), 60 times a second for 10 s.
        for n in 0..600 {
            let at = now + Duration::from_millis(n * 1000 / 60);
            assert!(u.take(&frame(12, 20), 1, at), "frame {n}");
        }
        // Slices of a packet each, as encoders with a size limit make them.
        assert!(u.take(&frame(200, 1000), 200, now + Duration::from_secs(20)));
    }

    #[test]
    fn a_flood_of_units_stops() {
        let now = Instant::now();
        let mut u = Units::default();
        assert!(!u.take(&frame(366, 1), 1, now));
        assert!(!u.take(&[0, 0, 1, 0x41].repeat(300), 10, now));
        // Under the limit of a frame, but more frames than any video has.
        let took = |u: &mut Units, at| (0..5_000).filter(|_| u.take(&frame(17, 1), 1, at)).count();
        assert_eq!(took(&mut u, now), PER_SECOND / PER_FRAME);
        assert_eq!(
            took(&mut u, now + Duration::from_secs(1)),
            PER_SECOND / PER_FRAME
        );
    }
}
