//! The SFU loop: owns the UDP socket and every client, routes packets, and forwards media
//! between clients of the same room. Adapted from str0m's `examples/chat.rs` `run`.

use std::collections::{HashSet, VecDeque};
use std::io::ErrorKind;
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use str0m::media::{KeyframeRequestKind, MediaKind, Mid};
use str0m::net::{Protocol, Receive};
use str0m::rtp::{Extension, dependency_descriptor as dd};
use str0m::{Candidate, Input, Rtc};
use tokio::sync::mpsc as tmpsc;
use tracing::{debug, warn};

use crate::client::{Client, ClientId, Propagated, SHARE_H264};
use crate::game;
use crate::keyframe::KeyframeCounters;
use crate::offer::{self, Role};
use crate::recv::Reader;
use crate::send::Writer;
use crate::stats::{Counters, MediaDrop, classify};
use crate::{As, Command, JoinError, JoinOk, SfuConfig, SfuEvent};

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
            player_left(&mut clients);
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
    if client.refuses(data) {
        stats.media_dropped(MediaKind::Video, MediaDrop::NotSharing);
        return None;
    }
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
            who,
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
            client.send_only = who != As::Person;
            client.game = who == As::Game;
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
        Command::SetShareSound { user, on } => {
            if let Some(c) = live(clients, &user) {
                c.sharing_sound = on;
            }
        }
        Command::Watch { viewer, sharer, on } => {
            // A new viewer needs a keyframe to show anything.
            if on && let Some(s) = live(clients, &sharer) {
                let video = s.tracks_in.iter().find(|t| t.role == Role::Screen);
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
        Command::SetPlayer { game, player } => {
            let id = player.and_then(|p| live(clients, &p).map(|c| (c.id, c.room.clone())));
            if let Some(c) = live(clients, &game).filter(|c| c.game) {
                let id = id.filter(|(_, room)| *room == c.room).map(|(id, _)| id);
                c.set_player(id);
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

/// A client left the SFU: a game it played lets go of its buttons.
fn player_left(clients: &mut [Client]) {
    for i in 0..clients.len() {
        if let Some(p) = clients[i].player.as_ref().map(|p| p.id)
            && !clients.iter().any(|c| c.id == p)
        {
            clients[i].set_player(None);
        }
    }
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
    let offer = offer::parse(offer, cfg.game)?;
    let mut builder = Rtc::builder()
        .clear_codecs()
        .enable_opus(true, false)
        .enable_vp8(true)
        // Chromium and the desktop client mark their temporal layers in the dependency descriptor (`layers.rs`).
        .set_extension(
            DD_EXTENSION_ID,
            Extension::with_serializer(dd::URI, dd::Serializer),
        )
        // Each viewer's receiver reports, every second, for the temporal layers it gets (`layers::Chooser`).
        .set_stats_interval(Some(Duration::from_secs(1)));
    if cfg.game {
        builder = builder
            .enable_h264(true)
            .set_extension(game::PLAYOUT_DELAY_ID, Extension::PlayoutDelay);
    } else if cfg.share_h264 {
        // After VP8, so a sharer who is told nothing sends that. The types are the ones `enable_h264` has for it.
        let (pt, repeats) = (108.into(), 109.into());
        builder
            .codec_config()
            .add_h264(pt, Some(repeats), true, SHARE_H264);
    }
    let mut rtc = builder.build(Instant::now());
    for addr in advertised {
        match Candidate::host(*addr, "udp") {
            Ok(c) => {
                rtc.add_local_candidate(c);
            }
            Err(e) => warn!("skipping advertised address {addr}: {e}"),
        }
    }
    let answer = rtc.sdp_api().accept_offer(offer.sdp).map_err(|e| bad(&e))?;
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
    client.video = offer.video;
    client.sound = offer.sound;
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

/// Deliver one client's output to the other clients of its room. A share's video and sound go
/// only from a sharing sender to the clients watching it; a force-mute drops the voice and the share's sound. A keyframe request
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
        Propagated::Pad(from, message) => {
            // From anyone but the player it goes nowhere.
            let game = clients
                .iter_mut()
                .find(|c| c.player.as_ref().is_some_and(|p| p.id == *from));
            if let Some(game) = game {
                game.pad_in(message.as_deref());
            }
            return;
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
    // A `TrackOpen` goes to everyone in the room.
    let mut role = Role::Voice;
    if let Propagated::MediaData(_, data, _) = propagated {
        let Some(track) = sender.tracks_in.iter().find(|t| t.mid == data.mid) else {
            return;
        };
        role = track.role;
        // Checked again for a share: it may have ended since the frame came in.
        let why = match role {
            Role::Voice | Role::ShareSound if muted.contains(&sender.user) => {
                Some(MediaDrop::Muted)
            }
            Role::Screen if !sender.sharing => Some(MediaDrop::NotSharing),
            Role::ShareSound if !(sender.sharing && sender.sharing_sound) => {
                Some(MediaDrop::NotSharing)
            }
            _ => None,
        };
        if let Some(why) = why {
            stats.media_dropped(role.kind(), why);
            return;
        }
    }
    let (room, user) = (&sender.room, &sender.user);
    let player = sender.player.as_ref().map(|p| p.id);
    for client in before
        .iter_mut()
        .chain(after.iter_mut())
        .filter(|c| c.room == *room)
    {
        match propagated {
            Propagated::TrackOpen(_, track) => client.handle_track_open(track.clone()),
            Propagated::MediaData(_, data, layered) => {
                if !role.shared() || client.watching.contains(user) {
                    client.handle_media_data_out(
                        origin,
                        data,
                        role.kind(),
                        layered.as_ref(),
                        role == Role::Screen && player == Some(client.id),
                        stats,
                    );
                }
            }
            Propagated::KeyframeRequest(..)
            | Propagated::Pad(..)
            | Propagated::Noop
            | Propagated::Timeout(_) => {}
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

#[cfg(test)]
mod tests {
    use str0m::format::Codec;
    use str0m::media::Direction;

    use super::*;

    /// A client that offers every kind of H.264, on an SFU with these settings.
    fn client_with_h264(cfg: &SfuConfig) -> Client {
        let mut app = Rtc::builder().enable_h264(true).build(Instant::now());
        let mut change = app.sdp_api();
        for kind in [MediaKind::Audio, MediaKind::Video] {
            change.add_media(kind, Direction::SendOnly, None, None, None);
        }
        let offer = change.apply().unwrap().0.to_sdp_string();
        let addr = "127.0.0.1:9".parse().unwrap();
        let counters = Arc::default();
        let joined = new_client("r", "a", &offer, &[addr], addr, cfg, &counters);
        joined.unwrap().0
    }

    /// Its packets and their repeats both: str0m gathers what comes either way.
    #[test]
    fn h264_stops_at_the_socket_unless_it_is_a_games() {
        let mut client = client_with_h264(&SfuConfig {
            game: true,
            ..Default::default()
        });
        let params = client.rtc.codec_config().params().to_vec();
        let mut h264 = 0;
        for p in &params {
            for pt in std::iter::once(p.pt()).chain(p.resend()) {
                let is = p.spec().codec == Codec::H264;
                h264 += usize::from(is);
                // With and without the marker bit.
                for second in [*pt, *pt | 0x80] {
                    assert_eq!(client.refuses(&[0x80, second, 0]), is, "{p:?}");
                }
            }
        }
        assert!(h264 >= 2, "a type and its repeats");
        assert!(!client.refuses(&[0x80, 200, 0]), "RTCP");
        assert!(!client.refuses(&[]));
        client.game = true;
        for p in &params {
            assert!(!client.refuses(&[0x80, *p.pt(), 0]));
        }
    }

    /// Where shares may be H.264 a person may send one kind of it, and only while they share. With games on too, the relay
    /// knows the other kinds, and still takes them from the game only.
    #[test]
    fn a_person_who_shares_may_send_one_kind_of_h264() {
        for (game, kinds) in [(false, 1), (true, 7)] {
            let mut client = client_with_h264(&SfuConfig {
                game,
                share_h264: true,
                ..Default::default()
            });
            let params = client.rtc.codec_config().params().to_vec();
            let h264 = || params.iter().filter(|p| p.spec().codec == Codec::H264);
            assert_eq!(h264().count(), kinds);
            let taken = |c: &Client| {
                let types = h264().flat_map(|p| [Some(p.pt()), p.resend()]);
                let taken = types.flatten().filter(|pt| !c.refuses(&[0x80, **pt, 0]));
                taken.count()
            };
            assert_eq!(taken(&client), 0, "no share");
            client.sharing = true;
            assert_eq!(taken(&client), 2, "one type and its repeats");
            let ok = h264().find(|p| !client.refuses(&[0x80, *p.pt(), 0]));
            let format = ok.unwrap().spec().format;
            assert_eq!(format.profile_level_id, Some(SHARE_H264));
            assert_eq!(format.packetization_mode, Some(1));
        }
    }
}
