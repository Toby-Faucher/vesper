//! The SFU loop: owns the UDP socket and every client, routes packets, and forwards media
//! between clients of the same room. Adapted from str0m's `examples/chat.rs` `run`.

use std::collections::{HashSet, VecDeque};
use std::io::ErrorKind;
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use str0m::change::SdpOffer;
use str0m::media::{KeyframeRequestKind, MediaKind, Mid};
use str0m::net::{Protocol, Receive};
use str0m::rtp::{Extension, dependency_descriptor as dd};
use str0m::{Candidate, Input, Rtc};
use tokio::sync::mpsc as tmpsc;
use tracing::{debug, warn};

use crate::client::{Client, ClientId, Propagated};
use crate::keyframe::KeyframeCounters;
use crate::recv::Reader;
use crate::send::Writer;
use crate::stats::{Counters, MediaDrop, classify};
use crate::{Command, JoinError, JoinOk, SfuConfig, SfuEvent};

/// Upper bound on one loop iteration's socket wait, so commands (joins, answers) are picked up
/// within this time even when the socket is idle.
const MAX_WAIT: Duration = Duration::from_millis(10);
/// The dependency descriptor's header extension id in the SFU's offers (the desktop client offers the same).
pub const DD_EXTENSION_ID: u8 = 14;

pub(crate) fn run(
    socket: UdpSocket,
    rx: Receiver<Command>,
    cfg: SfuConfig,
    stats: &Counters,
    keyframes: Arc<KeyframeCounters>,
) {
    let socket_addr = socket.local_addr().expect("bound socket has an address");
    let mut advertised = cfg.advertised.clone();
    let mut clients: Vec<Client> = vec![];
    let mut to_propagate: VecDeque<Propagated> = VecDeque::new();
    // Force-muted users: their audio is dropped at the forward point, whatever the client sends.
    let mut muted: HashSet<String> = HashSet::new();
    let mut reader = Reader::new();
    let mut writer = Writer::new(&socket);

    loop {
        // Dropping a client drops its incoming tracks, which makes the other clients stop them.
        let before = clients.len();
        clients.retain_mut(|c| {
            let alive = c.rtc.is_alive();
            if !alive {
                c.close();
            }
            alive
        });
        if clients.len() != before {
            clients.iter_mut().for_each(Client::origin_left);
            publish_live(&clients, stats);
        }

        loop {
            match rx.try_recv() {
                Ok(cmd) => handle_command(
                    cmd,
                    &mut clients,
                    &mut muted,
                    &mut advertised,
                    socket_addr,
                    &cfg,
                    stats,
                    &keyframes,
                ),
                Err(TryRecvError::Empty) => break,
                // Every SfuHandle is gone: shut down, telling clients their sessions ended.
                Err(TryRecvError::Disconnected) => {
                    clients.iter_mut().for_each(Client::close);
                    return;
                }
            }
        }

        // Only the clients str0m asks for get a timeout; every client is polled first (an idle one answers at once).
        // str0m packetizes written media only in a timeout, so media delivered last pass makes its client due at
        // once, and it goes out now rather than after the wait. At most two timeouts a pass, so a client that stays
        // due cannot hold the loop.
        let now = Instant::now();
        let mut timeout = now + MAX_WAIT;
        for client in clients.iter_mut() {
            client.due = poll_until_timeout(client, &mut to_propagate, &mut writer, stats);
            for _ in 0..2 {
                if client.due > now {
                    break;
                }
                client.handle_input(Input::Timeout(now));
                client.due = poll_until_timeout(client, &mut to_propagate, &mut writer, stats);
            }
            timeout = timeout.min(client.due);
        }

        // Deliver everything queued, then poll once: str0m queues each write until the next poll, and a poll of
        // every client after each delivered packet repeated the same work. Delivery never queues more.
        if !to_propagate.is_empty() {
            for p in to_propagate.drain(..) {
                propagate(&p, &mut clients, &muted, stats);
            }
            continue;
        }

        // Everything made this pass goes out before the wait.
        writer.flush(stats);

        // The read timeout must not be 0.
        let wait = timeout
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1));
        // set_read_timeout only fails for a zero duration (ruled out above) or a bad fd, which
        // would be our bug, so panicking here is correct; AliveGuard reports the dead thread.
        socket
            .set_read_timeout(Some(wait))
            .expect("non-zero read timeout on an owned socket");

        match reader.recv(&socket) {
            // str0m wants each input drained to its timeout before the next one, so each
            // datagram's client is polled before the next datagram goes in.
            Ok(_) => {
                for (data, source) in reader.packets() {
                    if let Some(client) = route(data, source, socket_addr, &mut clients, stats) {
                        client.due =
                            poll_until_timeout(client, &mut to_propagate, &mut writer, stats);
                    }
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            // e.g. ECONNREFUSED from an ICMP unreachable after a client vanished.
            Err(e) => debug!("udp recv failed: {e}"),
        }
    }
}

fn receive(data: &[u8], source: SocketAddr, destination: SocketAddr) -> Option<Input<'_>> {
    Some(Input::Receive(
        Instant::now(),
        Receive {
            proto: Protocol::Udp,
            source,
            destination,
            contents: data.try_into().ok()?,
        },
    ))
}

/// Warn about advertised sets clients cannot use to reach a socket bound to `bind`.
pub(crate) fn check_advertised(bind: SocketAddr, advertised: &[SocketAddr]) {
    // A [::] socket is dual-stack (on Linux by default), so it serves both families.
    let dual_stack = bind.is_ipv6() && bind.ip().is_unspecified();
    if advertised.is_empty() {
        warn!("no advertised addresses: clients cannot reach the SFU on {bind}");
    } else if !dual_stack && !advertised.iter().any(|a| a.is_ipv4() == bind.is_ipv4()) {
        warn!("no advertised address {advertised:?} has the same IP family as bind {bind}");
    }
}

/// Live sessions and the rooms they are in, for [`Counters`]. Few clients, so a quadratic count beats a set.
fn publish_live(clients: &[Client], stats: &Counters) {
    let live = || clients.iter().filter(|c| c.rtc.is_alive());
    let rooms = live()
        .enumerate()
        .filter(|(i, c)| !live().take(*i).any(|o| o.room == c.room))
        .count();
    stats.set_live(live().count() as u64, rooms as u64);
}

/// Give a datagram to the client it belongs to, and return that client.
fn route<'c>(
    data: &[u8],
    source: SocketAddr,
    socket_addr: SocketAddr,
    clients: &'c mut [Client],
    stats: &Counters,
) -> Option<&'c mut Client> {
    // A dual-stack socket reports IPv4 peers as ::ffff:a.b.c.d; str0m and the SDP know them as
    // plain IPv4, so canonicalize (Client maps them back when sending).
    let source = SocketAddr::new(source.ip().to_canonical(), source.port());
    // rtc.accepts() demultiplexes on source address / STUN credentials, not destination.
    let Some(probe) = receive(data, source, socket_addr) else {
        stats.packet_in(classify(data, |_| None));
        return None;
    };
    let Some(client) = clients.iter_mut().find(|c| c.rtc.accepts(&probe)) else {
        // Common: a client's first STUN can beat its join being processed.
        debug!("no client accepts udp input from {source}");
        let kind = classify(data, |_| None);
        stats.packet_in(kind);
        stats.no_session(kind);
        return None;
    };
    stats.packet_in(classify(data, |pt| client.kind_of_pt(pt)));
    let destination = client.local_addr_for(source, socket_addr);
    client.handle_input(receive(data, source, destination)?);
    Some(client)
}

#[allow(clippy::too_many_arguments)]
fn handle_command(
    cmd: Command,
    clients: &mut Vec<Client>,
    muted: &mut HashSet<String>,
    advertised: &mut Vec<SocketAddr>,
    socket_addr: SocketAddr,
    cfg: &SfuConfig,
    stats: &Counters,
    keyframes: &Arc<KeyframeCounters>,
) {
    match cmd {
        Command::Join {
            room,
            user,
            offer,
            reply,
        } => {
            let (mut client, answer_sdp, events) = match new_client(
                &room,
                &user,
                &offer,
                advertised,
                socket_addr,
                cfg,
                keyframes,
            ) {
                Ok(v) => v,
                Err(e) => {
                    let _ = reply.send(Err(e));
                    return;
                }
            };
            // Superseded: the retain at the top of the loop closes and removes them. Every one, not the
            // first: two re-joins in one command drain leave an ended session ahead of a live one.
            for old in clients.iter_mut().filter(|c| c.user == user) {
                old.rtc.disconnect();
            }
            // Subscribe the newcomer to everyone already in the room.
            for track in clients
                .iter()
                .filter(|c| c.room == room && c.user != user && c.rtc.is_alive())
                .flat_map(|c| c.tracks_in.iter())
            {
                client.handle_track_open(Arc::downgrade(track));
            }
            // Counted before the reply, so a caller that got it reads a count with this session in it.
            clients.push(client);
            publish_live(clients, stats);
            if reply.send(Ok(JoinOk { answer_sdp, events })).is_err() {
                clients.pop();
                clients.iter_mut().for_each(Client::origin_left);
                publish_live(clients, stats);
            }
        }
        Command::Answer { user, sdp } => match live(clients, &user) {
            Some(c) => c.handle_answer(&sdp),
            None => debug!("answer for unknown user {user}"),
        },
        Command::Leave { user } => {
            if let Some(c) = live(clients, &user) {
                c.rtc.disconnect();
            }
        }
        Command::SetMuted { user, muted: true } => {
            muted.insert(user);
        }
        Command::SetMuted { user, muted: false } => {
            muted.remove(&user);
        }
        Command::SetSharing { user, on } => {
            if let Some(c) = live(clients, &user) {
                c.sharing = on;
            }
        }
        Command::Watch { viewer, sharer, on } => {
            // A new viewer needs a keyframe to show anything.
            if on && let Some(s) = live(clients, &sharer) {
                let video = s.tracks_in.iter().find(|t| t.kind == MediaKind::Video);
                if let Some(mid) = video.map(|t| t.mid) {
                    s.request_keyframe(mid, KeyframeRequestKind::Pli, Instant::now());
                }
            }
            if let Some(c) = live(clients, &viewer) {
                if on {
                    c.watching.insert(sharer);
                } else {
                    c.watching.remove(&sharer);
                }
            }
        }
        Command::Hold { user, on } => {
            if let Some(c) = live(clients, &user) {
                c.hold(on);
            }
        }
        Command::RestartIce { user } => {
            if let Some(c) = live(clients, &user) {
                c.want_ice_restart();
            }
        }
        Command::SetAdvertised(addrs) => {
            check_advertised(socket_addr, &addrs);
            *advertised = addrs;
        }
        #[cfg(feature = "test-support")]
        Command::Panic => panic!("SFU panic requested by a test"),
    }
}

/// The live session of `user`: after a re-join the dead old session may still be in the list.
fn live<'a>(clients: &'a mut [Client], user: &str) -> Option<&'a mut Client> {
    clients
        .iter_mut()
        .find(|c| c.user == user && c.rtc.is_alive())
}

/// Untrusted input: a client needs exactly one audio m-line (its voice) and may have one video
/// m-line (its screen). More would let one client make the SFU hold (and offer others)
/// arbitrarily many tracks. Returns the offer and whether it had the video m-line.
pub(crate) fn parse_offer(offer: &str) -> Result<(SdpOffer, bool), JoinError> {
    let bad = |e: &dyn std::fmt::Display| JoinError::BadOffer(e.to_string());
    let m_lines: Vec<&str> = offer.lines().filter(|l| l.starts_with("m=")).collect();
    let count = |kind: &str| m_lines.iter().filter(|l| l.starts_with(kind)).count();
    let (audio, video) = (count("m=audio "), count("m=video "));
    if audio != 1 || video > 1 || m_lines.len() != audio + video {
        return Err(bad(&format!(
            "expected one audio and at most one video m-line, got {audio} audio and {video} video of {} (first: {:?})",
            m_lines.len(),
            m_lines.first()
        )));
    }
    let offer = SdpOffer::from_sdp_string(offer).map_err(|e| bad(&e))?;
    Ok((offer, video == 1))
}

fn new_client(
    room: &str,
    user: &str,
    offer: &str,
    advertised: &[SocketAddr],
    socket_addr: SocketAddr,
    cfg: &SfuConfig,
    keyframes: &Arc<KeyframeCounters>,
) -> Result<(Client, String, tmpsc::UnboundedReceiver<SfuEvent>), JoinError> {
    let bad = |e: &dyn std::fmt::Display| JoinError::BadOffer(e.to_string());
    let (offer, video) = parse_offer(offer)?;
    let mut rtc = Rtc::builder()
        .clear_codecs()
        .enable_opus(true, false)
        .enable_vp8(true)
        // Chromium and the desktop client mark their temporal layers in the dependency descriptor (`layers.rs`).
        .set_extension(
            DD_EXTENSION_ID,
            Extension::with_serializer(dd::URI, dd::Serializer),
        )
        // Each viewer's receiver reports, every second, for the temporal layers it gets (`layers::Chooser`).
        .set_stats_interval(Some(Duration::from_secs(1)))
        .build(Instant::now());
    for addr in advertised {
        match Candidate::host(*addr, "udp") {
            Ok(c) => {
                rtc.add_local_candidate(c);
            }
            Err(e) => warn!("skipping advertised address {addr}: {e}"),
        }
    }
    let answer = rtc.sdp_api().accept_offer(offer).map_err(|e| bad(&e))?;
    let (tx, events) = tmpsc::unbounded_channel();
    let mut client = Client::new(
        rtc,
        room.into(),
        user.into(),
        tx,
        advertised.to_vec(),
        socket_addr.is_ipv6(),
        cfg,
    );
    client.keyframe_counters = keyframes.clone();
    client.video = video;
    Ok((client, answer.to_sdp_string(), events))
}

fn poll_until_timeout(
    client: &mut Client,
    queue: &mut VecDeque<Propagated>,
    writer: &mut Writer<'_>,
    stats: &Counters,
) -> Instant {
    loop {
        if !client.rtc.is_alive() {
            return Instant::now();
        }
        match client.poll_output(writer, stats) {
            Propagated::Timeout(t) => return t,
            Propagated::Noop => {}
            p => queue.push_back(p),
        }
    }
}

/// Deliver one client's output to the other clients of its room. Video media goes only from a
/// sharing sender to the clients watching it; a force-mute drops only audio. A keyframe request
/// goes to the sender of the track it is about.
fn propagate(
    propagated: &Propagated,
    clients: &mut [Client],
    muted: &HashSet<String>,
    stats: &Counters,
) {
    let origin = match propagated {
        Propagated::TrackOpen(c, _) | Propagated::MediaData(c, ..) => *c,
        Propagated::KeyframeRequest(viewer, mid, kind) => {
            return forward_keyframe_request(clients, *viewer, *mid, *kind);
        }
        Propagated::Noop | Propagated::Timeout(_) => return,
    };
    let Some(at) = clients.iter().position(|c| c.id == origin) else {
        return;
    };
    // The sender apart from the others, so its room and user are borrowed, not copied, for each packet.
    let (before, rest) = clients.split_at_mut(at);
    let Some((sender, after)) = rest.split_first_mut() else {
        return;
    };
    let sender = &*sender;
    let mut video = false;
    if let Propagated::MediaData(_, data, _) = propagated {
        let Some(track) = sender.tracks_in.iter().find(|t| t.mid == data.mid) else {
            return;
        };
        video = track.kind == MediaKind::Video;
        let dropped = if video {
            !sender.sharing
        } else {
            muted.contains(&sender.user)
        };
        if dropped {
            let (kind, why) = if video {
                (MediaKind::Video, MediaDrop::NotSharing)
            } else {
                (MediaKind::Audio, MediaDrop::Muted)
            };
            stats.media_dropped(kind, why);
            return;
        }
    }
    let (room, user) = (&sender.room, &sender.user);
    for client in before
        .iter_mut()
        .chain(after.iter_mut())
        .filter(|c| c.room == *room)
    {
        match propagated {
            Propagated::TrackOpen(_, track) => client.handle_track_open(track.clone()),
            Propagated::MediaData(_, data, layered) => {
                if !video || client.watching.contains(user) {
                    let kind = if video {
                        MediaKind::Video
                    } else {
                        MediaKind::Audio
                    };
                    client.handle_media_data_out(origin, data, kind, layered.as_ref(), stats);
                }
            }
            Propagated::KeyframeRequest(..) | Propagated::Noop | Propagated::Timeout(_) => {}
        }
    }
}

/// Pass `viewer`'s keyframe request on its outgoing m-line `mid` to the client sending that track, through that
/// track's limiter (see `keyframe.rs`).
fn forward_keyframe_request(
    clients: &mut [Client],
    viewer: ClientId,
    mid: Mid,
    kind: KeyframeRequestKind,
) {
    let Some(track) = clients
        .iter()
        .find(|c| c.id == viewer)
        .and_then(|c| c.track_in_of(mid))
    else {
        return;
    };
    if let Some(origin) = clients.iter_mut().find(|c| c.id == track.origin) {
        origin.request_keyframe(track.mid, kind, Instant::now());
    }
}
