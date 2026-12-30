//! A fake WebRTC client for tests (feature `test-support`): a str0m `Rtc` playing the browser
//! over real loopback UDP, driven by its own thread.
//!
//! Join flow: send [`FakeClient::offer`] to the SFU, pass the answer to
//! [`FakeClient::accept_answer`], and answer each SFU renegotiation offer with
//! [`FakeClient::accept_offer`]. Then [`FakeClient::send_audio`] and inspect
//! [`FakeClient::received`]. [`FakeClient::with_video`] adds a VP8 track
//! ([`FakeClient::send_video`], [`FakeClient::received_video`], keyframe requests both ways), and
//! [`FakeClient::with_share_sound`] a second Opus track on top ([`FakeClient::send_share_sound`]).

pub mod link;

use link::Link;

use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use str0m::change::{SdpAnswer, SdpOffer, SdpPendingOffer};
use str0m::channel::{ChannelConfig, ChannelId, Reliability};
use str0m::format::{Codec, CodecSpec};
pub use str0m::media::MediaKind;
use str0m::media::{Direction, Frequency, KeyframeRequestKind, MediaData, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::rtp::dependency_descriptor::{
    self as dd, DecodeTargetIndication, DependencyDescriptor, ParsedDependencyDescriptor,
    SharedStructure, SharedStructureTemplate,
};
use str0m::rtp::{Extension, RtpWrite};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};
use tokio::sync::Notify;
use tokio::sync::futures::Notified;

/// Every [`FakeClient`]'s steps ([`next_step`]).
static STEPS: Notify = Notify::const_new();

/// The next time any [`FakeClient`] has handled what came to it: what a test waits for changes then.
pub fn next_step() -> Notified<'static> {
    STEPS.notified()
}

/// Opus at 48 kHz, 20 ms frames.
const FRAME: Duration = Duration::from_millis(20);
const FRAME_TICKS: u64 = 960;
/// 64 kbps * 20 ms.
const PAYLOAD_LEN: usize = 160;
/// Video frames go at about 60 a second.
const VIDEO_FRAME: Duration = Duration::from_micros(16_667);

pub struct FakeClient {
    shared: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
    offer: String,
}

struct State {
    rtc: Rtc,
    tag: u64,
    /// Zero of the share's RTP times: they follow the clock, as a real capture's do.
    epoch: Instant,
    send_mid: Mid,
    pending: Option<SdpPendingOffer>,
    /// DTLS is up (str0m's `Event::Connected`, once per session) and ICE is connected now.
    dtls: bool,
    ice: bool,
    connected: bool,
    /// How many times ICE went to connected: an ICE restart that finished adds one.
    ice_connects: usize,
    /// Since when ICE is Disconnected; `None` while it is not.
    ice_lost: Option<Instant>,
    /// When the last datagram reached the current socket.
    heard: Option<Instant>,
    /// The SFU's ICE username fragment in its last SDP: a new one is an ICE restart.
    remote_ufrag: Option<String>,
    /// The address media goes from, and a new socket [`FakeClient::rebind`] made for the driver to take.
    addr: SocketAddr,
    rebind: Option<UdpSocket>,
    /// A rebound socket's address that is not a local candidate yet: it becomes one at the next ICE restart, as a
    /// browser gathers candidates again only then.
    ungathered: Option<SocketAddr>,
    /// The MSID stream id of each incoming m-line, from the SFU's offers.
    streams: HashMap<Mid, String>,
    /// Every incoming m-line negotiated so far, in order (a recycled mid appears again).
    remote_tracks: Vec<(Mid, MediaKind)>,
    to_send: usize,
    next_send: Instant,
    /// Gap between audio packets: [`FRAME`] unless [`FakeClient::set_audio_interval`] changed it.
    audio_interval: Duration,
    sent: Vec<Vec<u8>>,
    /// When each entry of `sent` was written, same order.
    sent_at: Vec<Instant>,
    received: Vec<Vec<u8>>,
    /// When the packet of each entry of `received` reached this client's socket, same order.
    received_at: Vec<Instant>,
    received_video: Vec<Vec<u8>>,
    /// When each entry of `received_video` came out of str0m, same order.
    received_video_at: Vec<Instant>,
    video: Option<VideoOut>,
    sound: Option<SoundOut>,
    received_sound: Vec<Shown>,
    /// [`Shown`] of each entry of `received_video`.
    received_video_shown: Vec<Shown>,
    /// The download is this slow ([`FakeClient::set_download_kbps`]); none for loopback's own speed.
    download: Option<Link>,
    /// Keyframe requests (PLI or FIR) that arrived for the video we send.
    keyframe_requests: usize,
    /// The codec the video goes in.
    codec: Codec,
    /// Packets of [`FakeClient::send_h264_frame`] so far.
    raw_seq: u64,
    /// The pad's data channel, once it is open, and what came on it.
    channel: Option<ChannelId>,
    messages: Vec<Vec<u8>>,
    /// The least and most playout delay in milliseconds that came with each entry of `received_video`.
    delays: Vec<Option<(u64, u64)>>,
}

/// The send side of [`FakeClient::with_video`].
struct VideoOut {
    mid: Mid,
    to_send: usize,
    bytes: usize,
    next_send: Instant,
    sent: u64,
    /// How long a picture is under way before it is written: capture and encoding.
    delay: Duration,
    captured: Vec<Instant>,
    /// Not only the kind of H.264 a share may be in: a game.
    any_h264: bool,
    /// L1T3: each frame's temporal layer goes in a dependency descriptor, as the desktop client sends it.
    layers: Option<SharedStructure>,
}

/// The send side of [`FakeClient::with_share_sound`].
struct SoundOut {
    mid: Mid,
    to_send: usize,
    bytes: usize,
    next_send: Instant,
    captured: Vec<Instant>,
}

/// A frame of a share as a viewer got it.
#[derive(Debug, Clone)]
pub struct Shown {
    pub payload: Vec<u8>,
    /// Its number, from 0, in what the sender sent.
    pub seq: usize,
    /// When it was captured, as the SFU's sender reports say: what a browser lines picture and sound up by. `None` before
    /// the first report.
    pub captured: Option<SystemTime>,
    /// Its RTP time as it came, 32 bits.
    pub rtp: u32,
}

/// What a [`FakeClient`] offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Voice,
    Video,
    ShareSound,
    ShareSoundNoVoice,
    /// Share sound, and H.264 after VP8, as browsers offer it.
    H264,
    /// Share sound and a data channel for a pad.
    Pad,
    /// A game (`SfuHandle::join_game`).
    Game,
}

impl FakeClient {
    /// Bind a loopback UDP socket and prepare an offer for one send-only Opus track.
    pub fn new() -> std::io::Result<Self> {
        Self::build(Shape::Voice)
    }

    /// Like [`new`](Self::new), plus a send-only VP8 video track.
    pub fn with_video() -> std::io::Result<Self> {
        Self::build(Shape::Video)
    }

    /// Like [`with_video`](Self::with_video), plus a second send-only Opus track after it: the share's sound.
    pub fn with_share_sound() -> std::io::Result<Self> {
        Self::build(Shape::ShareSound)
    }

    /// Like [`with_share_sound`](Self::with_share_sound), for a client with no microphone: its voice m-line is inactive.
    pub fn with_share_sound_and_no_voice() -> std::io::Result<Self> {
        Self::build(Shape::ShareSoundNoVoice)
    }

    /// Like [`with_share_sound`](Self::with_share_sound), with H.264 after VP8: an app that can send and show both.
    pub fn with_h264() -> std::io::Result<Self> {
        Self::build(Shape::H264)
    }

    /// Like [`with_share_sound`](Self::with_share_sound), plus a data channel for a gamepad: a person who may play.
    pub fn with_pad() -> std::io::Result<Self> {
        Self::build(Shape::Pad)
    }

    /// A game: H.264 video, its sound, no voice, and the data channel the pad comes on.
    pub fn game() -> std::io::Result<Self> {
        Self::build(Shape::Game)
    }

    fn build(shape: Shape) -> std::io::Result<Self> {
        let video = shape != Shape::Voice;
        let sound = !matches!(shape, Shape::Voice | Shape::Video);
        let pad = matches!(shape, Shape::Pad | Shape::Game);
        static TAG: AtomicU64 = AtomicU64::new(1);
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        let addr = socket.local_addr()?;
        let mut builder = Rtc::builder();
        if pad {
            builder = builder.set_extension(crate::game::PLAYOUT_DELAY_ID, Extension::PlayoutDelay);
        }
        let mut rtc = builder
            .clear_codecs()
            .enable_opus(true, false)
            .enable_vp8(video && shape != Shape::Game)
            .enable_h264(pad || shape == Shape::H264)
            .set_extension(
                crate::room::DD_EXTENSION_ID,
                Extension::with_serializer(dd::URI, dd::Serializer),
            )
            .build(Instant::now());
        let candidate = Candidate::host(addr, "udp").map_err(std::io::Error::other)?;
        rtc.add_local_candidate(candidate);
        let mut change = rtc.sdp_api();
        let voice = if matches!(shape, Shape::ShareSoundNoVoice | Shape::Game) {
            Direction::Inactive
        } else {
            Direction::SendOnly
        };
        let send_mid = change.add_media(MediaKind::Audio, voice, None, None, None);
        let video = video.then(|| VideoOut {
            mid: change.add_media(MediaKind::Video, Direction::SendOnly, None, None, None),
            to_send: 0,
            bytes: 0,
            next_send: Instant::now(),
            sent: 0,
            delay: Duration::ZERO,
            captured: vec![],
            any_h264: shape == Shape::Game,
            layers: None,
        });
        let sound = sound.then(|| SoundOut {
            mid: change.add_media(MediaKind::Audio, Direction::SendOnly, None, None, None),
            to_send: 0,
            bytes: 0,
            next_send: Instant::now(),
            captured: vec![],
        });
        if pad {
            // The pad's own way loses what is late; the game's way to it does not.
            let lossy = shape == Shape::Pad;
            change.add_channel_with_config(ChannelConfig {
                label: crate::game::CHANNEL.into(),
                ordered: !lossy,
                reliability: if lossy {
                    Reliability::MaxRetransmits { retransmits: 0 }
                } else {
                    Reliability::Reliable
                },
                ..Default::default()
            });
        }
        let (offer, pending) = change.apply().expect("adding media is a change");

        let shared = Arc::new(Mutex::new(State {
            rtc,
            tag: TAG.fetch_add(1, Ordering::Relaxed),
            epoch: Instant::now(),
            send_mid,
            pending: Some(pending),
            dtls: false,
            ice: false,
            connected: false,
            ice_connects: 0,
            ice_lost: None,
            heard: None,
            remote_ufrag: None,
            addr,
            rebind: None,
            ungathered: None,
            streams: HashMap::new(),
            remote_tracks: vec![],
            to_send: 0,
            next_send: Instant::now(),
            audio_interval: FRAME,
            sent: vec![],
            sent_at: vec![],
            received: vec![],
            received_at: vec![],
            received_video: vec![],
            received_video_at: vec![],
            video,
            sound,
            received_sound: vec![],
            received_video_shown: vec![],
            download: None,
            keyframe_requests: 0,
            codec: if shape == Shape::Game {
                Codec::H264
            } else {
                Codec::Vp8
            },
            raw_seq: 0,
            channel: None,
            messages: vec![],
            delays: vec![],
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (shared, stop) = (shared.clone(), stop.clone());
            std::thread::spawn(move || drive(socket, shared, stop))
        };
        Ok(FakeClient {
            shared,
            stop,
            thread: Mutex::new(Some(thread)),
            offer: offer.to_sdp_string(),
        })
    }

    /// The initial SDP offer (one send-only Opus track, a VP8 one with video, loopback host candidate).
    pub fn offer(&self) -> &str {
        &self.offer
    }

    /// Apply the SFU's answer to [`offer`](Self::offer).
    pub fn accept_answer(&self, sdp: &str) -> Result<(), String> {
        let answer = SdpAnswer::from_sdp_string(sdp).map_err(|e| e.to_string())?;
        let mut s = self.state();
        let pending = s.pending.take().ok_or("no offer pending")?;
        s.rtc
            .sdp_api()
            .accept_answer(pending, answer)
            .map_err(|e| e.to_string())?;
        s.remote_ufrag = ufrag(sdp);
        Ok(())
    }

    /// Accept an SFU renegotiation offer and return the SDP answer.
    pub fn accept_offer(&self, sdp: &str) -> Result<String, String> {
        let offer = SdpOffer::from_sdp_string(sdp).map_err(|e| e.to_string())?;
        let mut s = self.state();
        let answer = s
            .rtc
            .sdp_api()
            .accept_offer(offer)
            .map_err(|e| e.to_string())?;
        let restart = ufrag(sdp) != s.remote_ufrag;
        s.remote_ufrag = ufrag(sdp);
        s.streams.extend(msids(sdp));
        // An ICE restart gathers again: a rebound socket's address becomes a candidate now. It is not in the answer
        // (no trickle), so the SFU learns it from the checks, as a peer-reflexive candidate.
        if restart && let Some(addr) = s.ungathered.take() {
            let c = Candidate::host(addr, "udp").map_err(|e| e.to_string())?;
            s.rtc.add_local_candidate(c);
        }
        Ok(answer.to_sdp_string())
    }

    /// A network change: media moves to a new socket on a new port and the old one closes, so nothing goes out from
    /// the old address any more. As in a browser, the new address is used only after an ICE restart (an SFU offer with
    /// new ICE credentials, see [`accept_offer`](Self::accept_offer)). Returns the new address.
    pub fn rebind(&self) -> std::io::Result<SocketAddr> {
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        let addr = socket.local_addr()?;
        let mut s = self.state();
        (s.addr, s.rebind, s.ungathered) = (addr, Some(socket), Some(addr));
        Ok(addr)
    }

    /// When the last datagram (media, RTCP, STUN) from the SFU reached this client's socket.
    pub fn last_heard(&self) -> Option<Instant> {
        self.state().heard
    }

    /// Since when ICE is Disconnected, like a browser's `iceConnectionState`; `None` while it is not.
    pub fn ice_lost_since(&self) -> Option<Instant> {
        self.state().ice_lost
    }

    /// Queue `n` Opus-shaped packets, sent at 20 ms pacing once ICE is connected.
    /// Every payload is unique to this client and packet.
    pub fn send_audio(&self, n: usize) {
        self.state().to_send += n;
    }

    /// Send audio packets this far apart instead of every 20 ms (a throughput test). The RTP
    /// timestamp still steps one 20 ms frame per packet.
    pub fn set_audio_interval(&self, interval: Duration) {
        self.state().audio_interval = interval;
    }

    /// Queue `frames` video frames of `bytes` bytes, sent at 60 frames a second once ICE is connected.
    /// Every frame is unique to this client and frame. Panics without [`with_video`](Self::with_video).
    pub fn send_video(&self, frames: usize, bytes: usize) {
        let mut s = self.state();
        let video = s.video.as_mut().expect("client built with_video");
        video.to_send += frames;
        video.bytes = bytes;
    }

    /// How long each picture takes from capture to the wire: the sender's reports say it was captured that much before.
    pub fn set_video_delay(&self, delay: Duration) {
        let mut s = self.state();
        s.video.as_mut().expect("client built with_video").delay = delay;
    }

    /// Queue `packets` stereo Opus packets of `bytes` bytes on the share's sound track, 20 ms apart. Every one is unique to
    /// this client and packet. Panics without [`with_share_sound`](Self::with_share_sound).
    pub fn send_share_sound(&self, packets: usize, bytes: usize) {
        let mut s = self.state();
        let sound = s.sound.as_mut().expect("client built with_share_sound");
        sound.to_send += packets;
        sound.bytes = bytes;
    }

    /// Share sound packets sent so far.
    pub fn share_sound_sent(&self) -> usize {
        self.state().sound.as_ref().map_or(0, |s| s.captured.len())
    }

    /// When each video frame and each share sound packet sent so far was captured.
    pub fn captured(&self) -> (Vec<Instant>, Vec<Instant>) {
        let s = self.state();
        (
            s.video.as_ref().map_or(vec![], |v| v.captured.clone()),
            s.sound.as_ref().map_or(vec![], |v| v.captured.clone()),
        )
    }

    /// Share sound received so far, from any sharer, in arrival order. Not in [`received`](Self::received).
    pub fn received_share_sound(&self) -> Vec<Shown> {
        self.state().received_sound.clone()
    }

    /// [`received_video`](Self::received_video) with each frame's capture time.
    pub fn received_video_shown(&self) -> Vec<Shown> {
        self.state().received_video_shown.clone()
    }

    /// Send video in three temporal layers (L1T3: layers 0, 2, 1, 2 frame by frame), each frame's layer in a
    /// dependency descriptor as the desktop client marks it. The first frame is a keyframe, the others are not.
    pub fn set_video_layers(&self) {
        let mut s = self.state();
        let video = s.video.as_mut().expect("client built with_video");
        video.layers = Some(l1t3_structure());
    }

    /// Squeeze this client's download to `kbps` behind a 200 ms queue, as a slow link would ([`link::Link`]); 0 for
    /// loopback's own speed again.
    pub fn set_download_kbps(&self, kbps: u64) {
        let mut s = self.state();
        match (&mut s.download, kbps) {
            (_, 0) => s.download = None,
            (Some(l), k) => l.set_kbps(k),
            (None, k) => s.download = Some(Link::new(k, link::RELAY_QUEUE)),
        }
    }

    /// Datagrams the squeezed download dropped so far.
    pub fn download_dropped(&self) -> u64 {
        self.state().download.as_ref().map_or(0, |l| l.dropped)
    }

    /// Bytes 1 to 9 of every payload this client sends.
    pub fn tag(&self) -> [u8; 8] {
        self.state().tag.to_be_bytes()
    }

    /// Audio payloads sent so far, in order.
    pub fn sent(&self) -> Vec<Vec<u8>> {
        self.state().sent.clone()
    }

    /// Audio payloads received so far (from any audio track), in arrival order.
    pub fn received(&self) -> Vec<Vec<u8>> {
        self.state().received.clone()
    }

    /// Like [`sent`](Self::sent), with the time each packet was written. Every client in one
    /// process shares the clock, so a receiver can subtract these from its arrival times.
    pub fn sent_timed(&self) -> Vec<(Instant, Vec<u8>)> {
        let s = self.state();
        s.sent_at
            .iter()
            .copied()
            .zip(s.sent.iter().cloned())
            .collect()
    }

    /// Like [`received`](Self::received), with the time each packet reached this client's socket.
    pub fn received_timed(&self) -> Vec<(Instant, Vec<u8>)> {
        let s = self.state();
        s.received_at
            .iter()
            .copied()
            .zip(s.received.iter().cloned())
            .collect()
    }

    /// Video frames sent so far.
    pub fn video_sent(&self) -> u64 {
        self.state().video.as_ref().map_or(0, |v| v.sent)
    }

    /// Video frames received so far (from any video track), in arrival order.
    pub fn received_video(&self) -> Vec<Vec<u8>> {
        self.state().received_video.clone()
    }

    /// Like [`received_video`](Self::received_video), with the time each frame was whole.
    pub fn received_video_timed(&self) -> Vec<(Instant, Vec<u8>)> {
        let s = self.state();
        s.received_video_at
            .iter()
            .copied()
            .zip(s.received_video.iter().cloned())
            .collect()
    }

    /// Keyframe requests received so far for this client's video (as a sharer).
    pub fn keyframe_requests(&self) -> usize {
        self.state().keyframe_requests
    }

    /// Send the share in H.264 from now on, or in VP8 again, on the same track and without a new offer, as a browser does
    /// it (`setParameters`). Only [`with_h264`](Self::with_h264), a client with a pad and a game have both to choose from.
    pub fn use_h264(&self, on: bool) {
        self.state().codec = if on { Codec::H264 } else { Codec::Vp8 };
    }

    /// Send one H.264 frame of these RTP payloads as they are, at once: what a sender can do that no browser does. Not
    /// to be mixed with [`send_video`](Self::send_video), which counts its packets on its own.
    pub fn send_h264_frame(&self, payloads: &[Vec<u8>]) {
        let mut guard = self.state();
        let s = &mut *guard;
        let mid = s.video.as_ref().expect("client built with_h264").mid;
        let writer = s.rtc.writer(mid).expect("connected");
        let pt = writer.payload_params().find(|p| share_h264(p.spec()));
        let pt = pt.expect("the relay takes H.264").pt();
        let now = Instant::now();
        let time = rtp_time(now, s.epoch, Frequency::NINETY_KHZ).numer() as u32;
        let mut api = s.rtc.direct_api();
        let stream = api.stream_tx_by_mid(mid, None).expect("a video stream");
        for (i, payload) in payloads.iter().enumerate() {
            s.raw_seq += 1;
            let last = i + 1 == payloads.len();
            let packet = RtpWrite::new(pt, s.raw_seq.into(), time, now, &payload[..]);
            stream.write_rtp(packet.marker(last));
        }
    }

    /// Whether the data channel is open.
    pub fn channel_open(&self) -> bool {
        self.state().channel.is_some()
    }

    /// Send `message` on the data channel. False when it is not open or does not take it.
    pub fn send_message(&self, message: &[u8]) -> bool {
        let mut s = self.state();
        let Some(id) = s.channel else { return false };
        let channel = s.rtc.channel(id);
        channel.is_some_and(|mut c| c.write(true, message).unwrap_or(false))
    }

    /// Close the data channel.
    pub fn close_channel(&self) {
        let mut s = self.state();
        if let Some(id) = s.channel.take() {
            s.rtc.direct_api().close_data_channel(id);
        }
    }

    /// What came on the data channel so far.
    pub fn messages(&self) -> Vec<Vec<u8>> {
        self.state().messages.clone()
    }

    /// The least and most playout delay in milliseconds that came with each entry of [`received_video`](Self::received_video).
    pub fn video_delays(&self) -> Vec<Option<(u64, u64)>> {
        self.state().delays.clone()
    }

    /// Send a PLI on every incoming video m-line, as a viewer whose decoder lost the picture.
    pub fn request_keyframes(&self) {
        let mut guard = self.state();
        let s = &mut *guard;
        for (mid, kind) in &s.remote_tracks {
            if *kind == MediaKind::Video
                && let Some(mut writer) = s.rtc.writer(*mid)
            {
                let _ = writer.request_keyframe(None, KeyframeRequestKind::Pli);
            }
        }
    }

    /// Whether ICE and DTLS are up, so media can flow.
    pub fn is_connected(&self) -> bool {
        self.state().connected
    }

    /// How many times ICE went to connected. [`is_connected`](Self::is_connected) stays true from the
    /// last connection until the driver sees an ICE restart start, so a wait for the restart to finish
    /// waits for this to go up instead.
    pub fn ice_connects(&self) -> usize {
        self.state().ice_connects
    }

    /// Number of incoming tracks of any kind negotiated by the SFU (other users' voices and screens).
    pub fn remote_tracks(&self) -> usize {
        self.state().remote_tracks.len()
    }

    /// Number of incoming tracks of `kind` negotiated by the SFU.
    pub fn remote_tracks_of(&self, kind: MediaKind) -> usize {
        let s = self.state();
        s.remote_tracks.iter().filter(|(_, k)| *k == kind).count()
    }

    /// Vanish abruptly: stop the driver thread, so no more packets (not even STUN) are sent.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.lock().unwrap().take() {
            let _ = t.join();
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.shared.lock().unwrap()
    }
}

impl Drop for FakeClient {
    fn drop(&mut self) {
        self.stop();
    }
}

fn drive(mut socket: UdpSocket, shared: Arc<Mutex<State>>, stop: Arc<AtomicBool>) {
    let mut buf = vec![0; 2000];
    while !stop.load(Ordering::Relaxed) {
        let timeout = {
            let mut s = shared.lock().unwrap();
            if let Some(new) = s.rebind.take() {
                socket = new; // the old socket closes here: its address is gone
            }
            s.poll(&socket)
        };
        STEPS.notify_waiters();
        // Short cap so SDP changes made through the API take effect promptly.
        let link_next = shared
            .lock()
            .unwrap()
            .download
            .as_ref()
            .and_then(Link::next_at);
        let wait = timeout
            .min(link_next.unwrap_or(timeout))
            .saturating_duration_since(Instant::now())
            .clamp(Duration::from_millis(1), Duration::from_millis(5));
        socket
            .set_read_timeout(Some(wait))
            .expect("set read timeout");
        let received = match socket.recv_from(&mut buf) {
            Ok((n, source)) => Some((n, source)),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => None,
            Err(_) => None,
        };

        let mut s = shared.lock().unwrap();
        let now = Instant::now();
        // Through the squeezed download, if any: what has left it by now goes in.
        let mut arrived = vec![];
        match (&mut s.download, received) {
            (Some(link), Some((n, source))) => {
                link.push(now, buf[..n].to_vec(), source);
            }
            (None, Some((n, source))) => arrived.push((buf[..n].to_vec(), source)),
            _ => {}
        }
        if let Some(link) = &mut s.download {
            while let Some((_, data, source)) = link.pop(now) {
                arrived.push((data, source));
            }
        }
        for (data, source) in arrived {
            let Ok(contents) = data.as_slice().try_into() else {
                continue;
            };
            s.heard = Some(Instant::now());
            let input = Input::Receive(
                Instant::now(),
                Receive {
                    proto: Protocol::Udp,
                    source,
                    destination: s.addr,
                    contents,
                },
            );
            if s.rtc.handle_input(input).is_err() {
                return;
            }
        }
        if s.rtc.handle_input(Input::Timeout(Instant::now())).is_err() {
            return;
        }
        s.maybe_send();
    }
}

impl State {
    /// Drain output until the next timeout.
    fn poll(&mut self, socket: &UdpSocket) -> Instant {
        loop {
            match self.rtc.poll_output() {
                Ok(Output::Timeout(t)) => return t,
                // A packet from a local candidate whose socket is gone (after `rebind`) has no way out.
                Ok(Output::Transmit(t)) if t.source == self.addr => {
                    let _ = socket.send_to(&t.contents, t.destination);
                }
                Ok(Output::Transmit(_)) => {}
                Ok(Output::Event(e)) => match e {
                    // ICE + DTLS done; media written before this is silently dropped.
                    Event::Connected => {
                        self.dtls = true;
                        self.connected = self.ice;
                    }
                    // DTLS outlives an ICE restart: connected again as soon as ICE is.
                    Event::IceConnectionStateChange(state) => {
                        let was = self.ice;
                        self.ice = matches!(
                            state,
                            IceConnectionState::Connected | IceConnectionState::Completed
                        );
                        self.ice_connects += usize::from(self.ice && !was);
                        self.connected = self.dtls && self.ice;
                        if state == IceConnectionState::Disconnected {
                            self.ice_lost.get_or_insert_with(Instant::now);
                        } else if self.ice {
                            self.ice_lost = None;
                        }
                    }
                    Event::MediaAdded(m) if m.direction == Direction::RecvOnly => {
                        self.remote_tracks.push((m.mid, m.kind));
                    }
                    Event::KeyframeRequest(r)
                        if self.video.as_ref().is_some_and(|v| v.mid == r.mid) =>
                    {
                        self.keyframe_requests += 1;
                    }
                    Event::ChannelOpen(id, _) => self.channel = Some(id),
                    Event::ChannelData(d) => self.messages.push(d.data),
                    Event::MediaData(d) => {
                        // Latest entry for the mid: a stopped m-line can be recycled.
                        let track = self.remote_tracks.iter().rev().find(|(m, _)| *m == d.mid);
                        let share = self
                            .streams
                            .get(&d.mid)
                            .is_some_and(|s| s.ends_with("-share"));
                        match track {
                            Some((_, MediaKind::Audio)) if share => {
                                self.received_sound.push(shown(&d));
                            }
                            Some((_, MediaKind::Video)) => {
                                self.received_video_shown.push(shown(&d));
                                self.received_video.push(d.data.to_vec());
                                self.received_video_at.push(Instant::now());
                                let ms = |t: MediaTime| (t.as_seconds() * 1000.).round() as u64;
                                let e = &d.ext_vals;
                                let (min, max) = (e.play_delay_min, e.play_delay_max);
                                self.delays.push(min.map(ms).zip(max.map(ms)));
                            }
                            _ => {
                                self.received.push(d.data.to_vec());
                                self.received_at.push(d.network_time);
                            }
                        }
                    }
                    _ => {}
                },
                Err(_) => return Instant::now() + Duration::from_millis(5),
            }
        }
    }

    fn maybe_send(&mut self) {
        self.maybe_send_audio();
        self.maybe_send_video();
        self.maybe_send_sound();
    }

    fn maybe_send_sound(&mut self) {
        let now = Instant::now();
        let Some(sound) = self.sound.as_mut() else {
            return;
        };
        if !self.connected || sound.to_send == 0 || now < sound.next_send {
            return;
        }
        let Some(writer) = self.rtc.writer(sound.mid) else {
            return;
        };
        let Some(pt) = writer.payload_params().next().map(|p| p.pt()) else {
            return;
        };
        let seq = sound.captured.len() as u64;
        // TOC 0xFC: CELT fullband 20 ms, stereo, one frame. Then the same tag as the other tracks.
        let mut payload = vec![0xFC];
        payload.extend_from_slice(&self.tag.to_be_bytes());
        payload.extend_from_slice(&seq.to_be_bytes());
        payload.resize(sound.bytes.max(payload.len()), (seq % 251) as u8);
        let time = rtp_time(now, self.epoch, Frequency::FORTY_EIGHT_KHZ);
        if writer.write(pt, now, time, payload).is_ok() {
            sound.captured.push(now);
            sound.to_send -= 1;
            sound.next_send = now + FRAME;
        }
    }

    fn maybe_send_video(&mut self) {
        let now = Instant::now();
        let Some(video) = self.video.as_mut() else {
            return;
        };
        if !self.connected || video.to_send == 0 || now < video.next_send {
            return;
        }
        let Some(writer) = self.rtc.writer(video.mid) else {
            return;
        };
        let Some(pt) = writer
            .payload_params()
            .find(|p| {
                let spec = p.spec();
                // A person sends the one kind of H.264 a share may be in; a game sends any.
                let kind = video.any_h264 || spec.codec != Codec::H264 || share_h264(spec);
                spec.codec == self.codec && kind
            })
            .map(|p| p.pt())
        else {
            return;
        };
        let seq = video.sent;
        // Same tag layout as audio: a fixed first byte, then a tag unique to client + frame. With layers the frames
        // after the first are not keyframes: bit 0 of a VP8 frame's first byte set (RFC 6386).
        let first = if video.layers.is_some() && seq > 0 {
            0xF9
        } else {
            0xF8
        };
        let mut payload = vec![first];
        payload.extend_from_slice(&self.tag.to_be_bytes());
        payload.extend_from_slice(&seq.to_be_bytes());
        payload.resize(video.bytes.max(payload.len()), (seq % 251) as u8);
        if self.codec == Codec::H264 {
            // One slice in Annex B: a start code, then its NAL header. The rest stays clear of start codes.
            payload.iter_mut().for_each(|b| *b |= 0x40);
            // With layers the frames after the first are not keyframes here either.
            let nal = if first == 0xF9 { 0x41 } else { 0x65 };
            payload.splice(..1, [0, 0, 0, 1, nal]);
        }
        let captured = now.checked_sub(video.delay).unwrap_or(now);
        let time = rtp_time(captured, self.epoch, Frequency::NINETY_KHZ);
        let writer = match &video.layers {
            Some(structure) => writer.user_extension_value(l1t3_descriptor(structure, seq)),
            None => writer,
        };
        if writer.write(pt, captured, time, payload).is_ok() {
            video.captured.push(captured);
            video.sent += 1;
            video.to_send -= 1;
            video.next_send = now + VIDEO_FRAME;
        }
    }

    fn maybe_send_audio(&mut self) {
        let now = Instant::now();
        if !self.connected || self.to_send == 0 || now < self.next_send {
            return;
        }
        let Some(writer) = self.rtc.writer(self.send_mid) else {
            return;
        };
        let Some(pt) = writer
            .payload_params()
            .find(|p| p.spec().codec == Codec::Opus)
            .map(|p| p.pt())
        else {
            return;
        };
        let seq = self.sent.len() as u64;
        // TOC 0xF8: CELT fullband 20 ms, mono, one frame. Then a tag unique to client + packet.
        let mut payload = vec![0xF8];
        payload.extend_from_slice(&self.tag.to_be_bytes());
        payload.extend_from_slice(&seq.to_be_bytes());
        payload.resize(PAYLOAD_LEN, (seq % 251) as u8);
        let time = MediaTime::new(seq * FRAME_TICKS, Frequency::FORTY_EIGHT_KHZ);
        if writer.write(pt, now, time, payload.clone()).is_ok() {
            self.sent.push(payload);
            self.sent_at.push(now);
            self.to_send -= 1;
            self.next_send = now + self.audio_interval;
        }
    }
}

/// The one kind of H.264 a person's share may be in.
fn share_h264(spec: CodecSpec) -> bool {
    crate::client::is_share_h264(spec)
}

/// L1T3's dependency structure: decode targets for layer 0, layers 0 and 1, and all three. Frame by frame the
/// layers go 0, 2, 1, 2; a layer 0 frame refers to the layer 0 frame before it, the layer 1 frame and the first layer
/// 2 frame to the layer 0 frame before them, and the second layer 2 frame to the two frames before it. So the layer 1
/// frames and the first layer 2 frames are switch points.
pub fn l1t3_structure() -> SharedStructure {
    use DecodeTargetIndication::{Discardable as D, NotPresent as N, Required as R, Switch as S};
    let t = |layer, dti: [DecodeTargetIndication; 3], diffs: &[u16]| SharedStructureTemplate {
        spatial_layer_id: 0,
        temporal_layer_id: layer,
        decode_target_indications: dti.to_vec(),
        frame_diffs: diffs.to_vec(),
        chain_diffs: vec![],
    };
    let templates = vec![
        t(0, [S, S, S], &[]),
        t(0, [S, S, S], &[4]),
        t(1, [N, S, R], &[2]),
        t(2, [N, N, S], &[1]),
        t(2, [N, N, D], &[1, 3]),
    ];
    SharedStructure::new(0, templates, &[], None).expect("a valid L1T3 structure")
}

/// The dependency descriptor of frame `n` of an L1T3 stream ([`l1t3_structure`]) that starts with a keyframe at 0,
/// which attaches the structure.
pub fn l1t3_descriptor(structure: &SharedStructure, n: u64) -> DependencyDescriptor {
    let template = match n % 4 {
        _ if n == 0 => 0,
        0 => 1,
        1 => 3,
        2 => 2,
        _ => 4,
    };
    let mut d = ParsedDependencyDescriptor::for_frame(
        structure,
        &structure.templates()[template],
        n as u16,
        0b111,
    )
    .expect("a frame of the structure");
    if n == 0 {
        d.attached_structure = Some(structure.clone());
    }
    d.serialize(Some(structure)).expect("a valid descriptor")
}

/// A received share frame, with the capture time its track's last sender report gives it.
fn shown(d: &MediaData) -> Shown {
    let captured = d.last_sender_info.map(|r| {
        let ticks = (d.time.numer() as u32).wrapping_sub(r.rtp_time.numer() as u32) as i32;
        let after =
            Duration::from_secs_f64(f64::from(ticks.unsigned_abs()) / f64::from(d.time.denom()));
        if ticks < 0 {
            r.ntp_time - after
        } else {
            r.ntp_time + after
        }
    });
    // After the first byte come the sender's tag and the number (`maybe_send_sound`).
    let seq = d.data.get(9..17).and_then(|b| b.try_into().ok());
    Shown {
        payload: d.data.to_vec(),
        seq: seq.map_or(usize::MAX, |b| u64::from_be_bytes(b) as usize),
        captured,
        rtp: d.time.numer() as u32,
    }
}

/// The RTP time of a share frame captured at `at`. A second is added so a delayed first picture is not before zero.
fn rtp_time(at: Instant, epoch: Instant, clock: Frequency) -> MediaTime {
    let since = (at + Duration::from_secs(1)).saturating_duration_since(epoch);
    MediaTime::new((since.as_secs_f64() * f64::from(clock.get())) as u64, clock)
}

/// The MSID stream id of each m-line of an SDP.
fn msids(sdp: &str) -> Vec<(Mid, String)> {
    let mut out: Vec<(Mid, String)> = vec![];
    for block in sdp.split("\nm=").skip(1) {
        let find = |p: &str| block.lines().find_map(|l| l.strip_prefix(p));
        if let (Some(mid), Some(msid)) = (find("a=mid:"), find("a=msid:")) {
            let stream = msid.split_whitespace().next().unwrap_or_default();
            out.push((Mid::from(mid.trim_end()), stream.to_string()));
        }
    }
    out
}

/// The first `a=ice-ufrag` of an SDP.
fn ufrag(sdp: &str) -> Option<String> {
    sdp.lines()
        .find_map(|l| l.trim_end().strip_prefix("a=ice-ufrag:"))
        .map(String::from)
}
