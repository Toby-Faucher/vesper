//! One SFU session: a str0m `Rtc` plus the track bookkeeping for forwarding.
//! Adapted from str0m's `examples/chat.rs`; renegotiation goes over `SfuEvent`.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use str0m::change::{SdpAnswer, SdpPendingOffer};
use str0m::channel::ChannelId;
use str0m::format::{Codec, CodecSpec};
use str0m::media::{Direction, KeyframeRequestKind, MediaData, MediaKind, MediaTime, Mid};
use str0m::{Event, IceConnectionState, Input, Output, Rtc};
use tokio::sync::mpsc::UnboundedSender;
use tracing::{debug, warn};

use crate::clock::{ShareClock, shift_from_zero};
use crate::game::{self, Buffer, Player};
use crate::keyframe::{KeyframeCounters, KeyframeLimiter, Verdict};
use crate::layers::{Chooser, LayerFilter, LayerRates, LayerReader, Layered};
use crate::meter::RateMeter;
use crate::offer::Role;
use crate::send::Writer;
use crate::stats::{Counters, MediaDrop, classify};
use crate::units::Units;
use crate::{SfuConfig, SfuEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ClientId(u64);

#[cfg(test)]
impl ClientId {
    pub fn for_test() -> ClientId {
        ClientId(u64::MAX)
    }
}

#[derive(Debug)]
pub(crate) struct TrackIn {
    pub origin: ClientId,
    /// The sender's user id: forwarded tracks carry it in their MSID stream id (see [`stream_id`]), which browsers
    /// expose as `MediaStream.id` in `ontrack`.
    pub user: String,
    pub mid: Mid,
    pub role: Role,
    /// It is a game's (`game.rs`).
    pub game: bool,
}

/// The MSID stream id `track` has for a viewer. Browsers play the tracks of one stream in sync, so for a viewer with share
/// sound (`sound`) a screen and its sound are a stream of their own, apart from the voice. A viewer without it (an older
/// build) knows a screen by the bare user id. So is a game's picture for everyone: in a stream with its sound the browser
/// would hold it back until the sound is there.
fn stream_id(track: &TrackIn, sound: bool) -> String {
    match track.role {
        Role::Voice => track.user.clone(),
        Role::Screen if !sound || track.game => track.user.clone(),
        Role::Screen | Role::ShareSound => format!("{}-share", track.user),
    }
}

/// The H.264 a person's share may be in: Constrained Baseline in packets of any size (packetization mode 1), which every
/// browser has. The level is the one they offer.
pub(crate) const SHARE_H264: u32 = 0x42e01f;

/// Whether `spec` is [`SHARE_H264`].
pub(crate) fn is_share_h264(spec: CodecSpec) -> bool {
    spec.codec == Codec::H264
        && spec.format.packetization_mode == Some(1)
        && spec.format.profile_level_id == Some(SHARE_H264)
}

#[derive(Debug)]
struct TrackOut {
    track_in: Weak<TrackIn>,
    /// `track_in`'s origin and m-line, copied at open (they never change), so each forwarded packet finds its
    /// m-line without upgrading the weak reference of every track.
    origin: ClientId,
    mid_in: Mid,
    state: TrackOutState,
    /// The temporal layers this viewer gets of a video track, and how they are chosen.
    layers: LayerFilter,
    chooser: Chooser,
    /// The sharer's highest temporal layer at the last frame (0 for a stream without layers).
    top: u8,
    /// What this viewer's RTP times of a share are moved by ([`shift_from_zero`]), from the first frame on. Voice: 0.
    shift: Option<u64>,
    /// What this viewer's browser was last told of holding a game's picture back.
    buffer: Option<Buffer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrackOutState {
    ToOpen,
    Negotiating(Mid),
    Open(Mid),
    ToStop(Mid),
    NegotiatingStop(Mid),
}

impl TrackOut {
    fn mid(&self) -> Option<Mid> {
        match self.state {
            TrackOutState::ToOpen => None,
            TrackOutState::Negotiating(m)
            | TrackOutState::Open(m)
            | TrackOutState::ToStop(m)
            | TrackOutState::NegotiatingStop(m) => Some(m),
        }
    }
}

/// An ICE restart, from the client's ask to ICE connected again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Restart {
    None,
    /// Asked for: the next offer carries new ICE credentials.
    Wanted,
    /// In the outstanding offer.
    Offered,
    /// Answered: ICE must connect again by then.
    Connecting(Instant),
}

/// What a client's output means for the other clients.
// Short-lived queue entries; boxing MediaData per packet would only add an allocation.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Propagated {
    Noop,
    Timeout(std::time::Instant),
    TrackOpen(ClientId, Weak<TrackIn>),
    /// A frame, and for a video frame with temporal layers its layer and the track's layer bitrates.
    MediaData(ClientId, MediaData, Option<Layered>),
    /// A viewer asked for a keyframe on one of its outgoing (forwarded) m-lines.
    KeyframeRequest(ClientId, Mid, KeyframeRequestKind),
    /// A message on this client's pad channel. None: the channel closed.
    Pad(ClientId, Option<Vec<u8>>),
}

pub(crate) struct Client {
    pub id: ClientId,
    pub user: String,
    pub room: String,
    /// When str0m next wants `Input::Timeout`, as its last `poll_output` said. A write makes it due at once: str0m
    /// packetizes written media only in a timeout.
    pub due: Instant,
    pub rtc: Rtc,
    /// The client's offer had a video m-line, so it can be offered others' video.
    pub video: bool,
    /// The m-line of this client's share sound. With one, it can be offered others' share sound.
    pub sound: Option<Mid>,
    /// It gets nobody's tracks (`SfuHandle::join_send_only`).
    pub send_only: bool,
    /// It is a game (`SfuHandle::join_game`): it may send H.264 of any kind, and the pad goes to it.
    pub game: bool,
    /// `SfuConfig::share_h264`.
    share_h264: bool,
    /// Who plays this game.
    pub player: Option<Player>,
    /// The open data channel for the pad.
    pad: Option<ChannelId>,
    /// The server says this client is sharing: its video is forwarded to its watchers.
    pub sharing: bool,
    /// The server says its share has sound: while it shares, that goes to its watchers too.
    pub sharing_sound: bool,
    /// User ids of the sharers whose video (and share sound) this client gets.
    pub watching: HashSet<String>,
    events: UnboundedSender<SfuEvent>,
    /// Candidates this session was created with (see `local_addr_for`).
    advertised: Vec<SocketAddr>,
    /// Our outstanding offer and when it was sent.
    pending: Option<(SdpPendingOffer, Instant)>,
    answer_timeout: Duration,
    /// The server holds this session while its signaling is away: no answer timeout (see `SfuHandle::hold`).
    held: bool,
    share_ceiling_bps: u64,
    share_ceiling_secs: u32,
    /// Rate of the incoming video and share sound while sharing, and how many windows in a row were over the ceiling.
    share_rate: RateMeter,
    over_ceiling: u32,
    /// The shared socket is IPv6 (dual-stack), so IPv4 peers need v4-mapped destinations.
    socket_v6: bool,
    /// The client owns the strong refs to its incoming tracks; others hold weak ones.
    pub tracks_in: Vec<Arc<TrackIn>>,
    tracks_out: Vec<TrackOut>,
    /// `tracks_out` may need an offer: a track was added, or a client left and took its tracks with it. Checked on
    /// every poll, so the scan of `tracks_out` runs only after a change.
    tracks_changed: bool,
    /// One keyframe request limiter per incoming m-line that was asked for a keyframe.
    keyframe_limits: Vec<(Mid, KeyframeLimiter)>,
    keyframe_interval: Duration,
    /// Where an ICE restart asked for by the client is (see `SfuHandle::restart_ice`).
    restart: Restart,
    ice_restart_timeout: Duration,
    /// The SFU's counts; a client made alone (in a unit test) counts on its own.
    pub keyframe_counters: Arc<KeyframeCounters>,
    /// The temporal layer of each frame of this client's own video, and each layer's bitrate.
    layer_reader: LayerReader,
    layer_rates: LayerRates,
    /// How many packets its H.264 may become.
    units: Units,
    /// When this client's share frames were captured, for the viewers' lip sync.
    share_clock: ShareClock,
}

impl Client {
    pub fn new(
        rtc: Rtc,
        room: String,
        user: String,
        events: UnboundedSender<SfuEvent>,
        advertised: Vec<SocketAddr>,
        socket_v6: bool,
        cfg: &SfuConfig,
    ) -> Client {
        static ID_COUNTER: AtomicU64 = AtomicU64::new(0);
        Client {
            id: ClientId(ID_COUNTER.fetch_add(1, Ordering::Relaxed)),
            user,
            room,
            due: Instant::now(),
            rtc,
            video: false,
            sound: None,
            send_only: false,
            game: false,
            share_h264: cfg.share_h264,
            player: None,
            pad: None,
            sharing: false,
            sharing_sound: false,
            watching: HashSet::new(),
            events,
            advertised,
            pending: None,
            answer_timeout: cfg.answer_timeout,
            held: false,
            share_ceiling_bps: cfg.share_ceiling_bps,
            share_ceiling_secs: cfg.share_ceiling_secs,
            share_rate: RateMeter::new(),
            over_ceiling: 0,
            socket_v6,
            tracks_in: vec![],
            tracks_out: vec![],
            tracks_changed: false,
            keyframe_limits: vec![],
            keyframe_interval: cfg.keyframe_interval,
            restart: Restart::None,
            ice_restart_timeout: cfg.ice_restart_timeout,
            keyframe_counters: Arc::default(),
            layer_reader: LayerReader::default(),
            layer_rates: LayerRates::default(),
            units: Units::default(),
            share_clock: ShareClock::default(),
        }
    }

    /// The local address to report for a datagram from `source`. str0m drops STUN that does
    /// not arrive on one of its host candidates, and with `bind` = 0.0.0.0 (or behind NAT) the
    /// socket's own address is not one, so we attribute traffic to an advertised address.
    pub fn local_addr_for(&self, source: SocketAddr, socket_addr: SocketAddr) -> SocketAddr {
        self.advertised
            .iter()
            .copied()
            .find(|a| a.is_ipv4() == source.ip().to_canonical().is_ipv4())
            .unwrap_or(socket_addr)
    }

    /// End the session and emit `SfuEvent::Closed`. Called exactly once, when the client is removed.
    pub fn close(&mut self) {
        self.rtc.disconnect();
        let _ = self.events.send(SfuEvent::Closed);
    }

    /// See `SfuHandle::hold`.
    pub fn hold(&mut self, on: bool) {
        self.held = on;
        if !on && let Some((_, sent)) = &mut self.pending {
            *sent = Instant::now();
        }
    }

    /// See `SfuHandle::restart_ice`. A restart already in the outstanding offer is not asked for twice.
    pub fn want_ice_restart(&mut self) {
        if self.restart != Restart::Offered {
            self.restart = Restart::Wanted;
        }
    }

    pub fn handle_input(&mut self, input: Input) {
        if !self.rtc.is_alive() {
            return;
        }
        if let Err(e) = self.rtc.handle_input(input) {
            warn!("client {} disconnected: {e:?}", self.user);
            self.rtc.disconnect();
        }
    }

    /// The media kind the session's negotiated payload type `pt` carries (its RTX and RED types included).
    pub fn kind_of_pt(&self, pt: u8) -> Option<MediaKind> {
        let pt = pt.into();
        self.rtc
            .codec_config()
            .params()
            .iter()
            .find(|p| p.pt() == pt || p.resend() == Some(pt) || p.red() == Some(pt))
            .map(|p| p.spec().codec.kind())
    }

    /// Whether the RTP packet `data` stops at the socket: H.264, or a repeat of it, that this client may not send. A game
    /// may send all of it (ADR 0026), a person who shares only [`SHARE_H264`], and only where shares may be H.264. str0m
    /// puts the pieces of a frame together before anything else here looks at them, so what nobody wants never gets there.
    pub fn refuses(&self, data: &[u8]) -> bool {
        if self.game || !matches!(data, [128..=191, second, ..] if !(192..=223).contains(second)) {
            return false;
        }
        let pt = (data[1] & 0x7f).into();
        let params = self.rtc.codec_config().params().iter();
        params
            .filter(|p| p.spec().codec == Codec::H264)
            .filter(|p| !(self.share_h264 && self.sharing && is_share_h264(p.spec())))
            .any(|p| p.pt() == pt || p.resend() == Some(pt))
    }

    pub fn poll_output(&mut self, out: &mut Writer<'_>, stats: &Counters) -> Propagated {
        if !self.rtc.is_alive() {
            return Propagated::Noop;
        }
        if !self.held
            && let Some((_, sent)) = &self.pending
            && sent.elapsed() > self.answer_timeout
        {
            // No more offers can go out until this one is answered: end it so the server rejoins.
            warn!("client {} did not answer an offer in time", self.user);
            self.rtc.disconnect();
            return Propagated::Noop;
        }
        if let Restart::Connecting(by) = self.restart
            && Instant::now() > by
        {
            warn!("client {} did not connect after an ice restart", self.user);
            self.rtc.disconnect();
            return Propagated::Noop;
        }
        if self.negotiate_if_needed() {
            return Propagated::Noop;
        }
        self.send_due_keyframe_requests(Instant::now());
        match self.rtc.poll_output() {
            // Wake in time for a merged keyframe request.
            Ok(Output::Timeout(t)) => Propagated::Timeout(
                self.keyframe_limits
                    .iter()
                    .filter_map(|(_, l)| l.deadline())
                    .fold(t, Instant::min),
            ),
            Ok(output) => self.handle_output(output, out, stats),
            Err(e) => {
                warn!("client {} poll_output failed: {e:?}", self.user);
                self.rtc.disconnect();
                Propagated::Noop
            }
        }
    }

    fn handle_output(
        &mut self,
        output: Output,
        out: &mut Writer<'_>,
        stats: &Counters,
    ) -> Propagated {
        match output {
            Output::Transmit(t) => {
                let destination = match t.destination {
                    SocketAddr::V4(v4) if self.socket_v6 => {
                        SocketAddr::new(v4.ip().to_ipv6_mapped().into(), v4.port())
                    }
                    d => d,
                };
                // Counted before the send, so a peer that got the datagram never reads a count without it.
                let kind = classify(&t.contents, |pt| self.kind_of_pt(pt));
                stats.packet_out(kind);
                out.send(t.contents.into(), destination, kind, stats);
                Propagated::Noop
            }
            Output::Timeout(t) => Propagated::Timeout(t),
            Output::Event(e) => match e {
                // A lost connection ends the session, unless the client asked for an ICE restart: then the
                // restart's own timeout ends it if it does not connect.
                Event::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                    if self.restart == Restart::None {
                        warn!("client {} ice disconnected", self.user);
                        self.rtc.disconnect();
                    } else {
                        debug!("client {} ice disconnected during a restart", self.user);
                    }
                    Propagated::Noop
                }
                Event::IceConnectionStateChange(
                    IceConnectionState::Connected | IceConnectionState::Completed,
                ) => {
                    if matches!(self.restart, Restart::Connecting(_)) {
                        debug!("client {} connected after an ice restart", self.user);
                        self.restart = Restart::None;
                    }
                    Propagated::Noop
                }
                // The offer check allows two audio m-lines and one video, so at most three of these. A client without a
                // microphone may offer its voice m-line inactive: then it has no voice track, and the others get none.
                Event::MediaAdded(m)
                    if matches!(m.direction, Direction::RecvOnly | Direction::SendRecv) =>
                {
                    let role = match m.kind {
                        MediaKind::Video => Role::Screen,
                        MediaKind::Audio if self.sound == Some(m.mid) => Role::ShareSound,
                        MediaKind::Audio => Role::Voice,
                    };
                    let track = Arc::new(TrackIn {
                        origin: self.id,
                        user: self.user.clone(),
                        mid: m.mid,
                        role,
                        game: self.game,
                    });
                    let weak = Arc::downgrade(&track);
                    self.tracks_in.push(track);
                    Propagated::TrackOpen(self.id, weak)
                }
                Event::MediaData(data) => self.media_in(data, stats),
                // The viewer's receiver reports for a forwarded video track: its loss picks the layers it gets.
                Event::MediaEgressStats(s) => {
                    if let Some(loss) = s.loss
                        && let Some(t) = self.tracks_out.iter_mut().find(|t| t.mid() == Some(s.mid))
                    {
                        t.chooser.report(loss, t.top, s.timestamp);
                    }
                    Propagated::Noop
                }
                Event::KeyframeRequest(r) => Propagated::KeyframeRequest(self.id, r.mid, r.kind),
                // Only a client whose offer had a data channel gets these, and `offer::parse` takes one only while
                // `SfuConfig::game` is on.
                Event::ChannelOpen(id, label) => {
                    if label == game::CHANNEL && self.pad.is_none() {
                        self.pad = Some(id);
                    } else {
                        self.rtc.direct_api().close_data_channel(id);
                    }
                    Propagated::Noop
                }
                Event::ChannelClose(id) if self.pad == Some(id) => {
                    self.pad = None;
                    Propagated::Pad(self.id, None)
                }
                // A game has nothing to say here.
                Event::ChannelData(d) if self.pad == Some(d.id) && d.binary && !self.game => {
                    Propagated::Pad(self.id, Some(d.data))
                }
                _ => Propagated::Noop,
            },
        }
    }

    /// A frame this client sent. What belongs to a share stops here while the server says there is none.
    fn media_in(&mut self, mut data: MediaData, stats: &Counters) -> Propagated {
        let role = self
            .tracks_in
            .iter()
            .find(|t| t.mid == data.mid)
            .map_or(Role::Voice, |t| t.role);
        if !role.shared() {
            return Propagated::MediaData(self.id, data, None);
        }
        // Read before the drop below: a dependency descriptor's structure rides on a keyframe, and a keyframe dropped
        // here (it beat the share's start to the SFU) must still teach the reader the layers, or every later frame reads
        // as unlayered until the next keyframe.
        let frame = (role == Role::Screen)
            .then(|| self.layer_reader.read(&data))
            .flatten();
        let sharing = self.sharing && (role == Role::Screen || self.sharing_sound);
        // The sound counts toward the ceiling too, so a client cannot send past it there.
        if !sharing || !self.share_within_ceiling(data.data.len(), data.network_time) {
            let why = if sharing {
                MediaDrop::OverCeiling
            } else {
                MediaDrop::NotSharing
            };
            stats.media_dropped(role.kind(), why);
            return Propagated::Noop;
        }
        // A game's too: its token is no reason to send every room's packets.
        if data.params.spec().codec == Codec::H264 {
            let (first, last) = (**data.seq_range.start(), **data.seq_range.end());
            let packets = last.saturating_sub(first) as usize + 1;
            if !self.units.take(&data.data, packets, data.network_time) {
                stats.media_dropped(role.kind(), MediaDrop::Pieces);
                // The viewers cannot see the gap: the packets they get are numbered anew, so none of them would ask.
                self.request_keyframe(data.mid, KeyframeRequestKind::Pli, Instant::now());
                return Propagated::Noop;
            }
        }
        let layered = frame.map(|frame| {
            self.layer_rates
                .add(frame.layer, data.data.len(), data.network_time);
            Layered {
                frame,
                cumulative: self.layer_rates.cumulative(),
                top: self.layer_rates.top(),
            }
        });
        // From here on the frame's time is when it was captured, not when it came.
        let report = data.last_sender_info.map(|r| (r.ntp_time, r.rtp_time));
        data.network_time = self
            .share_clock
            .captured(role, data.time, report, data.network_time);
        Propagated::MediaData(self.id, data, layered)
    }

    /// Meter `bytes` of incoming video or share sound. False while not sharing, and from the moment the share
    /// stays over the ceiling, which ends it and tells the client with `SfuEvent::ShareCut`.
    fn share_within_ceiling(&mut self, bytes: usize, now: Instant) -> bool {
        if !self.sharing {
            return false;
        }
        let Some(bps) = self.share_rate.add(bytes, now) else {
            return true;
        };
        if bps <= self.share_ceiling_bps {
            self.over_ceiling = 0;
            return true;
        }
        self.over_ceiling += 1;
        if self.over_ceiling < self.share_ceiling_secs {
            return true;
        }
        warn!("client {} share cut at {bps} bit/s", self.user);
        self.sharing = false;
        self.sharing_sound = false;
        self.over_ceiling = 0;
        let _ = self.events.send(SfuEvent::ShareCut);
        false
    }

    /// Ask this client for a keyframe on its incoming m-line `mid`, for a viewer or a new watch. At most one
    /// request per `SfuConfig::keyframe_interval` goes out; the ones in between are merged (see `keyframe.rs`).
    pub fn request_keyframe(&mut self, mid: Mid, kind: KeyframeRequestKind, now: Instant) {
        let interval = self.keyframe_interval;
        let limiter = match self.keyframe_limits.iter_mut().position(|(m, _)| *m == mid) {
            Some(i) => &mut self.keyframe_limits[i].1,
            None => {
                self.keyframe_limits
                    .push((mid, KeyframeLimiter::new(interval)));
                &mut self.keyframe_limits.last_mut().expect("just pushed").1
            }
        };
        match limiter.request(kind, now) {
            Verdict::Forward(kind) => self.send_keyframe_request(mid, kind),
            Verdict::Suppressed => self.keyframe_counters.add_suppressed(),
        }
    }

    /// Send the merged keyframe requests whose interval has ended.
    fn send_due_keyframe_requests(&mut self, now: Instant) {
        for i in 0..self.keyframe_limits.len() {
            let (mid, limiter) = &mut self.keyframe_limits[i];
            let mid = *mid;
            if let Some(kind) = limiter.due(now) {
                self.send_keyframe_request(mid, kind);
            }
        }
    }

    fn send_keyframe_request(&mut self, mid: Mid, kind: KeyframeRequestKind) {
        self.keyframe_counters.add_forwarded();
        if let Some(mut writer) = self.rtc.writer(mid)
            && let Err(e) = writer.request_keyframe(None, kind)
        {
            debug!("client {} keyframe request failed: {e:?}", self.user);
        }
    }

    /// The incoming track this client gets on its outgoing m-line `mid`.
    pub fn track_in_of(&self, mid: Mid) -> Option<Arc<TrackIn>> {
        self.tracks_out
            .iter()
            .find(|t| t.mid() == Some(mid))
            .and_then(|t| t.track_in.upgrade())
    }

    /// A client left the SFU: some of `tracks_out` may have lost their origin.
    pub fn origin_left(&mut self) {
        self.tracks_changed = true;
    }

    fn negotiate_if_needed(&mut self) -> bool {
        // Nothing to offer unless a track changed or the client asked for an ICE restart.
        if self.pending.is_some() || !(self.tracks_changed || self.restart == Restart::Wanted) {
            return false;
        }

        // An Open track whose origin went away needs its m-line stopped.
        for track in &mut self.tracks_out {
            if let TrackOutState::Open(m) = track.state
                && track.track_in.upgrade().is_none()
            {
                track.state = TrackOutState::ToStop(m);
            }
        }
        // A track whose origin left before it was ever negotiated needs no m-line at all.
        self.tracks_out
            .retain(|t| t.state != TrackOutState::ToOpen || t.track_in.strong_count() > 0);

        let mut change = self.rtc.sdp_api();
        let restart = self.restart == Restart::Wanted;
        if restart {
            // Keep our host candidates: the SFU's addresses did not change, the client's did.
            change.ice_restart(true);
        }
        for track in &mut self.tracks_out {
            match track.state {
                TrackOutState::ToOpen => {
                    if let Some(track_in) = track.track_in.upgrade() {
                        // str0m drops non-token chars (RFC 8830) and truncates to 64; user ids
                        // must stay within that to round-trip. Track id: str0m picks a random one.
                        let mid = change.add_media(
                            track_in.role.kind(),
                            Direction::SendOnly,
                            Some(stream_id(&track_in, self.sound.is_some())),
                            None,
                            None,
                        );
                        track.state = TrackOutState::Negotiating(mid);
                    }
                }
                TrackOutState::ToStop(mid) => {
                    change.stop_media(mid);
                    track.state = TrackOutState::NegotiatingStop(mid);
                }
                _ => {}
            }
        }

        if !change.has_changes() {
            self.tracks_changed = false;
            return false;
        }
        let Some((offer, pending)) = change.apply() else {
            return false;
        };
        // Everything is in this offer; a change while it is out sets the flag again.
        self.tracks_changed = false;
        self.pending = Some((pending, Instant::now()));
        if restart {
            self.restart = Restart::Offered;
        }
        let _ = self.events.send(SfuEvent::Offer(offer.to_sdp_string()));
        true
    }

    pub fn handle_answer(&mut self, sdp: &str) {
        let Some((pending, _)) = self.pending.take() else {
            debug!("client {} sent an answer with no offer pending", self.user);
            return;
        };
        let result = SdpAnswer::from_sdp_string(sdp)
            .map_err(|e| e.to_string())
            .and_then(|answer| {
                self.rtc
                    .sdp_api()
                    .accept_answer(pending, answer)
                    .map_err(|e| e.to_string())
            });
        if let Err(e) = result {
            // Our view of the m-lines no longer matches the client's: end the session.
            warn!("client {} bad answer: {e}", self.user);
            self.rtc.disconnect();
            return;
        }
        if self.restart == Restart::Offered {
            self.restart = Restart::Connecting(Instant::now() + self.ice_restart_timeout);
        }

        for track in &mut self.tracks_out {
            if let TrackOutState::Negotiating(m) = track.state {
                track.state = TrackOutState::Open(m);
            }
        }
        // Stopped m-lines (port 0) can be recycled by a later add_media.
        self.tracks_out
            .retain(|t| !matches!(t.state, TrackOutState::NegotiatingStop(_)));
    }

    pub fn handle_track_open(&mut self, track_in: Weak<TrackIn>) {
        if self.send_only {
            return;
        }
        // Video only for a client whose offer had video, and share sound only for one whose offer had that: an older
        // build has neither.
        let wanted = match track_in.upgrade().map(|t| t.role) {
            None | Some(Role::Voice) => true,
            Some(Role::Screen) => self.video,
            Some(Role::ShareSound) => self.sound.is_some(),
        };
        if !wanted {
            return;
        }
        // A client joining while a TrackOpen is still queued subscribes from `tracks_in` at join
        // and then gets the TrackOpen too; a second m-line would be a silent duplicate stream.
        if self
            .tracks_out
            .iter()
            .any(|t| Weak::ptr_eq(&t.track_in, &track_in))
        {
            return;
        }
        let Some((origin, mid_in, role)) = track_in.upgrade().map(|t| (t.origin, t.mid, t.role))
        else {
            return; // its sender already left
        };
        self.tracks_out.push(TrackOut {
            track_in,
            origin,
            mid_in,
            state: TrackOutState::ToOpen,
            layers: LayerFilter::default(),
            chooser: Chooser::default(),
            top: 0,
            shift: (!role.shared()).then_some(0),
            buffer: None,
        });
        self.tracks_changed = true;
    }

    /// Send `message` to this game on its pad channel. A game that cannot be told to let go of the buttons is ended.
    fn tell_game(&mut self, message: &[u8]) {
        let Some(mut channel) = self.pad.and_then(|id| self.rtc.channel(id)) else {
            return;
        };
        if !matches!(channel.write(true, message), Ok(true)) && message == game::GONE {
            warn!("game {} does not take the pad's messages: ended", self.user);
            self.rtc.disconnect();
        }
    }

    /// `player` plays this game from now on, or nobody. What the one before held is let go of first.
    pub fn set_player(&mut self, player: Option<ClientId>) {
        self.tell_game(game::GONE);
        self.player = player.map(|id| Player::new(id, Instant::now()));
    }

    /// `message` came from the player's pad. None: their channel closed.
    pub fn pad_in(&mut self, message: Option<&[u8]>) {
        let Some(message) = message else {
            return self.tell_game(game::GONE);
        };
        let taken = self
            .player
            .as_mut()
            .and_then(|p| p.take(message, Instant::now()));
        if let Some(state) = taken {
            self.tell_game(&state);
        }
    }

    /// `plays`: this client plays the game that `data` is the picture of.
    pub fn handle_media_data_out(
        &mut self,
        origin: ClientId,
        data: &MediaData,
        kind: MediaKind,
        layered: Option<&Layered>,
        plays: bool,
        stats: &Counters,
    ) {
        // `origin` is sending, so it is still here and so are its tracks.
        let Some(at) = self
            .tracks_out
            .iter()
            .position(|o| o.origin == origin && o.mid_in == data.mid)
        else {
            return;
        };
        let Some(mid) = self.tracks_out[at].mid() else {
            return;
        };
        let Some(writer) = self.rtc.writer(mid) else {
            return;
        };
        // `match_params` looks at what the SFU knows, not at what this viewer's answer took: a picture in a codec it did
        // not take just stops there.
        let pt = writer
            .match_params(data.params)
            .filter(|pt| writer.payload_params().any(|p| p.pt() == *pt));
        let Some(pt) = pt else {
            stats.media_dropped(kind, MediaDrop::Codec);
            return;
        };
        if let Some(l) = layered {
            let track = &mut self.tracks_out[at];
            track.top = l.top;
            let was = track.layers.target;
            track.layers.target = track.chooser.target(l.top, Instant::now());
            if track.layers.target != was {
                debug!(
                    "client {} layers {was} -> {} (layer bitrates {:?})",
                    self.user, track.layers.target, l.cumulative
                );
            }
            if !track.layers.forward(l.frame) {
                stats.media_dropped(kind, MediaDrop::Layer);
                return;
            }
        }
        let Some(writer) = self.rtc.writer(mid) else {
            return;
        };
        let shift = *self.tracks_out[at]
            .shift
            .get_or_insert_with(|| shift_from_zero(data.time));
        let time = MediaTime::new(data.time.numer() + shift, data.time.frequency());
        let track = &mut self.tracks_out[at];
        track.buffer = Buffer::next(plays, track.buffer);
        let writer = match track.buffer.map(Buffer::bounds) {
            Some((min, max)) => writer.playout_delay(min, max),
            None => writer,
        };
        if let Err(e) = writer.write(pt, data.network_time, time, data.data.clone()) {
            warn!("client {} write failed: {e:?}", self.user);
            stats.media_dropped(kind, MediaDrop::WriteFailed);
            self.rtc.disconnect();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::assert_matches;

    fn client() -> Client {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let rtc = Rtc::builder().build(Instant::now());
        let cfg = SfuConfig {
            answer_timeout: Duration::MAX,
            ..Default::default()
        };
        Client::new(rtc, "r".into(), "b".into(), tx, vec![], false, &cfg)
    }

    fn track(mid: &str, role: Role) -> Arc<TrackIn> {
        Arc::new(TrackIn {
            origin: ClientId(u64::MAX),
            user: "a".into(),
            mid: Mid::from(mid),
            role,
            game: false,
        })
    }

    #[test]
    fn track_open_is_idempotent() {
        let mut c = client();
        let track = track("0", Role::Voice);
        // The join-time subscription and the queued TrackOpen deliver the same track.
        c.handle_track_open(Arc::downgrade(&track));
        c.handle_track_open(Arc::downgrade(&track));
        assert_eq!(c.tracks_out.len(), 1);
    }

    #[test]
    fn video_only_for_a_client_with_video() {
        let mut c = client();
        let (audio, video) = (track("0", Role::Voice), track("1", Role::Screen));
        c.handle_track_open(Arc::downgrade(&audio));
        c.handle_track_open(Arc::downgrade(&video));
        assert_eq!(c.tracks_out.len(), 1, "an audio-only client got video");
        c.video = true;
        c.handle_track_open(Arc::downgrade(&video));
        assert_eq!(c.tracks_out.len(), 2);
    }

    #[test]
    fn share_sound_only_for_a_client_with_share_sound() {
        let mut c = client();
        c.video = true;
        let (screen, sound) = (track("1", Role::Screen), track("2", Role::ShareSound));
        c.handle_track_open(Arc::downgrade(&screen));
        c.handle_track_open(Arc::downgrade(&sound));
        assert_eq!(c.tracks_out.len(), 1, "an older client got share sound");
        c.sound = Some(Mid::from("2"));
        c.handle_track_open(Arc::downgrade(&sound));
        assert_eq!(c.tracks_out.len(), 2);
    }

    /// Browsers sync the tracks of one stream: a share's picture and sound, and not the voice.
    #[test]
    fn a_share_is_a_stream_of_its_own_for_a_client_with_share_sound() {
        let ids = |sound| {
            [Role::Voice, Role::Screen, Role::ShareSound].map(|r| stream_id(&track("0", r), sound))
        };
        assert_eq!(ids(true), ["a", "a-share", "a-share"]);
        assert_eq!(ids(false)[..2], ["a", "a"]);
    }

    #[test]
    fn share_is_cut_only_after_windows_over_the_ceiling_in_a_row() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let cfg = SfuConfig {
            answer_timeout: Duration::MAX,
            share_ceiling_bps: 8_000_000,
            share_ceiling_secs: 2,
            ..Default::default()
        };
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let (over, under) = (2_000_000, 500_000); // bytes in one window: 16 and 4 Mbit/s
        let rtc = Rtc::builder().build(t0);
        let mut c = Client::new(rtc, "r".into(), "b".into(), tx, vec![], false, &cfg);
        c.sharing = true;
        // The first call opens the first window. Over, under, over: the count starts again.
        for (bytes, s) in [(0, 0), (over, 1), (under, 2), (over, 3)] {
            assert!(c.share_within_ceiling(bytes, at(s)), "cut at {s} s");
        }
        assert!(c.sharing && rx.try_recv().is_err());
        // A second window over in a row cuts the share.
        assert!(!c.share_within_ceiling(over, at(4)));
        assert!(!c.sharing);
        assert_matches!(rx.try_recv(), Ok(SfuEvent::ShareCut));
    }
}
