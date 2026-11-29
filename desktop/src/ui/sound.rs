//! The ring of an incoming DM call, the web's `chime('ring')` (`web/src/lib/ui/chime.ts`): E5 C5 E5 C5, 160 ms
//! triangle notes 40 ms apart, each a 10 ms rise then an exponential fall, at the web's default volume (50: a peak of
//! 0.08). It plays on the chosen speakers, on a thread of its own, apart from a call's audio.
//!
//! Not here: the web's other call sounds (join, leave, mute, connect). Settings > Notifications has the ring's switch
//! and volume.

use std::sync::Arc;
use std::time::Duration;

use crate::voice::{AudioDevices, FRAME, RATE};

/// The ring repeats this often while the prompt shows (`RING_EVERY_MS`).
pub const RING_EVERY: Duration = Duration::from_millis(2500);

const NOTES: [f32; 4] = [659.25, 523.25, 659.25, 523.25];
const STEP: f32 = 0.16;
const GAP: f32 = 0.04;
const PEAK: f32 = 0.08;

/// The ring as 48 kHz mono samples.
pub fn ring() -> Vec<f32> {
    let rate = RATE as f32;
    let start = 0.01;
    let len = start + NOTES.len() as f32 * (STEP + GAP) - GAP;
    (0..(len * rate).round() as usize)
        .map(|n| {
            let s = n as f32 / rate;
            NOTES
                .iter()
                .enumerate()
                .map(|(i, hz)| {
                    let t = s - (start + i as f32 * (STEP + GAP));
                    if !(0.0..STEP).contains(&t) {
                        return 0.0;
                    }
                    let level = if t < 0.01 {
                        PEAK * t / 0.01
                    } else {
                        PEAK * (0.0001 / PEAK).powf((t - 0.01) / (STEP - 0.01))
                    };
                    let phase = (hz * t).fract();
                    level * (4.0 * (phase - 0.5).abs() - 1.0)
                })
                .sum()
        })
        .collect()
}

/// Plays the ring once on `speakers` (none: the default) at `volume` (0 to 100; 50 is [`ring`]'s own level). A device
/// that does not open plays nothing.
pub fn play_ring(audio: Arc<dyn AudioDevices>, speakers: Option<String>, volume: u32) {
    let _ = std::thread::Builder::new()
        .name("vesper-ring".into())
        .spawn(move || {
            let Ok(mut out) = audio.output(speakers.as_deref()) else {
                return;
            };
            // In 20 ms steps: the output keeps 200 ms at most.
            let gain = volume.min(100) as f32 / 50.;
            let samples: Vec<f32> = ring().into_iter().map(|s| s * gain).collect();
            for chunk in samples.chunks(FRAME) {
                out.write(chunk);
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(250));
        });
}

/// A soundboard clip (ADR 0018) as 48 kHz mono samples at `gain`: its Ogg Opus file decoded with the call's own Opus
/// decoder, the pre-skip dropped and the padding cut. `None` for a file that is not one.
pub fn decode_clip(file: &[u8], gain: f32) -> Option<Vec<f32>> {
    let clip = vesper_clip::ogg::read(file)?;
    if clip.channels != 1 {
        return None;
    }
    let mut dec = opus::Decoder::new(RATE, opus::Channels::Mono).ok()?;
    let mut out = Vec::with_capacity(clip.samples as usize + FRAME * 2);
    let mut buf = vec![0f32; 5760];
    for p in &clip.packets {
        let n = dec.decode_float(p, &mut buf, false).ok()?;
        out.extend_from_slice(&buf[..n]);
    }
    let skip = usize::from(clip.pre_skip).min(out.len());
    out.drain(..skip);
    out.truncate(clip.samples as usize);
    out.iter_mut().for_each(|s| *s *= gain);
    Some(out)
}

/// Plays a clip once on `speakers` (none: the default), on a thread of its own, apart from the call's audio and never
/// through the mic path. A file that does not decode or a device that does not open plays nothing.
pub fn play_clip(
    audio: Arc<dyn AudioDevices>,
    speakers: Option<String>,
    file: Arc<Vec<u8>>,
    gain: f32,
) {
    let _ = std::thread::Builder::new()
        .name("vesper-clip".into())
        .spawn(move || {
            let Some(samples) = decode_clip(&file, gain) else {
                return;
            };
            let Ok(mut out) = audio.output(speakers.as_deref()) else {
                return;
            };
            for chunk in samples.chunks(FRAME) {
                out.write(chunk);
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(250));
        });
}

#[cfg(test)]
mod tests {
    /// A clip as the server writes it decodes back to its length, at the gain asked.
    #[test]
    fn a_clip_file_decodes_to_its_samples() {
        use super::{FRAME, RATE, decode_clip};
        let tone: Vec<f32> = (0..30_000)
            .map(|n| 0.3 * (n as f32 * 440. * std::f32::consts::TAU / RATE as f32).sin())
            .collect();
        let mut enc =
            opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::Audio).unwrap();
        let skip = enc.get_lookahead().unwrap() as u16;
        let mut padded = tone.clone();
        padded.resize((tone.len() + usize::from(skip)).div_ceil(FRAME) * FRAME, 0.);
        let packets: Vec<Vec<u8>> = padded
            .chunks(FRAME)
            .map(|f| enc.encode_vec_float(f, 4000).unwrap())
            .collect();
        let file = vesper_clip::ogg::write(&packets, skip, tone.len() as u64);
        let full = decode_clip(&file, 1.).unwrap();
        assert_eq!(full.len(), tone.len());
        let peak = |x: &[f32]| x.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!((0.25..0.35).contains(&peak(&full)), "{}", peak(&full));
        let half = decode_clip(&file, 0.25).unwrap();
        assert!((peak(&half) - peak(&full) * 0.25).abs() < 0.01);
        assert_eq!(decode_clip(b"not ogg", 1.), None);
    }

    #[test]
    fn the_ring_is_four_quiet_notes() {
        let r = super::ring();
        assert_eq!(r.len(), 36_960, "770 ms at 48 kHz");
        let peak = r.iter().fold(0f32, |a, s| a.max(s.abs()));
        assert!(peak > 0.07 && peak <= 0.08, "{peak}");
        assert_eq!(r[0], 0.0, "it starts silent");
        // The gap between the first two notes is silent.
        assert!(
            r[(0.175 * 48_000.) as usize..(0.205 * 48_000.) as usize]
                .iter()
                .all(|s| s.abs() < 1e-3)
        );
    }
}
