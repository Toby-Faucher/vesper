//! One call on its own thread: a str0m client (like the SFU's `FakeClient`), its UDP socket, Opus, and the devices.
//!
//! Every 20 ms the engine takes 20 ms of audio from each person's jitter buffer (one packet or more, decoded, or
//! concealed where one is missing, and what is left over waits for the next turn), and mixes them into the output; that mix is also the echo canceller's far end. Then it cleans what the microphone gave
//! and sends it, encoded, on its one audio m-line.
//!
//! A device that is lost mid-call is opened again (the saved one, else the default) every `REOPEN`, without ending
//! the call, and the call bar says so meanwhile.
//!
//! Screen shares come in on the video m-lines the SFU adds. The engine passes a watched share's VP8 frames to the
//! decoder thread (`video.rs`) and asks the sharer for a keyframe (a PLI, which the SFU passes on) when it needs one.
//! A share's sound comes on an audio m-line of its own, in stereo, and plays at its own volume beside the voices.
//! My own share's sound (`sound.rs`) goes out on the offer's second audio m-line, while someone watches.
//! My own share's frames come from its encode thread (`share.rs`) and go out on the video m-line of the join offer.
//! str0m's bandwidth estimate (BWE, from the SFU's transport-wide feedback) of my upload goes to the encode thread,
//! which keeps the share's bitrate under it.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use opus::{Application, Bitrate, Channels, Decoder, Encoder};
use str0m::bwe::{Bitrate as Rate, BweKind};
use str0m::change::{SdpAnswer, SdpOffer, SdpPendingOffer};
use str0m::format::Codec;
use str0m::media::{Direction, Frequency, KeyframeRequestKind, MediaKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::rtp::Extension;
use str0m::rtp::dependency_descriptor::{self as dd, SharedStructure};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};

use super::denoise::{Capture, Late, Loaded, deep_filter, rnnoise};
use super::echo::{self, Echo};
use super::jitter::{self, Jitter, Pop};
use super::layers;
use super::mix::{Limiter, Meter, MutedSpeech, Speaking, mix_into, rms, to_mono, volume_to_gain};
use super::share::{Out, Sending};
use super::sound;
use super::video::Video;
use super::{
    AudioDevices, AudioInput, AudioOutput, FRAME, RATE, Setup, VoiceCmd, VoiceEvent, share_key,
};

const TICK: Duration = Duration::from_millis(20);
/// The upload estimate a call starts from (kbps), before any share. A share starts the estimate again from its own
/// bitrate (what it sent before there was an estimate), and str0m brings it down within a second where the link
/// has less room.
const BWE_START_KBPS: u64 = 1_000;
/// Timeouts already due that one turn of the loop handles before it reads the socket again.
const MOST_DUE: u32 = 100;
/// Voice and headers (kbps), what the estimate must find room for without a share.
const VOICE_KBPS: u64 = 80;
/// The longest wait for the socket while my share sends, so its frames go out soon after they are encoded.
const SHARE_WAIT: Duration = Duration::from_millis(4);
/// Captured audio held at most, so a stalled engine does not send old sound later (100 ms).
const MAX_CAPTURED: usize = FRAME * 5;
/// One frame in ms, for `MutedSpeech`.
const FRAME_MS: u64 = (FRAME as u64 * 1000) / RATE as u64;
/// Media must be up this long after the answer.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// One keyframe request per share in this time at most: a keyframe of a big screen costs every viewer.
const KEYFRAME_EVERY: Duration = Duration::from_secs(1);
/// A share counts as struggling this long after lost packets or a frame that did not decode (the web's 6 s window).
const STRUGGLE_FOR: Duration = Duration::from_secs(6);
/// Packet loss above this, in a receiver report, is struggling (the web's 2 %).
const STRUGGLE_LOSS: f32 = 0.02;
/// How often a lost device is tried again.
const REOPEN: Duration = Duration::from_secs(1);
/// While the media is down the engine asks for an ICE restart this often: an ask or its offer can be lost with the
/// old network (the web's `RESTART_RETRY_MS`).
const RESTART_RETRY: Duration = Duration::from_secs(5);
/// ICE restarts that have not brought the media back in this long give up: the call is joined again (the web's
/// `RESTART_GIVE_UP_MS`).
const RESTART_GIVE_UP: Duration = Duration::from_secs(20);
/// How often the engine checks which local address reaches the SFU: a new one is a network change.
const ROUTE_EVERY: Duration = Duration::from_secs(1);
/// Nothing at all from the SFU for this long counts as lost media. An idle call still hears its STUN keepalives at
/// least every 3 s (str0m's longest STUN retransmit interval; 2.8 s measured over 30 s on loopback).
const SILENT: Duration = Duration::from_secs(5);
/// A person with no audio this long is forgotten (left, or muted with nothing sent); a new packet starts them afresh.
const PEER_IDLE: Duration = Duration::from_secs(10);

pub const NO_CONNECT: &str = "Could not reach the voice server. A firewall may block UDP.";
pub const LOST: &str = "The voice connection was lost.";
pub const MIC_LOST: &str = "Your microphone was disconnected.";
pub const SPEAKERS_LOST: &str = "Your speakers were disconnected.";
pub const BOTH_LOST: &str = "Your microphone and speakers were disconnected.";

/// The SFU gives a screen and its sound the MSID stream id `<user_id>-share` (ADR 0021).
const SHARE: &str = "-share";

/// One person's voice, or the sound of their share.
struct Peer {
    jitter: Jitter,
    decoder: Decoder,
    /// 1 for a voice, 2 for a share's sound.
    channels: usize,
    speaking: Speaking,
    /// When their last packet came.
    heard: Instant,
    /// Decoded audio not played yet: the rest of a packet longer than what a turn needed.
    ahead: Vec<f32>,
    /// Whether what was decoded lately is a pause, where the jitter buffer may change its delay unheard.
    quiet: jitter::Quiet,
}

impl Peer {
    fn new(decoder: Decoder, channels: usize) -> Peer {
        Peer {
            jitter: Jitter::default(),
            decoder,
            channels,
            speaking: Speaking::default(),
            heard: Instant::now(),
            ahead: Vec::new(),
            quiet: jitter::Quiet::default(),
        }
    }

    /// The next 20 ms of this person at `now` into `pcm` (`FRAME` samples of each channel, in turn), silence where
    /// there is none.
    fn play(&mut self, now: Instant, pcm: &mut [f32]) {
        let ch = self.channels;
        let mut buf = [0f32; jitter::MAX_SAMPLES * 2];
        // A turn needs at most a few packets; the bound keeps a bad stream from spinning here.
        for _ in 0..16 {
            if self.ahead.len() >= FRAME * ch {
                break;
            }
            let (n, keep) = match self.jitter.pop(now, self.quiet.pause()) {
                Pop::Frame(data) => (self.decode(&data, &mut buf), true),
                // A skipped packet with sound in it (a word starting) is played after all: the delay waits for the
                // next pause.
                Pop::Skip(data) => {
                    let n = self.decode(&data, &mut buf);
                    (n, self.quiet.sound())
                }
                Pop::Lost(n) => {
                    let n = n.min(jitter::MAX_SAMPLES);
                    let got = self
                        .decoder
                        .decode_float(&[], &mut buf[..n * ch], false)
                        .unwrap_or(0);
                    buf[got * ch..n * ch].fill(0.0);
                    (n, true)
                }
                Pop::Silent => break,
            };
            if keep {
                self.ahead.extend_from_slice(&buf[..n * ch]);
            }
        }
        let n = self.ahead.len().min(FRAME * ch);
        pcm[..n].copy_from_slice(&self.ahead[..n]);
        pcm[n..].fill(0.0);
        self.ahead.drain(..n);
    }

    /// Decodes a packet into `buf`: its length in samples of one channel, silence for one that does not decode.
    fn decode(&mut self, data: &[u8], buf: &mut [f32]) -> usize {
        let n = jitter::samples(data)
            .unwrap_or(jitter::DEFAULT_SAMPLES)
            .min(jitter::MAX_SAMPLES);
        let ch = self.channels;
        let n = match self.decoder.decode_float(data, buf, false) {
            Ok(got) if got > 0 => got,
            _ => {
                buf[..n * ch].fill(0.0);
                n
            }
        };
        self.quiet.heard(n, rms(&buf[..n * ch]) < Speaking::OFF);
        n
    }
}

/// Drops the people not heard from in `PEER_IDLE`, so a long call with people coming and going does not keep
/// decoding the gone ones every 20 ms.
fn forget_quiet(peers: &mut HashMap<String, Peer>, now: Instant) {
    peers.retain(|_, p| now.duration_since(p.heard) < PEER_IDLE);
}

struct Engine<'a> {
    rtc: Rtc,
    socket: UdpSocket,
    /// Each SFU address and our address towards it (the socket is bound to 0.0.0.0).
    routes: Vec<(SocketAddr, SocketAddr)>,
    mid: Mid,
    /// My screen share's m-line, and the share while it runs.
    video_mid: Mid,
    sending: Option<Sending>,
    /// Its sound's m-line (none on a server without share sound), and the capture while it is sent. `sound_wanted`: the
    /// share has sound and someone watches.
    sound_mid: Option<Mid>,
    sound: Option<sound::Sending>,
    sound_wanted: bool,
    /// Where the sound's RTP time is 0, and where its last capture ended.
    epoch: Instant,
    sound_end: u64,
    /// The last upload estimate (kbps); none until one comes or while it cannot be measured.
    link_kbps: Option<u32>,
    /// My share's encoder is on (someone watches).
    share_on: bool,
    /// My share's temporal layers in the dependency descriptor, and the next frame's number in it.
    l1t3: SharedStructure,
    dd_number: u16,
    pending: Option<SdpPendingOffer>,
    answered: Option<Instant>,
    connected: bool,
    /// Since when ICE is Disconnected; the call is joined again after `RESTART_GIVE_UP` of it.
    ice_lost: Option<Instant>,
    /// When the engine last asked for an ICE restart, and when it next checks the routes.
    restart_asked: Option<Instant>,
    route_check: Instant,
    /// When the last datagram from the SFU came.
    sfu_heard: Instant,
    /// The local address the OS would use towards an SFU address (`os_local_ip`; a fake in tests).
    local_ip: fn(SocketAddr) -> Option<IpAddr>,
    muted: bool,
    deafened: bool,
    /// Watch the muted mic for speech, and whether the notice shows.
    listen: bool,
    muted_speech: MutedSpeech,
    muted_shown: bool,
    devices: &'a dyn AudioDevices,
    /// The saved device names.
    names: (Option<String>, Option<String>),
    /// `None` while lost.
    input: Option<Box<dyn AudioInput>>,
    output: Option<Box<dyn AudioOutput>>,
    /// When to try a lost device again, and what the call bar was told about the devices.
    reopen: Instant,
    devices_shown: &'static str,
    encoder: Encoder,
    /// The echo canceller, then the noise filter, between the microphone and Opus.
    echo: Echo,
    capture: Capture,
    captured: Vec<f32>,
    /// Frames captured so far, sent or not: the RTP clock keeps running while muted.
    frames: u64,
    /// The voices by user id, and the sound of shares by [`share_key`].
    peers: HashMap<String, Peer>,
    /// Percent, by the same keys.
    volumes: HashMap<String, f32>,
    me: Speaking,
    /// Settings > Voice is open: the level goes to the model.
    meter: Option<Meter>,
    /// The mic test: what is sent is played too, a frame later.
    hear: bool,
    heard: Vec<f32>,
    limiter: Limiter,
    shown: (bool, Vec<String>),
    video: Video,
    /// Shares being decoded, by user id.
    watching: HashSet<String>,
    /// Each sharer's video m-line, by user id.
    video_mids: HashMap<String, Mid>,
    /// Shares whose last frame was dropped: the next one needs a keyframe.
    gaps: HashSet<String>,
    /// When each share was last asked for a keyframe.
    asked: HashMap<String, Instant>,
    /// When each share last lost packets or frames, and the shares shown as struggling.
    trouble: HashMap<String, Instant>,
    struggling: HashSet<String>,
    /// Each watched share's frames, bytes and size received since `seen_at`, for its tile's figures line.
    seen: HashMap<String, Seen>,
    seen_at: Instant,
    /// Packets received per audio m-line at the last stats window, and this window's samples by user.
    packets: HashMap<Mid, u64>,
    links: Vec<(String, crate::link::Sample)>,
    emit: &'a dyn Fn(VoiceEvent),
}

pub fn run<'a>(
    devices: &'a dyn AudioDevices,
    setup: Setup,
    denoiser: Receiver<Loaded>,
    video: Video,
    cmds: Receiver<VoiceCmd>,
    emit: &'a dyn Fn(VoiceEvent),
) {
    let mut e = match Engine::new(devices, setup, denoiser, video, emit) {
        Ok(e) => e,
        Err(text) => return emit(VoiceEvent::Failed(text)),
    };
    if let Err(text) = e.run(cmds) {
        emit(VoiceEvent::Failed(text.into()));
    }
}

impl<'a> Engine<'a> {
    fn new(
        devices: &'a dyn AudioDevices,
        setup: Setup,
        denoiser: Receiver<Loaded>,
        video: Video,
        emit: &'a dyn Fn(VoiceEvent),
    ) -> Result<Self, String> {
        let input = devices
            .input(setup.input.as_deref())
            .inspect_err(|e| log::warn!("call: {e}"))?;
        let output = devices
            .output(setup.output.as_deref())
            .inspect_err(|e| log::warn!("call: {e}"))?;
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
            .map_err(|e| format!("Could not open a network socket for the call: {e}"))?;
        if let Err(e) = socket2::SockRef::from(&socket).set_recv_buffer_size(RECV_BUFFER) {
            log::warn!("call: the socket keeps its small receive buffer: {e}");
        }
        let mut encoder = Encoder::new(RATE, Channels::Mono, Application::Voip)
            .map_err(|e| format!("Could not start the Opus encoder: {e}"))?;
        let bits = setup.bitrate_kbps.clamp(32, 510) as i32 * 1000;
        encoder
            .set_bitrate(Bitrate::Bits(bits))
            .map_err(|e| format!("Could not set the bitrate: {e}"))?;
        let mut rtc = Rtc::builder()
            .clear_codecs()
            .enable_opus(true, false)
            .enable_vp8(true)
            .set_stats_interval(Some(Duration::from_secs(2)))
            // As it is, not str0m's mean of the last 3 s (its default): with the mean, a share kept sending too much for that
            // long when its link got slower. `Follow` drops at once and climbs slowly.
            .enable_bwe(Some(Rate::kbps(BWE_START_KBPS)))
            .set_bwe_smoothing(false)
            .set_extension(
                layers::DD_EXTENSION_ID,
                Extension::with_serializer(dd::URI, dd::Serializer),
            )
            .build(Instant::now());
        // One audio m-line both ways, as the browser's addTrack makes. Others' voices come on m-lines the SFU adds.
        // One send-only video m-line for my own share, as the web's: an offer with a video m-line also gets others'
        // screens, on m-lines the SFU adds (ADR 0009).
        let mut change = rtc.sdp_api();
        let mid = change.add_media(MediaKind::Audio, Direction::SendRecv, None, None, None);
        let video_mid = change.add_media(MediaKind::Video, Direction::SendOnly, None, None, None);
        // The second audio m-line is my share's sound, and gets us others' (ADR 0021).
        let sound_mid = setup
            .share_sound
            .then(|| change.add_media(MediaKind::Audio, Direction::SendOnly, None, None, None));
        let (offer, pending) = change.apply().expect("adding media is a change");
        emit(VoiceEvent::Offer(offer.to_sdp_string()));
        Ok(Engine {
            rtc,
            socket,
            routes: vec![],
            mid,
            video_mid,
            sending: None,
            sound_mid,
            sound: None,
            sound_wanted: false,
            epoch: Instant::now(),
            sound_end: 0,
            link_kbps: None,
            share_on: false,
            l1t3: layers::structure(),
            dd_number: 0,
            pending: Some(pending),
            answered: None,
            connected: false,
            ice_lost: None,
            restart_asked: None,
            route_check: Instant::now() + ROUTE_EVERY,
            sfu_heard: Instant::now(),
            local_ip: os_local_ip,
            muted: false,
            deafened: false,
            listen: false,
            muted_speech: MutedSpeech::default(),
            muted_shown: false,
            devices,
            names: (setup.input, setup.output),
            input: Some(input),
            output: Some(output),
            reopen: Instant::now(),
            devices_shown: "",
            encoder,
            echo: Echo::new(setup.echo, echo::late()),
            capture: {
                let worker = match setup.denoise {
                    crate::settings::Denoise::Rnnoise => rnnoise,
                    _ => deep_filter,
                };
                let mut c = Capture::new(setup.denoise, denoiser, worker, Late::default());
                if let Some(g) = setup.gate_db {
                    c.set_gate(g);
                }
                c
            },
            captured: vec![],
            frames: 0,
            peers: HashMap::new(),
            volumes: setup.volumes,
            me: Speaking::default(),
            meter: None,
            hear: false,
            heard: vec![],
            limiter: Limiter::default(),
            shown: (false, vec![]),
            video,
            watching: HashSet::new(),
            video_mids: HashMap::new(),
            gaps: HashSet::new(),
            asked: HashMap::new(),
            trouble: HashMap::new(),
            struggling: HashSet::new(),
            seen: HashMap::new(),
            seen_at: Instant::now(),
            packets: HashMap::new(),
            links: vec![],
            emit,
        })
    }

    fn run(&mut self, cmds: Receiver<VoiceCmd>) -> Result<(), &'static str> {
        let mut buf = vec![0; 2000];
        let mut tick = Instant::now() + TICK;
        loop {
            loop {
                match cmds.try_recv() {
                    Ok(VoiceCmd::Stop) | Err(TryRecvError::Disconnected) => return Ok(()),
                    Ok(c) => self.command(c)?,
                    Err(TryRecvError::Empty) => break,
                }
            }
            let timeout = self.poll()?;
            let wait = timeout
                .min(tick)
                .saturating_duration_since(Instant::now())
                .clamp(
                    Duration::from_millis(1),
                    if self.sending.is_some() {
                        SHARE_WAIT
                    } else {
                        TICK
                    },
                );
            self.socket.set_read_timeout(Some(wait)).map_err(|_| LOST)?;
            match self.socket.recv_from(&mut buf) {
                Ok((n, source)) => self.receive(&buf[..n], source),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                // A port unreachable after a send comes back as an error on Linux; ICE copes.
                Err(_) => {}
            }
            while let Ok(need) = self.video.needs.try_recv() {
                self.need_keyframe(&need.user_id, need.broken);
            }
            self.send_share();
            self.send_sound();
            let now = Instant::now();
            self.rtc
                .handle_input(Input::Timeout(now))
                .map_err(|_| LOST)?;
            if now >= tick {
                self.check_devices();
                self.tick();
                self.struggle();
                tick += TICK;
                if tick < now {
                    tick = now + TICK; // fell behind: skip, do not burst
                }
            }
            if !self.connected && self.answered.is_some_and(|t| t.elapsed() > CONNECT_TIMEOUT) {
                return Err(NO_CONNECT);
            }
            if self.watch_ice(Instant::now()) {
                (self.emit)(VoiceEvent::Lost);
                return Ok(());
            }
        }
    }

    fn command(&mut self, cmd: VoiceCmd) -> Result<(), &'static str> {
        match cmd {
            VoiceCmd::Answer(sdp) => {
                let pending = self.pending.take().ok_or(LOST)?;
                let answer = SdpAnswer::from_sdp_string(&sdp).map_err(|_| LOST)?;
                self.rtc
                    .sdp_api()
                    .accept_answer(pending, answer)
                    .map_err(|_| LOST)?;
                self.add_routes(&sdp)?;
                self.answered = Some(Instant::now());
            }
            VoiceCmd::Offer(sdp) => {
                let offer = SdpOffer::from_sdp_string(&sdp).map_err(|_| LOST)?;
                let answer = self.rtc.sdp_api().accept_offer(offer).map_err(|_| LOST)?;
                (self.emit)(VoiceEvent::Answer(answer.to_sdp_string()));
            }
            VoiceCmd::Muted(m) => self.muted = m,
            VoiceCmd::Deafened(d) => self.deafened = d,
            VoiceCmd::Listen(on) => {
                self.listen = on;
                if !on {
                    self.show_muted(false);
                }
            }
            VoiceCmd::Meter(on) => self.meter = on.then(Meter::default),
            VoiceCmd::Hear(on) => (self.hear, self.heard) = (on, vec![]),
            VoiceCmd::Volume { user_id, percent } => {
                self.volumes.insert(user_id, percent);
            }
            VoiceCmd::Watch { user_id, on } => {
                if on {
                    self.watching.insert(user_id.clone());
                } else {
                    self.watching.remove(&user_id);
                    self.trouble.remove(&user_id);
                    self.seen.remove(&user_id);
                }
                self.video.watch(user_id, on);
            }
            VoiceCmd::Share(Some(setup)) => {
                // While watched, str0m probes for room for the share's own bitrate.
                let sound = setup.sound && setup.active && self.sound_mid.is_some();
                if sound != self.sound_wanted {
                    self.set_sound(sound);
                }
                let want = VOICE_KBPS
                    + u64::from(self.sound_kbps())
                    + if setup.active {
                        u64::from(setup.kbps)
                    } else {
                        0
                    };
                let on = setup.active && !self.sending.as_ref().is_some_and(|_| self.share_on);
                self.share_on = setup.active;
                self.rtc.bwe().set_bitrate(Rate::ZERO, Rate::kbps(want));
                if on {
                    // The encoder starts: the estimate starts again from the share's own bitrate.
                    self.rtc.bwe().reset(Rate::kbps(want));
                    self.link_kbps = None;
                }
                match &self.sending {
                    Some(s) => {
                        s.set(setup);
                        s.link(share_link(self.link_kbps, sound));
                    }
                    None => {
                        let s = Sending::start(self.devices.screen(setup.source), setup);
                        s.link(share_link(self.link_kbps, sound));
                        self.sending = Some(s);
                    }
                }
            }
            VoiceCmd::Share(None) => {
                (self.sending, self.share_on) = (None, false);
                self.set_sound(false);
                self.rtc
                    .bwe()
                    .set_bitrate(Rate::ZERO, Rate::kbps(VOICE_KBPS));
            }
            VoiceCmd::ShareSize {
                user_id,
                width,
                height,
            } => self.video.size(user_id, width, height),
            VoiceCmd::Start { .. } | VoiceCmd::Stop => {}
        }
        Ok(())
    }

    /// A host candidate for our side towards each SFU address in the answer, found by asking the OS which local
    /// address it would use. The SFU learns our public address from the ICE checks themselves.
    fn add_routes(&mut self, answer: &str) -> Result<(), &'static str> {
        let port = self.socket.local_addr().map_err(|_| LOST)?.port();
        for remote in sfu_addresses(answer)
            .into_iter()
            .filter(SocketAddr::is_ipv4)
        {
            let Some(ip) = (self.local_ip)(remote) else {
                continue;
            };
            let local = SocketAddr::new(ip, port);
            if let Ok(c) = Candidate::host(local, "udp") {
                self.rtc.add_local_candidate(c);
                self.routes.push((remote, local));
            }
        }
        if self.routes.is_empty() {
            return Err(NO_CONNECT);
        }
        Ok(())
    }

    /// Asks for an ICE restart (`VoiceEvent::RestartIce`) when the network changed or while the media is down, again
    /// every `RESTART_RETRY`. True once the media has been down for `RESTART_GIVE_UP`: the call is lost.
    fn watch_ice(&mut self, now: Instant) -> bool {
        if now >= self.route_check {
            self.route_check = now + ROUTE_EVERY;
            // A new network: ask now, even while ICE still looks connected.
            if self.reroute() {
                (self.emit)(VoiceEvent::RestartIce);
                self.restart_asked = Some(now);
            }
        }
        // str0m says Disconnected only after about 20 s, later than the SFU gives up on us, so silence counts first.
        let silent = (self.connected && now.saturating_duration_since(self.sfu_heard) >= SILENT)
            .then_some(self.sfu_heard);
        let Some(lost) = self.ice_lost.or(silent) else {
            return false;
        };
        if now.saturating_duration_since(lost) >= RESTART_GIVE_UP {
            return true;
        }
        if self
            .restart_asked
            .is_none_or(|t| now.saturating_duration_since(t) >= RESTART_RETRY)
        {
            (self.emit)(VoiceEvent::RestartIce);
            self.restart_asked = Some(now);
        }
        false
    }

    /// The socket is bound to 0.0.0.0, so it outlives a network change, but the local address towards the SFU moves
    /// (Wi-Fi to cable, a VPN). A moved route gets a host candidate on the new address, which an ICE restart then
    /// checks. True if a route moved.
    fn reroute(&mut self) -> bool {
        let mut moved = false;
        for i in 0..self.routes.len() {
            let (remote, local) = self.routes[i];
            let Some(ip) = (self.local_ip)(remote).filter(|ip| *ip != local.ip()) else {
                continue;
            };
            let local = SocketAddr::new(ip, local.port());
            if let Ok(c) = Candidate::host(local, "udp") {
                self.rtc.add_local_candidate(c);
            }
            self.routes[i].1 = local;
            moved = true;
        }
        moved
    }

    fn receive(&mut self, data: &[u8], source: SocketAddr) {
        let Some(&(_, destination)) = self
            .routes
            .iter()
            .find(|(r, _)| *r == source)
            .or(self.routes.first())
        else {
            return;
        };
        let Ok(contents) = data.try_into() else {
            return;
        };
        let input = Input::Receive(
            Instant::now(),
            Receive {
                proto: Protocol::Udp,
                source,
                destination,
                contents,
            },
        );
        self.sfu_heard = Instant::now();
        // A stray packet is not an error worth ending the call for.
        let _ = self.rtc.handle_input(input);
    }

    /// Sends what str0m wants sent and handles its events, until its next timeout.
    fn poll(&mut self) -> Result<Instant, &'static str> {
        let mut due = 0;
        loop {
            match self.rtc.poll_output().map_err(|_| LOST)? {
                // str0m's pacer gives one packet, then wants the time again at once. A wait on the socket takes a
                // millisecond or more each, so with one between packets a share got no faster than about 3.5 Mbps.
                Output::Timeout(t) => {
                    let now = Instant::now();
                    if t > now || due == MOST_DUE {
                        return Ok(t);
                    }
                    due += 1;
                    self.rtc
                        .handle_input(Input::Timeout(now))
                        .map_err(|_| LOST)?;
                }
                Output::Transmit(t) => {
                    let _ = self.socket.send_to(&t.contents, t.destination);
                }
                Output::Event(Event::Connected) => {
                    self.connected = true;
                    (self.emit)(VoiceEvent::Connected);
                }
                Output::Event(Event::IceConnectionStateChange(state)) => match state {
                    IceConnectionState::Disconnected => {
                        self.ice_lost.get_or_insert_with(Instant::now);
                    }
                    IceConnectionState::Connected | IceConnectionState::Completed => {
                        (self.ice_lost, self.restart_asked) = (None, None);
                    }
                    _ => {}
                },
                Output::Event(Event::MediaData(d)) => {
                    // The SFU labels each forwarded track with the sender's user_id as its MSID stream id.
                    // A screen and its sound have a stream of their own.
                    let Some((kind, stream)) = self
                        .rtc
                        .media(d.mid)
                        .map(|m| (m.kind(), m.stream_id().to_string()))
                        .filter(|(_, s)| !s.is_empty())
                    else {
                        continue;
                    };
                    let shared = stream.strip_suffix(SHARE);
                    if kind == MediaKind::Video {
                        let user = shared.unwrap_or(&stream).to_string();
                        self.screen(user, d.mid, d.contiguous, d.data.to_vec());
                        continue;
                    }
                    let (key, channels) = match shared {
                        Some(user) => (share_key(user), Channels::Stereo),
                        None => (stream, Channels::Mono),
                    };
                    let Some(peer) = self.peer(&key, channels) else {
                        continue;
                    };
                    let rtp = d.time.rebase(Frequency::FORTY_EIGHT_KHZ).numer();
                    peer.heard = Instant::now();
                    peer.jitter.push(peer.heard, rtp, d.data.to_vec());
                }
                // Every 2 s: the call's own round trip and loss, and each person's audio, for the quality icons.
                Output::Event(Event::PeerStats(s)) => {
                    let loss = [s.egress_loss_fraction, s.ingress_loss_fraction]
                        .into_iter()
                        .flatten()
                        .reduce(f32::max);
                    let own = crate::link::Sample {
                        loss_pct: loss.map(|l| l * 100.),
                        jitter_ms: None,
                        rtt_ms: s.rtt.map(|d| d.as_secs_f32() * 1000.),
                        packets: None,
                    };
                    let links = std::mem::take(&mut self.links);
                    (self.emit)(VoiceEvent::Stats { own, links });
                    self.share_figures();
                }
                Output::Event(Event::MediaIngressStats(s))
                    if self
                        .rtc
                        .media(s.mid)
                        .is_some_and(|m| m.kind() == MediaKind::Audio) =>
                {
                    let Some(user) = self
                        .rtc
                        .media(s.mid)
                        .map(|m| m.stream_id().to_string())
                        // A share's sound says nothing about a voice.
                        .filter(|u| !u.is_empty() && !u.ends_with(SHARE))
                    else {
                        continue;
                    };
                    let got = s
                        .packets
                        .saturating_sub(self.packets.insert(s.mid, s.packets).unwrap_or(s.packets));
                    self.links.push((
                        user,
                        crate::link::Sample {
                            // shortcut: str0m's loss is the last receiver report's fraction, not this window's
                            // count; it is shown only over enough packets, as the web does.
                            loss_pct: s
                                .loss
                                .filter(|_| got >= crate::link::MIN_PACKETS)
                                .map(|l| l * 100.),
                            // RTP timestamp units of the 48 kHz Opus clock.
                            jitter_ms: Some(s.jitter as f32 / 48.),
                            rtt_ms: None,
                            packets: Some(got),
                        },
                    ));
                }
                Output::Event(Event::MediaIngressStats(s))
                    if s.loss.is_some_and(|l| l > STRUGGLE_LOSS) =>
                {
                    if let Some(user) = self
                        .video_mids
                        .iter()
                        .find(|(_, m)| **m == s.mid)
                        .map(|(u, _)| u.clone())
                    {
                        self.trouble.insert(user, Instant::now());
                    }
                }
                // Only while str0m can measure: without feedback the share keeps its own bitrate, as before BWE.
                Output::Event(Event::EgressBitrateEstimate(BweKind::Twcc {
                    estimate,
                    can_probe,
                })) => {
                    self.link_kbps = can_probe.then(|| (estimate.as_u64() / 1000) as u32);
                    if let Some(s) = &self.sending {
                        s.link(share_link(self.link_kbps, self.sound_wanted));
                    }
                }
                Output::Event(Event::KeyframeRequest(r)) if r.mid == self.video_mid => {
                    if let Some(s) = &self.sending {
                        s.keyframe();
                    }
                }
                Output::Event(_) => {}
            }
        }
    }

    /// What my share's threads made: frames go out on my video m-line, the rest to the model.
    fn send_share(&mut self) {
        let Some(s) = &self.sending else {
            return;
        };
        let outs: Vec<Out> = s.out.try_iter().collect();
        for o in outs {
            match o {
                Out::Frame {
                    data,
                    rtp,
                    since_key,
                    at,
                } => {
                    let Some(w) = self.rtc.writer(self.video_mid) else {
                        continue;
                    };
                    let Some(pt) = w
                        .payload_params()
                        .find(|p| p.spec().codec == Codec::Vp8)
                        .map(|p| p.pt())
                    else {
                        continue;
                    };
                    let time = MediaTime::new(rtp, Frequency::NINETY_KHZ);
                    // Each frame's temporal layer, for the SFU; dropped where the SFU did not take the extension.
                    let dd = layers::descriptor(&self.l1t3, self.dd_number, since_key);
                    self.dd_number = self.dd_number.wrapping_add(1);
                    let _ = w.user_extension_value(dd).write(pt, at, time, data);
                }
                Out::Open => (self.emit)(VoiceEvent::ShareOpen),
                Out::Figures {
                    width,
                    height,
                    fps,
                    kbps,
                } => (self.emit)(VoiceEvent::ShareFigures {
                    width,
                    height,
                    fps,
                    kbps,
                }),
                Out::Ended(why) => {
                    self.sending = None;
                    self.set_sound(false);
                    (self.emit)(VoiceEvent::ShareEnded(why));
                    return;
                }
            }
        }
    }

    /// What my share's sound takes of the upload now (kbps).
    fn sound_kbps(&self) -> u32 {
        if self.sound_wanted { sound::KBPS } else { 0 }
    }

    /// Starts or stops the capture of my share's sound.
    fn set_sound(&mut self, on: bool) {
        self.sound_wanted = on;
        if let Some(s) = self.sound.take() {
            self.sound_end = s.end();
        }
        if on {
            let source = self.devices.share_sound();
            self.sound = sound::Sending::new(source, self.epoch, self.sound_end);
        }
    }

    /// What was captured of my share's sound since the last time goes out.
    fn send_sound(&mut self) {
        let (Some(s), Some(mid)) = (&mut self.sound, self.sound_mid) else {
            return;
        };
        if !s.alive() {
            self.set_sound(false);
            (self.emit)(VoiceEvent::ShareSoundLost);
            return;
        }
        for p in s.packets(Instant::now()) {
            let Some(w) = self.rtc.writer(mid) else {
                return;
            };
            let Some(pt) = w
                .payload_params()
                .find(|p| p.spec().codec == Codec::Opus)
                .map(|p| p.pt())
            else {
                return;
            };
            let time = MediaTime::new(p.rtp, Frequency::FORTY_EIGHT_KHZ);
            let _ = w.write(pt, p.at, time, p.data);
        }
    }

    /// A VP8 frame of `user`'s screen: to the decoder while watched. A frame dropped because the decoder is behind
    /// breaks the ones after it, so the next goes with `gap` and a keyframe is asked for.
    fn screen(&mut self, user: String, mid: Mid, contiguous: bool, data: Vec<u8>) {
        if !self.watching.contains(&user) {
            return;
        }
        self.video_mids.insert(user.clone(), mid);
        let seen = self.seen.entry(user.clone()).or_default();
        (seen.frames, seen.bytes) = (seen.frames + 1, seen.bytes + data.len());
        if let Some(size) = vp8_size(&data) {
            seen.size = size;
        }
        let gap = self.gaps.remove(&user) || !contiguous;
        if !self.video.frame(user.clone(), data, gap) {
            self.gaps.insert(user.clone());
            self.need_keyframe(&user, true);
        }
    }

    /// What each watched share brought since the last time, as the web's tile reads it from `getStats`.
    fn share_figures(&mut self) {
        let secs = self.seen_at.elapsed().as_secs_f32().max(0.001);
        self.seen_at = Instant::now();
        for (user, s) in &mut self.seen {
            let (width, height) = s.size;
            if width > 0 {
                (self.emit)(VoiceEvent::ShareSeen {
                    user_id: user.clone(),
                    width,
                    height,
                    fps: s.frames as f32 / secs,
                    kbps: s.bytes as f32 * 8. / secs / 1000.,
                });
            }
            (s.frames, s.bytes) = (0, 0);
        }
    }

    /// Asks `user` for a keyframe through the SFU, at most once a `KEYFRAME_EVERY`. `broken` counts as struggling.
    fn need_keyframe(&mut self, user: &str, broken: bool) {
        if broken {
            self.trouble.insert(user.into(), Instant::now());
        }
        if self
            .asked
            .get(user)
            .is_some_and(|t| t.elapsed() < KEYFRAME_EVERY)
        {
            return;
        }
        let Some(&mid) = self.video_mids.get(user) else {
            return;
        };
        if let Some(mut w) = self.rtc.writer(mid)
            && w.request_keyframe(None, KeyframeRequestKind::Pli).is_ok()
        {
            self.asked.insert(user.into(), Instant::now());
        }
    }

    /// Tells the model which watched shares struggle, when that changes.
    fn struggle(&mut self) {
        let now: HashSet<String> = self
            .trouble
            .iter()
            .filter(|(u, t)| self.watching.contains(*u) && t.elapsed() < STRUGGLE_FOR)
            .map(|(u, _)| u.clone())
            .collect();
        for user in now.symmetric_difference(&self.struggling) {
            (self.emit)(VoiceEvent::Struggling {
                user_id: user.clone(),
                on: now.contains(user),
            });
        }
        self.struggling = now;
    }

    fn peer(&mut self, key: &str, channels: Channels) -> Option<&mut Peer> {
        if !self.peers.contains_key(key) {
            let decoder = Decoder::new(RATE, channels).ok()?;
            let peer = Peer::new(decoder, channels as usize);
            self.peers.insert(key.to_string(), peer);
        }
        self.peers.get_mut(key)
    }

    /// Notices a lost device, and opens it again (the saved one, else the default) every `REOPEN` until it is back.
    fn check_devices(&mut self) {
        if self.input.as_ref().is_some_and(|i| !i.alive()) {
            (self.input, self.reopen) = (None, Instant::now() + REOPEN);
        }
        if self.output.as_ref().is_some_and(|o| !o.alive()) {
            (self.output, self.reopen) = (None, Instant::now() + REOPEN);
        }
        if (self.input.is_none() || self.output.is_none()) && Instant::now() >= self.reopen {
            let (d, (mic, speakers)) = (self.devices, &self.names);
            if self.input.is_none() {
                self.input = d.input(mic.as_deref()).or_else(|_| d.input(None)).ok();
            }
            if self.output.is_none() {
                self.output = d
                    .output(speakers.as_deref())
                    .or_else(|_| d.output(None))
                    .ok();
            }
            self.reopen = Instant::now() + REOPEN;
        }
        let text = match (self.input.is_none(), self.output.is_none()) {
            (true, true) => BOTH_LOST,
            (true, false) => MIC_LOST,
            (false, true) => SPEAKERS_LOST,
            (false, false) => "",
        };
        if text != self.devices_shown {
            self.devices_shown = text;
            (self.emit)(VoiceEvent::Devices(text.into()));
        }
    }

    /// 20 ms: play one frame of everyone, send what was captured, tell the model who speaks.
    fn tick(&mut self) {
        let now = Instant::now();
        forget_quiet(&mut self.peers, now);
        let mut mix = [0f32; FRAME];
        let mut pcm = [0f32; FRAME];
        let mut speaking = vec![];
        // The sound of watched shares, in stereo; none while no share has any.
        let mut shared: Option<[f32; FRAME * 2]> = None;
        for (id, p) in &mut self.peers {
            if p.channels == 2 {
                let mut pcm = [0f32; FRAME * 2];
                p.play(now, &mut pcm);
                let volume = self.volumes.get(id).copied().unwrap_or(100.0);
                let out = shared.get_or_insert([0f32; FRAME * 2]);
                mix_into(out, &pcm, volume_to_gain(volume));
                continue;
            }
            p.play(now, &mut pcm);
            if p.speaking.update(rms(&pcm)) {
                speaking.push(id.clone());
            }
            let volume = self.volumes.get(id).copied().unwrap_or(100.0);
            mix_into(&mut mix, &pcm, volume_to_gain(volume));
        }
        self.limiter.process(&mut mix);
        if self.deafened || self.output.is_none() {
            mix.fill(0.0);
            shared = None;
        }
        // The shares beside the voices, which stay in the middle. The limiter is the voices' alone: a share plays as it
        // was sent, and only what is past full scale is cut.
        let stereo = shared.map(|mut s| {
            for (f, v) in s.as_chunks_mut::<2>().0.iter_mut().zip(mix) {
                for side in f {
                    *side = (*side + v).clamp(-1.0, 1.0);
                }
            }
            s
        });
        if let Some(s) = &stereo {
            mix.copy_from_slice(&to_mono(s)); // what the echo canceller takes out of the microphone
        }
        if let Some(o) = &mut self.output {
            // The mic test's own voice is left out of the echo canceller's far end, or it would take the voice out.
            let n = self.heard.len().min(FRAME);
            let heard: Vec<f32> = self.heard.drain(..n).collect();
            let mine = if self.deafened { &[][..] } else { &heard };
            match stereo {
                Some(mut out) => {
                    for (f, v) in out.as_chunks_mut::<2>().0.iter_mut().zip(mine) {
                        f.iter_mut().for_each(|s| *s += v);
                    }
                    o.write_stereo(&out);
                }
                None => {
                    let mut out = mix;
                    mix_into(&mut out[..mine.len()], mine, 1.0);
                    o.write(&out);
                }
            }
        }
        // The far end is what went to the speakers: nothing while deafened or without them.
        self.echo.render(&mix);

        if let Some(i) = &mut self.input {
            i.read(&mut self.captured);
        }
        if self.captured.len() > MAX_CAPTURED {
            let extra = self.captured.len() - MAX_CAPTURED;
            self.captured.drain(..extra);
        }
        let mut me = self.shown.0 && !self.muted;
        while self.captured.len() >= FRAME {
            let mut frame: Vec<f32> = self.captured.drain(..FRAME).collect();
            // Mic, echo cancellation, the noise filter, then Opus. The canceller runs while muted too, so it stays in
            // step with the far end; the filter skips the work, as nothing is sent.
            // shortcut: no input gain yet (the web has one).
            if let Some(why) = self.echo.capture(&mut frame) {
                (self.emit)(VoiceEvent::EchoOff(why.into()));
            }
            if let Some(status) = self.capture.process(&mut frame, !self.muted) {
                (self.emit)(VoiceEvent::Filter(status));
            }
            let level = if self.muted { 0.0 } else { rms(&frame) };
            me = self.me.update(level);
            // Only the level of the echo cancelled mic is read while muted: no filter, nothing sent.
            let listening = self.listen && self.muted;
            let heard = if listening { rms(&frame) } else { 0.0 };
            let show = self.muted_speech.update(FRAME_MS, listening, heard);
            self.show_muted(show);
            if self.muted {
                frame.fill(0.0); // not filtered, not sent: silence on the meter and in the mic test
            }
            if let Some(db) = self.meter.as_mut().and_then(|m| m.update(&frame)) {
                (self.emit)(VoiceEvent::Level(db));
            }
            if self.hear && self.heard.len() < 4 * FRAME {
                self.heard.extend_from_slice(&frame);
            }
            self.send(&frame);
        }

        speaking.sort();
        if self.shown != (me, speaking.clone()) {
            self.shown = (me, speaking.clone());
            (self.emit)(VoiceEvent::Speaking {
                me,
                peers: speaking,
            });
        }
    }

    fn show_muted(&mut self, show: bool) {
        if show != self.muted_shown {
            self.muted_shown = show;
            (self.emit)(VoiceEvent::MutedSpeech(show));
        }
    }

    fn send(&mut self, frame: &[f32]) {
        let time = MediaTime::new(self.frames * FRAME as u64, Frequency::FORTY_EIGHT_KHZ);
        self.frames += 1;
        if self.muted || !self.connected {
            return;
        }
        let mut out = [0u8; 1500];
        let Ok(n) = self.encoder.encode_float(frame, &mut out) else {
            return;
        };
        let Some(writer) = self.rtc.writer(self.mid) else {
            return;
        };
        let Some(pt) = writer
            .payload_params()
            .find(|p| p.spec().codec == Codec::Opus)
            .map(|p| p.pt())
        else {
            return;
        };
        let _ = writer.write(pt, Instant::now(), time, out[..n].to_vec());
    }
}

/// The upload estimate as my share's picture may use it: without what its sound takes.
fn share_link(link_kbps: Option<u32>, sound: bool) -> Option<u32> {
    let sound = if sound { sound::KBPS } else { 0 };
    link_kbps.map(|k| k.saturating_sub(sound))
}

/// A watched share's video since the last figures: frames, bytes, and the size its last keyframe gave.
#[derive(Default)]
struct Seen {
    frames: u32,
    bytes: usize,
    size: (u32, u32),
}

/// A VP8 keyframe's width and height (RFC 6386 section 9.1: the 3-byte tag with bit 0 clear, the start code, then
/// 14 bits each); none for an interframe.
pub fn vp8_size(f: &[u8]) -> Option<(u32, u32)> {
    if f.len() < 10 || f[0] & 1 != 0 || f[3..6] != [0x9d, 0x01, 0x2a] {
        return None;
    }
    let dim = |i: usize| u32::from(u16::from_le_bytes([f[i], f[i + 1]]) & 0x3fff);
    Some((dim(6), dim(8)))
}

/// The receive buffer asked of the system for the call's socket. A sharp picture of a whole screen comes as a burst of a
/// few hundred KB; the default (64 KB on Windows, about 100 KB of packets on Linux) loses some of it, and the server
/// then sends this viewer fewer pictures (ADR 0016). Linux gives no more than its `net.core.rmem_max`.
const RECV_BUFFER: usize = 1 << 20;

/// The local address the OS would send from towards `remote`: connecting a UDP socket sends nothing, it only picks the
/// route. `None` without one (no network).
fn os_local_ip(remote: SocketAddr) -> Option<IpAddr> {
    let probe = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    probe.connect(remote).ok()?;
    Some(probe.local_addr().ok()?.ip())
}

/// The UDP addresses in an SDP's `a=candidate` lines.
pub fn sfu_addresses(sdp: &str) -> Vec<SocketAddr> {
    sdp.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.trim().strip_prefix("a=candidate:")?.split(' ').collect();
            if !f.get(2)?.eq_ignore_ascii_case("udp") {
                return None;
            }
            Some(SocketAddr::new(
                f.get(4)?.parse().ok()?,
                f.get(5)?.parse().ok()?,
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::settings::Denoise;

    #[test]
    fn a_keyframe_gives_the_share_size() {
        let mut enc =
            vp8_encoder::Encoder::new(vp8_encoder::EncoderConfig::new(320, 180, 30, 500_000))
                .unwrap();
        let grey = vec![128; 320 * 180 * 3 / 2];
        let pic = vp8_encoder::Picture::from_i420(&grey, 320, 180).unwrap();
        let key = enc.encode(&pic, true).unwrap().unwrap().data;
        assert_eq!(vp8_size(&key), Some((320, 180)));
        let next = enc.encode(&pic, false).unwrap().unwrap().data;
        assert_eq!(vp8_size(&next), None, "an interframe");
        assert_eq!(vp8_size(&[0; 4]), None);
    }

    /// A sender on 10 ms packets plays whole: two packets a turn, no 10 ms holes (ADR 0014's blocker).
    #[test]
    fn ten_ms_packets_play_without_holes() {
        let mut peer = Peer::new(Decoder::new(RATE, Channels::Mono).unwrap(), 1);
        peer.jitter = Jitter::Adaptive(Default::default());
        peer.quiet.heard(FRAME, false);
        let mut enc = Encoder::new(RATE, Channels::Mono, Application::Voip).unwrap();
        let mut packet = [0u8; 1500];
        let t0 = Instant::now();
        let half = FRAME / 2;
        for f in 0..40u64 {
            let tone: Vec<f32> = (0..half)
                .map(|i| 0.5 * ((f as usize * half + i) as f32 * 0.06).sin())
                .collect();
            let n = enc.encode_float(&tone, &mut packet).unwrap();
            assert_eq!(super::super::jitter::samples(&packet[..n]), Some(half));
            let at = t0 + Duration::from_millis(f * 10);
            peer.jitter.push(at, f * half as u64, packet[..n].to_vec());
        }
        let mut played = vec![];
        let mut pcm = [0f32; FRAME];
        for k in 0..14u64 {
            peer.play(t0 + Duration::from_millis(65 + k * 20), &mut pcm);
            played.extend_from_slice(&pcm);
        }
        let start = played.iter().position(|s| s.abs() > 0.01).unwrap();
        // 12 turns of tone after the start, each 10 ms of it with sound.
        for (i, chunk) in played[start..start + 24 * half]
            .chunks(half)
            .enumerate()
            .skip(1)
        {
            assert!(
                rms(chunk) > 0.1,
                "10 ms chunk {i} is a hole: {}",
                rms(chunk)
            );
        }
    }

    /// A web sender's Opus DTX: in a pause it sends a packet every 400 ms. Each word after a pause plays whole and on
    /// time. 3.0.0 waited out each pause as a late packet, then skipped the next words to catch up.
    #[test]
    fn a_dtx_sender_is_heard_whole_and_on_time_after_each_pause() {
        const MS: usize = 48;
        // Three times: 1 s of silence, then 600 ms of syllables, each a loud 100 ms vowel and a soft 50 ms sound
        // (-47 dBFS, under the speaking threshold, as the end of a word is).
        let cycle = 1600 * MS;
        let source: Vec<f32> = (0..3 * cycle + 1000 * MS)
            .map(|i| {
                let (pos, t) = (i % cycle, i as f32 / RATE as f32);
                if i >= 3 * cycle || pos < 1000 * MS {
                    return 0.0;
                }
                let syl = (pos - 1000 * MS) % (150 * MS);
                if syl < 100 * MS {
                    let env = (std::f32::consts::PI * syl as f32 / (100 * MS) as f32).sin();
                    0.3 * env * (std::f32::consts::TAU * 220.0 * t).sin()
                } else {
                    0.006 * (std::f32::consts::TAU * 3000.0 * t).sin()
                }
            })
            .collect();
        let mut enc = Encoder::new(RATE, Channels::Mono, Application::Voip).unwrap();
        enc.set_dtx(true).unwrap();
        let mut packet = [0u8; 1500];
        // As WebRTC sends them: a DTX frame (1 or 2 bytes) goes only once in 20.
        let mut packets = vec![];
        let mut dtx_run = 0;
        for (f, frame) in source.as_chunks::<FRAME>().0.iter().enumerate() {
            let n = enc.encode_float(frame, &mut packet).unwrap();
            dtx_run = if n <= 2 { dtx_run + 1 } else { 0 };
            if dtx_run % 20 <= 1 {
                packets.push((f, packet[..n].to_vec()));
            }
        }
        assert!(
            packets.len() < source.len() / FRAME - 60,
            "DTX left the pauses out"
        );

        let mut peer = Peer::new(Decoder::new(RATE, Channels::Mono).unwrap(), 1);
        peer.jitter = Jitter::Adaptive(Default::default());
        let t0 = Instant::now();
        let ms = |m: usize| t0 + Duration::from_millis(m as u64);
        let mut played = vec![];
        let mut pcm = [0f32; FRAME];
        let mut sent = packets.iter().peekable();
        // 30 ms from sender to here; a turn every 20 ms, 7 ms after the sender's.
        for turn in 0..source.len() / FRAME + 20 {
            let now = turn * 20 + 7;
            while let Some((f, p)) = sent.next_if(|(f, _)| f * 20 + 30 <= now) {
                peer.jitter
                    .push(ms(f * 20 + 30), (f * FRAME) as u64, p.clone());
            }
            peer.play(ms(now), &mut pcm);
            played.extend_from_slice(&pcm);
        }

        // 20 ms with a vowel in it, by the ms it starts at (output times are the turns').
        let loud = |x: &[f32], offset: usize| -> Vec<usize> {
            x.chunks(FRAME)
                .enumerate()
                .filter(|(_, c)| rms(c) > 0.05)
                .map(|(i, _)| i * 20 + offset)
                .collect()
        };
        let (src, out) = (loud(&source, 0), loud(&played, 7));
        for k in 0..3 {
            let start = k * 1600 + 1000;
            let src: Vec<_> = src
                .iter()
                .filter(|&&t| (start..start + 600).contains(&t))
                .collect();
            let out: Vec<_> = out
                .iter()
                .filter(|&&t| (start..start + 1000).contains(&t))
                .collect();
            let late = *out[0] - *src[0];
            assert!(
                late <= 30 + jitter::START_TARGET_MS as usize + 40,
                "word {k} plays {late} ms after it was said"
            );
            assert!(
                out.len() + 1 >= src.len(),
                "word {k}: {} of {} vowel turns played",
                out.len(),
                src.len()
            );
        }
    }

    #[test]
    fn a_person_not_heard_for_a_while_is_forgotten() {
        let t = Instant::now();
        let peer = |heard| Peer {
            heard,
            ..Peer::new(Decoder::new(RATE, Channels::Mono).unwrap(), 1)
        };
        let mut peers = HashMap::from([
            ("gone".to_string(), peer(t)),
            ("here".to_string(), peer(t + PEER_IDLE)),
        ]);
        forget_quiet(&mut peers, t + PEER_IDLE + Duration::from_millis(20));
        assert_eq!(peers.keys().collect::<Vec<_>>(), ["here"]);
    }

    /// Devices that can be unplugged (`mic` and `speakers` false) and refuse to open (`refuse`). Each open is logged.
    #[derive(Default)]
    struct Fake {
        played: Arc<Mutex<Vec<f32>>>,
        mic: Arc<AtomicBool>,
        speakers: Arc<AtomicBool>,
        refuse: AtomicBool,
        opened: Mutex<Vec<String>>,
    }

    struct Mic(Arc<AtomicBool>);
    impl AudioInput for Mic {
        fn read(&mut self, out: &mut Vec<f32>) {
            out.extend((0..FRAME).map(|i| 0.1 * (i as f32 * 0.05).sin()));
        }
        fn alive(&self) -> bool {
            self.0.load(Ordering::Relaxed)
        }
    }

    struct Speakers(Arc<Mutex<Vec<f32>>>, Arc<AtomicBool>);
    impl AudioOutput for Speakers {
        fn write(&mut self, samples: &[f32]) {
            self.0.lock().unwrap().extend_from_slice(samples);
        }
        fn alive(&self) -> bool {
            self.1.load(Ordering::Relaxed)
        }
    }

    impl Fake {
        fn open(&self, what: &str, name: Option<&str>) -> Result<(), String> {
            let name = name.unwrap_or("default");
            self.opened.lock().unwrap().push(format!("{what} {name}"));
            if self.refuse.load(Ordering::Relaxed) {
                return Err("No microphone was found.".into());
            }
            Ok(())
        }
    }

    impl AudioDevices for Fake {
        fn input(&self, name: Option<&str>) -> Result<Box<dyn AudioInput>, String> {
            self.open("mic", name)?;
            self.mic.store(true, Ordering::Relaxed);
            Ok(Box::new(Mic(self.mic.clone())))
        }
        fn output(&self, name: Option<&str>) -> Result<Box<dyn AudioOutput>, String> {
            self.open("speakers", name)?;
            self.speakers.store(true, Ordering::Relaxed);
            Ok(Box::new(Speakers(
                self.played.clone(),
                self.speakers.clone(),
            )))
        }
    }

    fn engine<'a>(fake: &'a Fake, emit: &'a dyn Fn(VoiceEvent)) -> Engine<'a> {
        let setup = Setup {
            bitrate_kbps: 64,
            denoise: Denoise::Off,
            echo: true,
            input: Some("USB mic".into()),
            output: Some("Headset".into()),
            ..Setup::default()
        };
        let (_, denoiser) = std::sync::mpsc::channel();
        let e = Engine::new(fake, setup, denoiser, Video::start(|_| {}), emit);
        e.unwrap_or_else(|_| panic!("the engine starts"))
    }

    /// The mic test plays what is sent, outside the echo canceller's far end; the meter says its level every 100 ms
    /// while on, and silence while muted.
    #[test]
    fn the_mic_test_is_heard_and_metered() {
        let fake = Fake::default();
        let levels = Mutex::new(vec![]);
        let emit = |ev| {
            if let VoiceEvent::Level(db) = ev {
                levels.lock().unwrap().push(db);
            }
        };
        let mut e = engine(&fake, &emit);
        e.tick();
        assert!(levels.lock().unwrap().is_empty(), "no meter until asked");
        e.command(VoiceCmd::Meter(true)).unwrap();
        e.command(VoiceCmd::Hear(true)).unwrap();
        for _ in 0..10 {
            e.tick();
        }
        let played = fake.played.lock().unwrap().clone();
        assert!(rms(&played[5 * FRAME..]) > 0.01, "my voice is played");
        assert!(
            e.echo.far.iter().all(|s| *s == 0.0),
            "and is not the far end"
        );
        let got = levels.lock().unwrap().clone();
        assert_eq!(got.len(), 2, "every fifth frame: {got:?}");
        assert!(got.iter().all(|db| *db > -60.0 && *db < 0.0), "{got:?}");

        e.command(VoiceCmd::Muted(true)).unwrap();
        for _ in 0..5 {
            e.tick();
        }
        assert_eq!(
            levels.lock().unwrap().last(),
            Some(&-100.0),
            "muted is silent"
        );
        e.command(VoiceCmd::Hear(false)).unwrap();
        e.command(VoiceCmd::Meter(false)).unwrap();
        for _ in 0..5 {
            e.tick();
        }
        assert_eq!(levels.lock().unwrap().len(), 3);
    }

    /// Talking while muted with `Listen` on says so once after the grace and half a second, and again only after the
    /// cool down; `Listen(false)` takes it away. Without `Listen` the muted mic is not read.
    #[test]
    fn speech_while_muted_is_noticed_only_when_listening() {
        let fake = Fake::default();
        let seen = Mutex::new(vec![]);
        let emit = |ev| {
            if let VoiceEvent::MutedSpeech(on) = ev {
                seen.lock().unwrap().push(on);
            }
        };
        let mut e = engine(&fake, &emit);
        e.command(VoiceCmd::Muted(true)).unwrap();
        for _ in 0..200 {
            e.tick();
        }
        assert!(seen.lock().unwrap().is_empty(), "not listening");
        e.command(VoiceCmd::Listen(true)).unwrap();
        let frames = |ms: u64| ms / FRAME_MS;
        for _ in 0..frames(MutedSpeech::GRACE_MS + MutedSpeech::SUSTAIN_MS) {
            e.tick();
        }
        assert!(
            seen.lock().unwrap().is_empty(),
            "not before the grace and half a second"
        );
        e.tick();
        e.tick();
        assert_eq!(*seen.lock().unwrap(), [true]);
        for _ in 0..frames(MutedSpeech::SHOW_MS) {
            e.tick();
        }
        assert_eq!(*seen.lock().unwrap(), [true, false], "shown for SHOW_MS");
        for _ in 0..frames(10_000) {
            e.tick();
        }
        assert_eq!(seen.lock().unwrap().len(), 2, "the cool down");
        e.command(VoiceCmd::Muted(false)).unwrap();
        e.command(VoiceCmd::Listen(false)).unwrap();
        assert_eq!(
            seen.lock().unwrap().len(),
            2,
            "nothing shown, nothing to take away"
        );
    }

    /// What goes to the speakers is, sample for sample, what the echo canceller gets as its far end: someone's
    /// voice at their volume after the limiter, and silence while deafened.
    #[test]
    fn the_far_end_is_exactly_what_was_played() {
        let fake = Fake::default();
        let emit = |_| {};
        let mut e = engine(&fake, &emit);
        let mut enc = Encoder::new(RATE, Channels::Mono, Application::Voip).unwrap();
        let mut packet = [0u8; 1500];
        // The 2.x buffer: it starts on a count of packets, not on time, and the ticks here come faster than 20 ms.
        e.peer("b", Channels::Mono).unwrap().jitter =
            Jitter::Fixed(super::super::jitter::Fixed::default());
        for f in 0..8u64 {
            let tone: Vec<f32> = (0..FRAME)
                .map(|i| 0.9 * ((f as usize * FRAME + i) as f32 * 0.06).sin())
                .collect();
            let n = enc.encode_float(&tone, &mut packet).unwrap();
            e.peer("b", Channels::Mono).unwrap().jitter.push(
                Instant::now(),
                f * FRAME as u64,
                packet[..n].to_vec(),
            );
        }
        e.volumes.insert("b".into(), 300.0); // loud enough for the limiter to work
        for _ in 0..6 {
            e.tick();
        }
        let played = fake.played.lock().unwrap().clone();
        assert_eq!(played.len(), 6 * FRAME);
        assert_eq!(e.echo.far, played);
        assert!(rms(&played[4 * FRAME..]) > 0.2, "a voice is playing");
        assert!(
            played
                .iter()
                .all(|s| s.abs() <= super::super::mix::Limiter::CEILING + 1e-6)
        );

        e.deafened = true;
        e.tick();
        let played = fake.played.lock().unwrap().clone();
        assert_eq!(e.echo.far, played);
        assert!(played[6 * FRAME..].iter().all(|s| *s == 0.0), "deafened");
    }

    /// An unplugged microphone or speaker set says so, is opened again (the saved one, then the default) without
    /// ending the call, and the notice clears once both are back.
    #[test]
    fn a_lost_device_says_so_and_is_opened_again() {
        let fake = Fake::default();
        let events = RefCell::new(vec![]);
        let emit = |ev| events.borrow_mut().push(ev);
        let mut e = engine(&fake, &emit);
        let devices = |events: &RefCell<Vec<VoiceEvent>>| -> Vec<String> {
            events
                .borrow_mut()
                .drain(..)
                .filter_map(|ev| match ev {
                    VoiceEvent::Devices(t) => Some(t),
                    VoiceEvent::Failed(t) => panic!("the call ended: {t}"),
                    _ => None,
                })
                .collect()
        };
        fake.opened.lock().unwrap().clear();
        e.check_devices();
        assert!(devices(&events).is_empty(), "nothing lost");

        fake.mic.store(false, Ordering::Relaxed);
        fake.refuse.store(true, Ordering::Relaxed);
        e.check_devices();
        assert_eq!(devices(&events), [MIC_LOST]);
        assert!(e.input.is_none());
        assert!(
            fake.opened.lock().unwrap().is_empty(),
            "not at once: after REOPEN"
        );
        e.tick(); // the call goes on without a mic
        assert_eq!(fake.played.lock().unwrap().len(), FRAME);

        e.reopen = Instant::now();
        e.check_devices();
        assert_eq!(*fake.opened.lock().unwrap(), ["mic USB mic", "mic default"]);
        assert!(devices(&events).is_empty(), "still lost: no new notice");
        assert!(e.reopen > Instant::now(), "tried again later");

        fake.speakers.store(false, Ordering::Relaxed);
        e.check_devices();
        assert_eq!(devices(&events), [BOTH_LOST]);

        fake.refuse.store(false, Ordering::Relaxed);
        fake.opened.lock().unwrap().clear();
        e.reopen = Instant::now();
        e.check_devices();
        assert_eq!(
            *fake.opened.lock().unwrap(),
            ["mic USB mic", "speakers Headset"]
        );
        assert_eq!(devices(&events), [""], "cleared");

        fake.speakers.store(false, Ordering::Relaxed);
        e.check_devices();
        assert_eq!(devices(&events), [SPEAKERS_LOST]);
    }

    #[test]
    fn sfu_addresses_from_candidates() {
        let sdp = "v=0\r\na=candidate:1 1 udp 2130706175 127.0.0.1 40000 typ host\r\n\
                   a=candidate:2 1 tcp 1 10.0.0.1 9 typ host\r\na=candidate:3 1 UDP 1 ::1 40001 typ host\r\n";
        assert_eq!(
            sfu_addresses(sdp),
            [
                "127.0.0.1:40000".parse().unwrap(),
                "[::1]:40001".parse().unwrap()
            ]
        );
    }

    /// While ICE is down the engine asks for a restart at once and every `RESTART_RETRY`, and gives up after
    /// `RESTART_GIVE_UP`; ICE connected again stops it.
    #[test]
    fn lost_media_asks_for_restarts_then_gives_up() {
        let fake = Fake::default();
        let asks = Mutex::new(0);
        let emit = |ev| {
            if ev == VoiceEvent::RestartIce {
                *asks.lock().unwrap() += 1;
            }
        };
        let mut e = engine(&fake, &emit);
        let t0 = Instant::now();
        e.route_check = t0 + Duration::from_secs(3600); // routes are another test
        assert!(!e.watch_ice(t0));
        assert_eq!(*asks.lock().unwrap(), 0, "ICE is fine");
        e.ice_lost = Some(t0);
        assert!(!e.watch_ice(t0));
        assert!(!e.watch_ice(t0 + Duration::from_secs(1)));
        assert_eq!(*asks.lock().unwrap(), 1);
        assert!(!e.watch_ice(t0 + RESTART_RETRY));
        assert_eq!(*asks.lock().unwrap(), 2);
        assert!(e.watch_ice(t0 + RESTART_GIVE_UP));

        // Back before the end: no more asks.
        (e.ice_lost, e.restart_asked) = (None, None);
        assert!(!e.watch_ice(t0 + RESTART_GIVE_UP * 2));
        assert_eq!(*asks.lock().unwrap(), 2);
    }

    /// A route to the SFU that moves to another local address (a network change) gets a candidate there and asks for
    /// a restart at once, while ICE still looks connected.
    #[test]
    fn a_moved_route_asks_for_a_restart() {
        let fake = Fake::default();
        let asks = Mutex::new(0);
        let emit = |ev| {
            if ev == VoiceEvent::RestartIce {
                *asks.lock().unwrap() += 1;
            }
        };
        let mut e = engine(&fake, &emit);
        let sfu: SocketAddr = "203.0.113.9:40000".parse().unwrap();
        e.routes = vec![(sfu, "192.168.1.20:5000".parse().unwrap())];
        e.local_ip = |_| Some("192.168.1.20".parse().unwrap());
        let t0 = Instant::now();
        e.route_check = t0;
        assert!(!e.watch_ice(t0));
        assert_eq!(*asks.lock().unwrap(), 0, "same route");

        e.local_ip = |_| Some("10.8.0.2".parse().unwrap());
        assert!(
            !e.watch_ice(t0 + Duration::from_millis(500)),
            "checked once a second"
        );
        assert_eq!(*asks.lock().unwrap(), 0);
        assert!(!e.watch_ice(t0 + ROUTE_EVERY));
        assert_eq!(*asks.lock().unwrap(), 1);
        assert_eq!(e.routes, vec![(sfu, "10.8.0.2:5000".parse().unwrap())]);
        // No network at all: the route stays as it was.
        e.local_ip = |_| None;
        assert!(!e.watch_ice(t0 + ROUTE_EVERY * 2));
        assert_eq!(*asks.lock().unwrap(), 1);
    }

    /// Nothing from the SFU for `SILENT` in a connected call is lost media, long before str0m says Disconnected.
    #[test]
    fn silence_counts_as_lost_media() {
        let fake = Fake::default();
        let asks = Mutex::new(0);
        let emit = |ev| {
            if ev == VoiceEvent::RestartIce {
                *asks.lock().unwrap() += 1;
            }
        };
        let mut e = engine(&fake, &emit);
        let t0 = Instant::now();
        (e.route_check, e.connected, e.sfu_heard) = (t0 + Duration::from_secs(3600), true, t0);
        assert!(!e.watch_ice(t0 + SILENT - Duration::from_millis(1)));
        assert_eq!(
            *asks.lock().unwrap(),
            0,
            "an idle call hears keepalives in time"
        );
        assert!(!e.watch_ice(t0 + SILENT));
        assert_eq!(*asks.lock().unwrap(), 1);
        assert!(
            e.watch_ice(t0 + RESTART_GIVE_UP),
            "counted from the last packet"
        );
        // A packet ends it.
        e.sfu_heard = t0 + RESTART_GIVE_UP;
        assert!(!e.watch_ice(t0 + RESTART_GIVE_UP));
    }
}
