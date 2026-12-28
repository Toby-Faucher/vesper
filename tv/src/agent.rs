//! The side with the token: it waits for the server, has the stage open what won the vote, and sends the picture and sound
//! to the call. It runs no page, and it takes orders from the server only.

use std::io::{BufReader, Read, Write};
use std::net::SocketAddr;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use futures_util::{FutureExt, SinkExt, StreamExt};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
use vesper_protocol::{FromTv, ToTv, TvTab};

use crate::encode::Encoder;
use crate::guard::{Guard, within};
use crate::input::Queue;
use crate::rtc::{Link, Out, ticks};
use crate::screen::Screen;
use crate::tabs::{TABS, capped};
use crate::{FPS, shared_dir, videos_dir};

type Error = Box<dyn std::error::Error + Send + Sync>;

/// Video files a browser plays.
const VIDEO: [&str; 6] = ["mp4", "m4v", "webm", "mkv", "mov", "ogv"];
/// Input that is read together before X gets it.
const TOGETHER: usize = 64;
/// The least between two lists of the browser's tabs.
const TELL: Duration = Duration::from_millis(300);
/// The most the stage takes to read an order, the server to take a message, and a page to come up. This thread is what ends the
/// browser's side, and what broke out of the browser can stop the stage: so it never waits for either without an end.
const TAKES: Duration = Duration::from_secs(5);
const UP: Duration = Duration::from_secs(20);
/// Encoded again this many times after the last change, so a still page gets sharp.
const SHARPEN: u32 = 15;

struct Config {
    url: String,
    token: String,
    kbps: u32,
    media: Option<SocketAddr>,
}

impl Config {
    /// `VESPER_TV_SERVER` (`wss://host/ws/tv`), `VESPER_TV_TOKEN_FILE`, `VESPER_TV_KBPS` and `VESPER_TV_MEDIA`.
    fn from_env() -> Result<Config, String> {
        let url = std::env::var("VESPER_TV_SERVER").map_err(|_| "VESPER_TV_SERVER is not set")?;
        let file =
            std::env::var("VESPER_TV_TOKEN_FILE").map_err(|_| "VESPER_TV_TOKEN_FILE is not set")?;
        // The error names the file, never what is in it.
        let token = std::fs::read_to_string(&file)
            .map_err(|e| format!("{file}: {e}"))?
            .trim()
            .to_string();
        let kbps = match std::env::var("VESPER_TV_KBPS") {
            Ok(v) => v.parse().map_err(|_| "VESPER_TV_KBPS is not a number")?,
            Err(_) => 5000,
        };
        let media = match std::env::var("VESPER_TV_MEDIA") {
            Ok(v) => Some(v.parse().map_err(|_| "VESPER_TV_MEDIA is not ip:port")?),
            Err(_) => None,
        };
        Ok(Config {
            url,
            token,
            kbps,
            media,
        })
    }
}

/// The answer with the server's media address replaced by `to`. The server tells everyone its public address; this machine
/// is next to it and is allowed no other way (`tv/nix/module.nix`).
fn nearer(sdp: &str, to: SocketAddr) -> String {
    let line = |l: &str| {
        let mut f: Vec<&str> = l.split(' ').collect();
        let (ip, port) = (to.ip().to_string(), to.port().to_string());
        if l.starts_with("a=candidate:") && f.len() > 5 {
            (f[4], f[5]) = (&ip, &port);
        }
        f.join(" ")
    };
    sdp.split("\r\n").map(line).collect::<Vec<_>>().join("\r\n")
}

/// The names of the videos that can be opened.
fn files() -> Vec<String> {
    let Ok(dir) = std::fs::read_dir(videos_dir()) else {
        return vec![];
    };
    let mut names: Vec<String> = dir
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| {
            let ext = n.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
            !n.starts_with('.') && ext.is_some_and(|e| VIDEO.contains(&e.as_str()))
        })
        .collect();
    names.sort();
    names
}

/// The other side of this machine, for one page. It ends when this is dropped, whatever state it is in.
struct Stage {
    _guard: Guard,
    ask: UnixStream,
    /// The browser's tabs, as it last said.
    tabs: watch::Receiver<Vec<TvTab>>,
}

impl Drop for Stage {
    fn drop(&mut self) {
        // The thread that reads the tabs has this connection too: without a word the stage would wait on.
        let _ = self.ask.shutdown(std::net::Shutdown::Both);
    }
}

impl Stage {
    fn connect() -> Result<Stage, Error> {
        let dir = shared_dir();
        let guard = Guard::hold(&[&dir, Path::new("/run/tv-page")])?;
        // The guard's service brings the stage's up.
        let ask = within("the stage did not start", || {
            UnixStream::connect(dir.join("stage")).ok()
        })?;
        Stage::new(guard, ask)
    }

    fn new(guard: Guard, ask: UnixStream) -> Result<Stage, Error> {
        ask.set_write_timeout(Some(TAKES))?;
        Ok(Stage {
            _guard: guard,
            ask,
            tabs: watch::channel(vec![]).1,
        })
    }

    fn tell(&mut self, m: &ToTv) -> Result<(), Error> {
        writeln!(self.ask, "{}", serde_json::to_string(m)?)?;
        Ok(())
    }

    /// Opens the page and waits until the screen is up.
    fn open(&mut self, m: &ToTv) -> Result<(), Error> {
        self.tell(m)?;
        // A byte at a time, so one that says little by little does not get more time.
        let (until, mut said) = (Instant::now() + UP, vec![]);
        while said.last() != Some(&b'\n') {
            let left = until.saturating_duration_since(Instant::now());
            // A time of zero is refused: then it is over too.
            self.ask.set_read_timeout(Some(left))?;
            let mut b = [0];
            self.ask.read_exact(&mut b)?;
            said.push(b[0]);
        }
        if said != b"ready\n" {
            return Err(format!("the stage said {:?}", String::from_utf8_lossy(&said)).into());
        }
        self.ask.set_read_timeout(None)?;
        let mut answers = BufReader::new(self.ask.try_clone()?);
        let (tx, rx) = watch::channel(vec![]);
        self.tabs = rx;
        std::thread::spawn(move || {
            while let Some(line) = crate::stage::line(&mut answers) {
                // Only the last list is kept, however fast they come.
                let Ok(tabs) = serde_json::from_slice(&line) else {
                    break;
                };
                if tx.send(capped(tabs)).is_err() {
                    break;
                }
            }
        });
        Ok(())
    }
}

/// What the picture's thread reads and the server sets.
struct Knobs {
    stop: AtomicBool,
    kbps: AtomicU32,
    watchers: AtomicU32,
}

/// The stage is up: a connection to the call, the threads that fill it, and the hands.
struct Show {
    link: Link,
    knobs: Arc<Knobs>,
    hands: Arc<Queue>,
    shared: bool,
}

impl Drop for Show {
    fn drop(&mut self) {
        self.knobs.stop.store(true, Ordering::Release);
        self.hands.close();
    }
}

impl Show {
    fn start(server: SocketAddr, kbps: u32) -> Result<Show, Error> {
        let epoch = Instant::now();
        let link = Link::start(server, epoch)?;
        let knobs = Arc::new(Knobs {
            stop: AtomicBool::new(false),
            kbps: AtomicU32::new(kbps),
            watchers: AtomicU32::new(0),
        });
        let (out, want_key, connected) = (
            link.out.clone(),
            link.want_key.clone(),
            link.connected.clone(),
        );
        let k = knobs.clone();
        std::thread::spawn(move || {
            if let Err(e) = picture(&k, epoch, &want_key, &connected, &out) {
                eprintln!("vesper-tv: the picture ended: {e}");
            }
        });
        let (out, k, connected) = (link.out.clone(), knobs.clone(), link.connected.clone());
        std::thread::spawn(move || {
            let send = |p| {
                if connected.load(Ordering::Acquire) && k.watchers.load(Ordering::Relaxed) > 0 {
                    let _ = out.send(Out::Sound(p));
                }
                !k.stop.load(Ordering::Acquire)
            };
            // It also ends with the stage, when the TV is turned off.
            if let Err(e) = crate::sound::run(send)
                && !k.stop.load(Ordering::Acquire)
            {
                eprintln!("vesper-tv: the sound ended: {e}");
            }
        });
        Ok(Show {
            link,
            knobs,
            hands: Queue::start(),
            shared: false,
        })
    }
}

/// Captures and encodes while someone watches: each change, at most [`FPS`] times a second, and a still picture a few
/// times more.
fn picture(
    k: &Knobs,
    epoch: Instant,
    want_key: &AtomicBool,
    connected: &AtomicBool,
    out: &std::sync::mpsc::Sender<Out>,
) -> Result<(), Error> {
    let mut screen = Screen::open()?;
    let mut kbps = k.kbps.load(Ordering::Relaxed);
    let mut enc = Encoder::new(kbps)?;
    let step = Duration::from_secs(1) / u32::from(FPS);
    let mut next = Instant::now();
    let mut still = 0;
    let mut stats = Stats::new();
    while !k.stop.load(Ordering::Acquire) {
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
        // On a grid, so the rate is even. After a pause the grid starts again.
        next = (next + step).max(Instant::now());
        let changed = screen.changed()?;
        if !connected.load(Ordering::Acquire) || k.watchers.load(Ordering::Relaxed) == 0 {
            still = 0;
            continue;
        }
        let key = want_key.swap(false, Ordering::AcqRel);
        still = if changed { 0 } else { still + 1 };
        if still > SHARPEN && !key {
            continue;
        }
        let want = k.kbps.load(Ordering::Relaxed);
        if want != kbps {
            enc.set_kbps(want)?;
            kbps = want;
        }
        let captured = Instant::now();
        let i420 = screen.shot()?;
        let shot = captured.elapsed();
        let Some((data, since_key)) = enc.encode(i420, ticks(captured, epoch), key) else {
            // Dropped by the rate control. A keyframe that was asked for is still due.
            want_key.fetch_or(key, Ordering::AcqRel);
            continue;
        };
        stats.frame(shot, captured.elapsed(), data.len());
        let sent = out.send(Out::Picture {
            data,
            since_key,
            captured,
        });
        if sent.is_err() {
            break;
        }
    }
    Ok(())
}

/// Every 10 s, with `VESPER_TV_STATS` set: frames, bitrate, and the time from the capture to an encoded frame.
struct Stats {
    on: bool,
    from: Instant,
    shot: Duration,
    whole: Vec<Duration>,
    bytes: usize,
}

impl Stats {
    fn new() -> Stats {
        Stats {
            on: std::env::var_os("VESPER_TV_STATS").is_some(),
            from: Instant::now(),
            shot: Duration::ZERO,
            whole: vec![],
            bytes: 0,
        }
    }

    fn frame(&mut self, shot: Duration, whole: Duration, bytes: usize) {
        if !self.on {
            return;
        }
        self.shot += shot;
        self.whole.push(whole);
        self.bytes += bytes;
        let secs = self.from.elapsed().as_secs_f64();
        if secs >= 10. {
            self.whole.sort();
            let n = self.whole.len();
            let ms = |d: Duration| d.as_secs_f64() * 1000.;
            eprintln!(
                "picture: {:.1} fps, {:.0} kbps, capture {:.1} ms, capture to encoded {:.1} ms median, {:.1} ms p95",
                n as f64 / secs,
                self.bytes as f64 * 8. / 1000. / secs,
                ms(self.shot) / n as f64,
                ms(self.whole[n / 2]),
                ms(self.whole[n * 95 / 100]),
            );
            *self = Stats::new();
        }
    }
}

/// Tells the server. A line that takes nothing for a while is as good as gone.
async fn say<S>(ws: &mut S, m: &FromTv) -> Result<(), Error>
where
    S: futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    let m = Message::text(serde_json::to_string(m)?);
    tokio::time::timeout(TAKES, ws.send(m)).await??;
    Ok(())
}

/// One connection to the server, until it ends.
async fn session(cfg: &Config) -> Result<(), Error> {
    let mut req = cfg.url.as_str().into_client_request()?;
    let mut bearer: tokio_tungstenite::tungstenite::http::HeaderValue =
        format!("Bearer {}", cfg.token).parse()?;
    bearer.set_sensitive(true);
    req.headers_mut().insert("authorization", bearer);
    let host = req.uri().host().ok_or("VESPER_TV_SERVER has no host")?;
    let port = match (req.uri().port_u16(), req.uri().scheme_str()) {
        (Some(p), _) => p,
        (None, Some("wss")) => 443,
        (None, _) => 80,
    };
    let server = tokio::net::lookup_host((host, port))
        .await?
        .next()
        .ok_or("VESPER_TV_SERVER has no address")?;
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await?;
    let ready = FromTv::Ready {
        files: files(),
        tabs: TABS as u32,
    };
    say(&mut ws, &ready).await?;
    eprintln!("vesper-tv: connected");

    let mut stage: Option<Stage> = None;
    // The number the server gave the browser that runs. None: a server from before tabs, which takes no word of them.
    let mut number = None;
    let mut told = Instant::now();
    let mut show: Option<Show> = None;
    let mut rate = cfg.kbps;
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    let mut heard = Instant::now();
    let mut inputs = vec![];
    loop {
        // All that is here already is read before X gets any input of it: after a stall of the line, the end of a holder's turn
        // comes right behind what they did.
        let ready = ws.next().now_or_never();
        if (ready.is_none() || inputs.len() >= TOGETHER) && !inputs.is_empty() {
            let inputs = std::mem::take(&mut inputs);
            if let Some(s) = &show {
                s.hands.push(inputs);
            }
        }
        let m = if let Some(m) = ready {
            m
        } else {
            tokio::select! {
                m = ws.next() => m,
                _ = tick.tick() => {
                    // The server pings every 25 s or so.
                    if heard.elapsed() > Duration::from_secs(90) {
                        return Err("nothing from the server".into());
                    }
                    if let (Some(s), Some(page)) = (&mut stage, number)
                        && told.elapsed() > TELL
                        && s.tabs.has_changed().unwrap_or(false)
                    {
                        told = Instant::now();
                        let tabs = s.tabs.borrow_and_update().clone();
                        say(&mut ws, &FromTv::Tabs { page, tabs }).await?;
                    }
                    let Some(s) = &mut show else { continue };
                    if s.hands.closed() {
                        return Err("the screen takes no input".into());
                    }
                    if s.link.lost.load(Ordering::Acquire) {
                        // The way to the SFU broke: join again on a new one.
                        drop(show.take());
                        let s = Show::start(server, rate)?;
                        let offer = s.link.offer.clone();
                        show = Some(s);
                        say(&mut ws, &FromTv::Join { offer }).await?;
                    } else if !s.shared && s.link.connected.load(Ordering::Acquire) {
                        s.shared = true;
                        say(&mut ws, &FromTv::Share { fps: FPS, bitrate_kbps: cfg.kbps }).await?;
                    }
                    continue;
                }
            }
        };
        let text = match m {
            Some(Ok(Message::Text(t))) => t,
            Some(Ok(Message::Close(_))) | None => return Ok(()),
            Some(Ok(_)) => {
                heard = Instant::now();
                continue;
            }
            Some(Err(e)) => return Err(e.into()),
        };
        heard = Instant::now();
        let order = serde_json::from_str(&text)?;
        // The remote passed, or another page comes on the screen: what waits was not meant for that.
        if matches!(
            order,
            ToTv::Release | ToTv::Open { .. } | ToTv::Go { .. } | ToTv::Tab { .. } | ToTv::Close
        ) {
            inputs.clear();
            if let Some(s) = &show
                && !s.hands.release()
            {
                return Err("the screen takes no input".into());
            }
        }
        match order {
            open @ ToTv::Open { .. } => {
                // Another page gets nothing of the last one: not its screen either.
                drop(show.take());
                drop(stage.take());
                if let ToTv::Open { page, .. } = &open {
                    number = *page;
                }
                stage.insert(Stage::connect()?).open(&open)?;
                rate = cfg.kbps;
                let s = Show::start(server, rate)?;
                let offer = s.link.offer.clone();
                show = Some(s);
                say(&mut ws, &FromTv::Join { offer }).await?;
            }
            m @ (ToTv::Go { .. } | ToTv::Tab { .. }) => {
                if let Some(s) = &mut stage {
                    s.tell(&m)?;
                }
            }
            ToTv::Close => {
                drop(show.take());
                drop(stage.take());
            }
            ToTv::Answer { sdp } => {
                if let Some(s) = &show {
                    let sdp = cfg.media.map_or(sdp.clone(), |to| nearer(&sdp, to));
                    let _ = s.link.out.send(Out::Answer(sdp));
                }
            }
            ToTv::Rate { kbps } => {
                rate = kbps;
                if let Some(s) = &show {
                    s.knobs.kbps.store(kbps, Ordering::Relaxed);
                }
            }
            ToTv::Watchers { count } => {
                if let Some(s) = &show {
                    s.knobs.watchers.store(count, Ordering::Relaxed);
                }
            }
            ToTv::Input { input } => inputs.push(input),
            ToTv::Release => {}
        }
    }
}

pub fn run() -> Result<(), String> {
    let cfg = Config::from_env()?;
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async {
        // The stage and the call end with each connection, so every try starts clean.
        loop {
            if let Err(e) = session(&cfg).await {
                eprintln!("vesper-tv: {e}");
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_candidates_address_changes() {
        let sdp = "v=0\r\nc=IN IP4 0.0.0.0\r\na=candidate:1 1 udp 2130706175 203.0.113.9 40000 typ host\r\na=end-of-candidates\r\n";
        let to = "10.0.0.5:40001".parse().unwrap();
        assert_eq!(
            nearer(sdp, to),
            sdp.replace("203.0.113.9 40000", "10.0.0.5 40001")
        );
    }

    fn within(most: Duration, f: impl FnOnce() + Send + 'static) {
        let (tx, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            f();
            let _ = tx.send(());
        });
        done.recv_timeout(most).expect("the agent hangs");
    }

    /// What broke out of the browser stops the stage while the holder goes on: the orders pile up, and the agent, which ends all of it,
    /// must come out of that.
    #[test]
    fn a_stopped_stage_does_not_stop_the_agent() {
        within(3 * TAKES, || {
            let (ours, _theirs) = UnixStream::pair().unwrap();
            let mut s = Stage::new(Guard::hold(&[]).unwrap(), ours).unwrap();
            let m = ToTv::Go {
                kind: vesper_protocol::TvKind::Web,
                target: "https://example.com/".into(),
                new_tab: false,
            };
            while s.tell(&m).is_ok() {}
        });
    }

    #[test]
    fn a_stage_that_never_ends_its_line_does_not_either() {
        within(UP + TAKES, || {
            let (ours, theirs) = UnixStream::pair().unwrap();
            let mut s = Stage::new(Guard::hold(&[]).unwrap(), ours).unwrap();
            let (_tx, never) = std::sync::mpsc::channel::<()>();
            std::thread::spawn(move || {
                while (&theirs).write_all(b"r").is_ok() {
                    let _ = never.recv_timeout(Duration::from_millis(500));
                }
            });
            let m = ToTv::Open {
                kind: vesper_protocol::TvKind::Web,
                target: "https://example.com/".into(),
                page: Some(1),
            };
            let e = s.open(&m).unwrap_err();
            let kind = e.downcast_ref().map(std::io::Error::kind);
            use std::io::ErrorKind::{InvalidInput, WouldBlock};
            assert!(matches!(kind, Some(WouldBlock | InvalidInput)), "{e}");
        });
    }

    /// The stage reads what the agent passes on: the two share the server's own messages.
    #[test]
    fn an_order_is_one_line() {
        let m = ToTv::Open {
            kind: vesper_protocol::TvKind::Web,
            target: "https://example.com/\n".into(),
            page: Some(1),
        };
        assert_eq!(serde_json::to_string(&m).unwrap().lines().count(), 1);
        let i = ToTv::Input {
            input: vesper_protocol::TvInput::Move { x: 0.5, y: 1. },
        };
        let back: ToTv = serde_json::from_str(&serde_json::to_string(&i).unwrap()).unwrap();
        assert_eq!(back, i);
    }
}
