//! The media connection to the SFU, on a thread of its own: it only sends. One voice m-line that stays inactive, the
//! picture, and its stereo sound (ADR 0021's offer).

use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use str0m::change::{SdpAnswer, SdpPendingOffer};
use str0m::format::Codec;
use str0m::media::{Direction, Frequency, MediaKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::rtp::Extension;
use str0m::rtp::dependency_descriptor as dd;
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};

use crate::layers::{DD_EXTENSION_ID, descriptor, structure};

/// The longest wait on the socket, so that a frame waits no longer to go out.
const WAIT: Duration = Duration::from_millis(3);

pub enum Out {
    Answer(String),
    Picture {
        data: Vec<u8>,
        since_key: u64,
        captured: Instant,
    },
    Sound(crate::sound::Packet),
}

/// The running connection. Dropping it ends it.
pub struct Link {
    pub offer: String,
    pub out: Sender<Out>,
    /// A viewer needs a keyframe. Whoever encodes takes it.
    pub want_key: Arc<AtomicBool>,
    pub connected: Arc<AtomicBool>,
    /// The connection broke, for good.
    pub lost: Arc<AtomicBool>,
}

/// Media time of `at` on the clock that started at `epoch`: the picture and the sound share it.
fn time(at: Instant, epoch: Instant, f: Frequency) -> MediaTime {
    let us = at.saturating_duration_since(epoch).as_micros() as u64;
    MediaTime::new(us * f.get() as u64 / 1_000_000, f)
}

/// Picture time in 90 kHz ticks, for the encoder.
pub fn ticks(at: Instant, epoch: Instant) -> u64 {
    at.saturating_duration_since(epoch).as_micros() as u64 * 90 / 1000
}

impl Link {
    /// Prepares the offer and starts the thread. `server` says which of this machine's addresses faces the SFU.
    pub fn start(server: SocketAddr, epoch: Instant) -> Result<Link, String> {
        let e = |e: std::io::Error| e.to_string();
        let any: SocketAddr = if server.is_ipv4() {
            ([0, 0, 0, 0], 0).into()
        } else {
            ([0u16; 8], 0).into()
        };
        let probe = UdpSocket::bind(any).map_err(e)?;
        probe.connect(server).map_err(e)?;
        let ip = probe.local_addr().map_err(e)?.ip();
        let socket = UdpSocket::bind((ip, 0)).map_err(e)?;
        let me = socket.local_addr().map_err(e)?;

        let mut rtc = Rtc::builder()
            .clear_codecs()
            .enable_opus(true, false)
            .enable_vp8(true)
            .set_extension(
                DD_EXTENSION_ID,
                Extension::with_serializer(dd::URI, dd::Serializer),
            )
            .build(Instant::now());
        rtc.add_local_candidate(Candidate::host(me, "udp").map_err(|e| e.to_string())?);
        let mut change = rtc.sdp_api();
        change.add_media(MediaKind::Audio, Direction::Inactive, None, None, None);
        let picture = change.add_media(MediaKind::Video, Direction::SendOnly, None, None, None);
        let sound = change.add_media(MediaKind::Audio, Direction::SendOnly, None, None, None);
        let (offer, pending) = change.apply().ok_or("no offer")?;

        let (out, orders) = std::sync::mpsc::channel();
        let link = Link {
            offer: offer.to_sdp_string(),
            out,
            want_key: Arc::default(),
            connected: Arc::default(),
            lost: Arc::default(),
        };
        let run = Run {
            rtc,
            socket,
            me,
            epoch,
            picture,
            sound,
            pending: Some(pending),
            want_key: link.want_key.clone(),
            connected: link.connected.clone(),
            number: 0,
            structure: structure(),
        };
        let lost = link.lost.clone();
        std::thread::spawn(move || {
            if let Err(e) = run.run(&orders) {
                eprintln!("vesper-tv: the media connection ended: {e}");
            }
            lost.store(true, Ordering::Release);
        });
        Ok(link)
    }
}

struct Run {
    rtc: Rtc,
    socket: UdpSocket,
    me: SocketAddr,
    epoch: Instant,
    picture: Mid,
    sound: Mid,
    pending: Option<SdpPendingOffer>,
    want_key: Arc<AtomicBool>,
    connected: Arc<AtomicBool>,
    /// Frames sent, for the dependency descriptor.
    number: u16,
    structure: dd::SharedStructure,
}

impl Run {
    fn run(mut self, orders: &Receiver<Out>) -> Result<(), String> {
        let mut buf = vec![0; 2000];
        loop {
            loop {
                match orders.try_recv() {
                    Ok(o) => {
                        self.order(o)?;
                        // str0m keeps a write until the next poll.
                        self.poll()?;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.rtc.disconnect();
                        let _ = self.poll();
                        return Ok(());
                    }
                }
            }
            let due = self.poll()?;
            let wait = due
                .saturating_duration_since(Instant::now())
                .clamp(Duration::from_millis(1), WAIT);
            self.socket
                .set_read_timeout(Some(wait))
                .map_err(|e| e.to_string())?;
            if let Ok((n, source)) = self.socket.recv_from(&mut buf)
                && let Ok(contents) = buf[..n].try_into()
            {
                let packet = Receive {
                    proto: Protocol::Udp,
                    source,
                    destination: self.me,
                    contents,
                };
                // A stray packet is no reason to end.
                let _ = self
                    .rtc
                    .handle_input(Input::Receive(Instant::now(), packet));
            }
            self.rtc
                .handle_input(Input::Timeout(Instant::now()))
                .map_err(|e| e.to_string())?;
        }
    }

    fn order(&mut self, o: Out) -> Result<(), String> {
        let e = |e: str0m::RtcError| e.to_string();
        match o {
            Out::Answer(sdp) => {
                let sdp = SdpAnswer::from_sdp_string(&sdp).map_err(|e| e.to_string())?;
                let pending = self.pending.take().ok_or("a second answer")?;
                self.rtc.sdp_api().accept_answer(pending, sdp).map_err(e)?;
            }
            Out::Picture {
                data,
                since_key,
                captured,
            } => {
                let at = time(captured, self.epoch, Frequency::NINETY_KHZ);
                let d = descriptor(&self.structure, self.number, since_key);
                self.number = self.number.wrapping_add(1);
                let Some(w) = self.rtc.writer(self.picture) else {
                    return Ok(());
                };
                let pt = w
                    .payload_params()
                    .find(|p| p.spec().codec == Codec::Vp8)
                    .map(|p| p.pt());
                if let Some(pt) = pt {
                    w.user_extension_value(d)
                        .write(pt, captured, at, data)
                        .map_err(e)?;
                }
            }
            Out::Sound(p) => {
                let at = time(p.captured, self.epoch, Frequency::FORTY_EIGHT_KHZ);
                let Some(w) = self.rtc.writer(self.sound) else {
                    return Ok(());
                };
                let pt = w.payload_params().next().map(|p| p.pt());
                if let Some(pt) = pt {
                    w.write(pt, p.captured, at, p.data).map_err(e)?;
                }
            }
        }
        Ok(())
    }

    /// Sends what is due and reads events, until str0m wants to wait.
    fn poll(&mut self) -> Result<Instant, String> {
        loop {
            match self.rtc.poll_output().map_err(|e| e.to_string())? {
                Output::Timeout(t) => {
                    let now = Instant::now();
                    if t > now {
                        return Ok(t);
                    }
                    self.rtc
                        .handle_input(Input::Timeout(now))
                        .map_err(|e| e.to_string())?;
                }
                Output::Transmit(t) => {
                    let _ = self.socket.send_to(&t.contents, t.destination);
                }
                Output::Event(Event::Connected) => self.connected.store(true, Ordering::Release),
                Output::Event(Event::KeyframeRequest(r)) if r.mid == self.picture => {
                    self.want_key.store(true, Ordering::Release);
                }
                Output::Event(Event::IceConnectionStateChange(
                    IceConnectionState::Disconnected,
                )) => return Err("no way to the SFU".into()),
                Output::Event(_) => {}
            }
        }
    }
}
