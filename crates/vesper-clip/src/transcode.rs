//! An upload to a clip: decode (wav, mp3, flac, Ogg Vorbis, AAC in mp4, Opus in Ogg or WebM), mix to mono,
//! resample to 48 kHz, trim silence at both ends, cap the loudness, encode Opus, wrap in Ogg.
//!
//! The input is untrusted. A small file can unpack to hours of audio (a FLAC of silence), so decoding stops at
//! [`DECODE_MAX_MS`] of audio, and the sample rate and channel count are checked before anything is allocated
//! for them.

use std::io::Cursor;

use opus::{Application, Bitrate, Channels};
use rubato::{FftFixedIn, Resampler};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, CODEC_TYPE_OPUS, DecoderOptions};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::{FRAME, RATE};

/// Decoding stops past this much audio, before the silence is trimmed.
pub const DECODE_MAX_MS: u32 = 20_000;
/// Opus bitrate of a clip (bits/s). 5 s is about 40 kB.
pub const BITRATE: i32 = 64_000;
/// Below this level (about -60 dBFS) a sample counts as silence when trimming.
const SILENCE: f32 = 0.001;
/// The loudest a clip may peak (-1 dBFS).
const MAX_PEAK: f32 = 0.89;
/// The loudest a clip's RMS may be (about -16 dBFS): no clip is much louder than speech.
const MAX_RMS: f32 = 0.16;

/// Why an upload is not a clip. `Display` is the text the user sees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Not an audio file this server reads.
    Unreadable,
    /// Nothing but silence.
    Silent,
    /// Longer than allowed after trimming silence (ms).
    TooLong(u32),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Unreadable => {
                f.write_str("not an audio file this server reads (wav, mp3, ogg, opus, flac, m4a)")
            }
            Refused::Silent => f.write_str("the clip is silent"),
            Refused::TooLong(ms) => write!(f, "the clip is {:.1} s long", f64::from(*ms) / 1000.0),
        }
    }
}

impl std::error::Error for Refused {}

/// A transcoded clip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clip {
    /// Ogg Opus, mono, 48 kHz.
    pub ogg: Vec<u8>,
    pub duration_ms: u32,
}

/// `input` as a clip of at most `max_ms`.
pub fn transcode(input: &[u8], max_ms: u32) -> Result<Clip, Refused> {
    let (mono, rate) = decode(input)?;
    let mut pcm = resample(&mono, rate)?;
    trim(&mut pcm);
    if pcm.is_empty() {
        return Err(Refused::Silent);
    }
    let duration_ms = (pcm.len() as u64 * 1000).div_ceil(u64::from(RATE)) as u32;
    if duration_ms > max_ms {
        return Err(Refused::TooLong(duration_ms));
    }
    level(&mut pcm);
    let ogg = encode(&pcm).ok_or(Refused::Unreadable)?;
    Ok(Clip { ogg, duration_ms })
}

/// Mono samples and their rate, at most [`DECODE_MAX_MS`] long.
fn decode(input: &[u8]) -> Result<(Vec<f32>, u32), Refused> {
    let mss = MediaSourceStream::new(Box::new(Cursor::new(input.to_vec())), Default::default());
    let probed = symphonia::default::get_probe()
        .format(
            &Hint::new(),
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|_| Refused::Unreadable)?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or(Refused::Unreadable)?;
    let track_id = track.id;
    let params = track.codec_params.clone();
    let rate = params.sample_rate.ok_or(Refused::Unreadable)?;
    if !(8_000..=192_000).contains(&rate) {
        return Err(Refused::Unreadable);
    }
    let limit = (u64::from(rate) * u64::from(DECODE_MAX_MS) / 1000) as usize;
    let mut mono: Vec<f32> = Vec::new();

    if params.codec == CODEC_TYPE_OPUS {
        // symphonia 0.5 demuxes Opus but has no decoder for it.
        let channels = params.channels.map_or(1, |c| c.count());
        let ch = match channels {
            1 => Channels::Mono,
            2 => Channels::Stereo,
            _ => return Err(Refused::Unreadable),
        };
        let mut dec = opus::Decoder::new(RATE, ch).map_err(|_| Refused::Unreadable)?;
        let mut buf = vec![0f32; 5760 * channels];
        while mono.len() < limit {
            let packet = match format.next_packet() {
                Ok(p) => p,
                Err(_) => break,
            };
            if packet.track_id() != track_id {
                continue;
            }
            let n = dec
                .decode_float(&packet.data, &mut buf, false)
                .map_err(|_| Refused::Unreadable)?;
            mix_down(&buf[..n * channels], channels, &mut mono);
        }
        mono.truncate(limit);
        return Ok((mono, RATE));
    }

    let mut decoder = symphonia::default::get_codecs()
        .make(&params, &DecoderOptions::default())
        .map_err(|_| Refused::Unreadable)?;
    let mut samples: Option<SampleBuffer<f32>> = None;
    while mono.len() < limit {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(_) => break,
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            // One bad frame in an mp3 is common: skip it, as players do.
            Err(SymError::DecodeError(_)) => continue,
            Err(_) => return Err(Refused::Unreadable),
        };
        let spec = *decoded.spec();
        let channels = spec.channels.count();
        if channels == 0 || channels > 8 || spec.rate != rate {
            return Err(Refused::Unreadable);
        }
        let need = decoded.capacity() as u64;
        let buf = match &mut samples {
            Some(b) if b.capacity() as u64 >= need * channels as u64 => b,
            _ => samples.insert(SampleBuffer::new(need, spec)),
        };
        buf.copy_interleaved_ref(decoded);
        mix_down(buf.samples(), channels, &mut mono);
    }
    mono.truncate(limit);
    Ok((mono, rate))
}

fn mix_down(interleaved: &[f32], channels: usize, out: &mut Vec<f32>) {
    let k = 1.0 / channels as f32;
    out.extend(
        interleaved
            .chunks_exact(channels)
            .map(|f| f.iter().sum::<f32>() * k),
    );
}

fn resample(pcm: &[f32], rate: u32) -> Result<Vec<f32>, Refused> {
    if rate == RATE || pcm.is_empty() {
        return Ok(pcm.to_vec());
    }
    let chunk = 1024;
    let mut r = FftFixedIn::<f32>::new(rate as usize, RATE as usize, chunk, 2, 1)
        .map_err(|_| Refused::Unreadable)?;
    let delay = r.output_delay();
    let want = (pcm.len() as u64 * u64::from(RATE) / u64::from(rate)) as usize;
    let mut out = Vec::with_capacity(want + delay + chunk * 2);
    let mut at = 0;
    // Zeros after the end push the resampler's delay out.
    while out.len() < want + delay {
        let n = r.input_frames_next();
        let mut block = vec![0f32; n];
        if at < pcm.len() {
            let take = n.min(pcm.len() - at);
            block[..take].copy_from_slice(&pcm[at..at + take]);
        }
        at += n;
        let o = r.process(&[block], None).map_err(|_| Refused::Unreadable)?;
        out.extend_from_slice(&o[0]);
    }
    Ok(out[delay..delay + want].to_vec())
}

/// Drops silence at the start and the end, keeping 10 ms on each side.
fn trim(pcm: &mut Vec<f32>) {
    let pad = RATE as usize / 100;
    let Some(first) = pcm.iter().position(|s| s.abs() > SILENCE) else {
        pcm.clear();
        return;
    };
    let last = pcm.iter().rposition(|s| s.abs() > SILENCE).unwrap_or(first);
    let end = (last + 1 + pad).min(pcm.len());
    pcm.truncate(end);
    pcm.drain(..first.saturating_sub(pad));
}

/// Turns a clip down when it peaks or averages louder than allowed. Never up.
fn level(pcm: &mut [f32]) {
    let peak = pcm.iter().fold(0f32, |m, s| m.max(s.abs()));
    let rms = (pcm.iter().map(|s| s * s).sum::<f32>() / pcm.len() as f32).sqrt();
    let gain = 1f32
        .min(MAX_PEAK / peak.max(1e-9))
        .min(MAX_RMS / rms.max(1e-9));
    if gain < 1.0 {
        pcm.iter_mut().for_each(|s| *s *= gain);
    }
}

fn encode(pcm: &[f32]) -> Option<Vec<u8>> {
    let mut enc = opus::Encoder::new(RATE, Channels::Mono, Application::Audio).ok()?;
    enc.set_bitrate(Bitrate::Bits(BITRATE)).ok()?;
    let lookahead = u16::try_from(enc.get_lookahead().ok()?).ok()?;
    // The decoder drops `lookahead` samples at the start: send that much more at the end.
    let total = pcm.len() + usize::from(lookahead);
    let frames = total.div_ceil(FRAME);
    let mut padded = pcm.to_vec();
    padded.resize(frames * FRAME, 0.0);
    let mut out = vec![0u8; 4000];
    let mut packets = Vec::with_capacity(frames);
    for f in padded.as_chunks::<FRAME>().0 {
        let n = enc.encode_float(f, &mut out).ok()?;
        packets.push(out[..n].to_vec());
    }
    Some(crate::ogg::write(&packets, lookahead, pcm.len() as u64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::assert_matches;

    /// A 16-bit PCM wav of `samples` at `rate` with `channels` interleaved.
    fn wav(samples: &[f32], rate: u32, channels: u16) -> Vec<u8> {
        let data: Vec<u8> = samples
            .iter()
            .flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())
            .collect();
        let mut b = b"RIFF".to_vec();
        b.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&channels.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
        b.extend_from_slice(&(channels * 2).to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(&data);
        b
    }

    fn tone(secs: f32, rate: u32, amp: f32) -> Vec<f32> {
        (0..(secs * rate as f32) as usize)
            .map(|n| amp * (n as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin())
            .collect()
    }

    /// Decodes a clip back to samples with libopus, after the pre-skip.
    fn play(ogg: &[u8]) -> Vec<f32> {
        let clip = crate::ogg::read(ogg).expect("an Ogg Opus file");
        assert_eq!(clip.channels, 1);
        let mut dec = opus::Decoder::new(RATE, Channels::Mono).unwrap();
        let mut out = Vec::new();
        let mut buf = vec![0f32; 5760];
        for p in &clip.packets {
            let n = dec.decode_float(p, &mut buf, false).unwrap();
            out.extend_from_slice(&buf[..n]);
        }
        out.drain(..usize::from(clip.pre_skip));
        out.truncate(clip.samples as usize);
        out
    }

    #[test]
    fn a_stereo_44k1_wav_becomes_a_mono_48k_opus_clip() {
        let left = tone(1.5, 44_100, 0.3);
        let stereo: Vec<f32> = left.iter().flat_map(|s| [*s, *s]).collect();
        let clip = transcode(&wav(&stereo, 44_100, 2), 5_000).unwrap();
        assert!(
            (1_490..=1_510).contains(&clip.duration_ms),
            "{}",
            clip.duration_ms
        );
        assert!(clip.ogg.len() < 20_000, "{} bytes", clip.ogg.len());
        let pcm = play(&clip.ogg);
        let ms = clip.duration_ms as usize;
        assert!(
            (ms * 48 - 48..=ms * 48).contains(&pcm.len()),
            "{} samples",
            pcm.len()
        );
        let rms = (pcm.iter().map(|s| s * s).sum::<f32>() / pcm.len() as f32).sqrt();
        // 0.3 peak sine: RMS 0.21, turned down to the 0.16 cap.
        assert!((0.13..0.18).contains(&rms), "rms {rms}");
    }

    #[test]
    fn our_ogg_file_is_read_by_another_demuxer() {
        let clip = transcode(&wav(&tone(0.5, 48_000, 0.1), 48_000, 1), 5_000).unwrap();
        let (pcm, rate) = decode(&clip.ogg).unwrap();
        assert_eq!(rate, RATE);
        assert!(pcm.len() > 20_000, "{}", pcm.len());
    }

    #[test]
    fn silence_is_trimmed_before_the_length_is_checked() {
        let mut pcm = vec![0.0; 48_000 * 3];
        pcm.extend(tone(1.0, 48_000, 0.1));
        pcm.extend(vec![0.0; 48_000 * 3]);
        let clip = transcode(&wav(&pcm, 48_000, 1), 5_000).unwrap();
        assert!(
            (1_000..=1_030).contains(&clip.duration_ms),
            "{}",
            clip.duration_ms
        );
        assert_eq!(
            transcode(&wav(&vec![0.0; 48_000], 48_000, 1), 5_000),
            Err(Refused::Silent)
        );
    }

    #[test]
    fn a_long_clip_is_refused_and_decoding_stops_early() {
        let long = wav(&tone(6.0, 16_000, 0.1), 16_000, 1);
        assert_matches!(
            transcode(&long, 5_000),
            Err(Refused::TooLong(ms)) if (5_990..=6_010).contains(&ms)
        );
        // Far past the decode cap: refused at the cap, not decoded to the end.
        let huge = wav(&tone(60.0, 8_000, 0.1), 8_000, 1);
        assert_eq!(
            transcode(&huge, 5_000),
            Err(Refused::TooLong(DECODE_MAX_MS))
        );
    }

    #[test]
    fn junk_is_unreadable() {
        assert_eq!(
            transcode(b"not audio at all", 5_000),
            Err(Refused::Unreadable)
        );
        assert_eq!(transcode(&[], 5_000), Err(Refused::Unreadable));
        assert_eq!(
            transcode(b"<html><script>alert(1)</script></html>", 5_000),
            Err(Refused::Unreadable)
        );
    }
}
