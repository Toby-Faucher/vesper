//! Debug builds and `--features dev-hooks` only (a shipped release build has none of it): puts the app in a
//! state for the parity harness (`web/e2e/parity.mjs`) without typing.
//!
//! - `VESPER_DEV_SERVER`, `VESPER_DEV_USER`, `VESPER_DEV_PASSWORD`: sign in with these once the sign in screen shows.
//! - `VESPER_DEV_SCENE`: `sign-in` (stay there), or after signing in `room:<name>` (and wait for its messages),
//!   `settings`, `settings:<section>` (`voice`, `notifications`, `appearance`, `account`, `desktop`), `admin:<section>`
//!   (`invites`, `members`, `rooms`, `disk`, `server`), or anything else for the main screen as it opens.
//! - `VESPER_DEV_CLOCK`: `HH:MM`, the time every message shows (the web scenes pin 7:41 PM). Dates are left alone.
//! - `VESPER_DEV_SHIFT`: `id:days,...`, messages moved back that many days (the web harness does the same to its pages).
//! - `VESPER_DEV_EMPTY`: the room has no messages: ready once its first page came.
//! - `VESPER_DEV_DRAFT`: text put in the composer, with focus there, once the room is ready.
//! - `VESPER_DEV_PINS`: opens the pins list once the room is ready.
//! - `VESPER_DEV_EMOJI`: `compose` opens the composer's emoji picker, `react` the reaction picker on the newest
//!   message, once the room is ready.
//! - `VESPER_DEV_VIEWER`: `<n>`: opens the image viewer on the room's n-th picture (oldest first) once ready.
//! - `VESPER_DEV_FIND`: `switcher:<text>`, `search:<text>` or `shortcuts:`: opens that layer with the text typed, once
//!   the room is ready.
//! - `VESPER_DEV_SEND`: text sent from the composer 2.5 s after the room is ready (past the first hello's calm), then
//!   `VESPER_DEV_ARRIVED` on stderr once it is in the list, for the harness's motion frames.
//! - `VESPER_DEV_TYPING`: the room is ready only once someone is typing there (a typing push comes every few seconds).
//! - `VESPER_DEV_THEN`: with a `settings:` scene, 2.5 s after READY: `scheme:<id>@<x>,<y>` picks that colour scheme
//!   with a click at x, y (the theme reveal), or `page:<section>` opens that section (the nav's slide); then
//!   `VESPER_DEV_ARRIVED`, for the harness's motion frames.
//! - `VESPER_DEV_TRAY`: `name|size|mime|state;...` rows put in the room's upload tray (no upload runs). The state is
//!   `queued`, `uploading:<share>` or `failed:quota`.
//!
//! - `VESPER_DEV_DISK`: a `DiskUse` as JSON: Admin > Disk use shows it in place of the server's answer (the harness
//!   answers the web's GET with the same, so the bars do not hang on this machine's disk).
//!
//! - `VESPER_DEV_VOICE`: a room name: once the scene is reached, join voice there, with a silent fake microphone and
//!   speakers that play nothing (no audio device is opened). Ready once connected and the first stats came.
//! - `VESPER_DEV_LINKS`: with VOICE, ready only once everyone else in the call has a connection grade.
//! - `VESPER_DEV_RTT`: with VOICE, the call's round trip in ms, in place of the measured one (`call-weak`).
//! - `VESPER_DEV_MIC_LOST`: with VOICE, the fake microphone is unplugged a second into the call and does not come back.
//! - `VESPER_DEV_DEAFEN`: with VOICE, deafened once in.
//! - `VESPER_DEV_PTT_HELD`: with VOICE, the push-to-talk key is held (push to talk is on in the scene's settings).
//! - `VESPER_DEV_PERSON`: `<display name>@bar` or `@side`: opens that person's card from the call bar or the sidebar
//!   once ready; `VESPER_DEV_VOLUME` sets their volume first.
//! - `VESPER_DEV_SHARE`: with VOICE, `<width>x<height>`: once in, shares moving colour bars of that size in place of
//!   the screen (`voice::share::Pattern`), through the real encode and send path, at 60 fps and 8 Mbps. Ready once
//!   the share is announced; the encoder runs when someone watches. `screen` in place of the size shares the real
//!   screen, `dialog` opens the share dialog and shares nothing, and `@sharp` or `@smooth` after either one takes that preset (`screen@smooth`), for the cost harness.
//! - `VESPER_DEV_RING`: a username: a DM call from them rings once ready (not from the server: for motion frames).
//!
//! - `VESPER_DEV_FRAMES`: once a second on stderr, `VESPER_DEV_FRAMES` with the draws, the share pictures that came,
//!   and how late a 10 ms timer on the UI thread ran at most (a stall: the UI thread was busy that long). While I
//!   share, `VESPER_DEV_SENT` too: the size, frame rate and bitrate sent (the encoder's figures, every 2 s).
//!
//! Prints `VESPER_DEV_READY` on stderr once the state is reached; the harness takes its picture after that. Then
//! `VESPER_DEV_OFFLINE` once the socket drops (the harness stops the server for the offline scenes), and
//! `VESPER_DEV_ARRIVED` once a ring comes (`motion-ring`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{Context, Window};
use gpui_component::input::RopeExt;

use super::Vesper;
use crate::model::{Phase, Screen};
use crate::uploads::{Item, UPLOAD_QUOTA, UpState};
use crate::voice::share::{self, OpenScreen, Pattern};
use crate::voice::{AudioDevices, AudioInput, AudioOutput, RATE};

#[derive(Debug, Default, PartialEq)]
enum Step {
    #[default]
    SignIn,
    Scene,
    /// The room is open; ready once its messages are in.
    Room,
    /// In voice; ready once connected and measured.
    Voice,
    Done,
}

#[derive(Debug, Default)]
pub struct Dev {
    login: Option<(String, String, String)>,
    scene: Option<String>,
    step: Step,
    /// Days back, by message id.
    shift: HashMap<i64, i64>,
    empty: bool,
    draft: Option<String>,
    pins: bool,
    emoji: Option<String>,
    find: Option<String>,
    viewer: Option<usize>,
    typing: bool,
    tray: Option<String>,
    send: Option<String>,
    then: Option<String>,
    /// The newest message id when the send went: ARRIVED is printed once a newer one is in.
    sent_after: Option<i64>,
    voice: Option<String>,
    /// What to share, and whether the share was started.
    share: Option<Share>,
    shared: bool,
    links: bool,
    rtt: Option<f32>,
    ptt_held: bool,
    deafen: bool,
    person: Option<(String, bool)>,
    volume: Option<f32>,
    ring: Option<String>,
    disk: Option<String>,
    offline_said: bool,
    /// A ring came after ready: ARRIVED was printed.
    rang: bool,
    /// `VESPER_DEV_FRAMES`, and whether its probe runs.
    frames: bool,
    probing: bool,
}

/// A silent microphone paced by the clock, and speakers that drop what they get. `lose` unplugs the microphone a
/// second in, for good.
pub struct FakeAudio {
    lose: bool,
    share: Option<(u32, u32)>,
    opened: AtomicBool,
}

struct Mic {
    start: Instant,
    made: u64,
    lose: bool,
}

impl AudioInput for Mic {
    fn read(&mut self, out: &mut Vec<f32>) {
        let due = (self.start.elapsed().as_secs_f64() * f64::from(RATE)) as u64;
        out.extend((self.made..due).map(|_| 0.));
        self.made = due;
    }
    fn alive(&self) -> bool {
        !self.lose || self.start.elapsed() < Duration::from_secs(1)
    }
}

struct Speakers;

impl AudioOutput for Speakers {
    fn write(&mut self, _: &[f32]) {}
}

impl AudioDevices for FakeAudio {
    fn input(&self, _: Option<&str>) -> Result<Box<dyn AudioInput>, String> {
        if self.lose && self.opened.swap(true, Ordering::Relaxed) {
            return Err("No microphone was found.".into());
        }
        Ok(Box::new(Mic {
            start: Instant::now(),
            made: 0,
            lose: self.lose,
        }))
    }
    fn output(&self, _: Option<&str>) -> Result<Box<dyn AudioOutput>, String> {
        Ok(Box::new(Speakers))
    }
    fn screen(&self, source: Option<crate::voice::capture::Source>) -> OpenScreen {
        match self.share {
            Some((w, h)) => {
                Box::new(move |fps| Ok(Box::new(Pattern::new(w, h, fps)) as Box<dyn share::Screen>))
            }
            None => Box::new(move |fps| crate::voice::capture::open(fps, source)),
        }
    }
}

/// `VESPER_DEV_SHARE`: `<width>x<height>` for the test pattern of that size, or `screen` (none) for the real screen,
/// then the preset (sharp or not), if one was named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Share {
    /// Open the share dialog instead.
    dialog: bool,
    pattern: Option<(u32, u32)>,
    sharp: Option<bool>,
}

impl Share {
    fn from_env() -> Option<Share> {
        Share::parse(&std::env::var("VESPER_DEV_SHARE").ok()?)
    }

    fn parse(v: &str) -> Option<Share> {
        let (what, preset) = v.split_once('@').map_or((v, None), |(a, b)| (a, Some(b)));
        let dialog = what == "dialog";
        let pattern = if dialog || what == "screen" {
            None
        } else {
            let (w, h) = what.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        };
        let sharp = preset.map(|p| p == "sharp");
        Some(Share {
            dialog,
            pattern,
            sharp,
        })
    }

    /// The frame rate, bitrate, preference and size to share with.
    fn how(self) -> (u8, u32, (bool, share::Size)) {
        match self.sharp {
            Some(sharp) => {
                let (fps, size) = share::preset(sharp);
                (fps, share::PRESET_KBPS, (sharp, size))
            }
            None => (60, 8_000, (true, share::Size::P1440)),
        }
    }
}

/// The fake devices when a scene joins voice, else none (the real ones).
pub fn audio() -> Option<Arc<dyn AudioDevices>> {
    std::env::var("VESPER_DEV_VOICE")
        .ok()
        .filter(|v| !v.is_empty())?;
    Some(Arc::new(FakeAudio {
        lose: std::env::var_os("VESPER_DEV_MIC_LOST").is_some(),
        share: Share::from_env().and_then(|s| s.pattern),
        opened: AtomicBool::new(false),
    }))
}

impl Dev {
    pub fn from_env() -> Dev {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let login = match (
            var("VESPER_DEV_SERVER"),
            var("VESPER_DEV_USER"),
            var("VESPER_DEV_PASSWORD"),
        ) {
            (Some(s), Some(u), Some(p)) => Some((s, u, p)),
            _ => None,
        };
        let any = login.is_some() || var("VESPER_DEV_SCENE").is_some();
        if let Some((h, m)) = var("VESPER_DEV_CLOCK").and_then(|c| {
            let (h, m) = c.split_once(':')?;
            Some((h.parse().ok()?, m.parse().ok()?))
        }) {
            let _ = crate::timeline::FIXED_CLOCK.set((h, m));
        }
        let shift = var("VESPER_DEV_SHIFT")
            .unwrap_or_default()
            .split(',')
            .filter_map(|p| {
                let (id, d) = p.split_once(':')?;
                Some((id.parse().ok()?, d.parse().ok()?))
            })
            .collect();
        Dev {
            login,
            scene: var("VESPER_DEV_SCENE"),
            step: if any { Step::SignIn } else { Step::Done },
            shift,
            empty: var("VESPER_DEV_EMPTY").is_some(),
            draft: var("VESPER_DEV_DRAFT"),
            pins: var("VESPER_DEV_PINS").is_some(),
            emoji: var("VESPER_DEV_EMOJI"),
            find: var("VESPER_DEV_FIND"),
            viewer: var("VESPER_DEV_VIEWER").and_then(|v| v.parse().ok()),
            typing: var("VESPER_DEV_TYPING").is_some(),
            send: var("VESPER_DEV_SEND"),
            then: var("VESPER_DEV_THEN"),
            sent_after: None,
            tray: var("VESPER_DEV_TRAY"),
            disk: var("VESPER_DEV_DISK"),
            voice: var("VESPER_DEV_VOICE"),
            share: Share::from_env(),
            shared: false,
            links: var("VESPER_DEV_LINKS").is_some(),
            rtt: var("VESPER_DEV_RTT").and_then(|v| v.parse().ok()),
            ptt_held: var("VESPER_DEV_PTT_HELD").is_some(),
            deafen: var("VESPER_DEV_DEAFEN").is_some(),
            person: var("VESPER_DEV_PERSON").and_then(|v| {
                let (name, at) = v.rsplit_once('@')?;
                Some((name.to_string(), at == "bar"))
            }),
            volume: var("VESPER_DEV_VOLUME").and_then(|v| v.parse().ok()),
            ring: var("VESPER_DEV_RING"),
            offline_said: false,
            rang: false,
            frames: var("VESPER_DEV_FRAMES").is_some(),
            probing: false,
        }
    }

    /// Moves the shifted messages back, once each: a message still within the last 20 hours has not been moved.
    fn shift(&self, model: &mut crate::model::Model) {
        const DAY: i64 = 86_400_000;
        let recent = chrono::Utc::now().timestamp_millis() - 20 * 3_600_000;
        for log in model.chat.rooms.values_mut() {
            for m in &mut log.messages {
                if let Some(d) = self.shift.get(&m.id).filter(|_| m.created_at > recent) {
                    m.created_at -= d * DAY;
                }
            }
        }
    }
}

impl Vesper {
    /// `VESPER_DEV_THEN`: one step a motion scene films.
    fn dev_then(&mut self, then: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(rest) = then.strip_prefix("scheme:") {
            let (id, at) = rest.split_once('@').unwrap_or((rest, ""));
            let at = at
                .split_once(',')
                .and_then(|(x, y)| Some((x.parse::<f32>().ok()?, y.parse::<f32>().ok()?)));
            self.page.reveal_from = at.map(|(x, y)| gpui::point(gpui::px(x), gpui::px(y)));
            let id = id.to_string();
            self.change_settings(|s| s.scheme = id, cx);
            self.sync_look(window, cx);
        } else if let Some(section) = then.strip_prefix("page:") {
            let at = super::settings::Section::from_id(section).map(super::settings::At::Settings);
            self.open_page(at.unwrap_or_default(), window, cx);
        }
        cx.notify();
        eprintln!("VESPER_DEV_ARRIVED");
    }
}

fn ready(what: &str) {
    eprintln!("VESPER_DEV_READY {what}");
}

impl Vesper {
    /// `VESPER_DEV_FRAMES`: a 10 ms timer on the UI thread, and once a second how late it ran at most.
    fn dev_probe(&mut self, cx: &mut Context<Self>) {
        self.dev.probing = true;
        cx.spawn(async move |this, cx| {
            let tick = Duration::from_millis(10);
            let (mut since, mut worst, mut sum, mut n) =
                (Instant::now(), Duration::ZERO, Duration::ZERO, 0u32);
            let mut last = (0, 0);
            loop {
                let t = Instant::now();
                cx.background_executor().timer(tick).await;
                // Back on the UI thread: anything past the tick was the thread being busy.
                let Ok((counts, sent)) = this.update(cx, |v, _| {
                    let c = &v.model.call;
                    ((v.draws, c.pictures), c.mine.and_then(|m| m.figures))
                }) else {
                    return;
                };
                let late = t.elapsed().saturating_sub(tick);
                (worst, sum, n) = (worst.max(late), sum + late, n + 1);
                if since.elapsed() >= Duration::from_secs(1) {
                    eprintln!(
                        "VESPER_DEV_FRAMES draws {} pictures {} stall max {} ms mean {:.1} ms",
                        counts.0 - last.0,
                        counts.1.saturating_sub(last.1),
                        worst.as_millis(),
                        sum.as_secs_f64() * 1000. / f64::from(n.max(1)),
                    );
                    if let Some((w, h, fps, kbps)) = sent {
                        eprintln!("VESPER_DEV_SENT {w}x{h} {fps:.1} fps {kbps:.0} kbps");
                    }
                    (since, worst, sum, n, last) =
                        (Instant::now(), Duration::ZERO, Duration::ZERO, 0, counts);
                }
            }
        })
        .detach();
    }

    /// One step towards the asked-for state, after each event from the network.
    pub(super) fn dev_step(&mut self, latest: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.dev.frames && !self.dev.probing {
            self.dev_probe(cx);
        }
        if !self.dev.shift.is_empty() {
            self.dev.shift(&mut self.model);
        }
        let last = self
            .model
            .log()
            .and_then(|l| l.messages.last())
            .map(|m| m.id);
        if self
            .dev
            .sent_after
            .is_some_and(|a| last.is_some_and(|l| l > a))
        {
            self.dev.sent_after = None;
            eprintln!("VESPER_DEV_ARRIVED");
        }
        if self.dev.step == Step::Done && !self.model.rings.is_empty() && !self.dev.rang {
            self.dev.rang = true;
            eprintln!("VESPER_DEV_ARRIVED");
        }
        if self.dev.step == Step::Done && !self.model.online && !self.dev.offline_said {
            self.dev.offline_said = true;
            eprintln!("VESPER_DEV_OFFLINE");
        }
        if let Some(rtt) = self.dev.rtt
            && let Some(q) = &mut self.model.call.quality
        {
            q.rtt_ms = Some(rtt);
        }
        match self.dev.step {
            Step::SignIn if self.model.screen == Screen::SignIn => {
                let Some((server, user, pass)) = self.dev.login.clone() else {
                    self.dev.step = Step::Done;
                    return ready("sign-in");
                };
                self.server
                    .update(cx, |i, cx| i.set_value(server, window, cx));
                self.username
                    .update(cx, |i, cx| i.set_value(user, window, cx));
                self.password
                    .update(cx, |i, cx| i.set_value(pass, window, cx));
                self.submit_sign_in(window, cx);
                self.dev.step = Step::Scene;
            }
            // The server takes 5 sign ins per name, then one a minute, fewer than a harness run makes: wait, try again.
            Step::Scene if self.model.screen == Screen::SignIn && !self.model.busy => {
                self.dev.step = Step::Done;
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(13))
                        .await;
                    let _ = this.update_in(cx, |v, window, cx| {
                        v.dev.step = Step::SignIn;
                        v.dev_step(false, window, cx);
                    });
                })
                .detach();
            }
            Step::Scene
                if self.model.screen == Screen::Main && !self.model.state.rooms.is_empty() =>
            {
                match self.dev.scene.as_deref().unwrap_or("") {
                    s if s == "settings"
                        || s.starts_with("settings:")
                        || s.starts_with("admin:") =>
                    {
                        use super::settings::{At, Section};
                        let s = s.to_string();
                        let s = s.as_str();
                        let (page, section) = s.split_once(':').unwrap_or((s, "voice"));
                        let at = if page == "admin" {
                            super::admin::Section::from_id(section).map(At::Admin)
                        } else {
                            Section::from_id(section).map(At::Settings)
                        };
                        self.model.not_remembered = false;
                        self.open_page(at.unwrap_or_default(), window, cx);
                        // Nothing focused, as the web scenes' rest(); the lists the page asked for come before READY.
                        self.key_focus.focus(window);
                        self.dev.step = Step::Done;
                        let s = s.to_string();
                        let disk = self.dev.disk.clone();
                        cx.spawn_in(window, async move |this, cx| {
                            cx.background_executor()
                                .timer(Duration::from_millis(1500))
                                .await;
                            if let Some(d) = disk.and_then(|d| serde_json::from_str(&d).ok()) {
                                let ev = crate::net::Event::Http {
                                    tag: "admin:disk".into(),
                                    result: Ok(crate::net::Json(d)),
                                };
                                let _ = this.update_in(cx, |v, window, cx| v.apply(ev, window, cx));
                            }
                            ready(&s);
                        })
                        .detach();
                        if let Some(then) = self.dev.then.take() {
                            cx.spawn_in(window, async move |this, cx| {
                                cx.background_executor()
                                    .timer(Duration::from_millis(4000))
                                    .await;
                                let _ = this
                                    .update_in(cx, |v, window, cx| v.dev_then(&then, window, cx));
                            })
                            .detach();
                        }
                    }
                    s if s.starts_with("room:") => {
                        let name = &s["room:".len()..];
                        let Some(id) = self
                            .model
                            .state
                            .rooms
                            .iter()
                            .find(|r| r.name == name)
                            .map(|r| r.id)
                        else {
                            return;
                        };
                        self.open_room(id, window, cx);
                        self.dev.step = Step::Room;
                    }
                    _ => {
                        self.model.not_remembered = false;
                        self.dev.step = Step::Done;
                        self.dev_finish("main", window, cx);
                    }
                }
            }
            Step::Room
                if (self.model.log().is_some_and(|l| !l.messages.is_empty())
                    || (self.dev.empty && latest))
                    && (!self.dev.typing
                        || self.model.active.is_some_and(|r| {
                            !self.model.typers(r, std::time::Instant::now()).is_empty()
                        })) =>
            {
                // The throwaway home has no keyring on purpose: its note is not part of any web scene.
                self.model.not_remembered = false;
                if let Some(text) = self.dev.draft.take() {
                    // The caret at the end, as after typing: the @ list reads the text before it.
                    self.set_composer(&text, window, cx);
                    self.composer.update(cx, |i, cx| i.focus(window, cx));
                    self.composer_changed(window, cx);
                } else {
                    // Nothing focused, as the web scenes' rest(): no caret or focus border in the picture.
                    self.key_focus.focus(window);
                }
                if self.dev.pins {
                    let cmds = self.model.toggle_pins();
                    self.run(cmds);
                }
                match self.dev.emoji.take().as_deref() {
                    Some("compose") => self.open_picker(None, window, cx),
                    Some("react") => {
                        let newest = self
                            .model
                            .log()
                            .and_then(|l| l.messages.last())
                            .map(|m| m.id);
                        if let Some(id) = newest {
                            self.open_picker(Some(id), window, cx);
                        }
                    }
                    _ => {}
                }
                if let Some(id) = self
                    .dev
                    .viewer
                    .take()
                    .and_then(|n| self.room_pictures().get(n).map(|a| a.id.clone()))
                {
                    self.open_viewer(&id, cx);
                }
                if let Some((layer, text)) = self
                    .dev
                    .find
                    .take()
                    .as_deref()
                    .and_then(|f| f.split_once(':'))
                {
                    use super::find::Layer;
                    let l = match layer {
                        "search" => Layer::Search,
                        "shortcuts" => Layer::Shortcuts,
                        _ => Layer::Switcher,
                    };
                    self.open_layer(l, window, cx);
                    let text = text.to_string();
                    self.find_field.update(cx, |i, cx| {
                        let end = text.len();
                        i.set_value(text, window, cx);
                        let pos = i.text().offset_to_position(end);
                        i.set_cursor_position(pos, window, cx);
                    });
                    self.find_changed(window, cx);
                }
                if let (Some(rows), Some(room)) = (self.dev.tray.take(), self.model.active) {
                    self.model
                        .tray
                        .items
                        .extend(rows.split(';').zip(1000..).filter_map(|(r, key)| {
                            let mut f = r.split('|');
                            let (name, size) = (f.next()?, f.next()?.parse().ok()?);
                            let state = f.nth(1)?;
                            let (state, progress, error) = match state.split_once(':') {
                                Some(("uploading", p)) => (UpState::Uploading, p.parse().ok()?, ""),
                                Some(("failed", _)) => (UpState::Failed, 0., UPLOAD_QUOTA),
                                _ => (UpState::Queued, 0., ""),
                            };
                            Some(Item {
                                key,
                                room,
                                path: PathBuf::from(name),
                                name: name.into(),
                                size,
                                state,
                                progress,
                                error: error.into(),
                                retry: state == UpState::Failed,
                                attachment: None,
                            })
                        }));
                }
                if let Some(text) = self.dev.send.take() {
                    cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(2500))
                            .await;
                        let _ = this.update_in(cx, |v, window, cx| {
                            v.composer.update(cx, |i, cx| i.set_value(text, window, cx));
                            v.dev.sent_after = Some(
                                v.model
                                    .log()
                                    .and_then(|l| l.messages.last())
                                    .map_or(0, |m| m.id),
                            );
                            v.send(&super::SendMessage, window, cx);
                        });
                    })
                    .detach();
                }
                self.dev.step = Step::Done;
                self.dev_finish("room", window, cx);
            }
            Step::Voice
                if !self.dev.shared
                    && self.model.call.phase == Phase::Joined
                    && self.model.call.connected
                    && let Some(s) = self.dev.share =>
            {
                self.dev.shared = true;
                if s.dialog {
                    self.open_share(cx);
                    return;
                }
                let (fps, kbps, how) = s.how();
                self.act(|m| m.share(fps, kbps, how, None), cx);
            }
            Step::Voice
                if self.model.call.phase == Phase::Joined
                    && self.model.call.connected
                    && self.model.call.quality.is_some()
                    && (self.dev.share.is_none_or(|s| s.dialog)
                        || self.model.call.mine.is_some_and(|m| m.open))
                    && (!self.dev.links || {
                        let c = &self.model.call;
                        let me = self.model.state.my_id();
                        self.model
                            .state
                            .voice
                            .iter()
                            .filter(|p| Some(p.room_id) == c.room && p.user_id != me)
                            .all(|p| c.links.get(&p.user_id).is_some_and(|l| l.grade.is_some()))
                    })
                    && (self.model.call.devices.is_empty()
                        == std::env::var_os("VESPER_DEV_MIC_LOST").is_none()) =>
            {
                self.dev.step = Step::Done;
                if self.dev.ptt_held {
                    self.act(|m| m.set_ptt(true), cx);
                }
                if self.dev.deafen {
                    self.act(crate::model::Model::toggle_deafen, cx);
                }
                self.dev_person(window, cx);
                ready("voice");
            }
            _ => {}
        }
    }
}

impl Vesper {
    /// The scene is reached: join voice when asked (ready comes later), else open what was asked and say ready.
    fn dev_finish(&mut self, what: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(name) = self.dev.voice.clone() {
            let Some(id) = self
                .model
                .state
                .rooms
                .iter()
                .find(|r| r.name == name)
                .map(|r| r.id)
            else {
                return ready(what);
            };
            self.act(|m| m.join_voice(id), cx);
            self.dev.step = Step::Voice;
            return;
        }
        if let Some(user) = self.dev.ring.take() {
            let me = self.model.state.my_id().to_string();
            let caller = self
                .model
                .state
                .users
                .values()
                .find(|u| u.username == user)
                .map(|u| u.user_id.clone());
            let dm = caller.as_ref().and_then(|c| {
                self.model
                    .state
                    .dms
                    .iter()
                    .find(|d| d.members.contains(c) && d.members.contains(&me))
                    .map(|d| d.id)
            });
            if let (Some(c), Some(room)) = (caller, dm) {
                self.model.rings.push((room, c));
            }
        }
        self.dev_person(window, cx);
        ready(what);
    }

    /// Opens the asked-for person card, at its volume.
    fn dev_person(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some((name, bar)) = self.dev.person.take() else {
            return;
        };
        let s = &self.model.state;
        let me = s.me.as_ref().map(|m| m.user.clone());
        let Some(id) = s
            .users
            .values()
            .chain(me.as_ref())
            .find(|u| u.display_name == name)
            .map(|u| u.user_id.clone())
        else {
            return;
        };
        if let Some(v) = self.dev.volume {
            self.act(|m| m.set_volume(&id, v), cx);
        }
        let anchor = if bar {
            format!("bar-{id}")
        } else {
            let room = self
                .model
                .state
                .voice
                .iter()
                .find(|p| p.user_id == id)
                .map_or(0, |p| p.room_id);
            format!("person-{room}-{id}")
        };
        self.open_person(id, anchor, bar, cx);
    }
}
