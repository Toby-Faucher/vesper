//! The VP8 encoder: the desktop app's settings for a share (`desktop/src/voice/share.rs` `Vp8`, ADR 0012 and 0016) for one
//! fixed size. Three temporal layers, so the SFU can send a viewer on a slow link fewer frames.

use std::num::NonZero;
use std::time::Duration;

use vpx_rs::enc::ctrl::EncoderControlSet as Set;
use vpx_rs::enc::{
    CodecId, EncoderFrameFlags as F, EncodingDeadline, ErrorResilient, KeyFrameMode, Packet,
    RateControl, TemporalLayer, Timebase,
};

use crate::layers::PATTERN;
use crate::{HEIGHT, WIDTH};

/// libvpx's realtime speed. Films and pages at 1080p30 on two to four small cores: docs/tv.md has the measurements.
const CPU_USED: i32 = -8;
const THREADS: u32 = 2;
const RATE_BUFFER: Duration = Duration::from_secs(1);

pub struct Encoder {
    enc: vpx_rs::Encoder<u8>,
    since_key: Option<u64>,
    clock: (u64, u64),
}

fn layer_kbps(kbps: u32) -> [u32; 3] {
    [40, 60, 100].map(|p| kbps * p / 100)
}

impl Encoder {
    pub fn new(kbps: u32) -> Result<Encoder, vpx_rs::Error> {
        let clock = Timebase {
            num: NonZero::<u32>::MIN,
            den: NonZero::new(90_000).expect("not 0"),
        };
        let rate = RateControl::ConstantBitRate(kbps);
        let (w, h) = (u32::from(WIDTH), u32::from(HEIGHT));
        let mut c = vpx_rs::EncoderConfig::<u8>::new(CodecId::VP8, w, h, clock, rate)?;
        c.temporal_layers = layer_kbps(kbps)
            .iter()
            .zip([4, 2, 1])
            .map(|(k, every)| TemporalLayer::new(*k, every))
            .collect();
        c.temporal_periodicity = PATTERN.map(u32::from).to_vec();
        c.layer_target_bitrate[..3].copy_from_slice(&layer_kbps(kbps));
        c.threads = THREADS;
        c.error_resilient = ErrorResilient::DEFAULT;
        c.lag_in_frames = 0;
        c.kf_mode = KeyFrameMode::Disabled;
        c.rc_resize_allowed = None;
        c.rc_buf_optimal_sz = RATE_BUFFER;
        c.rc_buf_initial_sz = RATE_BUFFER;
        c.rc_buf_sz = RATE_BUFFER * 6 / 5;
        let mut enc = vpx_rs::Encoder::new(c)?;
        enc.codec_control_set(Set::CpuUsed(CPU_USED))?;
        enc.codec_control_set(Set::StaticThreshold(1))?;
        Ok(Encoder {
            enc,
            since_key: None,
            clock: (0, 0),
        })
    }

    pub fn set_kbps(&mut self, kbps: u32) -> Result<(), vpx_rs::Error> {
        self.enc.set_bitrate(kbps, &layer_kbps(kbps))
    }

    /// One frame at `rtp` (90 kHz), and how many frames ago the last keyframe was. None if libvpx dropped it. The frames
    /// refer to each other as `desktop/src/voice/share.rs` `Vp8::encode` says.
    pub fn encode(&mut self, i420: &[u8], rtp: u64, key: bool) -> Option<(Vec<u8>, u64)> {
        let (w, h) = (usize::from(WIDTH), usize::from(HEIGHT));
        let pic =
            vpx_rs::YUVImageData::from_raw_data(vpx_rs::ImageFormat::I420, w, h, i420).ok()?;
        let since = match self.since_key {
            Some(n) if !key => n + 1,
            _ => 0,
        };
        let no_update = F::NO_UDP_LAST | F::NO_UDP_GF | F::NO_UDP_ARF;
        let flags = match since % 4 {
            _ if since == 0 => F::FORCE_KF,
            0 => F::NO_REF_GF | F::NO_REF_ARF | F::NO_UDP_GF | F::NO_UDP_ARF,
            1 => F::NO_REF_GF | F::NO_REF_ARF | no_update,
            2 => F::NO_REF_GF | F::NO_REF_ARF | F::NO_UDP_LAST | F::NO_UDP_ARF,
            _ => F::NO_REF_ARF | no_update,
        };
        let layer = i32::from(PATTERN[since as usize % 4]);
        self.enc
            .codec_control_set(Set::Vp8TemporalLayerID(layer))
            .ok()?;
        // At most a tenth of a second: a still page must not save up bits for one huge frame.
        let ticks = rtp.saturating_sub(self.clock.0).clamp(1, 9_000);
        self.clock = (rtp, self.clock.1 + ticks);
        let mut packets = self
            .enc
            .encode(
                self.clock.1 as i64,
                ticks,
                pic,
                EncodingDeadline::Realtime,
                flags,
            )
            .ok()?;
        let data = packets.find_map(|p| match p {
            Packet::CompressedFrame(f) => Some(f.data),
            _ => None,
        })?;
        self.since_key = Some(since);
        Some((data, since))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_frame_and_an_asked_one_are_keyframes() {
        let mut e = Encoder::new(3000).unwrap();
        let grey = vec![128u8; usize::from(WIDTH) * usize::from(HEIGHT) * 3 / 2];
        let mut at = 0;
        let mut frame = |key| {
            at += 3000;
            let (data, since) = e.encode(&grey, at, key).expect("a frame");
            // Bit 0 of a VP8 frame is 0 on a keyframe (RFC 6386).
            assert_eq!(data[0] & 1 == 0, since == 0);
            since
        };
        assert_eq!(
            [frame(false), frame(false), frame(true), frame(false)],
            [0, 1, 0, 1]
        );
    }
}
