//! Temporal layers of a screen share, chosen per viewer (ADR 0009). A sharer encodes VP8 in three temporal layers
//! (L1T3): layer 0 has every 4th frame, layer 1 adds the frames between, layer 2 the rest. A frame never depends on a
//! higher layer, so dropping the top layers of a stream leaves it decodable at a half or a quarter of the frame
//! rate. Each viewer gets the layers its link can take: [`Chooser`] drops a layer when the viewer's receiver reports
//! (RTCP) show loss, and tries one back after a while. Not str0m's bandwidth estimate: with it str0m also paces each
//! viewer's video to the estimate, and in the load test noisy estimates cost free viewers frames.
//!
//! A frame's layer comes from the VP8 payload descriptor (`TID`, what browsers send) or from the dependency descriptor
//! (DD) header extension (what the desktop client sends: str0m's VP8 packetizer cannot write `TID`). Going down a layer
//! is safe at any frame; going up waits for a frame the encoder marked as a switch point (VP8's `Y` bit, DD's
//! `Switch`), or a keyframe. The SFU writes every frame again with new picture ids and no `TID`, so a viewer sees a
//! plain stream at a lower frame rate.

use std::time::{Duration, Instant};

use str0m::format::CodecExtra;
use str0m::media::MediaData;
use str0m::rtp::dependency_descriptor::{
    DecodeTargetIndication, DependencyDescriptor, DependencyDescriptorReceiver,
    ReceivedDependencyDescriptor,
};

/// Temporal layers the SFU tells apart; a higher one counts as the top.
pub const LAYERS: usize = 3;
const TOP: u8 = LAYERS as u8 - 1;

/// One incoming video frame's temporal layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FrameLayer {
    pub layer: u8,
    /// A viewer that forwards the layers below can start taking this frame's layer here.
    pub switch: bool,
    pub keyframe: bool,
}

/// The layer of each frame of one incoming video track.
#[derive(Debug, Default)]
pub(crate) struct LayerReader {
    dd: DependencyDescriptorReceiver,
}

impl LayerReader {
    /// `data`'s layer: from its dependency descriptor if it has one, else its VP8 payload descriptor. None for a frame
    /// that is not VP8, or a descriptor that does not parse (yet): such a frame counts as layer 0, sent to everyone.
    pub fn read(&mut self, data: &MediaData) -> Option<FrameLayer> {
        let dd = data.ext_vals.user_values.get::<DependencyDescriptor>();
        self.read_parts(&data.codec_extra, dd)
    }

    fn read_parts(
        &mut self,
        codec: &CodecExtra,
        dd: Option<&DependencyDescriptor>,
    ) -> Option<FrameLayer> {
        let CodecExtra::Vp8(vp8) = codec else {
            return None;
        };
        if let Some(dd) = dd {
            let r = self.dd.receive(dd);
            let ReceivedDependencyDescriptor::Parsed { descriptor, .. } = r else {
                return None;
            };
            let structure = self.dd.latest_shared_structure()?;
            let template = structure.template(descriptor.template_id)?;
            let layer = template.temporal_layer_id.min(TOP);
            // A switch point for the decode target of the frame's own layer.
            let target = structure
                .decode_targets()
                .iter()
                .position(|t| t.spatial_layer_id == 0 && t.temporal_layer_id == layer);
            let switch = target
                .and_then(|i| descriptor.decode_target_indications.get(i))
                .is_some_and(|d| *d == DecodeTargetIndication::Switch);
            return Some(FrameLayer {
                layer,
                switch,
                keyframe: vp8.is_keyframe,
            });
        }
        Some(FrameLayer {
            layer: vp8.layer_index.min(TOP),
            switch: vp8.sync,
            keyframe: vp8.is_keyframe,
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

/// One viewer's forwarding of one track: the highest layer it gets now, moving towards a target.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LayerFilter {
    current: u8,
    pub target: u8,
}

impl Default for LayerFilter {
    /// Every layer until a budget says otherwise.
    fn default() -> Self {
        LayerFilter {
            current: TOP,
            target: TOP,
        }
    }
}

impl LayerFilter {
    /// Whether to forward this frame. A keyframe takes the target at once (everything after it is decodable at any
    /// layer); otherwise the filter goes down at once and up one layer at a switch point of that layer.
    pub fn forward(&mut self, f: FrameLayer) -> bool {
        if f.keyframe || self.target < self.current {
            self.current = self.target;
        } else if self.target > self.current && f.switch && f.layer == self.current + 1 {
            self.current += 1;
        }
        f.layer <= self.current
    }

    /// The highest layer forwarded now.
    #[cfg(test)]
    pub fn current(&self) -> u8 {
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// L1T3's layers, frame by frame, as libwebrtc sends them: switch points on the first layer 1 and 2 frames after
    /// each layer 0 frame of an 8 frame cycle.
    fn l1t3(n: usize) -> FrameLayer {
        let layer = [0, 2, 1, 2][n % 4];
        FrameLayer {
            layer,
            switch: n % 8 < 4 && layer > 0,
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
        assert_eq!(f.current(), 2);
        f.target = 1;
        assert_eq!(got(&mut f, 24, 28), [0, 1]);
        // A keyframe takes the target at once.
        f.target = 2;
        let key = FrameLayer {
            layer: 0,
            switch: false,
            keyframe: true,
        };
        assert!(f.forward(key));
        assert_eq!(f.current(), 2);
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
}
