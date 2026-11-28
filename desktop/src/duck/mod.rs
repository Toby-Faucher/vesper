//! Lowers the other apps on this computer while someone in the call speaks (Discord calls it attenuation), then puts
//! them back. Off by default (Settings > Voice > Other apps).
//!
//! The parts, outside in:
//! - `Model::duck` (model.rs) says what is wanted: lowered or not, by how much, and the fade times.
//! - [`Ducker`] runs a thread that a [`Want`] goes to. Its [`Ducking`] turns wants into volumes: an [`Envelope`]
//!   fades a level between 1 (as the user set them) and `1 - amount`, and a [`Tracker`] applies the level to each
//!   other app's stream through a [`Backend`].
//! - A backend reads and sets the streams of the system's mixer: `pactl` on Linux (PulseAudio or PipeWire,
//!   `pactl.rs`), WASAPI audio sessions on Windows (`windows.rs`).
//!
//! The rules: Vesper's own stream is never touched. A stream's volume is read once when it is first lowered, and every
//! later value is that original times the level, so lowering never stacks. A stream the user moves while it is lowered
//! is theirs again: it is left alone and not put back. Before anything is lowered, the originals go to a small file
//! (`ducked.json`); the next start puts back what a crash left lowered.

pub mod pactl;
#[cfg(windows)]
pub mod windows;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// After the last speech, the others stay lowered this long before they come back, so they do not pump between words.
/// The speaking detector holds 300 ms already (`voice::mix::Speaking`).
pub const HOLD: Duration = Duration::from_millis(400);
/// How often the streams are set during a fade.
pub const FADE_STEP: Duration = Duration::from_millis(40);
/// How often the streams are looked at while lowered: an app that starts playing is lowered too.
pub const HELD_STEP: Duration = Duration::from_secs(1);
/// Two volumes closer than this are the same (pactl keeps 1/65536 steps).
const SAME: f32 = 0.002;

/// What the other apps should do now, from `Model::duck`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Want {
    /// Someone speaks who should lower the others.
    pub active: bool,
    /// How much lower, 0.0 to 1.0: 0.5 plays them at half their volume.
    pub amount: f32,
    /// How long lowering and coming back take, for the full amount.
    pub down: Duration,
    pub up: Duration,
}

impl Want {
    /// Nothing lowered, coming back at `up`.
    pub fn idle(up: Duration) -> Want {
        Want {
            active: false,
            amount: 0.0,
            down: Duration::ZERO,
            up,
        }
    }
}

/// The level the other apps play at, 1.0 being their own volume: moves in a straight line to the wanted level, at
/// `amount` per fade time.
#[derive(Debug, Clone)]
pub struct Envelope {
    want: Want,
    level: f32,
    /// When the last speech stopped, while the level holds.
    quiet_since: Option<Instant>,
    at: Option<Instant>,
}

impl Default for Envelope {
    fn default() -> Self {
        Envelope {
            want: Want::idle(Duration::ZERO),
            level: 1.0,
            quiet_since: None,
            at: None,
        }
    }
}

impl Envelope {
    pub fn level(&self) -> f32 {
        self.level
    }

    /// A new want. The level moves at the next `advance`.
    pub fn set(&mut self, want: Want, now: Instant) {
        self.advance(now);
        if self.want.active && !want.active {
            self.quiet_since = Some(now);
        }
        if want.active {
            self.quiet_since = None;
        }
        // Coming back keeps the amount it fades from: the rate of a fade up is the last amount per `up`.
        let amount = if want.active {
            want.amount
        } else {
            self.want.amount
        };
        self.want = Want { amount, ..want };
    }

    /// Ends any hold and fade at once: the level is 1. For quitting.
    pub fn release_now(&mut self, now: Instant) {
        self.want = Want::idle(Duration::ZERO);
        (self.level, self.quiet_since, self.at) = (1.0, None, Some(now));
    }

    fn target(&self, now: Instant) -> f32 {
        let holding = self
            .quiet_since
            .is_some_and(|q| now.saturating_duration_since(q) < HOLD);
        if self.want.active || holding {
            (1.0 - self.want.amount).clamp(0.0, 1.0)
        } else {
            1.0
        }
    }

    /// The level at `now`.
    pub fn advance(&mut self, now: Instant) -> f32 {
        let target = self.target(now);
        let mut from = self.at.unwrap_or(now);
        // A fade up starts when the hold ends, not at the last step before it.
        if let Some(q) = self.quiet_since.filter(|_| target > self.level) {
            from = from.max(q + HOLD);
        }
        let dt = now.saturating_duration_since(from);
        self.at = Some(now);
        let fade = if target < self.level {
            self.want.down
        } else {
            self.want.up
        };
        let span = self.want.amount.max(SAME);
        let step = if fade.is_zero() {
            f32::INFINITY
        } else {
            span * dt.as_secs_f32() / fade.as_secs_f32()
        };
        self.level = if target < self.level {
            (self.level - step).max(target)
        } else {
            (self.level + step).min(target)
        };
        if self.quiet_since.is_some() && !self.want.active && target >= 1.0 {
            self.quiet_since = None;
        }
        self.level
    }

    /// When the level next moves or the hold ends; `None` when it stays put.
    pub fn next(&self, now: Instant) -> Option<Instant> {
        let target = self.target(now);
        if (target - self.level).abs() > f32::EPSILON {
            return Some(now + FADE_STEP);
        }
        self.quiet_since.map(|q| q + HOLD).filter(|e| *e > now)
    }
}

/// One stream of another app, as the backend reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Stream {
    /// This stream while it plays: pactl's sink input index, Windows' session instance id.
    pub key: String,
    /// The app, the same after it restarts: the binary or session identifier. For putting back after a crash.
    pub app: String,
    /// The process that plays it, 0 when unknown.
    pub pid: u32,
    /// Each channel, 1.0 being the app's full volume.
    pub volume: Vec<f32>,
}

/// Talks to the system's mixer.
pub trait Backend {
    /// Every playing stream, Vesper's own too.
    fn streams(&mut self) -> Result<Vec<Stream>, String>;
    /// Sets one stream's volume, each channel.
    fn set(&mut self, key: &str, volume: &[f32]) -> Result<(), String>;
}

fn same(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() <= SAME)
}

fn scaled(v: &[f32], level: f32) -> Vec<f32> {
    v.iter().map(|x| (x * level).max(0.0)).collect()
}

/// A stream lowered by us.
#[derive(Debug, Clone, PartialEq)]
struct Held {
    app: String,
    /// Its volume before it was lowered.
    original: Vec<f32>,
    /// The last volume we set.
    set: Vec<f32>,
    /// The lowest level it had: a stream between `original * floor` and `original` may be one we lowered.
    floor: f32,
}

/// An app whose stream ended while lowered. The mixer may keep that volume for the app's next stream (PulseAudio's and
/// WirePlumber's stream restore, the Windows volume mixer), so a stream of it that starts at a lowered volume is put
/// back to the original.
#[derive(Debug, Clone)]
struct Gone {
    saved: Saved,
    since: Instant,
}

/// How long an ended stream's app is remembered.
pub const GONE_FOR: Duration = Duration::from_secs(600);

/// The streams lowered now, and the ones the user took back.
#[derive(Debug, Default)]
pub struct Tracker {
    own_pid: u32,
    held: HashMap<String, Held>,
    /// Moved by the user while lowered: left alone until the others are back to full.
    left: HashSet<String>,
    gone: Vec<Gone>,
}

impl Tracker {
    pub fn new(own_pid: u32) -> Tracker {
        Tracker {
            own_pid,
            ..Tracker::default()
        }
    }

    /// Nothing is lowered and no ended stream is remembered.
    pub fn idle(&self) -> bool {
        self.held.is_empty() && self.gone.is_empty()
    }

    /// Something is lowered now.
    pub fn holding(&self) -> bool {
        !self.held.is_empty()
    }

    /// The volumes to set for `level`, given the streams as they are now. Records what it sets.
    pub fn step(
        &mut self,
        level: f32,
        streams: &[Stream],
        now: Instant,
    ) -> Vec<(String, Vec<f32>)> {
        let mine = |s: &Stream| s.pid != 0 && s.pid == self.own_pid;
        let live: HashMap<&str, &Stream> = streams
            .iter()
            .filter(|s| !mine(s))
            .map(|s| (s.key.as_str(), s))
            .collect();
        let ended: Vec<String> = self
            .held
            .keys()
            .filter(|k| !live.contains_key(k.as_str()))
            .cloned()
            .collect();
        for k in ended {
            let h = self.held.remove(&k).expect("a held key");
            if !same(&h.set, &h.original) {
                self.gone.push(Gone {
                    saved: Saved {
                        app: h.app,
                        original: h.original,
                        floor: h.floor,
                    },
                    since: now,
                });
            }
        }
        self.gone
            .retain(|g| now.saturating_duration_since(g.since) < GONE_FOR);
        self.left.retain(|k| live.contains_key(k.as_str()));
        let mut out = vec![];
        // Moved by the user since we set it: theirs again.
        let moved: Vec<String> = self
            .held
            .iter()
            .filter(|(k, h)| !same(&live[k.as_str()].volume, &h.set))
            .map(|(k, _)| k.clone())
            .collect();
        for k in moved {
            self.held.remove(&k);
            self.left.insert(k);
        }
        let full = level >= 1.0 - f32::EPSILON;
        // Put back in this step, or the user's: not new streams below.
        let mut back = HashSet::new();
        if full {
            for (k, h) in self.held.drain() {
                back.insert(k.clone());
                out.push((k, h.original));
            }
            back.extend(self.left.drain());
        }
        let mut keys: Vec<&str> = live.keys().copied().collect();
        keys.sort_unstable();
        for k in keys {
            let s = live[k];
            if self.left.contains(k) || self.held.contains_key(k) || back.contains(k) {
                continue;
            }
            // A new stream: an ended one's app that starts where we left it gets its original back.
            let at = self
                .gone
                .iter()
                .position(|g| g.saved.app == s.app && lowered_by_us(&g.saved, &s.volume));
            let original = match at {
                Some(i) => self.gone.remove(i).saved.original,
                None => s.volume.clone(),
            };
            if full {
                if !same(&original, &s.volume) {
                    out.push((s.key.clone(), original));
                }
                continue;
            }
            self.held.insert(
                s.key.clone(),
                Held {
                    app: s.app.clone(),
                    original,
                    set: s.volume.clone(),
                    floor: 1.0,
                },
            );
        }
        if !full {
            for (k, h) in &mut self.held {
                h.floor = h.floor.min(level);
                let target = scaled(&h.original, level);
                if !same(&target, &h.set) {
                    h.set = target.clone();
                    out.push((k.clone(), target));
                }
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Watches for a stream of `saved`'s app, as if one had just ended while lowered.
    pub fn remember(&mut self, saved: Saved, now: Instant) {
        self.gone.push(Gone { saved, since: now });
    }

    /// What the crash file keeps: each lowered or ended app's original and lowest level.
    pub fn saved(&self) -> Vec<Saved> {
        let mut v: Vec<Saved> = self
            .held
            .values()
            .map(|h| Saved {
                app: h.app.clone(),
                original: h.original.clone(),
                floor: h.floor,
            })
            .chain(self.gone.iter().map(|g| g.saved.clone()))
            .collect();
        v.sort_by(|a, b| a.app.cmp(&b.app).then(a.floor.total_cmp(&b.floor)));
        v
    }
}

/// One lowered app in `ducked.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub app: String,
    pub original: Vec<f32>,
    pub floor: f32,
}

/// A stream of `saved`'s app at a volume we could have lowered it to: between `original * floor` and `original`, and
/// not at the original itself.
fn lowered_by_us(saved: &Saved, volume: &[f32]) -> bool {
    let low = scaled(&saved.original, saved.floor);
    saved.original.len() == volume.len()
        && volume
            .iter()
            .zip(saved.original.iter().zip(&low))
            .all(|(v, (o, l))| *v <= o + SAME && *v >= l - SAME)
        && !same(volume, &saved.original)
}

/// After a crash: the volumes that put back each saved app still at a level we lowered it to. A stream the user moved
/// above its original or below its floor is left alone, and so is one already back.
pub fn recover(saved: &[Saved], streams: &[Stream], own_pid: u32) -> Vec<(String, Vec<f32>)> {
    streams
        .iter()
        .filter(|s| s.pid == 0 || s.pid != own_pid)
        .filter_map(|s| {
            let sv = saved
                .iter()
                .find(|sv| sv.app == s.app && lowered_by_us(sv, &s.volume))?;
            Some((s.key.clone(), sv.original.clone()))
        })
        .collect()
}

/// The crash file, `<config dir>/Vesper/ducked.json`.
pub fn journal_path() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("Vesper").join("ducked.json"))
}

fn read_journal(path: &Path) -> Vec<Saved> {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn write_journal(path: &Path, saved: &[Saved]) {
    let r = if saved.is_empty() {
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    } else {
        let tmp = path.with_extension("json.tmp");
        let json = serde_json::to_vec(saved).expect("saved volumes are JSON");
        path.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&tmp, json))
            .and_then(|()| std::fs::rename(&tmp, path))
    };
    if let Err(e) = r {
        log::warn!("duck: could not write {}: {e}", path.display());
    }
}

/// The ducking logic without the mixer or a thread: it is told the time and the streams, and says what to set. The
/// thread (`tick`) reads and sets the real mixer; tests hand it streams as plain data.
pub struct Ducking {
    envelope: Envelope,
    tracker: Tracker,
    journal: Option<PathBuf>,
    saved: Vec<Saved>,
    /// What the crash file held at the start, until the streams are read once.
    recovering: Vec<Saved>,
    /// The last mixer error, for Settings. Empty when it works.
    pub problem: String,
}

impl Ducking {
    /// Reads the crash file at `journal`: the first `plan` puts back what a crash left lowered.
    pub fn new(own_pid: u32, journal: Option<PathBuf>) -> Ducking {
        let recovering = journal.as_deref().map(read_journal).unwrap_or_default();
        Ducking {
            envelope: Envelope::default(),
            tracker: Tracker::new(own_pid),
            journal,
            saved: recovering.clone(),
            recovering,
            problem: String::new(),
        }
    }

    pub fn want(&mut self, want: Want, now: Instant) {
        self.envelope.set(want, now);
    }

    /// The level the other apps play at.
    pub fn level(&self) -> f32 {
        self.envelope.level()
    }

    /// Moves the level to `now`. True when the mixer's streams are needed for `plan`.
    pub fn wake(&mut self, now: Instant) -> bool {
        let level = self.envelope.advance(now);
        !self.recovering.is_empty() || level < 1.0 || !self.tracker.idle()
    }

    /// The volumes to set, given the mixer's streams (or why it could not be read). The crash file is written before
    /// this returns when something is newly lowered, so the originals are on disk before any of it is set.
    pub fn plan(
        &mut self,
        streams: Result<Vec<Stream>, String>,
        now: Instant,
    ) -> Vec<(String, Vec<f32>)> {
        let mut streams = match streams {
            Ok(s) => s,
            Err(e) => {
                if e != self.problem {
                    log::warn!("duck: {e}");
                }
                self.problem = e;
                return vec![];
            }
        };
        self.problem.clear();
        let mut out = vec![];
        if !self.recovering.is_empty() {
            let left = std::mem::take(&mut self.recovering);
            out = recover(&left, &streams, self.tracker.own_pid);
            log::info!(
                "duck: put back {} streams the last run left lowered",
                out.len()
            );
            // The tracker reads these streams at their originals, never at what the crash left.
            for (k, v) in &out {
                if let Some(s) = streams.iter_mut().find(|s| &s.key == k) {
                    s.volume.clone_from(v);
                }
            }
            let apps: HashSet<&str> = streams.iter().map(|s| s.app.as_str()).collect();
            for s in left.into_iter().filter(|s| !apps.contains(s.app.as_str())) {
                self.tracker.remember(s, now);
            }
        }
        let level = self.envelope.level();
        if level < 1.0 || !self.tracker.idle() {
            out.extend(self.tracker.step(level, &streams, now));
        }
        let saved = self.tracker.saved();
        if saved != self.saved && !saved.is_empty() {
            self.write(&saved);
            self.saved = saved;
        }
        out
    }

    /// After the volumes are set: the crash file goes once all is back. When to wake next (`None`: at the next want).
    pub fn next(&mut self, now: Instant) -> Option<Instant> {
        if self.tracker.saved().is_empty() && !self.saved.is_empty() {
            self.write(&[]);
            self.saved.clear();
        }
        // A mixer that failed is tried again while there is something to do.
        let busy = self.envelope.level() < 1.0 || !self.tracker.idle();
        if !self.recovering.is_empty() || (!self.problem.is_empty() && busy) {
            return Some(now + HELD_STEP);
        }
        match self.envelope.next(now) {
            Some(t) => Some(t),
            None if !self.tracker.idle() => Some(now + HELD_STEP),
            None => None,
        }
    }

    /// Ends any hold and fade: the next `plan` puts every stream back. For quitting.
    pub fn release_now(&mut self, now: Instant) {
        self.envelope.release_now(now);
    }

    fn write(&self, saved: &[Saved]) {
        if let Some(p) = &self.journal {
            write_journal(p, saved);
        }
    }
}

/// One turn on the real mixer: read it if needed, set what the plan says.
fn tick<B: Backend>(d: &mut Ducking, b: &mut B, now: Instant) -> Option<Instant> {
    if d.wake(now) {
        for (k, v) in d.plan(b.streams(), now) {
            if let Err(e) = b.set(&k, &v) {
                log::warn!("duck: could not set a stream: {e}");
            }
        }
    }
    d.next(now)
}

enum Msg {
    Want(Want),
    /// Put everything back, answer, and end.
    Finish(Sender<()>),
}

/// The ducking thread's handle. Cloning shares the thread.
#[derive(Clone)]
pub struct Ducker {
    tx: Sender<Msg>,
    last: Arc<Mutex<Option<Want>>>,
    problem: Arc<Mutex<String>>,
}

impl Ducker {
    /// Starts the thread with the backend `make` builds there (a COM backend must live on its thread), and the crash
    /// file at `journal`. `None` when the thread cannot start.
    pub fn start<B: Backend + 'static>(
        make: impl FnOnce() -> Result<B, String> + Send + 'static,
        journal: Option<PathBuf>,
    ) -> Option<Ducker> {
        let (tx, rx) = mpsc::channel();
        let problem = Arc::new(Mutex::new(String::new()));
        let shown = problem.clone();
        std::thread::Builder::new()
            .name("duck".into())
            .spawn(move || match make() {
                Ok(b) => run(Ducking::new(std::process::id(), journal), b, rx, &shown),
                Err(e) => {
                    log::warn!("duck: {e}");
                    *shown.lock().unwrap_or_else(|p| p.into_inner()) = e;
                    // Answer a Finish so quitting never waits on us.
                    while let Ok(m) = rx.recv() {
                        if let Msg::Finish(done) = m {
                            let _ = done.send(());
                        }
                    }
                }
            })
            .ok()?;
        Some(Ducker {
            tx,
            last: Arc::new(Mutex::new(None)),
            problem,
        })
    }

    /// The system's backend: pactl on Linux, WASAPI on Windows, none elsewhere.
    pub fn start_system() -> Option<Ducker> {
        #[cfg(windows)]
        return Ducker::start(windows::Wasapi::new, journal_path());
        #[cfg(target_os = "linux")]
        return Ducker::start(|| Ok(pactl::Pactl), journal_path());
        #[allow(unreachable_code)]
        None
    }

    /// Sends a want when it changed.
    pub fn want(&self, want: Want) {
        let mut last = self.last.lock().unwrap_or_else(|p| p.into_inner());
        if *last != Some(want) {
            *last = Some(want);
            let _ = self.tx.send(Msg::Want(want));
        }
    }

    /// Why lowering does not work, for Settings; empty when it does.
    pub fn problem(&self) -> String {
        self.problem
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Puts every app back and ends the thread, waiting at most `wait`.
    pub fn finish(&self, wait: Duration) {
        let (done, back) = mpsc::channel();
        if self.tx.send(Msg::Finish(done)).is_ok() {
            let _ = back.recv_timeout(wait);
        }
    }
}

fn run<B: Backend>(mut d: Ducking, mut b: B, rx: Receiver<Msg>, problem: &Mutex<String>) {
    // Puts back what a crash left, if anything.
    let mut next = tick(&mut d, &mut b, Instant::now());
    loop {
        let msg = match next {
            Some(t) => match rx.recv_timeout(t.saturating_duration_since(Instant::now())) {
                Ok(m) => Some(m),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            },
            None => match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => break,
            },
        };
        let now = Instant::now();
        let done = match msg {
            Some(Msg::Want(w)) => {
                d.want(w, now);
                None
            }
            Some(Msg::Finish(done)) => {
                d.release_now(now);
                Some(done)
            }
            None => None,
        };
        next = tick(&mut d, &mut b, now);
        let mut p = problem.lock().unwrap_or_else(|p| p.into_inner());
        if *p != d.problem {
            p.clone_from(&d.problem);
        }
        if let Some(done) = done {
            let _ = done.send(());
            return;
        }
    }
    // Every handle is gone: put the others back.
    d.release_now(Instant::now());
    tick(&mut d, &mut b, Instant::now());
}

#[cfg(test)]
mod tests;
