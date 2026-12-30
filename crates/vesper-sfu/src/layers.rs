//! Temporal layers of a screen share, chosen per viewer (ADR 0009). A sharer encodes in three temporal layers
//! (L1T3): layer 0 has every 4th frame, layer 1 adds the frames between, layer 2 the rest. A frame never depends on a
//! higher layer, so dropping the top layers of a stream leaves it decodable at a half or a quarter of the frame
//! rate. Each viewer gets the layers its link can take: [`Chooser`] drops a layer when the viewer's receiver reports
//! (RTCP) show loss, and tries one back after a while. Not str0m's bandwidth estimate: with it str0m also paces each
//! viewer's video to the estimate, and in the load test noisy estimates cost free viewers frames.
//!
//! A frame's layer comes from the dependency descriptor (DD) header extension (what Chromium and the desktop client
//! send, with H.264 too), or without one from the VP8 payload descriptor (`TID`); H.264 has nothing like it. Going down a layer is safe at any frame. Going up, a
//! viewer must not get a frame that refers to one it was not sent. The DD lists the frames each frame refers to, so the
//! filter checks that list. It does not wait for the DD's `Switch` mark: Chromium marks its top layer `Discardable`
//! only. `TID` has no such list, so there going up waits for VP8's `Y` bit. A keyframe takes every layer at once. The
//! SFU writes every frame again with new picture ids and no `TID`, so a viewer sees a
//! plain stream at a lower frame rate.

use std::time::{Duration, Instant};

use str0m::format::CodecExtra;
use str0m::media::MediaData;
use str0m::rtp::dependency_descriptor::{
    DependencyDescriptor, DependencyDescriptorReceiver, ReceivedDependencyDescriptor,
};

/// Temporal layers the SFU tells apart; a higher one counts as the top.
pub const LAYERS: usize = 3;
const TOP: u8 = LAYERS as u8 - 1;

/// One incoming video frame's temporal layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FrameLayer {
    pub layer: u8,
    pub needs: Needs,
    pub keyframe: bool,
}

/// What a viewer must have been sent to decode a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Needs {
    /// From the DD: the frame's number, and the frames it refers to. Bit d is the frame d before it, and bit 63 is any
    /// frame 63 or more before it.
    Frames { number: i64, refs: u64 },
    /// From VP8's `Y` bit: whether a viewer that gets the layers below can start taking this frame's layer here.
    Below { switch: bool },
}

/// The last bit of a frame history: that frame and every older one.
const OLDEST: u32 = u64::BITS - 1;

/// The layer of each frame of one incoming video track.
#[derive(Debug, Default)]
pub(crate) struct LayerReader {
    dd: DependencyDescriptorReceiver,
}

impl LayerReader {
    /// `data`'s layer: from its dependency descriptor if it has one, else its VP8 payload descriptor. None for H.264
    /// without one, or a descriptor that does not parse (yet): such a frame counts as layer 0, sent to everyone.
    pub fn read(&mut self, data: &MediaData) -> Option<FrameLayer> {
        let dd = data.ext_vals.user_values.get::<DependencyDescriptor>();
        self.read_parts(&data.codec_extra, dd)
    }

    fn read_parts(
        &mut self,
        codec: &CodecExtra,
        dd: Option<&DependencyDescriptor>,
    ) -> Option<FrameLayer> {
        let keyframe = match codec {
            CodecExtra::Vp8(vp8) => vp8.is_keyframe,
            CodecExtra::H264(h264) => h264.is_keyframe,
            _ => return None,
        };
        if let Some(dd) = dd {
            let r = self.dd.receive(dd);
            let ReceivedDependencyDescriptor::Parsed {
                frame_number,
                descriptor,
            } = r
            else {
                return None;
            };
            let structure = self.dd.latest_shared_structure()?;
            let template = structure.template(descriptor.template_id)?;
            let refs = descriptor
                .frame_diffs
                .iter()
                .fold(0, |refs, d| refs | 1 << u32::from(*d).min(OLDEST));
            return Some(FrameLayer {
                layer: template.temporal_layer_id.min(TOP),
                needs: Needs::Frames {
                    number: frame_number,
                    refs,
                },
                keyframe,
            });
        }
        let CodecExtra::Vp8(vp8) = codec else {
            return None;
        };
        Some(FrameLayer {
            layer: vp8.layer_index.min(TOP),
            needs: Needs::Below { switch: vp8.sync },
            keyframe,
        })
    }
}

/// The bitrate of each temporal layer of one incoming track, over the last second.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LayerRates {
    since: Option<Instant>,
    bytes: [u64; LAYERS],
    /// Bits per second of each layer alone, over the last whole window.
    bps: [u64; LAYERS],
}

const WINDOW: Duration = Duration::from_secs(1);

impl Default for LayerRates {
    fn default() -> Self {
        LayerRates {
            since: None,
            bytes: [0; LAYERS],
            bps: [0; LAYERS],
        }
    }
}

impl LayerRates {
    pub fn add(&mut self, layer: u8, bytes: usize, now: Instant) {
        let since = *self.since.get_or_insert(now);
        let gone = now.saturating_duration_since(since);
        if gone >= WINDOW {
            let ms = gone.as_millis().max(1) as u64;
            self.bps = self.bytes.map(|b| b * 8 * 1000 / ms);
            self.bytes = [0; LAYERS];
            self.since = Some(now);
        }
        self.bytes[usize::from(layer.min(TOP))] += bytes as u64;
    }

    /// Bits per second of layers 0 to n, for each n.
    pub fn cumulative(&self) -> [u64; LAYERS] {
        let mut sum = 0;
        self.bps.map(|b| {
            sum += b;
            sum
        })
    }

    /// The highest layer the sharer sends (0 for a stream without layers).
    pub fn top(&self) -> u8 {
        self.bps.iter().rposition(|b| *b > 0).unwrap_or(0) as u8
    }
}

/// What a forwarded frame carries to the viewers: its layer, and its track's layer bitrates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Layered {
    pub frame: FrameLayer,
    pub cumulative: [u64; LAYERS],
    pub top: u8,
}

/// A receiver report with more loss than this takes a layer away.
const DOWN_LOSS: f32 = 0.05;
/// Within `SETTLE` of a step up, more loss than this takes it back; and a step up waits for a report under it.
const CLEAR_LOSS: f32 = 0.02;
/// Reports this soon after a change still count packets sent before it, so they are not acted on.
const HOLD: Duration = Duration::from_millis(1500);
/// How long a step up is on trial.
const SETTLE: Duration = Duration::from_secs(4);
/// The first wait before a step up, doubled (up to `MAX_BACKOFF`) each time a step up is taken back on trial.
const BACKOFF: Duration = Duration::from_secs(4);
const MAX_BACKOFF: Duration = Duration::from_secs(32);

/// Which layers one viewer gets of one track, from the loss in its receiver reports: down a layer on loss, and one
/// layer up after a backoff, kept if the reports stay clean while it is on trial. A viewer that loses nothing keeps
/// every layer.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Chooser {
    target: u8,
    /// The last change, and whether it was a step up.
    changed: Option<(Instant, bool)>,
    backoff: Duration,
    /// The last report's loss.
    loss: f32,
}

impl Default for Chooser {
    fn default() -> Self {
        Chooser {
            target: TOP,
            changed: None,
            backoff: BACKOFF,
            loss: 0.,
        }
    }
}

impl Chooser {
    /// A receiver report's loss (0 to 1) for this track. `top` is the sharer's highest layer.
    pub fn report(&mut self, loss: f32, top: u8, now: Instant) {
        self.loss = loss;
        let (at, up) = self.changed.unwrap_or((now - HOLD, false));
        if now - at < HOLD {
            return;
        }
        let current = self.target.min(top);
        let trial = up && now - at < SETTLE;
        if current > 0 && (loss > DOWN_LOSS || trial && loss > CLEAR_LOSS) {
            self.target = current - 1;
            self.backoff = if trial {
                (self.backoff * 2).min(MAX_BACKOFF)
            } else {
                BACKOFF
            };
            self.changed = Some((now, false));
        }
    }

    /// The highest layer to forward now; a step up when its backoff is over and the last report was clean.
    pub fn target(&mut self, top: u8, now: Instant) -> u8 {
        if self.target < top
            && self.loss <= CLEAR_LOSS
            && self.changed.is_none_or(|(at, _)| now - at >= self.backoff)
        {
            self.target += 1;
            self.changed = Some((now, true));
        }
        // At the sharer's top there is nothing to drop: keep the target there, so a layer that comes back is taken.
        if self.target >= top {
            self.target = TOP;
        }
        self.target
    }
}

/// One viewer's forwarding of one track: which frames it gets, given the highest layer it should get.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LayerFilter {
    pub target: u8,
    /// The highest layer forwarded now, moving towards the target. Only for a stream without a DD.
    current: u8,
    /// The number of the last frame with a DD.
    last: i64,
    /// The frames this viewer was not sent since the last keyframe: bit d is the frame d before `last`, and bit 63 is
    /// any frame 63 or more before it.
    withheld: u64,
}

impl Default for LayerFilter {
    /// Every layer until the viewer's loss says otherwise.
    fn default() -> Self {
        LayerFilter {
            target: TOP,
            current: TOP,
            last: 0,
            withheld: 0,
        }
    }
}

impl LayerFilter {
    /// Whether to forward this frame. After a keyframe everything is decodable at any layer.
    pub fn forward(&mut self, f: FrameLayer) -> bool {
        match f.needs {
            Needs::Frames { number, refs } => {
                self.withheld = if f.keyframe {
                    0
                } else {
                    age(self.withheld, number.saturating_sub(self.last))
                };
                self.last = number;
                let send = f.layer <= self.target && refs & self.withheld == 0;
                self.withheld |= u64::from(!send);
                send
            }
            Needs::Below { switch } => {
                if f.keyframe || self.target < self.current {
                    self.current = self.target;
                } else if self.target > self.current && switch && f.layer == self.current + 1 {
                    self.current += 1;
                }
                f.layer <= self.current
            }
        }
    }
}

/// A frame history `frames` later: each bit moves up, and what passes the last bit stays in it.
fn age(history: u64, frames: i64) -> u64 {
    let by = u32::try_from(frames.max(0)).unwrap_or(u32::MAX).min(OLDEST);
    let oldest = history >> (OLDEST - by) != 0;
    history << by | u64::from(oldest) << OLDEST
}

#[cfg(test)]
mod tests {
    use str0m::format::{H264CodecExtra, Vp8CodecExtra};

    use super::*;
    use crate::testing::{l1t3_descriptor, l1t3_structure};

    /// L1T3's layers, frame by frame, as VP8's `TID` and `Y` say them: switch points on the first layer 1 and 2 frames after
    /// each layer 0 frame of an 8 frame cycle.
    fn l1t3(n: usize) -> FrameLayer {
        let layer = [0, 2, 1, 2][n % 4];
        FrameLayer {
            layer,
            needs: Needs::Below {
                switch: n % 8 < 4 && layer > 0,
            },
            keyframe: n == 0,
        }
    }

    #[test]
    fn loss_takes_layers_away_and_a_step_up_is_kept_while_reports_stay_clean() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut c = Chooser::default();
        assert_eq!(c.target(2, at(0)), 2, "every layer at first");
        c.report(0.0, 2, at(1_000));
        assert_eq!(c.target(2, at(1_000)), 2, "no loss, no change");
        // Loss: one layer a report, but not on a report that still counts packets from before the last change.
        c.report(0.20, 2, at(2_000));
        assert_eq!(c.target(2, at(2_000)), 1);
        c.report(0.20, 2, at(3_000));
        assert_eq!(
            c.target(2, at(3_000)),
            1,
            "held: this report is from before"
        );
        c.report(0.10, 2, at(4_000));
        assert_eq!(c.target(2, at(4_000)), 0);
        // Clean again: up after the backoff (4 s from the last change).
        c.report(0.0, 2, at(6_000));
        assert_eq!(c.target(2, at(7_000)), 0, "the backoff");
        assert_eq!(c.target(2, at(8_000)), 1, "a step up");
        // On trial, a little loss takes it back and doubles the wait.
        c.report(0.03, 2, at(10_000));
        assert_eq!(c.target(2, at(10_000)), 0);
        c.report(0.0, 2, at(12_000));
        assert_eq!(c.target(2, at(17_000)), 0, "8 s now");
        assert_eq!(c.target(2, at(18_000)), 1);
        // Kept: the trial passes clean, and the same loss later is no reason to drop.
        c.report(0.0, 2, at(20_000));
        c.report(0.03, 2, at(23_000));
        assert_eq!(c.target(2, at(23_000)), 1);
        assert_eq!(
            c.target(2, at(26_000)),
            1,
            "but no step up after a lossy report"
        );
        c.report(0.0, 2, at(27_000));
        assert_eq!(c.target(2, at(27_000)), 2);
        // A stream without layers is all layer 0: nothing to drop.
        let mut flat = Chooser::default();
        flat.report(0.5, 0, at(30_000));
        assert_eq!(flat.target(0, at(30_000)), 2);
    }

    #[test]
    fn down_at_once_up_at_a_switch_point_and_at_a_keyframe() {
        let mut f = LayerFilter::default();
        let got = |f: &mut LayerFilter, from: usize, to: usize| -> Vec<u8> {
            (from..to)
                .map(l1t3)
                .filter(|l| f.forward(*l))
                .map(|l| l.layer)
                .collect()
        };
        assert_eq!(got(&mut f, 0, 4), [0, 2, 1, 2], "every layer at first");
        f.target = 0;
        assert_eq!(
            got(&mut f, 4, 12),
            [0, 0],
            "layer 0 only, from the next frame"
        );
        f.target = 2;
        // 12..16 has no switch points. 17 is one for layer 2, but layer 1 comes first: 18 is its switch point, then
        // 19 is layer 2's.
        assert_eq!(got(&mut f, 12, 24), [0, 0, 1, 2, 0, 2, 1, 2]);
        assert_eq!(f.current, 2);
        f.target = 1;
        assert_eq!(got(&mut f, 24, 28), [0, 1]);
        // A keyframe takes the target at once.
        f.target = 2;
        let key = FrameLayer {
            layer: 0,
            needs: Needs::Below { switch: false },
            keyframe: true,
        };
        assert!(f.forward(key));
        assert_eq!(f.current, 2);
    }

    #[test]
    fn layer_rates_add_up_over_a_second() {
        let t0 = Instant::now();
        let mut r = LayerRates::default();
        // One second of 60 frames: 15 per layer 0 (1000 bytes), 15 layer 1 (500), 30 layer 2 (250).
        for n in 0..=60u32 {
            let layer = [0, 2, 1, 2][n as usize % 4];
            let bytes = [1000, 500, 250][usize::from(layer)];
            r.add(
                layer,
                bytes,
                t0 + Duration::from_millis(u64::from(n) * 1000 / 60),
            );
        }
        assert_eq!(r.cumulative(), [120_000, 180_000, 240_000]);
        assert_eq!(r.top(), 2);
    }

    /// The dependency descriptors of a share's first 17 frames, captured in the SFU from Chromium 158 (web app, L1T3,
    /// 2026-12-27). The keyframe's has the structure. From frame 2 the templates repeat every 8 frames, as in the whole
    /// capture of 1801 frames, up to each next keyframe.
    const CHROMIUM_KEY: &str = "8000018002044eaaaf2860414d34538a094040efc086c0";
    const CHROMIUM: [&str; 16] = [
        "850002", "830003", "850004", "820005", "860006", "840007", "850008", "810009", "85000a",
        "83000b", "85000c", "82000d", "86000e", "84000f", "850010", "810011",
    ];

    /// A frame as the SFU reads it, its number, and the numbers of the frames it refers to, straight from the DD.
    type Read = (FrameLayer, u64, Vec<u64>);

    /// A share's frames, the first a keyframe, as the SFU reads them from their DDs. H.264 has the same ones as VP8.
    fn read(dds: impl Iterator<Item = DependencyDescriptor>) -> Vec<Read> {
        let mut reader = LayerReader::default();
        let mut h264_reader = LayerReader::default();
        let mut structure = None;
        dds.enumerate()
            .map(|(i, dd)| {
                let parsed = dd.parse(structure.as_ref()).unwrap();
                structure = structure.take().or(parsed.attached_structure);
                let number = u64::from(parsed.truncated_frame_number);
                let refs = parsed.frame_diffs.iter().map(|d| number - u64::from(*d));
                // With a DD, Chromium leaves the layer, the `Y` bit and the picture id out of VP8's own descriptor.
                let vp8 = vp8(None, i == 0);
                let frame = reader.read_parts(&vp8, Some(&dd)).unwrap();
                assert_eq!(
                    h264_reader.read_parts(&h264(i == 0), Some(&dd)),
                    Some(frame)
                );
                (frame, number, refs.collect())
            })
            .collect()
    }

    fn h264(is_keyframe: bool) -> CodecExtra {
        CodecExtra::H264(H264CodecExtra { is_keyframe })
    }

    fn vp8(picture_id: Option<u64>, is_keyframe: bool) -> CodecExtra {
        CodecExtra::Vp8(Vp8CodecExtra {
            discardable: false,
            sync: false,
            layer_index: 0,
            picture_id,
            tl0_picture_id: None,
            is_keyframe,
        })
    }

    /// `n` frames of that capture. Later frames repeat the last 8 with new frame numbers.
    fn chromium(n: usize) -> Vec<Read> {
        let dd = |i: usize| {
            let hex = match i {
                0 => CHROMIUM_KEY,
                1..=16 => CHROMIUM[i - 1],
                _ => CHROMIUM[8 + (i - 1) % 8],
            };
            let mut dd: Vec<u8> = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect();
            dd[1..3].copy_from_slice(&(i as u16 + 1).to_be_bytes());
            DependencyDescriptor::from_bytes(dd).unwrap()
        };
        read((0..n).map(dd))
    }

    /// `n` frames as the desktop app sends them.
    fn desktop(n: usize) -> Vec<Read> {
        let structure = l1t3_structure();
        read((0..n as u64).map(|i| l1t3_descriptor(&structure, i)))
    }

    /// Forward `frames` with the target that `target(i)` says, and check that no forwarded frame refers to one that was
    /// not. Returns which frames went out.
    fn forwarded(frames: &[Read], target: impl Fn(usize) -> u8) -> Vec<bool> {
        let mut f = LayerFilter::default();
        let mut sent = std::collections::HashSet::new();
        let went = |(i, (frame, number, refs)): (usize, &Read)| {
            f.target = target(i);
            let go = f.forward(*frame);
            if go {
                assert!(
                    refs.iter().all(|r| sent.contains(r)),
                    "frame {number} refers to {refs:?}, not all sent"
                );
                sent.insert(*number);
            }
            go
        };
        frames.iter().enumerate().map(went).collect()
    }

    #[test]
    fn a_share_gets_back_to_every_frame_without_a_keyframe() {
        for (frames, down) in [
            (chromium(80), 0),
            (chromium(80), 1),
            (desktop(80), 0),
            (desktop(80), 1),
        ] {
            // Down for 24 frames, then up at any place in the 8 frame cycle.
            for back in 40..48 {
                let went = forwarded(&frames, |i| if (16..back).contains(&i) { down } else { 2 });
                let count = |r: std::ops::Range<usize>| went[r].iter().filter(|w| **w).count();
                assert_eq!(count(0..16), 16, "every frame at first");
                assert_eq!(count(16..40), [6, 12][usize::from(down)], "thinned");
                assert_eq!(
                    count(back + 8..80),
                    80 - back - 8,
                    "from layer {down} at {back}: every frame within one cycle"
                );
            }
        }
    }

    #[test]
    fn no_target_makes_a_frame_go_out_without_the_frames_it_refers_to() {
        // A new target every few frames, at every place of the cycle (a fixed pseudo-random walk).
        let mut x = 1u32;
        let targets: Vec<u8> = (0..4000)
            .scan(2, |t, _| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                if (x >> 16).is_multiple_of(5) {
                    *t = ((x >> 20) % 3) as u8;
                }
                Some(*t)
            })
            .collect();
        for frames in [chromium(4000), desktop(4000)] {
            let went = forwarded(&frames, |i| targets[i]);
            for (i, (frame, ..)) in frames.iter().enumerate() {
                assert!(frame.layer > 0 || went[i], "layer 0 always goes out");
                assert!(
                    frame.layer <= targets[i] || !went[i],
                    "never over the target"
                );
            }
        }
    }

    #[test]
    fn a_reference_past_the_history_counts_as_withheld_if_anything_that_old_was() {
        let frame = |number, diff: u32, layer| FrameLayer {
            layer,
            needs: Needs::Frames {
                number,
                refs: 1 << diff.min(OLDEST),
            },
            keyframe: false,
        };
        let mut f = LayerFilter {
            target: 0,
            ..Default::default()
        };
        assert!(!f.forward(frame(1, 1, 1)));
        f.target = 2;
        assert!(f.forward(frame(2, 2, 0)));
        assert!(!f.forward(frame(500, 499, 2)), "refers to frame 1");
        assert!(f.forward(frame(501, 2, 2)));
        assert_eq!(age(1, 63), 1 << 63);
        assert_eq!(age(1 << 63 | 1, 1), 1 << 63 | 2);
        assert_eq!(age(0, i64::MAX), 0);
        assert_eq!(age(5, -3), 5);
    }

    #[test]
    fn a_share_without_layers_goes_out_whole_at_any_target() {
        // Firefox: no DD, and no layer in VP8's own descriptor.
        let mut reader = LayerReader::default();
        let mut f = LayerFilter::default();
        for n in 0..40 {
            let vp8 = vp8(Some(n), n == 0);
            f.target = (n / 5 % 3) as u8;
            assert!(f.forward(reader.read_parts(&vp8, None).unwrap()), "{n}");
        }
        // H.264 without a DD has no layer at all: nothing is thinned.
        assert_eq!(reader.read_parts(&h264(false), None), None);
    }
}
