//! A real `vesper-server` (with its SFU) on a free loopback port, and desktop clients driven through `Model` and the
//! network thread, the same path the GPUI views take. Plain http, so the session cookie has no `Secure` flag; the
//! server turns `Secure` and the `__Host-` name on only for an https origin (`docs/env.md`).
#![allow(dead_code)] // each test binary uses a different part

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;
use tempfile::TempDir;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use vesper_desktop::model::{Model, Screen};
use vesper_desktop::net::{self, Cmd, Event};
use vesper_desktop::settings::Denoise;
use vesper_desktop::store::MemStore;
use vesper_desktop::voice::share::{self, OpenScreen, Pattern};
use vesper_desktop::voice::{AudioDevices, AudioInput, AudioOutput, RATE, sound};
use vesper_protocol::Me;
use vesper_server::config::Config;
use vesper_server::{AppState, cli};

pub const PASSWORD: &str = "test-password-1";

pub struct Server {
    pub state: AppState,
    /// A slow link in front of the SFU, for `start_relayed`.
    pub relay: Option<vesper_sfu::testing::link::Relay>,
    /// `http://127.0.0.1:<port>`, the server's `VESPER_ORIGIN`.
    pub origin: String,
    _data: TempDir,
}

impl Server {
    pub async fn start() -> Server {
        Server::start_with(false).await
    }

    /// Like `start`, with every client's media going through a `Relay` the test can slow down.
    pub async fn start_relayed() -> Server {
        Server::start_with(true).await
    }

    async fn start_with(relayed: bool) -> Server {
        let data = TempDir::new().unwrap();
        // The origin must name the port before the server binds it.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let origin = format!("http://127.0.0.1:{port}");
        let cfg = Config {
            http_bind: format!("127.0.0.1:{port}").parse().unwrap(),
            udp_bind: "127.0.0.1:0".parse().unwrap(),
            public_host: None,
            udp_port_public: 0,
            udp_recv_buffer: 0,
            max_room_size: 12,
            ring_timeout: Duration::from_secs(30),
            ping_interval: Duration::from_secs(30),
            max_sockets: 16,
            web_dir: "does-not-exist".into(),
            data_dir: data.path().to_path_buf(),
            origin: origin.clone(),
            secure_cookies: false, // what config.rs sets for an http origin
            upload_quota_bytes: 1 << 30,
            upload_max_bytes: 100 << 20,
            push_subject: None,
            build: "test-build".into(),
            backup_keep: 5,
            backup_every_hours: 0,
            backup_uploads: false,
            emoji_adders: vesper_protocol::EmojiAdders::Members,
            header_timeout: vesper_server::config::HEADER_TIMEOUT,
            body_idle: vesper_server::config::BODY_IDLE,
            body_total: vesper_server::config::BODY_TOTAL,
            metrics_bind: None,
            sounds_add: vesper_protocol::Role::Member,
            dev_autologin: None,
            tv_token_sha256: None,
            game_token_sha256: None,
            share_h264: false,
            youtube_key: None,
            youtube_stub: None,
        };
        let sfu = vesper_sfu::Sfu::spawn(vesper_sfu::SfuConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        })
        .unwrap();
        let store = vesper_store::Store::open(&cfg.data_dir.join("vesper.db"))
            .await
            .unwrap();
        let hub = vesper_server::hub::Hub::default();
        let push = vesper_server::push::Push::new(store.clone(), hub.clone(), None, false)
            .await
            .unwrap();
        let state = AppState {
            youtube: None,
            push,
            store,
            voice: vesper_server::voice::Voice::new(sfu.clone(), hub.clone(), 12, cfg.ring_timeout),
            passkeys: Arc::new(vesper_server::api_passkeys::Passkeys::new(&cfg.origin)),
            cfg: Arc::new(cfg),
            limits: vesper_server::limits::Limiter::default(),
            hub,
        };
        let handle = sfu.clone();
        vesper_server::serve(state.clone(), sfu).await.unwrap();
        // After `serve`, which advertises the SFU's own address.
        let relay = relayed.then(|| {
            let relay = vesper_sfu::testing::link::Relay::spawn(handle.local_addr()).unwrap();
            handle.set_advertised(vec![relay.addr]);
            relay
        });
        Server {
            state,
            relay,
            origin,
            _data: data,
        }
    }

    /// Signs up `username` with `PASSWORD` over HTTP; the first account is the owner.
    pub async fn signup(&self, username: &str, owner: bool) -> Me {
        let args = [if owner { "create-owner" } else { "invite" }.to_string()];
        let link = cli::run(&args, &self.state.cfg).await.unwrap().unwrap();
        let code = link.split_once('#').unwrap().1;
        let body = json!({ "invite": code, "username": username, "password": PASSWORD, "display_name": username });
        let res = self
            .http()
            .post(format!("{}/api/signup", self.origin))
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 201);
        res.json().await.unwrap()
    }

    /// A plain HTTP client that sends our Origin, for what the desktop client cannot do.
    pub fn http(&self) -> reqwest::Client {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut h = reqwest::header::HeaderMap::new();
        h.insert(reqwest::header::ORIGIN, self.origin.parse().unwrap());
        reqwest::Client::builder()
            .default_headers(h)
            .build()
            .unwrap()
    }

    pub async fn room_id(&self, name: &str) -> i64 {
        let rooms = self.state.store.rooms().await.unwrap();
        rooms.iter().find(|r| r.name == name).unwrap().id
    }

    /// Posts straight into the store: no push to sockets, no rate limit.
    pub async fn seed(&self, room_id: i64, author_id: &str, n: usize) {
        for i in 0..n {
            let m = vesper_store::NewMessage {
                room_id,
                author_id,
                body: &format!("seed {i}"),
                reply_to: None,
                mentions: &[],
                attachments: &[],
                now: vesper_store::now_ms(),
            };
            self.state.store.post_message(m).await.unwrap();
        }
    }
}

/// Audio for a call without devices: the microphone plays a sine (or silence) in real time, the speakers record.
#[derive(Clone, Default)]
pub struct FakeAudio {
    /// The microphone's tone in Hz; `None` is silence.
    pub tone: Arc<Mutex<Option<f32>>>,
    /// Everything played, 48 kHz mono.
    pub played: Arc<Mutex<Vec<f32>>>,
    /// Share noise this wide (16:9, a new picture each frame, which takes every bit it is given) in place of the bars.
    /// 0: the bars.
    pub noise: Arc<AtomicU32>,
    /// What was played while a watched share had sound: left and right in turn.
    pub stereo: Arc<Mutex<Vec<f32>>>,
    /// Share a plain picture, dark or (while this is set) white, in place of the bars. The share's sound is a tone on the
    /// left while it is white and silence while it is dark; without this the tone goes on all the time.
    pub flash: Option<Arc<AtomicBool>>,
}

/// The screen of [`FakeAudio::flash`].
struct Flash {
    paced: Pattern,
    on: Arc<AtomicBool>,
}

impl share::Screen for Flash {
    fn next(&mut self) -> Result<Option<share::Shot>, String> {
        let shot = self.paced.next()?;
        let level = if self.on.load(Ordering::Relaxed) {
            235
        } else {
            20
        };
        Ok(shot.map(|mut s| {
            s.data.fill(level);
            s
        }))
    }
}

/// The share's sound: [`SHARE_TONE`] on the left, in real time.
struct ShareTone {
    on: Option<Arc<AtomicBool>>,
    start: Instant,
    made: u64,
}
pub const SHARE_TONE: f32 = 880.;

impl sound::ShareSound for ShareTone {
    fn read(&mut self, out: &mut Vec<f32>) {
        let due = (self.start.elapsed().as_secs_f64() * f64::from(RATE)) as u64;
        let on = self.on.as_ref().is_none_or(|f| f.load(Ordering::Relaxed));
        for i in self.made..due {
            let phase = (i as f32 * SHARE_TONE / RATE as f32).fract();
            let v = if on {
                0.4 * (phase * std::f32::consts::TAU).sin()
            } else {
                0.
            };
            out.extend([v, 0.]);
        }
        self.made = due;
    }
}

/// A screen of noise: libvpx spends its whole bitrate on it, so what is sent is what the encoder was set to. The
/// moving bars pace it at the frame rate.
struct Noise {
    paced: Pattern,
    seed: u64,
}

impl share::Screen for Noise {
    fn next(&mut self) -> Result<Option<share::Shot>, String> {
        let Some(mut shot) = self.paced.next()? else {
            return Ok(None);
        };
        for px in shot.data.as_chunks_mut::<8>().0 {
            // xorshift64
            self.seed ^= self.seed << 13;
            self.seed ^= self.seed >> 7;
            self.seed ^= self.seed << 17;
            // Faint: libvpx can keep full-range noise to no bitrate a test would use.
            *px = self.seed.to_le_bytes().map(|b| 112 + b % 32);
        }
        Ok(Some(shot))
    }
}

impl FakeAudio {
    pub fn set_tone(&self, hz: Option<f32>) {
        *self.tone.lock().unwrap() = hz;
    }

    /// The last `ms` milliseconds played.
    pub fn last(&self, ms: usize) -> Vec<f32> {
        let p = self.played.lock().unwrap();
        let n = (RATE as usize * ms / 1000).min(p.len());
        p[p.len() - n..].to_vec()
    }
}

struct Mic {
    tone: Arc<Mutex<Option<f32>>>,
    start: Instant,
    made: u64,
    phase: f32,
}

impl AudioInput for Mic {
    fn read(&mut self, out: &mut Vec<f32>) {
        let due = (self.start.elapsed().as_secs_f64() * f64::from(RATE)) as u64;
        let tone = *self.tone.lock().unwrap();
        for _ in self.made..due {
            out.push(tone.map_or(0.0, |hz| {
                self.phase = (self.phase + hz / RATE as f32).fract();
                0.5 * (self.phase * std::f32::consts::TAU).sin()
            }));
        }
        self.made = due;
    }
}

struct Speakers(Arc<Mutex<Vec<f32>>>, Arc<Mutex<Vec<f32>>>);

impl AudioOutput for Speakers {
    fn write(&mut self, samples: &[f32]) {
        self.0.lock().unwrap().extend_from_slice(samples);
    }

    fn write_stereo(&mut self, samples: &[f32]) {
        self.1.lock().unwrap().extend_from_slice(samples);
        self.write(&vesper_desktop::voice::mix::to_mono(samples));
    }
}

impl AudioDevices for FakeAudio {
    fn input(&self, _: Option<&str>) -> Result<Box<dyn AudioInput>, String> {
        Ok(Box::new(Mic {
            tone: self.tone.clone(),
            start: Instant::now(),
            made: 0,
            phase: 0.0,
        }))
    }

    fn output(&self, _: Option<&str>) -> Result<Box<dyn AudioOutput>, String> {
        Ok(Box::new(Speakers(self.played.clone(), self.stereo.clone())))
    }

    /// A shared screen is the moving colour bars, 320x180, or `noise`.
    fn screen(&self, _: Option<vesper_desktop::voice::capture::Source>) -> OpenScreen {
        if let Some(on) = self.flash.clone() {
            return Box::new(move |fps| {
                let paced = Pattern::new(320, 180, fps);
                Ok(Box::new(Flash { paced, on }) as Box<dyn share::Screen>)
            });
        }
        let width = self.noise.load(Ordering::Relaxed);
        if width > 0 {
            return Box::new(move |fps| {
                Ok(Box::new(Noise {
                    paced: Pattern::new(width, width * 9 / 16, fps),
                    seed: 0x9e37_79b9_7f4a_7c15,
                }) as Box<dyn share::Screen>)
            });
        }
        Box::new(|fps| Ok(Box::new(Pattern::new(320, 180, fps)) as Box<dyn share::Screen>))
    }

    fn share_sound(&self) -> Box<dyn sound::ShareSound> {
        Box::new(ShareTone {
            on: self.flash.clone(),
            start: Instant::now(),
            made: 0,
        })
    }
}

/// A desktop client without a window.
pub struct Client {
    pub tx: UnboundedSender<Cmd>,
    rx: UnboundedReceiver<Event>,
    pub model: Model,
    pub store: Arc<MemStore>,
    pub audio: FakeAudio,
}

impl Client {
    /// Starts the network thread and asks it for the stored session, as the app does at start.
    pub async fn start(store: Arc<MemStore>) -> Client {
        Client::start_on(store, FakeAudio::default()).await
    }

    /// Like `start`, with this audio.
    pub async fn start_on(store: Arc<MemStore>, audio: FakeAudio) -> Client {
        let (tx, rx) = net::start(store.clone(), Arc::new(audio.clone()));
        let mut c = Client {
            tx,
            rx,
            model: Model::default(),
            store,
            audio,
        };
        // The tones must reach the other side as they are, and the test server has no `/dsp/` model.
        c.model.settings.denoise = Denoise::Off;
        c.run(vec![Cmd::Restore]);
        c.until("start", |m| m.screen != Screen::Starting).await;
        c
    }

    pub fn run(&self, cmds: Vec<Cmd>) {
        for c in cmds {
            self.tx.send(c).unwrap();
        }
    }

    /// Like `start`, keeping pictures under `media` between runs as the app does (`media.rs`). Returns, waiting
    /// for the hello when signed in, the events that came on the way (when, and `Debug` of each).
    pub async fn start_with_media(
        store: Arc<MemStore>,
        media: std::path::PathBuf,
    ) -> (Client, Vec<(Instant, String)>) {
        let audio = FakeAudio::default();
        let (tx, rx) = net::start_with_media(store.clone(), Arc::new(audio.clone()), Some(media));
        let mut c = Client {
            tx,
            rx,
            model: Model::default(),
            store,
            audio,
        };
        c.model.settings.denoise = Denoise::Off;
        c.run(vec![Cmd::Restore]);
        let mut seen = vec![];
        let deadline = Instant::now() + Duration::from_secs(20);
        while c.model.screen == Screen::Starting
            || (c.model.screen == Screen::Main && !c.model.online)
        {
            assert!(Instant::now() < deadline, "timed out starting");
            if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(50), c.rx.recv()).await
            {
                seen.push((Instant::now(), format!("{ev:?}")));
                let cmds = c.model.apply(ev);
                c.run(cmds);
            }
        }
        (c, seen)
    }

    /// Waits for an event `pick` takes, applying every event to the model, and returns it with when it came.
    pub async fn event<T>(
        &mut self,
        what: &str,
        mut pick: impl FnMut(&Event) -> Option<T>,
    ) -> (Instant, T) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            if let Ok(Some(ev)) =
                tokio::time::timeout(Duration::from_millis(50), self.rx.recv()).await
            {
                let got = pick(&ev);
                let cmds = self.model.apply(ev);
                self.run(cmds);
                if let Some(v) = got {
                    return (Instant::now(), v);
                }
            }
        }
    }

    /// Feeds events into the model until `done` holds, as the GPUI event pump does.
    pub async fn until(&mut self, what: &str, done: impl Fn(&Model) -> bool) {
        let wait = async {
            while !done(&self.model) {
                // A short wait, so a condition that no event signals (the store) is checked again.
                let Ok(ev) = tokio::time::timeout(Duration::from_millis(50), self.rx.recv()).await
                else {
                    continue;
                };
                let cmds = self.model.apply(ev.expect("the network thread stopped"));
                self.run(cmds);
            }
        };
        if tokio::time::timeout(Duration::from_secs(20), wait)
            .await
            .is_err()
        {
            panic!("timed out waiting for {what}: {:?}", self.model);
        }
    }

    /// Applies the next event, waiting for it until `until`; false if none came by then.
    pub async fn next_event(&mut self, until: Instant) -> bool {
        let until = tokio::time::Instant::from_std(until);
        let Ok(Some(ev)) = tokio::time::timeout_at(until, self.rx.recv()).await else {
            return false;
        };
        let cmds = self.model.apply(ev);
        self.run(cmds);
        true
    }

    /// Applies the events that came, without waiting.
    pub fn pump(&mut self) {
        self.pump_with(|_| vec![]);
    }

    /// Like `pump`, and `also` sees each event first; what it returns is sent too. For a test's own media.
    pub fn pump_with(&mut self, mut also: impl FnMut(&Event) -> Vec<Cmd>) {
        while let Ok(ev) = self.rx.try_recv() {
            let extra = also(&ev);
            let cmds = self.model.apply(ev);
            self.run(cmds);
            self.run(extra);
        }
    }

    /// Signs in and waits for `hello`.
    pub async fn sign_in(&mut self, server: &str, username: &str) {
        let cmds = self.model.sign_in(server, username, PASSWORD);
        self.run(cmds);
        self.until("signed in and online", |m| m.online).await;
    }

    pub fn id(&self) -> String {
        self.model.state.my_id().to_string()
    }

    pub fn room(&self, name: &str) -> i64 {
        self.model
            .state
            .rooms
            .iter()
            .find(|r| r.name == name)
            .unwrap()
            .id
    }

    pub fn has(&self, room: i64, body: &str) -> bool {
        self.model
            .chat
            .rooms
            .get(&room)
            .is_some_and(|l| l.messages.iter().any(|m| m.body == body))
    }

    pub fn unread(&self, room: i64) -> u32 {
        self.model.state.unread.get(&room).map_or(0, |u| u.unread)
    }
}

/// Two signed-in clients: `ann` (owner) and `bob`.
pub async fn two() -> (Server, Client, Client) {
    two_on(Server::start().await).await
}

/// `two` on a server made by the caller (`Server::start_relayed`).
pub async fn two_on(s: Server) -> (Server, Client, Client) {
    s.signup("ann", true).await;
    s.signup("bob", false).await;
    let mut a = Client::start(Arc::default()).await;
    a.sign_in(&s.origin, "ann").await;
    let mut b = Client::start(Arc::default()).await;
    b.sign_in(&s.origin, "bob").await;
    (s, a, b)
}

/// Feeds every client's events into its model until `done` holds. A call needs this: the SFU's offers are answered
/// through each client's model.
pub async fn until_all(cs: &mut [&mut Client], what: &str, done: impl Fn(&[&mut Client]) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        for c in cs.iter_mut() {
            c.pump();
        }
        if done(cs) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
