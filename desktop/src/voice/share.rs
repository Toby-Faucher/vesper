//! Sending my screen share. A capture thread (`vesper-capture`) takes pictures of the screen (`capture.rs`) and keeps
//! only the newest. An encode thread (`vesper-encode`) scales it down and turns it into I420 (`to_i420`, SIMD), then
//! into VP8 (libvpx in realtime mode through `vpx-rs`, linked statically, ADR 0011) at the share's frame rate and
//! bitrate, and hands each frame to the call engine, which sends it on its video m-line. Neither runs on the UI or the
//! call's thread, so a slow encode costs frames, never voice. `share_bench` (ignored) measures each step.
//!
//! The bitrate follows the upload: the engine passes str0m's bandwidth estimate (`Sending::link`), and `Follow`
//! turns it into the encoder's bitrate, never above the share's own (the preset's or the dialog's). libvpx takes
//! a new bitrate in place (`vpx_codec_enc_config_set`, as libwebrtc does), so a change costs no keyframe.
//!
//! The encoder runs only while someone watches (`ShareSetup::active`, from the server's watcher count), as the web
//! turns its encoding off. A still screen gives no new pictures on Wayland and Windows, so the newest one is kept
//! and encoded again when a viewer asks for a keyframe.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// One captured picture: `height` rows of `stride` bytes, each pixel `bpp` bytes with red, green and blue at `rgb`.
pub struct Shot {
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub bpp: usize,
    pub rgb: [usize; 3],
    pub data: Vec<u8>,
}

impl Shot {
    /// The same size, layout and pixels: nothing on the screen changed.
    pub fn same_picture(&self, o: &Shot) -> bool {
        (self.width, self.height, self.stride, self.bpp, self.rgb)
            == (o.width, o.height, o.stride, o.bpp, o.rgb)
            && self.data == o.data
    }
}

/// A screen being captured. Dropping it stops the capture.
pub trait Screen: Send {
    /// Waits a moment for the next picture: none if the screen stayed still, so a stop is not missed. An error ends
    /// the share; its text is for the user.
    fn next(&mut self) -> Result<Option<Shot>, String>;

    /// The share's frame rate changed: the most pictures a second wanted from now on.
    fn set_fps(&mut self, _fps: u32) {}
}

/// Opens a screen, on the capture thread: on Wayland this waits for the system's screen picker.
pub type OpenScreen = Box<dyn FnOnce(u32) -> Result<Box<dyn Screen>, String> + Send>;

/// How my share is sent, from the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShareSetup {
    /// 5, 15, 30 or 60.
    pub fps: u32,
    pub kbps: u32,
    /// The most a picture is sent at; a bigger screen is scaled down.
    pub size: Size,
    /// Someone watches: encode and send. Otherwise the encoder is off.
    pub active: bool,
    /// What to share, chosen in the share dialog; none for the system's picker or the primary monitor.
    pub source: Option<super::capture::Source>,
    /// Send the sound of the other programs too (`sound.rs`), while someone watches.
    pub sound: bool,
}

/// What Sharp and Smooth mean, as the web's `web/src/lib/share/presets.ts` (ADR 0013): Sharp is text, code and
/// slides, up to 1440p at 15 fps; Smooth is video and games, up to 1080p at 60 fps; both in 4 Mbps. The frame rate,
/// size and bitrate can each be changed in the share dialog.
pub const FPS: [u8; 4] = [5, 15, 30, 60];

/// The most a picture is sent at, in pixels of any shape: up to 1080p or 1440p, or the screen's own size. Saved by
/// the web's names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Size {
    #[serde(rename = "1080")]
    P1080,
    #[default]
    #[serde(rename = "1440")]
    P1440,
    #[serde(rename = "full")]
    Full,
}

impl Size {
    pub const ALL: [Size; 3] = [Size::P1080, Size::P1440, Size::Full];

    /// The most pixels sent; none for the screen's own size.
    pub fn pixels(self) -> Option<u32> {
        match self {
            Size::P1080 => Some(1920 * 1080),
            Size::P1440 => Some(2560 * 1440),
            Size::Full => None,
        }
    }
}

/// A preset's frame rate and size.
pub fn preset(sharp: bool) -> (u8, Size) {
    if sharp {
        (15, Size::P1440)
    } else {
        (60, Size::P1080)
    }
}

/// The bitrate both presets start at (kbps): about LiveKit's 1080p15 (2.5 Mbps) scaled to 1440p. Smooth had 8 Mbps
/// (5 Mbps at 30 fps) until 2026-11-29; see the web's `PRESET_KBPS`.
pub const PRESET_KBPS: u32 = 4_000;

/// The least a share sends on a slow link (kbps): less is a blur at any size. A share set lower keeps its own.
pub const MIN_KBPS: u32 = 300;
/// Of the link's estimate, what the share may use: the rest is the estimate's error. Near all of it, as libwebrtc
/// does: a sender well under its estimate is "application limited", and the estimate then hardly climbs.
const SHARE_OF_LINK: u32 = 95;
/// My voice and the packets' headers (kbps), taken off the estimate first.
const VOICE_KBPS: u32 = 80;
/// A higher bitrate is taken at most this often: the estimate climbs in steps, and each step is not worth a change.
const UP_EVERY: Duration = Duration::from_secs(1);
/// A change smaller than this (percent) is not made, unless it reaches a bound.
const STEP_PERCENT: u32 = 5;

/// The encoder's bitrate for the link: the estimate less voice and a margin, between `MIN_KBPS` and the share's
/// own bitrate. Down as soon as the estimate drops, up at most once a `UP_EVERY`.
#[derive(Debug, Clone, Copy)]
pub struct Follow {
    kbps: u32,
    up_from: Instant,
}

impl Follow {
    pub fn new(kbps: u32, now: Instant) -> Follow {
        Follow { kbps, up_from: now }
    }

    /// The bitrate to encode at now. `own` is the share's bitrate, `link` the upload estimate (kbps), none before
    /// the first one or when it cannot be measured: then the share's own, as before there was an estimate.
    pub fn next(&mut self, own: u32, link: Option<u32>, now: Instant) -> u32 {
        let floor = MIN_KBPS.min(own);
        let want = link
            .map_or(own, |l| {
                (l / 100 * SHARE_OF_LINK).saturating_sub(VOICE_KBPS)
            })
            .clamp(floor, own);
        let big = want.abs_diff(self.kbps) * 100 > self.kbps * STEP_PERCENT;
        let bound = want == floor || want == own;
        let allowed = want < self.kbps || now >= self.up_from;
        if want != self.kbps && (big || bound) && allowed {
            self.kbps = want;
            self.up_from = now + UP_EVERY;
        }
        self.kbps
    }
}

/// From the share's threads to the engine.
#[derive(Debug, PartialEq)]
pub enum Out {
    /// The screen is open (the picker, if any, was answered): the share can start.
    Open,
    /// One VP8 frame, its time on the 90 kHz RTP clock, and frames since the last keyframe (its temporal layer,
    /// `layers::PATTERN`).
    Frame {
        data: Vec<u8>,
        rtp: u64,
        since_key: u64,
        /// When the picture was taken for encoding: what `rtp` stands for.
        at: Instant,
    },
    /// Every 2 s while encoding: what was sent, as the web's share card shows it.
    Figures {
        width: u32,
        height: u32,
        fps: f32,
        kbps: f32,
    },
    /// The share ended here: the picker was cancelled (empty text) or the capture failed.
    Ended(String),
}

/// The newest picture, waiting for the encoder.
#[derive(Default)]
struct Slot {
    /// The picture, and whether the encoder must look again without one.
    shot: Mutex<(Option<Shot>, bool)>,
    came: Condvar,
}

impl Slot {
    fn put(&self, s: Shot) {
        self.shot.lock().unwrap().0 = Some(s);
        self.came.notify_one();
    }

    /// Ends the encoder's wait: something else than the picture changed.
    fn wake(&self) {
        self.shot.lock().unwrap().1 = true;
        self.came.notify_one();
    }

    /// The newest picture, waiting for one until `until` or a `wake`.
    fn take(&self, until: Instant) -> Option<Shot> {
        let mut g = self.shot.lock().unwrap();
        while g.0.is_none() && !g.1 {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            g = self.came.wait_timeout(g, left).unwrap().0;
        }
        g.1 = false;
        g.0.take()
    }
}

struct Shared {
    setup: Mutex<ShareSetup>,
    /// The upload estimate in kbps; 0 for none.
    link: AtomicU32,
    keyframe: AtomicBool,
    stop: AtomicBool,
    slot: Slot,
    /// Pictures compared with the one before, for the tests.
    #[cfg(test)]
    compared: AtomicU32,
    /// A viewer asks for a keyframe while the next picture is converted, for the tests.
    #[cfg(test)]
    ask_mid_frame: AtomicBool,
}

/// The engine's end of a running share. Dropping it ends both threads.
pub struct Sending {
    shared: Arc<Shared>,
    pub out: Receiver<Out>,
}

impl Sending {
    pub fn start(open: OpenScreen, setup: ShareSetup) -> Sending {
        let shared = Arc::new(Shared {
            setup: Mutex::new(setup),
            link: AtomicU32::new(0),
            keyframe: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            slot: Slot::default(),
            #[cfg(test)]
            compared: AtomicU32::new(0),
            #[cfg(test)]
            ask_mid_frame: AtomicBool::new(false),
        });
        let (tx, out) = channel();
        let (s, t) = (shared.clone(), tx.clone());
        std::thread::Builder::new()
            .name("vesper-capture".into())
            .spawn(move || capture(open, &s, &t))
            .expect("the capture thread starts");
        let s = shared.clone();
        std::thread::Builder::new()
            .name("vesper-encode".into())
            .spawn(move || encode(&s, &tx))
            .expect("the encode thread starts");
        Sending { shared, out }
    }

    pub fn set(&self, setup: ShareSetup) {
        *self.shared.setup.lock().unwrap() = setup;
        self.shared.slot.wake();
    }

    /// The upload's estimate (str0m's BWE) in kbps, or none when it cannot be measured.
    pub fn link(&self, kbps: Option<u32>) {
        self.shared.link.store(kbps.unwrap_or(0), Ordering::Relaxed);
    }

    /// A viewer asked for a keyframe (a PLI through the SFU).
    pub fn keyframe(&self) {
        self.shared.keyframe.store(true, Ordering::Relaxed);
        self.shared.slot.wake();
    }
}

impl Drop for Sending {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.slot.wake();
    }
}

/// A capture crate that panics (Windows' does when the capture cannot start) ends the share, not the app.
fn capture(open: OpenScreen, shared: &Shared, out: &Sender<Out>) {
    let run = std::panic::AssertUnwindSafe(|| run_capture(open, shared, out));
    if std::panic::catch_unwind(run).is_err() {
        shared.stop.store(true, Ordering::Relaxed);
        let _ = out.send(Out::Ended(super::capture::FAILED.into()));
    }
}

fn run_capture(open: OpenScreen, shared: &Shared, out: &Sender<Out>) {
    let mut fps = shared.setup.lock().unwrap().fps;
    let mut screen = match open(fps) {
        Ok(s) => s,
        Err(e) => return drop(out.send(Out::Ended(e))),
    };
    if shared.stop.load(Ordering::Relaxed) {
        return; // stopped while the picker was open
    }
    let _ = out.send(Out::Open);
    while !shared.stop.load(Ordering::Relaxed) {
        let want = shared.setup.lock().unwrap().fps;
        if want != fps {
            fps = want;
            screen.set_fps(fps);
        }
        match screen.next() {
            Ok(Some(s)) => shared.slot.put(s),
            Ok(None) => {}
            Err(e) => {
                shared.stop.store(true, Ordering::Relaxed);
                let _ = out.send(Out::Ended(e));
                return;
            }
        }
    }
}

fn encode(shared: &Shared, out: &Sender<Out>) {
    let start = Instant::now();
    let mut enc: Option<Vp8> = None;
    let mut follow: Option<Follow> = None;
    let mut pictures = I420::default();
    let mut held: Option<Shot> = None;
    // Whether `held` differs from the picture encoded last.
    let mut changed = false;
    // The size `pictures` holds `held` at, converted; none after a new shot.
    let mut converted: Option<(u32, u32)> = None;
    let mut pace = Pace::new(start);
    let (mut since, mut frames, mut bytes) = (start, 0u32, 0usize);
    let mut wait = start;
    while !shared.stop.load(Ordering::Relaxed) {
        let shot = shared.slot.take(wait);
        // One read for the comparison and the encoder: a picture not compared is always followed by a new encoder.
        let setup = *shared.setup.lock().unwrap();
        if let Some(s) = shot {
            // X11 capture sends a picture every frame, changed or not. Unwatched, it is not compared: watched
            // again, the first frame is a keyframe, whatever `changed` says.
            changed |= setup.active
                && !held.as_ref().is_some_and(|h| {
                    #[cfg(test)]
                    shared.compared.fetch_add(1, Ordering::Relaxed);
                    h.same_picture(&s)
                });
            (held, converted) = (Some(s), None);
        }
        let now = Instant::now();
        if !setup.active {
            // Off until watched; the next start begins with a keyframe.
            enc = None;
            (since, frames, bytes) = (now, 0, 0);
            wait = now + FIGURES;
            continue;
        }
        let secs = since.elapsed();
        if let Some(e) = enc.as_ref().filter(|_| secs >= FIGURES) {
            // A still screen sends nothing; the figures say so.
            let _ = out.send(Out::Figures {
                width: e.w,
                height: e.h,
                fps: frames as f32 / secs.as_secs_f32(),
                kbps: bytes as f32 * 8. / secs.as_secs_f32() / 1000.,
            });
            (since, frames, bytes) = (now, 0, 0);
        }
        wait = since.max(now - FIGURES) + FIGURES;
        let Some(shot) = held.as_ref() else {
            continue;
        };
        let (w, h) = fit(shot.width, shot.height, setup.size);
        let key = shared.keyframe.load(Ordering::Relaxed);
        let why = if key || !enc.as_ref().is_some_and(|e| (e.w, e.h) == (w, h)) {
            Why::Key
        } else if changed {
            Why::Changed
        } else {
            Why::Again
        };
        match pace.due(why, setup.fps) {
            Some(due) if due <= now => {}
            due => {
                wait = due.unwrap_or(wait).min(wait);
                continue;
            }
        }
        let i420 = if converted == Some((w, h)) {
            &pictures.out[..]
        } else {
            let i = pictures.convert(shot, w, h);
            converted = (!i.is_empty()).then_some((w, h));
            i
        };
        #[cfg(test)]
        if shared.ask_mid_frame.swap(false, Ordering::Relaxed) {
            shared.keyframe.store(true, Ordering::Relaxed);
        }
        let link = Some(shared.link.load(Ordering::Relaxed)).filter(|&k| k > 0);
        let kbps = follow
            .get_or_insert_with(|| Follow::new(setup.kbps, now))
            .next(setup.kbps, link, now);
        // Only a new size starts a new encoder (and a keyframe); a new bitrate is set in place. A new frame rate keeps
        // the encoder's threads.
        if !enc.as_ref().is_some_and(|e| (e.w, e.h) == (w, h)) {
            enc = Vp8::new(w, h, kbps, threads(w, h, setup.fps));
        }
        let sent = enc.as_mut().and_then(|e| {
            let kbps = why.kbps(kbps, setup.fps);
            if e.kbps != kbps {
                e.set_kbps(kbps).ok()?;
            }
            // Only a keyframe answers a request. One that came since `key` was read keeps for the next frame: the
            // viewer asks right after a frame of ours, so cleared here each of its tries could be lost the same way.
            if key || e.since_key.is_none() {
                shared.keyframe.store(false, Ordering::Relaxed);
            }
            let rtp = (now - start).as_micros() as u64 * 90 / 1000;
            let (data, since_key) = e.encode(i420, rtp, why.time(setup.fps), key)?;
            Some((data, since_key, rtp, e.quantizer()))
        });
        let done = Done {
            why,
            bytes: sent.as_ref().map_or(0, |s| s.0.len()),
            link: link.map_or(kbps, |l| l / 10 * PACED),
            quantizer: sent.as_ref().map_or(0, |s| s.3),
            took: now.elapsed(),
        };
        pace.sent(now, setup.fps, done);
        wait = now; // the next turn finds out how long
        let Some((data, since_key, rtp, _)) = sent else {
            enc = None; // libvpx refused it: a new encoder next frame
            continue;
        };
        changed = false;
        (frames, bytes) = (frames + 1, bytes + data.len());
        if out
            .send(Out::Frame {
                data,
                rtp,
                since_key,
                at: now,
            })
            .is_err()
        {
            return;
        }
    }
}

/// How often the share's figures go out.
const FIGURES: Duration = Duration::from_secs(2);
/// A picture that has not changed is encoded again this often, so libvpx sharpens it: the bitrate, not the number of
/// frames, sets how fast it gets sharp (`pace_bench`).
const AGAIN_EVERY: Duration = Duration::from_millis(100);
/// The same while the picture is still coarse, as after a long scroll: libvpx takes a few frames to come down from its
/// highest quantizer, however many bits there are.
const COARSE_EVERY: Duration = Duration::from_millis(33);
/// A quantizer (0 to 63) from which on a picture is coarse.
const COARSE_QUANTIZER: i32 = 30;
/// What such a frame may take, in time of the share's bitrate: there are few of them, and each waits until the link is
/// nearly done with the last.
const AGAIN_BUDGET: Duration = Duration::from_millis(150);
/// The most time a frame counts for in libvpx's budget, however long ago the last one was: a changed picture (or a tick
/// of the frame rate, if that is longer), and the same one again. With the real time, a letter typed after a pause went
/// out as one burst of 200 KB, and what a burst loses on its way costs the viewer pictures. The same one again has one
/// time at every frame rate: with a tick of 30 fps libvpx kept to its coarse quantizers while someone typed.
const CHANGED_TIME: Duration = Duration::from_millis(66);
const AGAIN_TIME: Duration = Duration::from_millis(25);
/// str0m sends at the estimate times this over 10 (its `PACING_FACTOR`); what is more waits in its queue.
const PACED: u32 = 11;
/// How much of the link's time the frames before may still need when a picture is encoded again.
const AHEAD: Duration = Duration::from_millis(250);
/// The same for a changed picture. A long scroll can take more than the bitrate at any quantizer: the frames then come
/// slower instead of ever later. With less than this a scroll stutters, since each frame of a slower one moves further
/// and takes more bits (`pace_bench`).
const MOST_BEHIND: Duration = Duration::from_secs(1);
/// Frames of one picture at `SHARP_QUANTIZER` or finer before no more are encoded until it changes: one
/// turn of the layers (`layers::PATTERN`), so a viewer that gets layer 0 alone has a sharp one too.
const SHARP_FRAMES: u32 = 4;
/// Frames of one picture at most, sharp or not (a bitrate too low for the picture).
const MOST_FRAMES: u32 = 60;

/// Why a frame would be encoded now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    /// A viewer waits for a keyframe, or the size changed.
    Key,
    /// The picture changed.
    Changed,
    /// The same picture, to sharpen it.
    Again,
}

impl Why {
    /// The most time such a frame counts for at `fps`.
    fn time(self, fps: u32) -> Duration {
        match self {
            Why::Again => AGAIN_TIME,
            _ => CHANGED_TIME.max(Duration::from_secs(1) / fps.max(1)),
        }
    }

    /// libvpx's bitrate for such a frame of a share at `kbps`.
    fn kbps(self, kbps: u32, fps: u32) -> u32 {
        match self {
            Why::Again => {
                (kbps * AGAIN_BUDGET.as_millis() as u32) / self.time(fps).as_millis() as u32
            }
            _ => kbps,
        }
    }
}

/// What one encoded frame came to.
struct Done {
    why: Why,
    bytes: usize,
    /// What the link takes, in kbps.
    link: u32,
    /// libvpx's quantizer for the frame, 0 (finest) to 63.
    quantizer: i32,
    /// Time spent on it, converting and encoding.
    took: Duration,
}

/// When the next frame is encoded. Each frame costs a whole encode, changed or not, so none is made that a viewer
/// would not see.
struct Pace {
    last: Instant,
    /// When the link is done with the frames so far, at the share's bitrate.
    free_at: Instant,
    /// The time a frame of a changed picture takes, a running mean.
    work: Duration,
    /// Every `step`th tick of the frame rate has a frame: more than one when encoding takes longer than a tick.
    step: u32,
    /// When a smaller step was tried last, or is tried next, and the wait before it.
    up_at: Instant,
    wait: Duration,
    /// Frames of the picture since it changed, and how many in a row were sharp.
    frames: u32,
    sharp: u32,
    /// The last frame was a coarse one.
    coarse: bool,
}

impl Pace {
    fn new(now: Instant) -> Pace {
        Pace {
            last: now - Duration::from_secs(1),
            free_at: now,
            work: Duration::ZERO,
            step: 1,
            up_at: now - STEADY,
            wait: STEADY,
            frames: 0,
            sharp: 0,
            coarse: false,
        }
    }

    /// When to encode a frame, at `fps`; none for a picture that is done.
    fn due(&self, why: Why, fps: u32) -> Option<Instant> {
        let tick = Duration::from_secs(1) / fps.max(1);
        let every = tick * self.step;
        match why {
            Why::Key => Some(self.last + tick),
            // More frames than the link takes only wait behind each other, and the viewer falls behind.
            Why::Changed => Some((self.last + every).max(self.free_at - MOST_BEHIND)),
            Why::Again if self.sharp >= SHARP_FRAMES || self.frames >= MOST_FRAMES => None,
            // Never ahead of the link, so a change to come goes out at once.
            Why::Again => {
                let again = if self.coarse {
                    COARSE_EVERY
                } else {
                    AGAIN_EVERY
                };
                Some((self.last + every.max(again)).max(self.free_at - AHEAD))
            }
        }
    }

    /// A frame begun at `at` is encoded.
    fn sent(&mut self, at: Instant, fps: u32, d: Done) {
        self.last = at;
        let on_link = Duration::from_micros(d.bytes as u64 * 8 * 1000 / u64::from(d.link.max(1)));
        self.free_at = self.free_at.max(at) + on_link;
        if d.why != Why::Again {
            (self.frames, self.sharp) = (0, 0);
        }
        self.frames += 1;
        self.sharp = if d.quantizer <= SHARP_QUANTIZER {
            self.sharp + 1
        } else {
            0
        };
        self.coarse = d.quantizer >= COARSE_QUANTIZER;
        if d.why != Why::Changed {
            return; // a keyframe takes several times a frame's time, a still picture less
        }
        // Too slow for the frame rate: half of it, evenly, in place of a core kept busy for uneven frames. Then the
        // full rate on trial after a while, longer each time it fails: a frame's time at the lower rate does not tell,
        // since the picture has moved further and the processor clocks down.
        let every = Duration::from_secs(1) / fps.max(1) * self.step;
        self.work = (self.work * 15 + d.took) / 16;
        if self.work > every && self.step < 4 {
            let trial = at < self.up_at + STEADY;
            self.wait = if trial {
                (self.wait * 2).min(MOST_WAIT)
            } else {
                STEADY
            };
            self.up_at = at + self.wait;
            self.step *= 2;
        } else if self.step > 1 && at >= self.up_at {
            self.step /= 2;
            self.work = Duration::ZERO;
            self.up_at = at;
        }
    }
}

/// How long a lower frame rate lasts before the higher one is tried again, at first and at most.
const STEADY: Duration = Duration::from_secs(2);
const MOST_WAIT: Duration = Duration::from_secs(32);

/// libvpx's VP8 speed in realtime: -n is a fixed speed n (higher is faster), +n lets libvpx pick by the time left.
/// share_bench: -6 (WebRTC's) scrolls 1080p text in 2.4 ms at 11 KB a frame; -8 and faster send twice the bytes on
/// a scroll and lose 3 to 11 dB of PSNR, and are no quicker.
const CPU_USED: i32 = -6;

/// How little a block may differ from the last frame's for libvpx to copy it and look no further. `pace_bench`: 1
/// takes about 30 % off a frame that is mostly still and changes no quality; WebRTC's 100 for screens is no faster.
const STATIC_THRESHOLD: u32 = 1;

/// libvpx's rate buffer. Its default (5 s) lets a scroll run seconds of bitrate ahead, and the page stays blurred that
/// much longer once it stops. With 1 s the frames vary more, and a link that gets slower loses more of them.
const RATE_BUFFER: Duration = Duration::from_secs(2);

/// A quantizer (0 to 63) at or under this shows no more detail in a finer one.
const SHARP_QUANTIZER: i32 = 6;

/// libvpx's VP8 encoder, set up for a screen as WebRTC does: realtime, no lag, constant bitrate, screen content,
/// error resilient, keyframes only when asked (a viewer's PLI) or when it starts.
struct Vp8 {
    enc: vpx_rs::Encoder<u8>,
    w: u32,
    h: u32,
    kbps: u32,
    /// Frames since the last keyframe; none before the first.
    since_key: Option<u64>,
    /// The last frame's RTP time, and its time on libvpx's clock (`Why::time`).
    clock: (u64, u64),
}

/// libvpx's encoder threads for `w` x `h` at `fps`: one up to 1080p at 60 fps (both presets), else two. Each thread
/// more costs CPU for little time saved, and far more on a busy machine (ADR 0012, "one encoder thread"): at 1080p60 on a
/// quiet 4-core runner 8.0 ms of CPU a frame with one, 16.5 with four.
fn threads(w: u32, h: u32, fps: u32) -> u32 {
    let rate = u64::from(w) * u64::from(h) * u64::from(fps);
    if rate <= 1920 * 1080 * 60 { 1 } else { 2 }
}

/// Each temporal layer's share of the bitrate, with the layers below (libwebrtc's for three layers: 40, 20, 40 %).
const LAYER_PERCENT: [u32; 3] = [40, 60, 100];

impl Vp8 {
    fn new(w: u32, h: u32, kbps: u32, threads: u32) -> Option<Vp8> {
        use super::layers::PATTERN;
        use vpx_rs::enc::ctrl::{EncoderControlSet as Set, Vp8ScreenContentMode};
        use vpx_rs::enc::{
            CodecId, ErrorResilient, KeyFrameMode, RateControl, TemporalLayer, Timebase,
        };
        // Times are on the 90 kHz RTP clock, so a new frame rate needs no new encoder.
        let clock = Timebase {
            num: std::num::NonZero::<u32>::MIN,
            den: std::num::NonZero::new(90_000)?,
        };
        let rate = RateControl::ConstantBitRate(kbps);
        let mut c = vpx_rs::EncoderConfig::<u8>::new(CodecId::VP8, w, h, clock, rate).ok()?;
        // Three temporal layers (L1T3, ADR 0016): 1 frame in 4, 2 in 4, all. Which frame refers to which is set per
        // frame in `encode`.
        c.temporal_layers = layer_kbps(kbps)
            .iter()
            .zip([4, 2, 1])
            .map(|(k, every)| TemporalLayer::new(*k, every))
            .collect();
        c.temporal_periodicity = PATTERN.map(u32::from).to_vec();
        c.layer_target_bitrate[..3].copy_from_slice(&layer_kbps(kbps));
        c.threads = threads;
        c.error_resilient = ErrorResilient::DEFAULT;
        c.lag_in_frames = 0;
        c.kf_mode = KeyFrameMode::Disabled;
        c.rc_resize_allowed = None;
        // Started full: libvpx's default (4 s of an optimal 5) underspends until it fills.
        c.rc_buf_optimal_sz = RATE_BUFFER;
        c.rc_buf_initial_sz = RATE_BUFFER;
        c.rc_buf_sz = RATE_BUFFER * 6 / 5;
        let mut enc = vpx_rs::Encoder::new(c).ok()?;
        enc.codec_control_set(Set::CpuUsed(CPU_USED)).ok()?;
        enc.codec_control_set(Set::Vp8ScreenContentMode(Vp8ScreenContentMode::On))
            .ok()?;
        enc.codec_control_set(Set::StaticThreshold(STATIC_THRESHOLD))
            .ok()?;
        Some(Vp8 {
            enc,
            w,
            h,
            kbps,
            since_key: None,
            clock: (0, 0),
        })
    }

    /// A new target bitrate for the frames from now on, in place: no keyframe.
    fn set_kbps(&mut self, kbps: u32) -> Result<(), vpx_rs::Error> {
        self.enc.set_bitrate(kbps, &layer_kbps(kbps))?;
        self.kbps = kbps;
        Ok(())
    }

    /// The quantizer of the frame encoded last, 0 (finest) to 63.
    fn quantizer(&mut self) -> i32 {
        self.enc.last_quantizer().unwrap_or(0)
    }

    /// One frame of I420 at `rtp` (90 kHz) that counts for `most` time at most in the bitrate, and frames since the last keyframe; none if libvpx
    /// failed or dropped it. The first frame is a keyframe.
    ///
    /// L1T3 with two of VP8's reference buffers, as libvpx's `vp8_scalable_patterns` does: "last" holds the newest
    /// layer 0 frame, "golden" the newest layer 1 frame. A layer 0 frame refers to "last" and replaces it; a layer 1
    /// frame refers to "last" and replaces "golden"; the first layer 2 frame refers to "last", the second to both, and
    /// neither replaces anything. So no frame refers to a higher layer, and a viewer can switch up at any layer 1
    /// frame or first layer 2 frame.
    fn encode(
        &mut self,
        i420: &[u8],
        rtp: u64,
        most: Duration,
        key: bool,
    ) -> Option<(Vec<u8>, u64)> {
        use super::layers::PATTERN;
        use vpx_rs::enc::ctrl::EncoderControlSet as Set;
        use vpx_rs::enc::{EncoderFrameFlags as F, EncodingDeadline, Packet};
        let (w, h) = (self.w as usize, self.h as usize);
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
        let layer = PATTERN[since as usize % 4];
        self.enc
            .codec_control_set(Set::Vp8TemporalLayerID(i32::from(layer)))
            .ok()?;
        let ticks = rtp
            .saturating_sub(self.clock.0)
            .clamp(1, most.as_micros() as u64 * 90 / 1000);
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

/// Each temporal layer's target (kbps, with the layers below) at `kbps`.
fn layer_kbps(kbps: u32) -> [u32; 3] {
    LAYER_PERCENT.map(|p| kbps / 100 * p)
}

/// The size to send `w` x `h` at: as it is up to the size's pixels, else scaled down to fit. Always even, as I420
/// wants: an odd edge is cropped.
pub fn fit(w: u32, h: u32, size: Size) -> (u32, u32) {
    let px = u64::from(w) * u64::from(h);
    let k = size.pixels().map_or(1., |most| {
        (f64::from(most) / px.max(1) as f64).sqrt().min(1.)
    });
    let even = |n: u32| ((f64::from(n) * k) as u32 & !1).max(2);
    (even(w), even(h))
}

/// The shot as I420 of `w` x `h`, BT.601 limited range (what the viewers' VP8 decoders turn back into RGB). A
/// smaller size is scaled down in RGB first, so only the pixels sent are converted; both steps use SIMD. Empty if
/// the shot cannot be read. For one picture; the encode thread keeps an [`I420`].
pub fn to_i420(s: &Shot, w: u32, h: u32) -> Vec<u8> {
    I420::default().convert(s, w, h).to_vec()
}

/// [`to_i420`] that keeps its two buffers, the scaled picture and the I420 one, from frame to frame. A frame
/// allocates nothing once they have grown to the share's size. Fresh buffers each frame (8 MB of RGBA and 3 MB of
/// I420 at 1080p, 60 times a second) cost the kernel's page faults and zeroing on every frame.
#[derive(Default)]
pub struct I420 {
    scaled: Vec<u8>,
    out: Vec<u8>,
}

impl I420 {
    /// The shot as I420 of `w` x `h`, as [`to_i420`]; valid until the next call.
    pub fn convert(&mut self, s: &Shot, w: u32, h: u32) -> &[u8] {
        use yuv::{
            BufferStoreMut, YuvConversionMode, YuvPlanarImageMut, YuvRange, YuvStandardMatrix,
        };
        let (sw, sh) = (s.width as usize, s.height as usize);
        let whole = s.stride >= sw * s.bpp
            && s.stride.checked_rem(s.bpp) == Some(0)
            && s.data.len() >= s.stride * sh;
        let convert = match (s.bpp, s.rgb) {
            (4, [2, 1, 0]) if whole => yuv::bgra_to_yuv420, // BGRx too: alpha is not read
            (4, [0, 1, 2]) if whole => yuv::rgba_to_yuv420,
            (3, [2, 1, 0]) if whole => yuv::bgr_to_yuv420,
            (3, [0, 1, 2]) if whole => yuv::rgb_to_yuv420,
            // shortcut: other layouts (xRGB from some PipeWire streams) are repacked as RGBA, a slower scalar pass.
            _ => return self.convert(&rgba(s), w, h),
        };
        let (mut data, mut stride) = (&s.data[..], s.stride);
        // An odd edge is cropped by converting w x h of the shot as it is.
        if (w, h) != (s.width & !1, s.height & !1) {
            use fast_image_resize as fr;
            let kind = if s.bpp == 4 {
                fr::PixelType::U8x4
            } else {
                fr::PixelType::U8x3
            };
            // The rows' padding is read as pixels on the right, then cut off (the filter never reads past the cut).
            let Ok(padded) =
                fr::images::ImageRef::new((s.stride / s.bpp) as u32, s.height, &s.data, kind)
            else {
                return &[];
            };
            let Ok(src) = fr::images::CroppedImage::new(&padded, 0, 0, s.width, s.height) else {
                return &[];
            };
            // Every pixel is written by the resize, so the old contents need no clearing.
            let size = w as usize * h as usize * s.bpp;
            self.scaled.resize(size, 0);
            let Ok(mut dst) =
                fr::images::Image::from_slice_u8(w, h, &mut self.scaled[..size], kind)
            else {
                return &[];
            };
            let how = fr::ResizeOptions::new()
                .use_alpha(false)
                .resize_alg(fr::ResizeAlg::Convolution(fr::FilterType::Box)); // the source area under each pixel
            // Kept between frames (the encode thread's): setting up its buffers costs about 1 ms a frame.
            thread_local!(static R: std::cell::RefCell<fr::Resizer> = std::cell::RefCell::new(fr::Resizer::new()));
            if R.with_borrow_mut(|r| r.resize(&src, &mut dst, &how))
                .is_err()
            {
                return &[];
            }
            (data, stride) = (&self.scaled[..size], w as usize * s.bpp);
        }
        let (wu, hu) = (w as usize, h as usize);
        let (cw, ch) = (wu.div_ceil(2), hu.div_ceil(2));
        // Every byte of the three planes is written by the conversion.
        self.out.resize(wu * hu + 2 * cw * ch, 0);
        let (y, uv) = self.out.split_at_mut(wu * hu);
        let (u, v) = uv.split_at_mut(cw * ch);
        let mut planes = YuvPlanarImageMut {
            y_plane: BufferStoreMut::Borrowed(y),
            y_stride: w,
            u_plane: BufferStoreMut::Borrowed(u),
            u_stride: cw as u32,
            v_plane: BufferStoreMut::Borrowed(v),
            v_stride: cw as u32,
            width: w,
            height: h,
        };
        let range = (YuvRange::Limited, YuvStandardMatrix::Bt601);
        match convert(
            &mut planes,
            data,
            stride as u32,
            range.0,
            range.1,
            YuvConversionMode::Balanced,
        ) {
            Ok(()) => &self.out,
            Err(_) => &[],
        }
    }
}

/// The shot repacked as tightly packed RGBA, for a layout the SIMD conversion does not take.
fn rgba(s: &Shot) -> Shot {
    let [r, g, b] = s.rgb;
    let mut data = Vec::with_capacity(s.width as usize * s.height as usize * 4);
    for y in 0..s.height as usize {
        for x in 0..s.width as usize {
            let i = y * s.stride + x * s.bpp;
            let p = s
                .data
                .get(i..i + s.bpp)
                .map_or([0; 4], |p| [p[r], p[g], p[b], 255]);
            data.extend_from_slice(&p);
        }
    }
    Shot {
        width: s.width,
        height: s.height,
        stride: s.width as usize * 4,
        bpp: 4,
        rgb: [0, 1, 2],
        data,
    }
}

/// Moving colour bars for tests and the parity harness (`VESPER_DEV_SHARE`): red, green, blue and white, sliding a
/// pixel a frame, paced at the frame rate.
pub struct Pattern {
    pub width: u32,
    pub height: u32,
    fps: u32,
    start: Instant,
    made: u64,
}

impl Pattern {
    pub fn new(width: u32, height: u32, fps: u32) -> Pattern {
        let start = Instant::now();
        Pattern {
            width,
            height,
            fps: fps.max(1),
            start,
            made: 0,
        }
    }
}

impl Screen for Pattern {
    fn next(&mut self) -> Result<Option<Shot>, String> {
        let at = self.start + Duration::from_secs(1) * self.made as u32 / self.fps;
        std::thread::sleep(at.saturating_duration_since(Instant::now()));
        self.made += 1;
        let (w, h) = (self.width as usize, self.height as usize);
        let bars: [[u8; 4]; 4] = [
            [0, 0, 255, 255],
            [0, 255, 0, 255],
            [255, 0, 0, 255],
            [255; 4],
        ];
        let mut data = Vec::with_capacity(w * h * 4);
        for _ in 0..h {
            for x in 0..w {
                data.extend_from_slice(&bars[(x + self.made as usize) * 4 / w.max(1) % 4]);
            }
        }
        Ok(Some(Shot {
            width: self.width,
            height: self.height,
            stride: w * 4,
            bpp: 4,
            rgb: [2, 1, 0],
            data,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No frame counts for less than its real time.
    const ANY_TIME: Duration = Duration::from_secs(9);

    #[test]
    fn one_encoder_thread_up_to_1080p60() {
        assert_eq!(threads(1920, 1080, 60), 1);
        assert_eq!(threads(2560, 1440, 15), 1, "Sharp");
        assert_eq!(threads(2560, 1440, 60), 2);
        assert_eq!(threads(3840, 2160, 30), 2);
    }

    #[test]
    fn big_screens_are_scaled_to_the_size() {
        assert_eq!(fit(1920, 1080, Size::P1080), (1920, 1080));
        assert_eq!(fit(1280, 720, Size::P1440), (1280, 720));
        assert_eq!(fit(2560, 1440, Size::P1440), (2560, 1440));
        assert_eq!(fit(3840, 2160, Size::P1440), (2560, 1440));
        assert_eq!(fit(3840, 2160, Size::P1080), (1920, 1080));
        assert_eq!(fit(3840, 2160, Size::Full), (3840, 2160));
        assert_eq!(fit(1440, 2560, Size::P1080), (1080, 1920), "portrait");
        let (w, h) = fit(3440, 1440, Size::P1440);
        assert!(w * h <= 2560 * 1440 && w % 2 == 0 && h % 2 == 0, "{w}x{h}");
        assert!((f64::from(w) / f64::from(h) - 3440. / 1440.).abs() < 0.01);
    }

    #[test]
    fn presets_match_the_web() {
        // web/src/lib/share/presets.test.ts
        assert_eq!(
            (preset(true), preset(false)),
            ((15, Size::P1440), (60, Size::P1080))
        );
        assert_eq!(PRESET_KBPS, 4_000);
        let names: Vec<_> = Size::ALL
            .iter()
            .map(|s| serde_json::to_string(s).unwrap())
            .collect();
        assert_eq!(names, [r#""1080""#, r#""1440""#, r#""full""#]);
    }

    #[test]
    fn colours_survive_the_conversion_and_the_codec() {
        let mut p = Pattern::new(64, 16, 1000);
        let shot = p.next().unwrap().unwrap();
        let i420 = to_i420(&shot, 64, 16);
        let mut enc = Vp8::new(64, 16, 2_000, 1).unwrap();
        let (f, _) = enc.encode(&i420, 0, ANY_TIME, true).unwrap();
        // libvpx's VP8, read by the viewers' decoder.
        let mut dec = vp8_decoder::Decoder::new();
        let pic = dec.decode(&f).unwrap().unwrap();
        let bgra = super::super::video::bgra(&pic, pic.width, pic.height);
        // The middle of each bar (the first frame is shifted one pixel): red, green, blue, white.
        for (x, want) in [
            (8, [0, 0, 255]),
            (24, [0, 255, 0]),
            (40, [255, 0, 0]),
            (56, [255; 3]),
        ] {
            let i = (8 * 64 + x) * 4;
            for c in 0..3 {
                assert!(
                    bgra[i + c].abs_diff(want[c]) < 24,
                    "x {x}: {:?}",
                    &bgra[i..i + 3]
                );
            }
        }
        // Scaled down, the size is the one asked for.
        assert_eq!(to_i420(&shot, 32, 8).len(), 32 * 8 + 2 * 16 * 4);
    }

    #[test]
    fn a_kept_converter_matches_a_fresh_one_when_the_size_changes() {
        let mut p = Pattern::new(64, 32, 1000);
        let mut kept = I420::default();
        for (w, h) in [(64, 32), (32, 16), (64, 32), (16, 8), (64, 32)] {
            let shot = p.next().unwrap().unwrap();
            let want = to_i420(&shot, w, h);
            assert_eq!(kept.convert(&shot, w, h), &want[..], "{w}x{h}");
        }
    }

    #[test]
    fn odd_sizes_padded_rows_and_other_layouts_convert() {
        // Red, 33 x 17 with 8 bytes of padding a row, as BGRx and as xRGB (the slower repacked path).
        for (rgb, px) in [([2, 1, 0], [0, 0, 255, 0]), ([1, 2, 3], [0, 255, 0, 0])] {
            let (w, h, stride) = (33u32, 17u32, 33 * 4 + 8);
            let mut data = vec![7u8; stride * h as usize];
            for row in data.chunks_exact_mut(stride) {
                row[..w as usize * 4].as_chunks_mut::<4>().0.fill(px);
            }
            let shot = Shot {
                width: w,
                height: h,
                stride,
                bpp: 4,
                rgb,
                data,
            };
            assert_eq!(fit(w, h, Size::P1440), (32, 16), "an odd edge is cropped");
            for (tw, th) in [(32, 16), (16, 8)] {
                let i420 = to_i420(&shot, tw, th);
                let (n, c) = ((tw * th) as usize, (tw * th / 4) as usize);
                assert_eq!(i420.len(), n + 2 * c, "{rgb:?} {tw}x{th}");
                // BT.601 limited range red: Y 82, U 90, V 240.
                let near = |p: &[u8], want: u8| p.iter().all(|&v| v.abs_diff(want) <= 2);
                assert!(near(&i420[..n], 82), "{rgb:?} {tw}x{th} Y {:?}", &i420[..n]);
                assert!(near(&i420[n..n + c], 90), "{rgb:?} U {:?}", &i420[n..n + 4]);
                assert!(
                    near(&i420[n + c..], 240),
                    "{rgb:?} V {:?}",
                    &i420[n + c..n + c + 4]
                );
            }
        }
    }

    #[test]
    fn frames_flow_only_while_watched_and_a_keyframe_comes_on_request() {
        let open: OpenScreen =
            Box::new(|fps| Ok(Box::new(Pattern::new(64, 32, fps)) as Box<dyn Screen>));
        let mut setup = ShareSetup {
            fps: 30,
            kbps: 500,
            size: Size::P1440,
            active: false,
            source: None,
            sound: false,
        };
        let s = Sending::start(open, setup);
        assert_eq!(s.out.recv_timeout(Duration::from_secs(5)), Ok(Out::Open));
        std::thread::sleep(Duration::from_millis(200));
        assert!(s.out.try_recv().is_err(), "nothing while nobody watches");
        let compared = s.shared.compared.load(Ordering::Relaxed);
        assert_eq!(compared, 0, "no picture compared while nobody watches");

        setup.active = true;
        s.set(setup);
        let frame = || loop {
            match s.out.recv_timeout(Duration::from_secs(5)).unwrap() {
                Out::Frame { data, .. } => return data,
                _ => continue,
            }
        };
        let is_key = |d: &[u8]| d[0] & 1 == 0; // RFC 6386 frame tag: bit 0 clear is a keyframe
        let mut dec = vp8_decoder::Decoder::new();
        let first = frame();
        assert!(is_key(&first), "the first frame is a keyframe");
        assert!(dec.decode(&first).unwrap().is_some());
        for _ in 0..5 {
            let f = frame();
            assert!(!is_key(&f));
            assert!(
                dec.decode(&f).unwrap().is_some(),
                "the next frames decode too"
            );
        }
        s.keyframe();
        assert!((0..5).any(|_| is_key(&frame())), "a keyframe on request");
        // Asked for while a frame is on its way to the encoder: the next one is the keyframe, and only that one.
        s.shared.ask_mid_frame.store(true, Ordering::Relaxed);
        let keys = (0..10).filter(|_| is_key(&frame())).count();
        assert_eq!(keys, 1, "a request during a frame is not lost");
    }

    /// A screen that shows one colour until `shade` changes, at 60 pictures a second (paced by a [`Pattern`]), as X11
    /// capture sends them.
    struct Still(Pattern, Arc<AtomicU32>);

    impl Screen for Still {
        fn next(&mut self) -> Result<Option<Shot>, String> {
            self.0.next()?;
            let shade = self.1.load(Ordering::Relaxed) as u8;
            Ok(Some(Shot {
                width: 64,
                height: 32,
                stride: 64 * 4,
                bpp: 4,
                rgb: [2, 1, 0],
                data: vec![shade; 64 * 32 * 4],
            }))
        }
    }

    /// A still screen that tells the frame rates it is asked for.
    struct Asked(Pattern, Sender<u32>);

    impl Screen for Asked {
        fn next(&mut self) -> Result<Option<Shot>, String> {
            self.0.next()?;
            Ok(None)
        }

        fn set_fps(&mut self, fps: u32) {
            self.1.send(fps).unwrap();
        }
    }

    #[test]
    fn a_new_frame_rate_reaches_the_screen_while_it_is_shared() {
        let (tx, asked) = channel();
        let opened = tx.clone();
        let open: OpenScreen = Box::new(move |fps| {
            opened.send(fps).unwrap();
            Ok(Box::new(Asked(Pattern::new(1, 1, 60), tx)) as Box<dyn Screen>)
        });
        let sharp = ShareSetup {
            fps: 15,
            kbps: 500,
            size: Size::P1440,
            active: true,
            source: None,
            sound: false,
        };
        let s = Sending::start(open, sharp);
        let next = || asked.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(next(), 15);
        s.set(ShareSetup { fps: 60, ..sharp });
        assert_eq!(next(), 60);
        s.set(ShareSetup { fps: 15, ..sharp });
        assert_eq!(next(), 15);
    }

    /// A screen that sends one picture, then none while it stays still, as damage-driven capture (Windows, Wayland) does.
    struct Once(Pattern, bool);

    impl Screen for Once {
        fn next(&mut self) -> Result<Option<Shot>, String> {
            self.0.next()?;
            if std::mem::replace(&mut self.1, true) {
                return Ok(None);
            }
            Ok(Some(Shot {
                width: 64,
                height: 32,
                stride: 64 * 4,
                bpp: 4,
                rgb: [2, 1, 0],
                data: vec![90; 64 * 32 * 4],
            }))
        }
    }

    #[test]
    fn a_picture_that_comes_once_is_sharpened_all_the_same() {
        let open: OpenScreen =
            Box::new(|_| Ok(Box::new(Once(Pattern::new(1, 1, 60), false)) as Box<dyn Screen>));
        let setup = ShareSetup {
            fps: 60,
            kbps: 500,
            size: Size::P1440,
            active: true,
            source: None,
            sound: false,
        };
        let s = Sending::start(open, setup);
        let mut n = 0;
        while let Ok(o) = s.out.recv_timeout(Duration::from_millis(500)) {
            n += u32::from(matches!(o, Out::Frame { .. }));
        }
        assert!(
            (SHARP_FRAMES..=MOST_FRAMES).contains(&n),
            "the one picture, until it is sharp: {n} frames"
        );
    }

    #[test]
    fn a_still_screen_is_sharpened_then_not_sent_until_it_changes_or_a_keyframe_is_asked() {
        let shade = Arc::new(AtomicU32::new(40));
        let sh = shade.clone();
        let open: OpenScreen =
            Box::new(move |_| Ok(Box::new(Still(Pattern::new(1, 1, 60), sh)) as Box<dyn Screen>));
        let setup = ShareSetup {
            fps: 60,
            kbps: 500,
            size: Size::P1440,
            active: true,
            source: None,
            sound: false,
        };
        let s = Sending::start(open, setup);
        // Frames until none comes for half a second.
        let frames = || {
            let mut n = 0;
            loop {
                match s.out.recv_timeout(Duration::from_millis(500)) {
                    Ok(Out::Frame { .. }) => n += 1,
                    Ok(_) => {}
                    Err(_) => return n,
                }
            }
        };
        let some = SHARP_FRAMES..=MOST_FRAMES;
        let n = frames();
        assert!(
            some.contains(&n),
            "the keyframe and the same picture again: {n} frames"
        );
        shade.store(200, Ordering::Relaxed);
        let n = frames();
        assert!(some.contains(&n), "a change: {n} frames of the new picture");
        s.keyframe();
        let n = frames();
        assert!(
            some.contains(&n),
            "a keyframe asked for while still starts them again: {n} frames"
        );

        // Unwatched, the screen changes: the pictures are kept, not compared.
        s.set(ShareSetup {
            active: false,
            ..setup
        });
        assert_eq!(frames(), 0, "nothing while nobody watches");
        let compared = || s.shared.compared.load(Ordering::Relaxed);
        let before = compared();
        shade.store(90, Ordering::Relaxed);
        assert_eq!(frames(), 0);
        assert_eq!(compared(), before, "compared while nobody watches");
        // Watched again: a keyframe of the screen as it is now, then it is still.
        s.set(setup);
        let first = loop {
            match s.out.recv_timeout(Duration::from_secs(5)).unwrap() {
                Out::Frame { data, .. } => break data,
                _ => continue,
            }
        };
        assert_eq!(first[0] & 1, 0, "a keyframe");
        let mut dec = vp8_decoder::Decoder::new();
        let pic = dec.decode(&first).unwrap().unwrap();
        let grey = super::super::video::bgra(&pic, pic.width, pic.height)[0];
        assert!(grey.abs_diff(90) < 8, "the picture of now: {grey}");
        let n = 1 + frames();
        assert!(some.contains(&n), "watched again: {n} frames, then still");
        assert!(compared() > before, "watched, pictures are compared again");
    }

    /// A second of a screen that changes `changes` times, in frames encoded: each takes `took` and `bytes`.
    fn paced(p: &mut Pace, t0: Instant, changes: u32, took: Duration, bytes: usize) -> u32 {
        let ms = |n: u32| t0 + Duration::from_millis(n.into());
        let (mut n, mut pending, mut seen) = (0, false, 0);
        for i in 0..1000 {
            let shown = i * changes / 1000 + 1;
            pending |= shown != seen;
            seen = shown;
            let why = if pending { Why::Changed } else { Why::Again };
            if p.due(why, 60).is_some_and(|d| d <= ms(i)) {
                let done = Done {
                    why,
                    bytes,
                    link: 4_000,
                    quantizer: 4,
                    took,
                };
                p.sent(ms(i), 60, done);
                (n, pending) = (n + 1, false);
            }
        }
        n
    }

    #[test]
    fn frames_are_encoded_when_they_show_something_and_fit() {
        let (t0, fast) = (Instant::now(), Duration::from_millis(5));
        let sec = |n| t0 + Duration::from_secs(n);
        // Typing, 8 changes a second: each at once, and at most one more frame before the next change.
        let mut p = Pace::new(t0);
        let n = paced(&mut p, t0, 8, fast, 1_000);
        assert!((8..=16).contains(&n), "typing: {n} frames");
        // A video that fits keeps the frame rate (61 ticks of a millisecond clock at most).
        let n = paced(&mut p, sec(2), 60, fast, 8_000);
        assert!((55..=61).contains(&n), "a video: {n} frames");
        // The same picture again waits for the link: 100 KB takes 200 ms at 4 Mbps.
        let mut p = Pace::new(t0);
        paced(&mut p, t0, 1, fast, 100_000);
        assert_eq!(p.frames, SHARP_FRAMES);
        assert!(
            p.last >= t0 + Duration::from_millis(340),
            "{:?}",
            p.last - t0
        );
        // A scroll of 80 KB a frame, 160 ms each at 4 Mbps: as many as the link takes, about a second behind.
        let mut p = Pace::new(t0);
        paced(&mut p, t0, 60, fast, 80_000);
        let n = paced(&mut p, sec(1), 60, fast, 80_000);
        assert!((5..=8).contains(&n), "a scroll: {n} frames");
        assert!(p.free_at <= sec(2) + MOST_BEHIND + Duration::from_millis(160));
        // Frames of 20 ms at 60 a second: 30 even ones, and 60 again once they are fast.
        let mut p = Pace::new(t0);
        paced(&mut p, t0, 60, Duration::from_millis(20), 1_000);
        let n = paced(&mut p, sec(1), 60, Duration::from_millis(20), 1_000);
        assert!((28..=31).contains(&n), "a slow machine: {n} frames");
        for n in 2..6 {
            paced(&mut p, sec(n), 60, fast, 1_000);
        }
        let n = paced(&mut p, sec(6), 60, fast, 1_000);
        assert!((55..=61).contains(&n), "fast again: {n} frames");
        // Still: a turn of the layers, then nothing.
        paced(&mut p, sec(7), 1, fast, 1_000);
        assert_eq!(p.due(Why::Again, 60), None);
        assert!(
            p.due(Why::Key, 60).is_some(),
            "a viewer always gets its keyframe"
        );
    }

    #[test]
    fn the_bitrate_follows_the_link_down_at_once_and_up_slowly() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut f = Follow::new(4_000, t0);
        assert_eq!(f.next(4_000, None, at(0)), 4_000, "no estimate: its own");
        assert_eq!(
            f.next(4_000, Some(10_000), at(0)),
            4_000,
            "never above its own"
        );
        // 95 % of 2 Mbps, less 80 kbps of voice.
        assert_eq!(f.next(4_000, Some(2_000), at(100)), 1_820);
        assert_eq!(
            f.next(4_000, Some(1_000), at(200)),
            870,
            "down again at once"
        );
        assert_eq!(
            f.next(4_000, Some(3_000), at(700)),
            870,
            "up waits a second"
        );
        assert_eq!(f.next(4_000, Some(3_000), at(1_200)), 2_770);
        assert_eq!(
            f.next(4_000, Some(3_050), at(5_000)),
            2_770,
            "a small step waits"
        );
        assert_eq!(f.next(4_000, Some(100), at(5_100)), MIN_KBPS, "the floor");
        assert_eq!(
            f.next(200, Some(100), at(5_200)),
            200,
            "a share set lower keeps its own"
        );
    }

    #[test]
    fn a_frame_after_a_pause_is_no_burst() {
        let (w, h) = (640, 360);
        let kbps = 1_000;
        let mut enc = Vp8::new(w, h, kbps, 1).unwrap();
        let mut seed = 7;
        // Noise takes every bit there is, and a frame comes every 2 s.
        let sizes: Vec<usize> = (0..12)
            .map(|i| {
                let pic = noise(w as usize, h as usize, &mut seed);
                enc.encode(&pic, i * 180_000, Why::Changed.time(60), i == 0)
                    .unwrap()
                    .0
                    .len()
            })
            .collect();
        let mean = sizes[4..].iter().sum::<usize>() / 8;
        let most = kbps as usize * 1000 / 8 / 5; // 200 ms of the bitrate
        println!("{sizes:?}");
        assert!(mean < most, "{mean} bytes a frame, {most} at most");
    }

    /// Faint noise of `w` x `h` as I420: libvpx spends all of its bitrate on it, and can keep to it (full-range noise
    /// takes more than 3 Mbps at 320x180 at any quantizer).
    fn noise(w: usize, h: usize, seed: &mut u64) -> Vec<u8> {
        (0..w * h * 3 / 2)
            .map(|_| {
                *seed ^= *seed << 13;
                *seed ^= *seed >> 7;
                *seed ^= *seed << 17;
                112 + (*seed % 32) as u8
            })
            .collect()
    }

    #[test]
    fn a_new_bitrate_is_taken_in_place_without_a_keyframe() {
        let (w, h, fps) = (320, 180, 30u64);
        let mut enc = Vp8::new(w as u32, h as u32, 2_000, 1).unwrap();
        let mut seed = 1u64;
        let is_key = |d: &[u8]| d[0] & 1 == 0;
        // Bytes of the second second at each bitrate (the first lets the rate control settle), and the keyframes.
        let mut run = |enc: &mut Vp8, from: u64| {
            let (mut bytes, mut keys) = (0, 0);
            for i in from..from + 2 * fps {
                let pic = noise(w, h, &mut seed);
                let f = enc
                    .encode(&pic, i * 3000, ANY_TIME, i == 0)
                    .map(|f| f.0)
                    .unwrap_or_default();
                keys += usize::from(!f.is_empty() && is_key(&f) && i > 0);
                if i >= from + fps {
                    bytes += f.len();
                }
            }
            (bytes * 8 / 1000, keys)
        };
        let (high, _) = run(&mut enc, 0);
        enc.set_kbps(500).unwrap();
        let (low, keys) = run(&mut enc, 2 * fps);
        println!("noise 320x180 at 30 fps: {high} kbps at 2000, {low} kbps at 500");
        assert!((1_500..=2_500).contains(&high), "{high} kbps at 2000");
        assert!((350..=650).contains(&low), "{low} kbps at 500");
        assert_eq!(keys, 0, "no keyframe for the new bitrate");
    }

    /// What the viewers' decoder makes of `frames`, picture by picture.
    fn decoded(frames: &[&Vec<u8>]) -> Vec<Vec<u8>> {
        let mut dec = vp8_decoder::Decoder::new();
        frames
            .iter()
            .map(|f| {
                let pic = dec.decode(f).unwrap().unwrap();
                super::super::video::bgra(&pic, pic.width, pic.height)
            })
            .collect()
    }

    #[test]
    fn a_viewer_without_the_top_layers_decodes_the_same_pictures() {
        // Moving bars, so each frame differs and a wrong reference shows. 40 frames: keyframe, then L1T3.
        let mut p = Pattern::new(64, 32, 1000);
        let mut enc = Vp8::new(64, 32, 1_000, 1).unwrap();
        let frames: Vec<(Vec<u8>, u64)> = (0..40u64)
            .map(|i| {
                let i420 = to_i420(&p.next().unwrap().unwrap(), 64, 32);
                enc.encode(&i420, i * 3000, ANY_TIME, i == 0).unwrap()
            })
            .collect();
        let layer = |since: u64| super::super::layers::PATTERN[since as usize % 4];
        assert_eq!(
            frames
                .iter()
                .map(|f| layer(f.1))
                .take(8)
                .collect::<Vec<_>>(),
            [0, 2, 1, 2, 0, 2, 1, 2]
        );
        let all = decoded(&frames.iter().map(|f| &f.0).collect::<Vec<_>>());
        // Layers 0 and 1 alone, and layer 0 alone: each picture is bit for bit the one the whole stream gives.
        for top in [1, 0] {
            let kept: Vec<usize> = (0..frames.len())
                .filter(|&i| layer(frames[i].1) <= top)
                .collect();
            let some = decoded(&kept.iter().map(|&i| &frames[i].0).collect::<Vec<_>>());
            for (k, &i) in kept.iter().enumerate() {
                assert!(some[k] == all[i], "layers up to {top}: frame {i} differs");
            }
        }
    }

    #[test]
    fn a_failed_capture_ends_the_share() {
        let open: OpenScreen = Box::new(|_| Err("No screen.".into()));
        let setup = ShareSetup {
            fps: 30,
            kbps: 500,
            size: Size::P1440,
            active: true,
            source: None,
            sound: false,
        };
        let s = Sending::start(open, setup);
        assert_eq!(
            s.out.recv_timeout(Duration::from_secs(5)),
            Ok(Out::Ended("No screen.".into()))
        );
    }

    /// A page of text, as code in an editor: dark strokes in words on a light background, `w` x `h` RGBA.
    fn text_page(w: usize, h: usize) -> image::RgbaImage {
        let mut img =
            image::RgbaImage::from_pixel(w as u32, h as u32, image::Rgba([250, 250, 248, 255]));
        let hash =
            |a: usize, b: usize| (a.wrapping_mul(2_654_435_761) ^ b.wrapping_mul(40_503)) % 997;
        for line in 0..h / 18 {
            let (y0, indent) = (line * 18 + 4, (hash(line, 1) % 5) * 24);
            let mut x = 8 + indent;
            for word in 0..(hash(line, 2) % 14) {
                let len = 2 + hash(line, word) % 9;
                for ch in 0..len {
                    // A glyph: 7 x 11 strokes chosen by the hash.
                    for gy in 0..11 {
                        for gx in 0..7 {
                            if hash(line * 131 + word * 17 + ch, gy * 7 + gx) % 3 == 0 && x + gx < w
                            {
                                let c = if word % 3 == 0 {
                                    [30, 60, 160, 255]
                                } else {
                                    [20, 20, 20, 255]
                                };
                                img.put_pixel(
                                    (x + gx) as u32,
                                    (y0 + gy).min(h - 1) as u32,
                                    image::Rgba(c),
                                );
                            }
                        }
                    }
                    x += 8;
                }
                x += 8;
            }
        }
        img
    }

    /// Each preset on 1080p, 1440p and 4K screens: the size sent, the time a frame takes (convert and scale, then
    /// encode), the most frames a second one core keeps up with, the bitrate libvpx really sent at the preset's
    /// frame rate, the quality, and a viewer's decode and BGRA per frame; then [`watch_bench`]. The picture is
    /// web/e2e/parity/image-viewer-side.png (`desktop/scripts/parity.sh image-viewer`) when it is there, else a page
    /// of made-up text. Run:
    /// `cargo test --release --lib -- --ignored share_bench --nocapture --test-threads 1`.
    #[test]
    #[ignore = "a benchmark, run by hand in release"]
    fn share_bench() {
        // `BENCH=watch` runs only the viewer's part, `BENCH=pace` when the encoder makes a frame.
        match std::env::var("BENCH").as_deref() {
            Ok("watch") => return watch_bench(),
            Ok("pace") => return pace_bench(),
            _ => {}
        }
        let src = bench_picture();
        let (iw, ih) = (src.width() as usize, src.height() as usize);
        for (sw, sh) in [(1920u32, 1080u32), (2560, 1440), (3840, 2160)] {
            for (name, sharp, fps) in [
                ("sharp", true, 15u8),
                ("smooth", false, 60),
                ("smooth", false, 30),
            ] {
                let (size, kbps) = (preset(sharp).1, PRESET_KBPS);
                // Scrolling 8 px a frame, or still but for a blinking block.
                for (motion, step) in [("scroll", 8usize), ("still", 0)] {
                    let (w, h) = fit(sw, sh, size);
                    let mut enc = Vp8::new(w, h, kbps, threads(w, h, u32::from(fps))).unwrap();
                    let mut dec = vesper_vp8::Decoder::new(vesper_vp8::Backend::from_env());
                    let ticks = 90_000 / u64::from(fps);
                    let frames = usize::from(fps) * 4; // 4 s of the share
                    let mut pictures = I420::default();
                    let (mut conv, mut code, mut bytes, mut psnr, mut n, mut key) =
                        (Duration::ZERO, Duration::ZERO, 0, 0., 0., 0);
                    // What a viewer spends: decode, then BGRA at the size sent and at a 1280x720 tile.
                    let (mut dec_t, mut full_t, mut tile_t) =
                        (Duration::ZERO, Duration::ZERO, Duration::ZERO);
                    for f in 0..frames {
                        let mut data = vec![0u8; sw as usize * sh as usize * 4];
                        for (y, row) in data.chunks_exact_mut(sw as usize * 4).enumerate() {
                            let sy = (y + f * step) % ih;
                            for (x, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                                *p = src.get_pixel((x % iw) as u32, sy as u32).0;
                            }
                        }
                        if f % 2 == 0 {
                            data[..32 * 4].fill(255); // a blinking block, so a still screen still changes
                        }
                        let s = Shot {
                            width: sw,
                            height: sh,
                            stride: sw as usize * 4,
                            bpp: 4,
                            rgb: [0, 1, 2],
                            data,
                        };
                        let t = Instant::now();
                        let i420 = pictures.convert(&s, w, h);
                        let t2 = Instant::now();
                        let out = enc.encode(i420, f as u64 * ticks, ANY_TIME, f == 0);
                        let t3 = Instant::now();
                        let Some((out, _)) = out else { continue };
                        let t4 = Instant::now();
                        let d = dec.decode(&out).unwrap().unwrap();
                        let t5 = Instant::now();
                        std::hint::black_box(super::super::video::bgra(&d, d.width, d.height));
                        let t6 = Instant::now();
                        let (tw, th) =
                            super::super::video::scaled(d.width, d.height, Some((1280, 720)));
                        std::hint::black_box(super::super::video::bgra(&d, tw, th));
                        let t7 = Instant::now();
                        if f == 0 {
                            key = out.len();
                            continue;
                        }
                        (conv, code) = (conv + (t2 - t), code + (t3 - t2));
                        (dec_t, full_t, tile_t) =
                            (dec_t + (t5 - t4), full_t + (t6 - t5), tile_t + (t7 - t6));
                        (bytes, n) = (bytes + out.len(), n + 1.);
                        let (wu, hu) = (w as usize, h as usize);
                        let mut se = 0f64;
                        for y in 0..hu {
                            for x in 0..wu {
                                let e = f64::from(i420[y * wu + x])
                                    - f64::from(d.y[y * d.y_stride + x]);
                                se += e * e;
                            }
                        }
                        psnr += 10. * (255f64 * 255. / (se / (wu * hu) as f64).max(1e-9)).log10();
                    }
                    let ms = |t: Duration| t.as_secs_f64() * 1000. / n;
                    let (c, e) = (ms(conv), ms(code));
                    println!(
                        "BENCH {sw}x{sh} {name:6} {fps:2} fps {kbps:4} kbps -> {w}x{h} {motion:6} convert+scale {c:5.1} ms  \
                         encode {e:5.1} ms  max fps {:5.1}  sent {:5.0} kbps  keyframe {:3} KB  Y PSNR {:4.1} dB  \
                         viewer: decode {:5.1} ms  BGRA {:5.1} ms  720p tile {:5.1} ms",
                        1000. / (c + e),
                        bytes as f64 / n * 8. * f64::from(fps) / 1000.,
                        key / 1024,
                        psnr / n,
                        ms(dec_t),
                        ms(full_t),
                        ms(tile_t)
                    );
                }
            }
        }
        watch_bench();
    }

    /// The pacing against a frame every tick (how it was until 2026-12), on a clock of its own: 38 s of someone's
    /// screen, with pages that change whole, typing, a flick, a long scroll and a 24 fps video, over a link a little faster than the
    /// share's bitrate and over a free one. For each part: how sharp the viewer's picture is against the screen at that
    /// moment (dB, the mean over every tick), then frames, bitrate and the encoder's time a second.
    /// `BENCH_PICTURE=file.png`: a screenshot in place of the made-up text.
    fn pace_bench() {
        let fps: u32 = std::env::var("BENCH_FPS").map_or(60, |f| f.parse().unwrap());
        let src = match std::env::var("BENCH_PICTURE") {
            Ok(p) => image::imageops::resize(
                &image::open(p).unwrap().to_rgba8(),
                1920,
                2400,
                image::imageops::Nearest,
            ),
            Err(_) => text_page(1920, 2400),
        };
        // The page at line `top`, mirrored for another one, with `keys` characters typed.
        let page = |(top, mirrored, keys): (u32, bool, u32)| {
            let mut data = Vec::with_capacity(1920 * 1200 * 4);
            for y in 0..1200 {
                let row = ((y + top) % 2400) as usize * 1920 * 4;
                data.extend_from_slice(&src.as_raw()[row..][..1920 * 4]);
                if mirrored {
                    let n = data.len();
                    data[n - 1920 * 4..].as_chunks_mut::<4>().0.reverse();
                }
            }
            for (y, x) in (600..611).flat_map(|y| (0..keys as usize * 8).map(move |x| (y, x))) {
                let o = (y * 1920 + 300 + x) * 4;
                data[o..o + 3].fill(if (x * 7 + y * 3) % 5 < 2 { 20 } else { 250 });
            }
            Shot {
                width: 1920,
                height: 1200,
                stride: 1920 * 4,
                bpp: 4,
                rgb: [0, 1, 2],
                data,
            }
        };
        // What the screen shows at a tick, and the part it counts for.
        let screen = |t: u32| -> (usize, (u32, bool, u32)) {
            let typed = |from: u32| (t - from) * 8 / 60 + 1;
            match t {
                0..180 => (0, (0, false, 0)),
                180..210 => (0, (300, true, 0)),
                210..540 => (1, (300, true, typed(210))),
                540..720 => (0, (900, false, 0)),
                720..780 => (2, (900 + (t - 720) * 18, false, 0)),
                780..960 => (4, (900 + 60 * 18, false, 0)),
                960..1020 => (0, (0, true, 0)),
                1020..1080 => (0, (400, false, 0)),
                1080..1140 => (0, (700, true, 0)),
                1140..1500 => (1, (700, true, typed(1140))),
                1500..1680 => (3, (700 + (t - 1500) * 18, true, 0)),
                1680..1920 => (4, (700 + 180 * 18, true, 0)),
                _ => (5, ((t - 1920) * 24 / 60 * 3, false, 0)),
            }
        };
        let parts = ["page", "typing", "flick", "scroll", "after", "24 fps"];
        let (w, h) = fit(1920, 1200, Size::P1080);
        for (kbps, link) in [
            (PRESET_KBPS, PRESET_KBPS),
            (PRESET_KBPS, PRESET_KBPS * 5 / 4),
            (1_000, 1_250),
        ] {
            for paced in [false, true] {
                let t0 = Instant::now();
                let mut enc = Vp8::new(w, h, kbps, 1).unwrap();
                let mut dec = vesper_vp8::Decoder::new(vesper_vp8::Backend::Libvpx);
                let mut pace = Pace::new(t0);
                let mut shown = (u32::MAX, false, 0);
                let (mut i420, mut seen) = (vec![], vec![0; (w * h * 3 / 2) as usize]);
                let (mut changed, mut same) = (false, 0);
                let mut lag = Duration::ZERO;
                let (mut n, mut bytes, mut cost, mut free) =
                    ([0u32; 6], [0usize; 6], [Duration::ZERO; 6], t0);
                let (mut db, mut line, mut ticks) = ([0f64; 6], 0f64, [0u32; 6]);
                // Seconds from the end of each scroll until the viewer's page is at 40 dB, and its dB 3 s after.
                let (mut clear, mut at_3s) = ([f64::NAN; 2], [0f64; 2]);
                let mut way = std::collections::VecDeque::<(Instant, Vec<u8>)>::new();
                for tick in 0..2280u32 {
                    let now = t0 + Duration::from_secs(1) * tick / 60 + AGAIN_EVERY;
                    let (part, want) = screen(tick);
                    if want != shown {
                        (shown, changed, same) = (want, true, 0);
                        i420 = to_i420(&page(want), w, h);
                    }
                    let why = match tick {
                        0 => Why::Key,
                        _ if changed => Why::Changed,
                        _ => Why::Again,
                    };
                    let slack = Duration::from_millis(2);
                    let go = match paced {
                        true => pace.due(why, fps).is_some_and(|d| d <= now + slack),
                        false => same < 180 && tick % (60 / fps) == 0,
                    };
                    if go {
                        if paced && enc.kbps != why.kbps(kbps, fps) {
                            enc.set_kbps(why.kbps(kbps, fps)).unwrap();
                        }
                        let most = if paced { why.time(fps) } else { ANY_TIME };
                        let begun = Instant::now();
                        let (f, _) = enc
                            .encode(&i420, u64::from(tick) * 1500, most, tick == 0)
                            .unwrap();
                        let took = begun.elapsed();
                        let quantizer = enc.quantizer();
                        pace.sent(
                            now,
                            fps,
                            Done {
                                why,
                                bytes: f.len(),
                                link,
                                quantizer,
                                took: took.min(Duration::from_millis(12)),
                            },
                        );
                        (changed, same) = (false, same + 1);
                        (n[part], bytes[part], cost[part]) =
                            (n[part] + 1, bytes[part] + f.len(), cost[part] + took);
                        free = free.max(now)
                            + Duration::from_micros(f.len() as u64 * 8000 / u64::from(link));
                        lag = lag.max(free - now);
                        way.push_back((free, dec.decode(&f).unwrap().unwrap().to_i420()));
                    }
                    while way.front().is_some_and(|f| f.0 <= now) {
                        seen = way.pop_front().unwrap().1;
                    }
                    let now_db = psnr(&i420, &seen, w, h);
                    db[part] += now_db;
                    for (i, end) in [780, 1680].into_iter().enumerate().filter(|e| e.1 <= tick) {
                        if clear[i].is_nan() && now_db >= 40. {
                            clear[i] = f64::from(tick - end) / 60.;
                        }
                        if tick == end + 179 {
                            at_3s[i] = now_db;
                        }
                    }
                    ticks[part] += 1;
                    if part == 1 {
                        let rows = |p: &[u8]| p[569 * w as usize..580 * w as usize].to_vec();
                        line += psnr(&rows(&i420), &rows(&seen), w, 11);
                    }
                }
                print!(
                    "PACE {kbps} on {link:6} {:5}",
                    if paced { "paced" } else { "every" }
                );
                for p in 0..6 {
                    let s = f64::from(ticks[p]) / 60.;
                    print!(
                        " | {} {:4.1} dB {:4.1} fps {:5.0} kbps {:3.0} ms/s",
                        parts[p],
                        db[p] / f64::from(ticks[p]),
                        f64::from(n[p]) / s,
                        bytes[p] as f64 * 8e-3 / s,
                        cost[p].as_secs_f64() * 1e3 / s
                    );
                }
                println!(
                    " | late {:.1} s at most | typed line {:4.1} dB | after flick, scroll: 40 dB in {:.1}, {:.1} s, {:.1}, {:.1} dB at 3 s | all {:4.1} fps {:3.0} ms/s",
                    lag.as_secs_f64(),
                    line / f64::from(ticks[1]),
                    clear[0],
                    clear[1],
                    at_3s[0],
                    at_3s[1],
                    f64::from(n.iter().sum::<u32>()) / 38.,
                    cost.iter().sum::<Duration>().as_secs_f64() * 1e3 / 38.
                );
            }
        }
    }

    /// The luma PSNR (dB) of `b` against `a`, both I420 of `w` x `h`.
    fn psnr(a: &[u8], b: &[u8], w: u32, h: u32) -> f64 {
        let n = w as usize * h as usize;
        let off = |(a, b): (&u8, &u8)| u64::from(a.abs_diff(*b)).pow(2);
        let se: u64 = a[..n].iter().zip(&b[..n]).map(off).sum();
        10. * (255f64 * 255. / (se as f64 / n as f64).max(1e-3)).log10()
    }

    /// The benchmarks' picture: web/e2e/parity/image-viewer-side.png (`desktop/scripts/parity.sh image-viewer`) when
    /// it is there, else a page of made-up text.
    fn bench_picture() -> image::RgbaImage {
        let png = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../web/e2e/parity/image-viewer-side.png"
        );
        match image::open(png) {
            Ok(i) => i.to_rgba8(),
            Err(_) => {
                println!("BENCH no {png}: a page of made-up text");
                text_page(1920, 2400)
            }
        }
    }

    /// `n` frames of `src` scrolling `step` px a frame at `w` x `h`, from the share's own encoder (libvpx, realtime,
    /// `kbps`, 30 fps): a keyframe, then interframes.
    fn scrolled(
        src: &image::RgbaImage,
        w: u32,
        h: u32,
        kbps: u32,
        n: usize,
        step: usize,
    ) -> Vec<Vec<u8>> {
        let (iw, ih) = (src.width() as usize, src.height() as usize);
        let mut enc = Vp8::new(w, h, kbps, threads(w, h, 30)).unwrap();
        let mut pictures = I420::default();
        let ticks = 90_000 / 30;
        (0..n)
            .filter_map(|f| {
                let mut data = vec![0u8; w as usize * h as usize * 4];
                for (y, row) in data.chunks_exact_mut(w as usize * 4).enumerate() {
                    let sy = (y + f * step) % ih;
                    for (x, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        *p = src.get_pixel((x % iw) as u32, sy as u32).0;
                    }
                }
                let s = Shot {
                    width: w,
                    height: h,
                    stride: w as usize * 4,
                    bpp: 4,
                    rgb: [0, 1, 2],
                    data,
                };
                let i420 = pictures.convert(&s, w, h);
                enc.encode(i420, f as u64 * ticks, ANY_TIME, f == 0)
                    .map(|(out, _)| out)
            })
            .collect()
    }

    /// Each shown picture of `frames`, as a hash of its I420.
    fn pictures(backend: vesper_vp8::Backend, frames: &[Vec<u8>]) -> Vec<u64> {
        use std::hash::{Hash, Hasher};
        let mut d = vesper_vp8::Decoder::new(backend);
        let mut out = Vec::new();
        for f in frames {
            if let Some(p) = d.decode(f).unwrap() {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                p.to_i420().hash(&mut h);
                out.push(h.finish());
            }
        }
        out
    }

    #[test]
    fn both_decoders_give_the_same_picture_of_a_share() {
        // What the share really sends (libvpx, realtime, text scrolling), at an odd size, through both decoders.
        let src = text_page(400, 600);
        let frames = scrolled(&src, 362, 202, 1_000, 15, 8);
        let ours = pictures(vesper_vp8::Backend::Libvpx, &frames);
        assert_eq!(ours.len(), frames.len());
        assert_eq!(ours, pictures(vesper_vp8::Backend::Rust, &frames));
    }

    /// The CPU time this thread has had: from Linux's schedstat, else (elsewhere) the wall clock.
    fn cpu_now(start: Instant) -> Duration {
        std::fs::read_to_string("/proc/thread-self/schedstat")
            .ok()
            .and_then(|s| s.split_whitespace().next()?.parse().ok())
            .map_or_else(|| start.elapsed(), Duration::from_nanos)
    }

    /// What watching a share costs a viewer, libvpx against the pure Rust decoder, at 720p, 1080p and 1440p: 4 s of
    /// the bench picture scrolling 8 px a frame at 30 fps, sent at the preset's bitrate. Per frame, in CPU time (so a
    /// busy machine counts less): the decode alone, then all a viewer's thread does (decode and BGRA at the size
    /// sent), and that as a share of one core at 30 fps. Checks both decoders give the same pictures. The end of
    /// share_bench (one ignored benchmark a file).
    fn watch_bench() {
        use vesper_vp8::{Backend, Decoder};
        let src = bench_picture();
        let t0 = Instant::now();
        for (w, h) in [(1280u32, 720u32), (1920, 1080), (2560, 1440)] {
            let frames = scrolled(&src, w, h, PRESET_KBPS, 120, 8);
            assert_eq!(
                pictures(Backend::Libvpx, &frames),
                pictures(Backend::Rust, &frames),
                "{w}x{h}: the decoders disagree"
            );
            let n = (frames.len() - 1) as f64; // the keyframe is left out
            let mut decode = [0.; 2];
            for (i, backend) in [Backend::Rust, Backend::Libvpx].into_iter().enumerate() {
                // Three rounds, the fastest counts (the least disturbed by the rest of the machine).
                let (mut dec_best, mut all_best) = (f64::MAX, f64::MAX);
                for _ in 0..3 {
                    let mut d = Decoder::new(backend);
                    d.decode(&frames[0]).unwrap();
                    let c = cpu_now(t0);
                    for f in &frames[1..] {
                        std::hint::black_box(d.decode(f).unwrap());
                    }
                    dec_best = dec_best.min((cpu_now(t0) - c).as_secs_f64() * 1000. / n);
                    let mut d = Decoder::new(backend);
                    d.decode(&frames[0]).unwrap();
                    let c = cpu_now(t0);
                    for f in &frames[1..] {
                        let p = d.decode(f).unwrap().unwrap();
                        std::hint::black_box(super::super::video::bgra(&p, p.width, p.height));
                    }
                    all_best = all_best.min((cpu_now(t0) - c).as_secs_f64() * 1000. / n);
                }
                decode[i] = dec_best;
                println!(
                    "BENCH watch {w}x{h} {backend:6?} decode {dec_best:5.2} ms  decode+BGRA {all_best:5.2} ms  \
                     viewer at 30 fps {:4.1}% of a core",
                    all_best * 30. / 10.
                );
            }
            println!(
                "BENCH watch {w}x{h} libvpx decodes {:.1}x as fast, {} frames, {:.0} KB a frame",
                decode[0] / decode[1],
                frames.len(),
                frames[1..].iter().map(Vec::len).sum::<usize>() as f64 / n / 1024.
            );
        }
    }
}
