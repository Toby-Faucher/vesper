//! The sound of my screen share: what every other program plays, in stereo, and never Vesper's own playback, or the people in
//! the call would hear themselves ([ADR 0021](../../../docs/decisions/0021-share-sound.md)). One backend per system, each on
//! a thread of its own (`vesper-sound`):
//!
//! - Windows (10 version 2004 and later): WASAPI process loopback of everything but this process and its children.
//! - Linux: a PipeWire stream linked to the output of each program's playback, except ours and the ones whose program is
//!   not known. It does not listen to the speakers, so the program is heard at the volume it plays at.
//!
//! Other systems share no sound: [`support`] says why, and the share dialog shows that in the place of the switch.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use opus::{Application, Bitrate, Channels, Encoder};

use super::{FRAME, RATE};

/// Left and right.
pub const CHANNELS: usize = 2;
/// What the sound is sent at (kbps), as the web's `SOUND_KBPS`. The server counts the same in the room's budget.
pub const KBPS: u32 = 128;
/// The sound's RTP time may be this far from the clock. Programs that stop playing give no samples, and a sound card's
/// clock is not ours: past this the time jumps, so sound stays with the picture.
const DRIFT: Duration = Duration::from_millis(60);
/// The share dialog's line under the switch.
pub const HELP: &str = "Everyone who watches hears all your apps, but not Vesper.";
pub const NO_PIPEWIRE: &str = "Sharing sound needs PipeWire, which is not running here.";
pub const OLD_WINDOWS: &str = "Sharing sound needs Windows 10 version 2004 or newer.";
pub const NOT_HERE: &str = "Vesper cannot share sound on this system yet.";
/// The capture ended on its own; the picture goes on.
pub const LOST: &str = "Your share has no sound any more: the sound capture stopped.";

/// Captured share sound, 48 kHz, left and right in turn, -1 to 1.
pub trait ShareSound {
    /// Moves what was captured since the last call to the end of `out`.
    fn read(&mut self, out: &mut Vec<f32>);
    /// False once the capture failed.
    fn alive(&self) -> bool {
        true
    }
}

/// Whether this system can share sound without Vesper's own in it, else why not, for the user.
pub fn support() -> Result<(), &'static str> {
    #[cfg(target_os = "linux")]
    return linux::support();
    #[cfg(target_os = "windows")]
    return windows::support();
    #[allow(unreachable_code)]
    Err(NOT_HERE)
}

/// Starts the capture. It opens on its own thread, so this does not wait; a failure shows as not `alive`.
pub fn open() -> Box<dyn ShareSound> {
    let shared = Arc::new(Shared::default());
    let s = shared.clone();
    let run = move || {
        #[cfg(target_os = "linux")]
        let end = linux::run(&s, std::process::id());
        #[cfg(target_os = "windows")]
        let end = windows::run(&s);
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        let end: Result<(), String> = Err(NOT_HERE.into());
        if let Err(e) = end {
            log::warn!("share sound: {e}");
        }
        s.ended.store(true, Ordering::Relaxed);
    };
    if let Err(e) = std::thread::Builder::new()
        .name("vesper-sound".into())
        .spawn(run)
    {
        log::warn!("share sound: no thread: {e}");
        shared.ended.store(true, Ordering::Relaxed);
    }
    Box::new(Captured(shared))
}

/// Between the capture's thread and the call's.
#[derive(Default)]
struct Shared {
    queue: Mutex<VecDeque<f32>>,
    stop: AtomicBool,
    ended: AtomicBool,
}

impl Shared {
    /// Adds little-endian `f32` samples. Half a second at most is kept, if the call's thread stops reading.
    #[allow(dead_code)]
    fn push(&self, bytes: impl Iterator<Item = f32>) {
        let mut q = self.queue.lock().expect("sound queue");
        q.extend(bytes);
        let extra = q.len().saturating_sub(RATE as usize * CHANNELS / 2);
        q.drain(..extra.next_multiple_of(CHANNELS));
    }

    #[allow(dead_code)]
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

/// The capture into Opus packets.
pub struct Sending {
    source: Box<dyn ShareSound>,
    encoder: Encoder,
    /// Captured and not sent yet: less than a packet.
    held: Vec<f32>,
    /// Where RTP time 0 is, the same for every capture of a call: their times go on from each other.
    epoch: Instant,
    /// The RTP time (48 kHz) of the first sample of `held`.
    next: u64,
}

/// 20 ms of stereo Opus.
pub struct Packet {
    pub data: Vec<u8>,
    pub rtp: u64,
    /// When its first sample was captured.
    pub at: Instant,
}

impl Sending {
    /// `from` is the least RTP time to use: where an earlier capture of this call ended.
    pub fn new(source: Box<dyn ShareSound>, epoch: Instant, from: u64) -> Option<Sending> {
        let mut encoder = Encoder::new(RATE, Channels::Stereo, Application::Audio).ok()?;
        encoder
            .set_bitrate(Bitrate::Bits(KBPS as i32 * 1000))
            .ok()?;
        Some(Sending {
            source,
            encoder,
            held: vec![],
            epoch,
            next: from,
        })
    }

    pub fn alive(&self) -> bool {
        self.source.alive()
    }

    /// The RTP time after the last packet.
    pub fn end(&self) -> u64 {
        self.next
    }

    /// The packets that what was captured until `now` makes.
    pub fn packets(&mut self, now: Instant) -> Vec<Packet> {
        self.source.read(&mut self.held);
        let mut out = vec![];
        while self.held.len() >= FRAME * CHANNELS {
            // The last sample held was captured about now.
            let ago =
                Duration::from_secs_f64((self.held.len() / CHANNELS) as f64 / f64::from(RATE));
            let at = now.checked_sub(ago).unwrap_or(now).max(self.epoch);
            let clock = ((at - self.epoch).as_secs_f64() * f64::from(RATE)) as u64;
            let drift = (DRIFT.as_secs_f64() * f64::from(RATE)) as u64;
            let frame: Vec<f32> = self.held.drain(..FRAME * CHANNELS).collect();
            if self.next > clock + drift {
                continue; // ahead of the clock: this one is left out
            }
            if clock > self.next + drift {
                // Whole packets, so the viewers' jitter buffers see lost ones and not a new grid.
                self.next += (clock - self.next) / FRAME as u64 * FRAME as u64;
            }
            let mut data = [0u8; 1500];
            if let Ok(n) = self.encoder.encode_float(&frame, &mut data) {
                out.push(Packet {
                    data: data[..n].to_vec(),
                    rtp: self.next,
                    at,
                });
            }
            self.next += FRAME as u64;
        }
        out
    }
}

struct Captured(Arc<Shared>);

impl ShareSound for Captured {
    fn read(&mut self, out: &mut Vec<f32>) {
        out.extend(self.0.queue.lock().expect("sound queue").drain(..));
    }
    fn alive(&self) -> bool {
        !self.0.ended.load(Ordering::Relaxed)
    }
}

impl Drop for Captured {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use wasapi::{AudioClient, Direction, SampleType, StreamMode, WaveFormat};

    use super::{CHANNELS, Duration, OLD_WINDOWS, RATE, Shared};

    /// Windows 10 version 2004, the first with process loopback.
    const FIRST_BUILD: u32 = 19_041;

    pub fn support() -> Result<(), &'static str> {
        let build = windows_registry::LOCAL_MACHINE
            .open(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
            .and_then(|k| k.get_string("CurrentBuildNumber"))
            .ok()
            .and_then(|b| b.parse::<u32>().ok());
        // A build that cannot be read is let through: the capture says so itself if it does not open.
        if build.is_some_and(|b| b < FIRST_BUILD) {
            Err(OLD_WINDOWS)
        } else {
            Ok(())
        }
    }

    pub fn run(shared: &Shared) -> Result<(), String> {
        let text = |e: wasapi::WasapiError| e.to_string();
        let hr = wasapi::initialize_mta();
        if hr.is_err() {
            return Err(format!("COM did not start: {hr:?}"));
        }
        let format = WaveFormat::new(32, 32, SampleType::Float, RATE as usize, CHANNELS, None);
        // `false`: every process but this one and its children.
        let mut client = AudioClient::new_application_loopback_client(std::process::id(), false)
            .map_err(text)?;
        let mode = StreamMode::EventsShared {
            autoconvert: true,
            buffer_duration_hns: 200_000, // 20 ms
        };
        client
            .initialize_client(&format, Direction::Capture, mode, None)
            .map_err(text)?;
        let came = client.set_get_eventhandle().map_err(text)?;
        let capture = client.get_audiocaptureclient().map_err(text)?;
        client.start_stream().map_err(text)?;
        let mut bytes = std::collections::VecDeque::new();
        while !shared.stopped() {
            while capture
                .get_next_packet_size()
                .map_err(text)?
                .is_some_and(|n| n > 0)
            {
                capture
                    .read_from_device_to_deque(&mut bytes)
                    .map_err(text)?;
            }
            let whole = bytes.len() / 4 * 4;
            let all: Vec<u8> = bytes.drain(..whole).collect();
            shared.push(
                all.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| f32::from_le_bytes(*b)),
            );
            // Nothing playing gives no event: the wait ends to look at `stop`.
            let _ = came.wait_for_event(Duration::from_millis(100).as_millis() as u32);
        }
        client.stop_stream().map_err(text)
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::cell::RefCell;
    use std::collections::{BTreeMap, BTreeSet, HashMap};
    use std::rc::Rc;

    use pipewire as pw;
    use pw::spa;
    use pw::spa::utils::dict::DictRef;
    use pw::types::ObjectType;

    use super::{CHANNELS, Duration, NO_PIPEWIRE, RATE, Shared};

    pub fn support() -> Result<(), &'static str> {
        pw::init();
        let there = || {
            let main = pw::main_loop::MainLoopRc::new(None)?;
            let context = pw::context::ContextRc::new(&main, None)?;
            context.connect_rc(None).map(drop)
        };
        there().map_err(|_: pw::Error| NO_PIPEWIRE)
    }

    /// A program connected to PipeWire.
    #[derive(Debug, Default, Clone, PartialEq, Eq)]
    struct Client {
        /// Its process, as the kernel says.
        pid: Option<u32>,
        /// It has a sound device of its own: a mixer or an effects program, which plays on what others gave it.
        mixer: bool,
    }

    /// A program's playback.
    #[derive(Debug, Default, Clone, PartialEq, Eq)]
    struct Playback {
        client: Option<u32>,
        /// The process it plays for, as its program says.
        pid: Option<u32>,
        /// It came through PulseAudio's server, so its client is that server: only `pid` says whose it is.
        pulse: bool,
        /// One end of a filter or loopback: it plays on what others gave it.
        filter: bool,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Port {
        node: u32,
        out: bool,
        channel: String,
    }

    /// What is on PipeWire, by its ids, as far as the capture needs it.
    #[derive(Debug, Default)]
    struct Graph {
        clients: HashMap<u32, Client>,
        playbacks: HashMap<u32, Playback>,
        ports: BTreeMap<u32, Port>,
        /// The capture's own node.
        capture: Option<u32>,
        /// Ids that went since the links were last looked at. A new object can get one of them at once.
        gone: Vec<u32>,
    }

    /// The sides (left, right) a channel goes to.
    fn sides(channel: &str) -> [bool; CHANNELS] {
        match channel {
            "FL" | "RL" | "SL" | "FLC" | "RLC" | "TFL" | "TRL" | "AUX0" => [true, false],
            "FR" | "RR" | "SR" | "FRC" | "RRC" | "TFR" | "TRR" | "AUX1" => [false, true],
            "LFE" => [false, false],
            _ => [true, true], // mono, the centre, and what has no name
        }
    }

    impl Graph {
        /// Whether `p` may be captured: only when it is known not to be ours, and not to carry ours.
        fn takes(&self, p: &Playback, own: u32) -> bool {
            let Some(client) = p.client.and_then(|c| self.clients.get(&c)) else {
                return false;
            };
            if p.filter || client.mixer {
                return false;
            }
            let theirs = if p.pulse { None } else { client.pid };
            let known = [p.pid, theirs];
            known.iter().any(Option::is_some) && known.iter().flatten().all(|&pid| pid != own)
        }

        /// The links the capture should have: from an output port to one of its two inputs.
        fn wanted(&self, own: u32) -> BTreeSet<(u32, u32)> {
            let mut inputs = [None; CHANNELS];
            for (&id, p) in &self.ports {
                if !p.out && Some(p.node) == self.capture {
                    for (i, on) in sides(&p.channel).into_iter().enumerate() {
                        if on {
                            inputs[i] = Some(id);
                        }
                    }
                }
            }
            let mut out = BTreeSet::new();
            for (&id, p) in self.ports.iter().filter(|(_, p)| p.out) {
                let playback = self.playbacks.get(&p.node);
                if !playback.is_some_and(|b| self.takes(b, own)) {
                    continue;
                }
                for (input, on) in inputs.into_iter().zip(sides(&p.channel)) {
                    if let Some(input) = input.filter(|_| on) {
                        out.insert((id, input));
                    }
                }
            }
            out
        }

        fn node_of(&self, port: u32) -> u32 {
            self.ports.get(&port).map_or(0, |p| p.node)
        }
    }

    fn number(props: &DictRef, key: &str) -> Option<u32> {
        props.get(key)?.parse().ok()
    }

    impl Playback {
        /// Takes in what `props` say. A later update has only some of them, so what is missing stays as it was.
        fn update(&mut self, props: &DictRef) {
            self.client = number(props, "client.id").or(self.client);
            self.pid = number(props, "application.process.id").or(self.pid);
            self.pulse |= props.get("client.api") == Some("pipewire-pulse");
            self.filter |=
                props.get("node.link-group").is_some() || props.get("node.virtual") == Some("true");
        }
    }

    /// Captures until told to stop. `own` is the process left out.
    pub fn run(shared: &Shared, own: u32) -> Result<(), String> {
        capture(shared, own).map_err(|e| format!("PipeWire: {e}"))
    }

    fn capture(shared: &Shared, own: u32) -> Result<(), pw::Error> {
        pw::init();
        let main = pw::main_loop::MainLoopRc::new(None)?;
        let context = pw::context::ContextRc::new(&main, None)?;
        let core = context.connect_rc(None)?;
        let lost = Rc::new(std::cell::Cell::new(false));
        let gone = lost.clone();
        let _core_events = core
            .add_listener_local()
            .error(move |id, _, _, message| {
                log::debug!("share sound: PipeWire on {id}: {message}");
                // The core itself: the connection. Others are a port or a node that went while it was being linked.
                if id == pw::core::PW_ID_CORE {
                    log::warn!("share sound: PipeWire: {message}");
                    gone.set(true);
                }
            })
            .register();

        let graph = Rc::new(RefCell::new(Graph::default()));
        // The nodes bound for their full properties, with their listeners. Declared before the registry's listener,
        // which fills it.
        let bound = Rc::new(RefCell::new(HashMap::new()));
        let registry = core.get_registry_rc()?;
        let (weak, g, b) = (registry.downgrade(), graph.clone(), bound.clone());
        let g2 = graph.clone();
        let _registry_events = registry
            .add_listener_local()
            .global(move |o| {
                let Some(props) = o.props else { return };
                let mut graph = g.borrow_mut();
                match o.type_ {
                    ObjectType::Client => {
                        let c = graph.clients.entry(o.id).or_default();
                        c.pid = number(props, "pipewire.sec.pid");
                    }
                    ObjectType::Port => {
                        let (Some(node), Some(dir)) =
                            (number(props, "node.id"), props.get("port.direction"))
                        else {
                            return;
                        };
                        if props.get("port.monitor") == Some("true") {
                            return;
                        }
                        let port = Port {
                            node,
                            out: dir == "out",
                            channel: props.get("audio.channel").unwrap_or("").into(),
                        };
                        graph.ports.insert(o.id, port);
                    }
                    ObjectType::Node => match props.get("media.class") {
                        Some("Stream/Output/Audio") => {
                            // The registry gives only some of a node's properties: not the process.
                            let Some(node) = weak
                                .upgrade()
                                .and_then(|r| r.bind::<pw::node::Node, _>(o).ok())
                            else {
                                return;
                            };
                            let (id, g) = (o.id, g.clone());
                            let events = node
                                .add_listener_local()
                                .info(move |info| {
                                    if let Some(p) = info.props() {
                                        g.borrow_mut().playbacks.entry(id).or_default().update(p);
                                    }
                                })
                                .register();
                            b.borrow_mut().insert(o.id, (events, node));
                        }
                        Some(class) if class.starts_with("Audio/") => {
                            if let Some(c) = number(props, "client.id") {
                                graph.clients.entry(c).or_default().mixer = true;
                            }
                        }
                        _ => {}
                    },
                    _ => {}
                }
            })
            .global_remove(move |id| {
                let mut graph = g2.borrow_mut();
                graph.clients.remove(&id);
                graph.playbacks.remove(&id);
                graph.ports.remove(&id);
                graph.gone.push(id);
                bound.borrow_mut().remove(&id);
            })
            .register();

        // Not linked by the session manager (`node.autoconnect`): only to what `Graph::wanted` says.
        let stream = pw::stream::StreamBox::new(
            &core,
            "vesper-share-sound",
            pw::properties::properties! {
                *pw::keys::MEDIA_TYPE => "Audio",
                *pw::keys::MEDIA_CATEGORY => "Capture",
                *pw::keys::MEDIA_ROLE => "Screen",
                *pw::keys::NODE_NAME => "vesper-share-sound",
                *pw::keys::NODE_DESCRIPTION => "Vesper share sound",
                *pw::keys::NODE_AUTOCONNECT => "false",
                *pw::keys::NODE_LATENCY => "480/48000",
            },
        )?;
        let queue: Rc<RefCell<Vec<f32>>> = Rc::default();
        let q = queue.clone();
        let _stream_events = stream
            .add_local_listener_with_user_data(())
            .process(move |stream, ()| {
                let Some(mut buffer) = stream.dequeue_buffer() else {
                    return;
                };
                let Some(d) = buffer.datas_mut().first_mut() else {
                    return;
                };
                let (offset, size) = (d.chunk().offset() as usize, d.chunk().size() as usize);
                if let Some(bytes) = d.data().and_then(|b| b.get(offset..offset + size)) {
                    let samples = bytes.as_chunks::<4>().0.iter();
                    q.borrow_mut()
                        .extend(samples.map(|b| f32::from_le_bytes(*b)));
                }
            })
            .register()?;
        let mut info = spa::param::audio::AudioInfoRaw::new();
        info.set_format(spa::param::audio::AudioFormat::F32LE);
        info.set_rate(RATE);
        info.set_channels(CHANNELS as u32);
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
            spa::utils::Direction::Input,
            None,
            pw::stream::StreamFlags::MAP_BUFFERS,
            &mut params,
        )?;

        // Dropping a link's proxy takes the link away; so does the end of the connection.
        let mut links: HashMap<(u32, u32), pw::link::Link> = HashMap::new();
        while !shared.stopped() && !lost.get() {
            main.loop_().iterate(Duration::from_millis(50));
            shared.push(queue.borrow_mut().drain(..));
            let mut g = graph.borrow_mut();
            g.capture = Some(stream.node_id()).filter(|&id| id != u32::MAX);
            let want = g.wanted(own);
            let gone = std::mem::take(&mut g.gone);
            links.retain(|at, _| {
                want.contains(at) && !gone.contains(&at.0) && !gone.contains(&at.1)
            });
            for at in want {
                if links.contains_key(&at) {
                    continue;
                }
                let props = pw::properties::properties! {
                    "link.output.node" => g.node_of(at.0).to_string(),
                    "link.output.port" => at.0.to_string(),
                    "link.input.node" => g.node_of(at.1).to_string(),
                    "link.input.port" => at.1.to_string(),
                    "object.linger" => "false",
                };
                log::debug!("share sound: links port {} to {}", at.0, at.1);
                links.insert(at, core.create_object("link-factory", &props)?);
            }
        }
        if lost.get() {
            return Err(pw::Error::CreationFailed);
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const ME: u32 = 100;

        fn port(node: u32, out: bool, channel: &str) -> Port {
            Port {
                node,
                out,
                channel: channel.into(),
            }
        }

        /// Client 1 is `client`, its playback node 10 `p` in stereo (ports 11 and 12). The capture is node 20.
        fn graph(client: Client, p: Playback) -> Graph {
            Graph {
                clients: HashMap::from([(1, client)]),
                playbacks: HashMap::from([(
                    10,
                    Playback {
                        client: Some(1),
                        ..p
                    },
                )]),
                ports: BTreeMap::from([
                    (11, port(10, true, "FL")),
                    (12, port(10, true, "FR")),
                    (21, port(20, false, "FL")),
                    (22, port(20, false, "FR")),
                ]),
                capture: Some(20),
                gone: vec![],
            }
        }

        fn client(pid: u32) -> Client {
            Client {
                pid: Some(pid),
                ..Client::default()
            }
        }

        #[test]
        fn another_programs_sides_go_to_their_own_side() {
            let g = graph(client(7), Playback::default());
            assert_eq!(g.wanted(ME), BTreeSet::from([(11, 21), (12, 22)]));
        }

        #[test]
        fn our_own_playback_is_never_captured() {
            // Straight to PipeWire: the kernel says whose it is.
            assert!(graph(client(ME), Playback::default()).wanted(ME).is_empty());
            // Through PulseAudio's server: the stream says so.
            let of = |pid| Playback {
                pid,
                pulse: true,
                ..Playback::default()
            };
            assert!(graph(client(50), of(Some(ME))).wanted(ME).is_empty());
            assert_eq!(graph(client(50), of(Some(7))).wanted(ME).len(), 2);
            // It does not say: it could be ours.
            assert!(graph(client(50), of(None)).wanted(ME).is_empty());
            let unknown = graph(Client::default(), Playback::default());
            assert!(unknown.wanted(ME).is_empty());
        }

        #[test]
        fn what_plays_on_the_sound_of_others_is_not_captured() {
            let filter = Playback {
                filter: true,
                ..Playback::default()
            };
            assert!(graph(client(7), filter).wanted(ME).is_empty());
            let mixer = Client {
                mixer: true,
                ..client(7)
            };
            assert!(graph(mixer, Playback::default()).wanted(ME).is_empty());
        }

        /// PipeWire's later updates of a node leave most properties out.
        #[test]
        fn a_partial_update_keeps_what_is_known() {
            let full = pw::properties::properties! {
                "client.id" => "1", "application.process.id" => "7", "client.api" => "pipewire-pulse",
            };
            let mut p = Playback::default();
            p.update(full.dict());
            let known = p.clone();
            assert_eq!((p.client, p.pid, p.pulse), (Some(1), Some(7), true));
            p.update(pw::properties::properties! { "media.name" => "x" }.dict());
            assert_eq!(p, known);
        }

        #[test]
        fn mono_goes_to_both_sides_and_surround_folds_down() {
            let mut g = graph(client(7), Playback::default());
            g.ports.insert(11, port(10, true, "MONO"));
            g.ports.insert(12, port(10, true, "LFE"));
            assert_eq!(g.wanted(ME), BTreeSet::from([(11, 21), (11, 22)]));
            assert_eq!([sides("RL"), sides("SR")], [[true, false], [false, true]]);
        }

        #[test]
        fn nothing_is_linked_before_the_capture_has_ports() {
            let mut g = graph(client(7), Playback::default());
            g.capture = None;
            assert!(g.wanted(ME).is_empty());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives what `put` holds.
    #[derive(Clone, Default)]
    struct Put(Arc<Mutex<Vec<f32>>>);
    impl ShareSound for Put {
        fn read(&mut self, out: &mut Vec<f32>) {
            out.append(&mut self.0.lock().unwrap());
        }
    }
    impl Put {
        /// `n` packets of a tone on the left only.
        fn packets(&self, n: usize) {
            let mut q = self.0.lock().unwrap();
            for i in 0..n * FRAME {
                q.extend([0.5 * (i as f32 * 0.06).sin(), 0.0]);
            }
        }
    }

    #[test]
    fn packets_are_stereo_and_step_by_20_ms() {
        let (put, t0) = (Put::default(), Instant::now());
        let mut s = Sending::new(Box::new(put.clone()), t0, 0).unwrap();
        let mut decoder = opus::Decoder::new(RATE, Channels::Stereo).unwrap();
        let mut power = [0f32; 2];
        for i in 1..=20u64 {
            put.packets(1);
            let got = s.packets(t0 + Duration::from_millis(20 * i));
            assert_eq!(got.len(), 1);
            assert_eq!(got[0].rtp, (i - 1) * FRAME as u64);
            let mut pcm = [0f32; FRAME * CHANNELS];
            assert_eq!(
                decoder.decode_float(&got[0].data, &mut pcm, false).unwrap(),
                FRAME
            );
            for f in pcm.as_chunks::<2>().0 {
                power[0] += f[0] * f[0];
                power[1] += f[1] * f[1];
            }
        }
        assert!(
            power[0] > 100.0 * power[1],
            "the sides are mixed: {power:?}"
        );
    }

    /// Nothing plays for 5 s, then sound again: its time is the clock's, so it stays with the picture.
    #[test]
    fn a_silence_without_samples_keeps_the_time() {
        let (put, t0) = (Put::default(), Instant::now());
        let mut s = Sending::new(Box::new(put.clone()), t0, 0).unwrap();
        put.packets(1);
        assert_eq!(s.packets(t0 + Duration::from_millis(20))[0].rtp, 0);
        assert!(s.packets(t0 + Duration::from_secs(5)).is_empty());
        put.packets(1);
        let p = &s.packets(t0 + Duration::from_millis(5_020))[0];
        assert_eq!(p.rtp, 5 * u64::from(RATE));
        assert_eq!(p.at, t0 + Duration::from_secs(5));
    }

    /// A source that runs fast loses a packet now and then, instead of falling behind the picture.
    #[test]
    fn a_fast_source_does_not_run_away() {
        let (put, t0) = (Put::default(), Instant::now());
        let mut s = Sending::new(Box::new(put.clone()), t0, 0).unwrap();
        let mut last = 0;
        for i in 1..=100u64 {
            put.packets(1);
            for p in s.packets(t0 + Duration::from_millis(19 * i)) {
                last = p.rtp;
            }
        }
        let clock = u64::from(RATE) * 1_900 / 1_000;
        assert!(
            last <= clock + u64::from(RATE) * 80 / 1_000,
            "{last} of {clock}"
        );
    }
}
