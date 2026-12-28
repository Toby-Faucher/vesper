//! Checks the share sound capture (`voice/sound.rs`) on a real PipeWire. `desktop/scripts/share-sound-probe.sh` runs it on a
//! private one, with no sound card and nothing of the desktop's.
//!
//! This process plays 440 Hz, as Vesper plays the call, and starts a second one that plays 880 Hz, as a game would. The
//! capture must have the second, on the side it plays on, and nothing of the first. Then the second one stops, and a third
//! starts at 660 Hz while the capture runs.

#[cfg(target_os = "linux")]
fn main() {
    linux::main();
}

#[cfg(not(target_os = "linux"))]
fn main() {
    println!("PipeWire is Linux only");
}

#[cfg(target_os = "linux")]
mod linux {
    use std::process::{Child, Command};
    use std::time::{Duration, Instant};

    use pipewire as pw;
    use pw::spa;
    use vesper_desktop::voice::sound;

    const RATE: u32 = 48_000;
    const OURS: f32 = 440.;
    const THEIRS: f32 = 880.;
    const LATER: f32 = 660.;

    pub fn main() {
        if let Some(hz) = std::env::args().nth(1) {
            tone(hz.parse().expect("a frequency")).expect("PipeWire plays the tone");
            return;
        }
        log::set_logger(&Print).expect("no logger yet");
        log::set_max_level(log::LevelFilter::Debug);
        sound::support().expect("sound can be shared here");
        std::thread::spawn(|| tone(OURS).expect("PipeWire plays our tone"));
        let mut game = play(THEIRS);
        let mut capture = sound::open();
        let first = listen(&mut *capture);
        println!("with a second program: {first:?}");
        let _ = game.kill().and_then(|()| game.wait());
        let mut later = play(LATER);
        let second = listen(&mut *capture);
        println!("after it stopped and a third started: {second:?}");
        let _ = later.kill().and_then(|()| later.wait());

        assert!(capture.alive(), "the capture ended");
        assert!(first.theirs[0] > 0.1, "the other program is missing");
        assert!(first.theirs[1] < 0.005, "it plays on the left only");
        assert!(
            second.later[0] > 0.1,
            "a program that started later is missing"
        );
        assert!(
            second.theirs[0] < 0.005,
            "a program that stopped is still there"
        );
        for l in [first, second] {
            assert!(
                l.ours.iter().all(|v| *v < 0.0005),
                "our own playback is captured"
            );
        }
        println!("share-sound-probe: ok");
    }

    /// What the capture logs, on stderr.
    struct Print;
    impl log::Log for Print {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, r: &log::Record) {
            eprintln!("{}: {}", r.level(), r.args());
        }
        fn flush(&self) {}
    }

    fn play(hz: f32) -> Child {
        Command::new(std::env::current_exe().expect("this program"))
            .arg(hz.to_string())
            .spawn()
            .expect("a second program starts")
    }

    /// The level of each tone on the left and right.
    #[derive(Debug)]
    struct Levels {
        ours: [f32; 2],
        theirs: [f32; 2],
        later: [f32; 2],
    }

    /// Three seconds of the capture, of which the last counts.
    fn listen(capture: &mut dyn sound::ShareSound) -> Levels {
        let end = Instant::now() + Duration::from_secs(3);
        let mut got = vec![];
        while Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
            capture.read(&mut got);
        }
        println!("{} samples in 3 s", got.len() / 2);
        let last = &got[got.len().saturating_sub(RATE as usize * 2)..];
        let level = |hz: f32| {
            [0, 1].map(|side| {
                let (mut re, mut im) = (0f64, 0f64);
                for (i, f) in last.as_chunks::<2>().0.iter().enumerate() {
                    let a = std::f64::consts::TAU * i as f64 * f64::from(hz) / f64::from(RATE);
                    re += f64::from(f[side]) * a.cos();
                    im += f64::from(f[side]) * a.sin();
                }
                (2. * (re * re + im * im).sqrt() / (last.len() / 2).max(1) as f64) as f32
            })
        };
        Levels {
            ours: level(OURS),
            theirs: level(THEIRS),
            later: level(LATER),
        }
    }

    /// Plays `hz` on the left until the process ends.
    fn tone(hz: f32) -> Result<(), pw::Error> {
        pw::init();
        let main = pw::main_loop::MainLoopRc::new(None)?;
        let context = pw::context::ContextRc::new(&main, None)?;
        let core = context.connect_rc(None)?;
        let stream = pw::stream::StreamBox::new(
            &core,
            "tone",
            pw::properties::properties! {
                *pw::keys::MEDIA_TYPE => "Audio",
                *pw::keys::MEDIA_CATEGORY => "Playback",
                *pw::keys::MEDIA_ROLE => "Game",
            },
        )?;
        let _events = stream
            .add_local_listener_with_user_data(0u64)
            .process(move |stream, at| {
                let Some(mut buffer) = stream.dequeue_buffer() else {
                    return;
                };
                let Some(d) = buffer.datas_mut().first_mut() else {
                    return;
                };
                let Some(bytes) = d.data() else { return };
                let frames = (bytes.len() / 8).min(1_024);
                for f in bytes.as_chunks_mut::<8>().0.iter_mut().take(frames) {
                    let phase = (*at as f64 * f64::from(hz) / f64::from(RATE)).fract();
                    let v = (0.4 * (phase * std::f64::consts::TAU).sin()) as f32;
                    f[..4].copy_from_slice(&v.to_le_bytes());
                    f[4..].fill(0);
                    *at += 1;
                }
                let chunk = d.chunk_mut();
                *chunk.offset_mut() = 0;
                *chunk.stride_mut() = 8;
                *chunk.size_mut() = (frames * 8) as u32;
            })
            .register()?;
        let mut info = spa::param::audio::AudioInfoRaw::new();
        info.set_format(spa::param::audio::AudioFormat::F32LE);
        info.set_rate(RATE);
        info.set_channels(2);
        let mut position = [0; spa::param::audio::MAX_CHANNELS];
        position[0] = spa::sys::SPA_AUDIO_CHANNEL_FL;
        position[1] = spa::sys::SPA_AUDIO_CHANNEL_FR;
        info.set_position(position);
        let format = spa::pod::Object {
            type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
            id: spa::param::ParamType::EnumFormat.as_raw(),
            properties: info.into(),
        };
        let bytes = spa::pod::serialize::PodSerializer::serialize(
            std::io::Cursor::new(Vec::new()),
            &spa::pod::Value::Object(format),
        )
        .map_err(|_| pw::Error::CreationFailed)?
        .0
        .into_inner();
        let mut params = [spa::pod::Pod::from_bytes(&bytes).ok_or(pw::Error::CreationFailed)?];
        stream.connect(
            spa::utils::Direction::Output,
            None,
            pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
            &mut params,
        )?;
        main.run();
        Ok(())
    }
}
