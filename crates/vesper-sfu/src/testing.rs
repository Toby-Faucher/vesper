//! A fake WebRTC client for tests (feature `test-support`): a str0m `Rtc` playing the browser
//! over real loopback UDP, driven by its own thread.
//!
//! Join flow: send [`FakeClient::offer`] to the SFU, pass the answer to
//! [`FakeClient::accept_answer`], and answer each SFU renegotiation offer with
//! [`FakeClient::accept_offer`]. Then [`FakeClient::send_audio`] and inspect
//! [`FakeClient::received`]. [`FakeClient::with_video`] adds a VP8 track
//! ([`FakeClient::send_video`], [`FakeClient::received_video`], keyframe requests both ways).

pub mod link;

use std::io::ErrorKind;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use str0m::change::{SdpAnswer, SdpOffer, SdpPendingOffer};
use str0m::format::Codec;
pub use str0m::media::MediaKind;
use str0m::media::{Direction, Frequency, KeyframeRequestKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};

/// Opus at 48 kHz, 20 ms frames.
const FRAME: Duration = Duration::from_millis(20);
const FRAME_TICKS: u64 = 960;
/// 64 kbps * 20 ms.
const PAYLOAD_LEN: usize = 160;
/// Video frames go at 60 a second, on the 90 kHz video clock.
const VIDEO_FRAME: Duration = Duration::from_micros(16_667);
const VIDEO_FRAME_TICKS: u64 = 1500;

pub struct FakeClient {
    shared: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
    offer: String,
}

struct State {
    rtc: Rtc,
    tag: u64,
    send_mid: Mid,
    pending: Option<SdpPendingOffer>,
    /// DTLS is up (str0m's `Event::Connected`, once per session) and ICE is connected now.
    dtls: bool,
    ice: bool,
    connected: bool,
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
    video: Option<VideoOut>,
    /// Keyframe requests (PLI or FIR) that arrived for the video we send.
    keyframe_requests: usize,
}

/// The send side of [`FakeClient::with_video`].
struct VideoOut {
    mid: Mid,
    to_send: usize,
    bytes: usize,
    next_send: Instant,
    sent: u64,
}

impl FakeClient {
    /// Bind a loopback UDP socket and prepare an offer for one send-only Opus track.
    pub fn new() -> std::io::Result<Self> {
        Self::build(false)
    }

    /// Like [`new`](Self::new), plus a send-only VP8 video track.
    pub fn with_video() -> std::io::Result<Self> {
        Self::build(true)
    }

    fn build(video: bool) -> std::io::Result<Self> {
        static TAG: AtomicU64 = AtomicU64::new(1);
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        let addr = socket.local_addr()?;
        let mut rtc = Rtc::builder()
            .clear_codecs()
            .enable_opus(true, false)
            .enable_vp8(video)
            .build(Instant::now());
        let candidate = Candidate::host(addr, "udp").map_err(std::io::Error::other)?;
        rtc.add_local_candidate(candidate);
        let mut change = rtc.sdp_api();
        let send_mid = change.add_media(MediaKind::Audio, Direction::SendOnly, None, None, None);
        let video = video.then(|| VideoOut {
            mid: change.add_media(MediaKind::Video, Direction::SendOnly, None, None, None),
            to_send: 0,
            bytes: 0,
            next_send: Instant::now(),
            sent: 0,
        });
        let (offer, pending) = change.apply().expect("adding media is a change");

        let shared = Arc::new(Mutex::new(State {
            rtc,
            tag: TAG.fetch_add(1, Ordering::Relaxed),
            send_mid,
            pending: Some(pending),
            dtls: false,
            ice: false,
            connected: false,
            ice_lost: None,
            heard: None,
            remote_ufrag: None,
            addr,
            rebind: None,
            ungathered: None,
            remote_tracks: vec![],
            to_send: 0,
            next_send: Instant::now(),
            audio_interval: FRAME,
            sent: vec![],
            sent_at: vec![],
            received: vec![],
            received_at: vec![],
            received_video: vec![],
            video,
            keyframe_requests: 0,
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

    /// Video frames received so far (from any video track), in arrival order.
    pub fn received_video(&self) -> Vec<Vec<u8>> {
        self.state().received_video.clone()
    }

    /// Keyframe requests received so far for this client's video (as a sharer).
    pub fn keyframe_requests(&self) -> usize {
        self.state().keyframe_requests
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
        // Short cap so SDP changes made through the API take effect promptly.
        let wait = timeout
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
        if let Some((n, source)) = received
            && let Ok(contents) = buf[..n].try_into()
        {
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
                        self.ice = matches!(
                            state,
                            IceConnectionState::Connected | IceConnectionState::Completed
                        );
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
                    Event::MediaData(d) => {
                        // Latest entry for the mid: a stopped m-line can be recycled.
                        let track = self.remote_tracks.iter().rev().find(|(m, _)| *m == d.mid);
                        match track {
                            Some((_, MediaKind::Video)) => {
                                self.received_video.push(d.data.to_vec());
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
            .find(|p| p.spec().codec == Codec::Vp8)
            .map(|p| p.pt())
        else {
            return;
        };
        let seq = video.sent;
        // Same tag layout as audio: a fixed first byte, then a tag unique to client + frame.
        let mut payload = vec![0xF8];
        payload.extend_from_slice(&self.tag.to_be_bytes());
        payload.extend_from_slice(&seq.to_be_bytes());
        payload.resize(video.bytes.max(payload.len()), (seq % 251) as u8);
        let time = MediaTime::new(seq * VIDEO_FRAME_TICKS, Frequency::NINETY_KHZ);
        if writer.write(pt, now, time, payload).is_ok() {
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

/// The first `a=ice-ufrag` of an SDP.
fn ufrag(sdp: &str) -> Option<String> {
    sdp.lines()
        .find_map(|l| l.trim_end().strip_prefix("a=ice-ufrag:"))
        .map(String::from)
}
