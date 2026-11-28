//! The ducking logic on a mixer held as plain data and a clock the tests move. `Rig::step` does what the thread's
//! `tick` does with the real mixer: read the streams when asked, set what the plan says.

use std::time::{Duration, Instant};

use super::*;

const ME: u32 = 7;

struct Rig {
    d: Ducking,
    streams: Vec<Stream>,
    /// Every set: the stream and its volume.
    sets: Vec<(String, Vec<f32>)>,
    /// Reading the mixer fails with this.
    fail: Option<String>,
}

impl Rig {
    fn new(streams: &[(&str, &str, u32, f32)], journal: Option<PathBuf>) -> Rig {
        let mut r = Rig {
            d: Ducking::new(ME, journal),
            streams: vec![],
            sets: vec![],
            fail: None,
        };
        for s in streams {
            r.add(*s);
        }
        r
    }
    /// The app quits and starts again with the same mixer and crash file.
    fn restart(self, journal: Option<PathBuf>) -> Rig {
        Rig {
            d: Ducking::new(ME, journal),
            ..self
        }
    }
    fn want(&mut self, w: Want, now: Instant) {
        self.d.want(w, now);
    }
    fn step(&mut self, now: Instant) -> Option<Instant> {
        if self.d.wake(now) {
            let read = match &self.fail {
                Some(e) => Err(e.clone()),
                None => Ok(self.streams.clone()),
            };
            for (k, v) in self.d.plan(read, now) {
                if let Some(s) = self.streams.iter_mut().find(|s| s.key == k) {
                    s.volume.clone_from(&v);
                }
                self.sets.push((k, v));
            }
        }
        self.d.next(now)
    }
    fn finish(&mut self, now: Instant) {
        self.d.release_now(now);
        self.step(now);
    }
    fn add(&mut self, (key, app, pid, v): (&str, &str, u32, f32)) {
        self.streams.push(Stream {
            key: key.into(),
            app: app.into(),
            pid,
            volume: vec![v, v],
        });
    }
    fn remove(&mut self, key: &str) {
        self.streams.retain(|s| s.key != key);
    }
    fn vol(&self, key: &str) -> f32 {
        let s = self.streams.iter().find(|s| s.key == key);
        s.expect("a stream").volume[0]
    }
    /// The user moves a slider.
    fn user_sets(&mut self, key: &str, v: f32) {
        let s = self.streams.iter_mut().find(|s| s.key == key);
        s.expect("a stream").volume = vec![v, v];
    }
    fn touched(&self, key: &str) -> bool {
        self.sets.iter().any(|(k, _)| k == key)
    }
}

fn want(active: bool, amount: f32, down: u64, up: u64) -> Want {
    Want {
        active,
        amount,
        down: Duration::from_millis(down),
        up: Duration::from_millis(up),
    }
}

fn ms(t0: Instant, n: u64) -> Instant {
    t0 + Duration::from_millis(n)
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.003
}

#[test]
fn the_level_fades_down_holds_and_fades_back_up() {
    let t0 = Instant::now();
    let mut e = Envelope::default();
    assert_eq!(e.next(t0), None, "nothing to do");
    e.set(want(true, 0.5, 200, 1000), t0);
    assert!(e.next(t0).is_some());
    assert!(close(e.advance(ms(t0, 100)), 0.75), "half way down");
    assert!(close(e.advance(ms(t0, 200)), 0.5));
    assert!(close(e.advance(ms(t0, 900)), 0.5), "never below the amount");
    assert_eq!(e.next(ms(t0, 900)), None, "held while speech goes on");

    e.set(want(false, 0.5, 200, 1000), ms(t0, 1000));
    assert!(close(e.advance(ms(t0, 1300)), 0.5), "held after the speech");
    assert_eq!(e.next(ms(t0, 1300)), Some(ms(t0, 1000) + HOLD));
    // The fade up starts once the hold is over: 0.5 over 1000 ms.
    let up_from = ms(t0, 1000) + HOLD;
    e.advance(up_from);
    assert!(close(e.advance(up_from + Duration::from_millis(500)), 0.75));
    assert!(close(e.advance(up_from + Duration::from_millis(1000)), 1.0));
    assert_eq!(e.next(up_from + Duration::from_millis(1000)), None);

    // Speech again during the hold: no fade up at all.
    e.set(want(true, 0.5, 0, 1000), ms(t0, 5000));
    assert!(close(e.advance(ms(t0, 5000)), 0.5), "a zero fade jumps");
    e.set(want(false, 0.5, 0, 1000), ms(t0, 5100));
    e.set(want(true, 0.5, 0, 1000), ms(t0, 5300));
    assert!(close(e.advance(ms(t0, 5800)), 0.5));
}

#[test]
fn vesper_itself_is_never_lowered_and_lowering_never_stacks() {
    let t0 = Instant::now();
    let mut r = Rig::new(&[("1", "music", 100, 0.8), ("2", "vesper", ME, 1.0)], None);
    r.want(want(true, 0.5, 0, 0), t0);
    r.step(t0);
    assert!(close(r.vol("1"), 0.4));
    assert!(!r.touched("2"), "our own stream");
    // The same want again, a step, a deeper amount: always from the original.
    r.want(want(true, 0.5, 0, 0), ms(t0, 10));
    r.step(ms(t0, 10));
    r.step(ms(t0, 2000));
    assert!(close(r.vol("1"), 0.4), "not 0.2");
    r.want(want(true, 0.75, 0, 0), ms(t0, 2100));
    r.step(ms(t0, 2100));
    assert!(close(r.vol("1"), 0.2), "0.8 * 0.25");
    // Back up, then down again: the original is read fresh, and is the user's.
    r.want(want(false, 0.75, 0, 0), ms(t0, 3000));
    r.step(ms(t0, 3000) + HOLD);
    assert!(close(r.vol("1"), 0.8));
    r.want(want(true, 0.5, 0, 0), ms(t0, 5000));
    r.step(ms(t0, 5000));
    assert!(close(r.vol("1"), 0.4));
    assert!(!r.touched("2"));
}

#[test]
fn a_fade_sets_the_streams_step_by_step() {
    let t0 = Instant::now();
    let mut r = Rig::new(&[("1", "music", 100, 1.0)], None);
    r.want(want(true, 0.4, 400, 800), t0);
    let mut t = t0;
    let mut seen = vec![];
    while let Some(next) = r.step(t) {
        if t > ms(t0, 1000) {
            break;
        }
        seen.push(r.vol("1"));
        t = next;
    }
    assert!(seen.windows(2).all(|w| w[1] <= w[0]), "only down: {seen:?}");
    assert!(seen.len() >= 8, "about 400 / 40 steps: {seen:?}");
    assert!(close(r.vol("1"), 0.6));
    assert!(!r.d.tracker.idle());
}

#[test]
fn a_stream_the_user_moves_is_theirs_again() {
    let t0 = Instant::now();
    let mut r = Rig::new(&[("1", "music", 100, 1.0), ("2", "game", 101, 0.5)], None);
    r.want(want(true, 0.5, 0, 0), t0);
    r.step(t0);
    assert!(close(r.vol("1"), 0.5) && close(r.vol("2"), 0.25));
    r.user_sets("1", 0.9);
    r.step(ms(t0, 1000));
    assert!(close(r.vol("1"), 0.9), "left where the user put it");
    r.want(want(false, 0.5, 0, 0), ms(t0, 2000));
    r.step(ms(t0, 2000) + HOLD);
    assert!(close(r.vol("1"), 0.9), "and not put back");
    assert!(close(r.vol("2"), 0.5), "the other comes back");
    assert!(r.d.tracker.idle());
}

#[test]
fn streams_that_start_or_end_while_lowered() {
    let t0 = Instant::now();
    let mut r = Rig::new(&[("1", "music", 100, 1.0)], None);
    r.want(want(true, 0.5, 0, 0), t0);
    r.step(t0);
    r.add(("3", "video", 102, 0.6));
    r.step(ms(t0, 1000));
    assert!(close(r.vol("3"), 0.3), "a new app is lowered too");
    r.remove("3");
    // Its app plays again at the lowered volume the mixer kept for it: it gets its original once all is back.
    r.add(("4", "video", 102, 0.3));
    r.step(ms(t0, 2000));
    assert!(close(r.vol("4"), 0.3), "lowered, from the original");
    r.want(want(false, 0.5, 0, 0), ms(t0, 3000));
    r.step(ms(t0, 3000) + HOLD);
    assert!(close(r.vol("4"), 0.6) && close(r.vol("1"), 1.0));

    // Ended while lowered, back only after: put back the next time it is seen, within `GONE_FOR`.
    r.want(want(true, 0.5, 0, 0), ms(t0, 5000));
    r.step(ms(t0, 5000));
    r.remove("4");
    r.step(ms(t0, 5100));
    r.want(want(false, 0.5, 0, 0), ms(t0, 5200));
    let next = r.step(ms(t0, 5200) + HOLD);
    assert!(next.is_some(), "still watching for the ended app");
    assert!(
        close(r.vol("1"), 1.0),
        "music gets its own original, not the video's"
    );
    // Another app at a volume in the video's range is not the video.
    r.add(("6", "game", 103, 0.4));
    r.add(("5", "video", 102, 0.3));
    r.step(ms(t0, 9000));
    assert!(close(r.vol("6"), 0.4));
    assert!(close(r.vol("5"), 0.6));
    assert!(r.d.tracker.idle());
    assert_eq!(r.step(ms(t0, 9100)), None);
}

#[test]
fn the_originals_are_on_disk_while_lowered_and_a_crash_is_put_back() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("ducked.json");
    let t0 = Instant::now();
    let mut r = Rig::new(
        &[
            ("1", "music", 100, 0.8),
            ("2", "game", 101, 1.0),
            ("3", "chat", 103, 1.0),
        ],
        Some(file.clone()),
    );
    r.want(want(true, 0.5, 0, 0), t0);
    r.step(t0);
    assert!(file.exists(), "written before lowering");
    // Crash: the app is gone without putting back. The user moves one stream; another app quits.
    r.user_sets("2", 0.2);
    r.remove("3");
    let sets = r.sets.len();
    let mut r = r.restart(Some(file.clone()));
    assert!(
        r.step(ms(t0, 10_000)).is_some(),
        "the crashed app is watched"
    );
    assert!(close(r.vol("1"), 0.8), "put back");
    assert!(close(r.vol("2"), 0.2), "the user's below the floor: left");
    assert_eq!(r.sets.len(), sets + 1);
    assert_eq!(
        read_journal(&file)
            .iter()
            .map(|s| s.app.as_str())
            .collect::<Vec<_>>(),
        ["chat"],
        "the app with no stream is still watched"
    );

    // A normal end: the file goes.
    std::fs::remove_file(&file).unwrap();
    let mut r = r.restart(Some(file.clone()));
    r.want(want(true, 0.5, 0, 0), t0);
    r.step(t0);
    r.finish(ms(t0, 10));
    assert!(close(r.vol("1"), 0.8) && close(r.vol("2"), 0.2));
    assert!(!file.exists());
}

#[test]
fn recover_puts_back_only_what_we_could_have_lowered() {
    let saved = [Saved {
        app: "music".into(),
        original: vec![0.8, 0.8],
        floor: 0.5,
    }];
    let s = |key: &str, pid, v: f32| Stream {
        key: key.into(),
        app: "music".into(),
        pid,
        volume: vec![v, v],
    };
    let streams = [
        s("a", 1, 0.4),  // the floor
        s("b", 1, 0.6),  // mid fade
        s("c", 1, 0.8),  // already back
        s("d", 1, 0.3),  // below the floor: the user's
        s("e", 1, 0.9),  // above the original: the user's
        s("f", ME, 0.4), // ours
    ];
    let keys: Vec<String> = recover(&saved, &streams, ME)
        .into_iter()
        .map(|(k, v)| {
            assert_eq!(v, vec![0.8, 0.8]);
            k
        })
        .collect();
    assert_eq!(keys, ["a", "b"]);
}

#[test]
fn a_mixer_that_fails_is_said_and_tried_again() {
    let t0 = Instant::now();
    let mut r = Rig::new(&[("1", "music", 100, 1.0)], None);
    r.fail = Some("no pactl".into());
    r.want(want(true, 0.5, 0, 0), t0);
    assert_eq!(r.step(t0), Some(t0 + HELD_STEP));
    assert_eq!(r.d.problem, "no pactl");
    r.fail = None;
    r.step(t0 + HELD_STEP);
    assert!(r.d.problem.is_empty());
    assert!(close(r.vol("1"), 0.5));
}

#[test]
fn a_mixer_that_does_not_start_is_said() {
    let d = Ducker::start(|| Err::<pactl::Pactl, _>("no mixer".to_string()), None).unwrap();
    // The thread answers a finish after it has said why.
    d.finish(Duration::from_secs(30));
    assert_eq!(d.problem(), "no mixer");
}

#[test]
fn pactl_lists_streams_in_channel_order() {
    let json = br#"[
      {"index": 41, "channel_map": "front-left,front-right",
       "volume": {"front-right": {"value": 32768, "value_percent": "50%"},
                  "front-left": {"value": 65536, "value_percent": "100%"}},
       "properties": {"application.name": "Firefox", "application.process.binary": "firefox",
                      "application.process.id": "1234"}},
      {"index": 42, "channel_map": "mono", "volume": {"mono": {"value": 98304}},
       "properties": {"application.name": "mpv"}},
      {"index": "bad"}
    ]"#;
    let s = pactl::parse(json).unwrap();
    assert_eq!(s.len(), 2, "the one it cannot read is skipped");
    assert_eq!(
        (s[0].key.as_str(), s[0].app.as_str(), s[0].pid),
        ("41", "pactl:firefox", 1234)
    );
    assert_eq!(s[0].volume, vec![1.0, 0.5], "left, then right");
    assert_eq!(
        (s[1].app.as_str(), s[1].pid, s[1].volume.clone()),
        ("pactl:mpv", 0, vec![1.5])
    );
    let err = pactl::parse(b"not json").unwrap_err();
    assert!(err.starts_with("pactl's list is not JSON"), "{err}");
    assert_eq!(
        pactl::set_args("41", &[1.0, 0.25, 1.5]),
        ["set-sink-input-volume", "41", "65536", "16384", "98304"]
    );
}
