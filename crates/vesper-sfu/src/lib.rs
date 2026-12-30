#![forbid(unsafe_code)]
//! SFU on str0m: one UDP socket, rooms keyed by name, Opus voice and one VP8 or H.264 screen with stereo Opus sound per client
//! forwarded as-is (no decoding, mixing or transcoding). The screen and its sound go only from a client the server
//! marked as sharing ([`SfuHandle::set_sharing`], [`SfuHandle::set_share_sound`]) to the clients watching it
//! ([`SfuHandle::watch`]).
//!
//! The str0m loop runs on its own OS thread; [`SfuHandle`] is a cloneable async facade over it.
//! Signaling is the caller's job: the client's offer goes into [`SfuHandle::join`], the SFU's
//! renegotiation offers come out as [`SfuEvent::Offer`] and their answers go back through
//! [`SfuHandle::answer`].

mod client;
mod clock;
mod game;
mod keyframe;
mod layers;
mod meter;
mod offer;
mod recv;
mod room;
mod send;
mod socket;
mod stats;
#[cfg(feature = "test-support")]
pub mod testing;
mod units;

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use tokio::sync::{mpsc as tmpsc, oneshot};

use keyframe::KeyframeCounters;
pub use keyframe::KeyframeStats;
use stats::Counters;
pub use stats::{ByKind, MediaDrop, PacketKind, SfuStats};
pub use str0m::media::MediaKind;

/// Build with struct syntax plus `..Default::default()` for the fields you don't set.
#[derive(Debug, Clone)]
pub struct SfuConfig {
    /// Address the single media UDP socket binds to.
    pub bind: SocketAddr,
    /// Addresses clients can reach that socket on; each becomes a host ICE candidate.
    pub advertised: Vec<SocketAddr>,
    /// How long a client may take to answer an [`SfuEvent::Offer`] before its session is closed.
    pub answer_timeout: Duration,
    /// A share whose incoming video and sound together stay above this many bits per second for
    /// `share_ceiling_secs` one-second windows in a row is cut ([`SfuEvent::ShareCut`]).
    pub share_ceiling_bps: u64,
    pub share_ceiling_secs: u32,
    /// `SO_RCVBUF` of the media socket, in bytes; 0 keeps the system default. The kernel caps
    /// it at `net.core.rmem_max`; the SFU logs what it got and warns when it got less.
    pub recv_buffer: usize,
    /// Keyframe requests (PLI or FIR) to one sharer's video go out at most once per this interval. The first one
    /// after a quiet interval goes out at once; the ones inside it are merged into one sent when it ends.
    pub keyframe_interval: Duration,
    /// How long a session may take to connect again after the answer to an ICE restart offer
    /// ([`SfuHandle::restart_ice`]) before it is closed. While a restart runs, ICE Disconnected does not close it.
    pub ice_restart_timeout: Duration,
    /// Games may join ([`SfuHandle::join_game`]), and people's offers may have a data channel for a gamepad. Off: no
    /// session has either.
    pub game: bool,
    /// A person's share may be H.264 (Constrained Baseline) too, after VP8 in every offer and answer. Off: with
    /// [`game`](Self::game) off too, no session has H.264.
    pub share_h264: bool,
}

/// 4 MiB: holds about 0.4 s of four 20 Mbps shares, enough for the bursts in the video load
/// test (docs/testing/latency.md).
pub const DEFAULT_RECV_BUFFER: usize = 4 * 1024 * 1024;

impl Default for SfuConfig {
    /// Binds `0.0.0.0:0` with no advertised addresses (set them!), a 10 s answer timeout and a
    /// share ceiling of 35 Mbps for 5 s (above the client's 30 Mbps maximum), a receive buffer of
    /// [`DEFAULT_RECV_BUFFER`], a keyframe interval of 500 ms and an ICE restart timeout of 15 s.
    /// 500 ms caps the keyframes viewers can force at 2 a second (a screen keyframe can be many times a normal
    /// frame), and a viewer who asks while a request is merged waits at most that long for a picture.
    fn default() -> Self {
        SfuConfig {
            bind: (Ipv4Addr::UNSPECIFIED, 0).into(),
            advertised: vec![],
            answer_timeout: Duration::from_secs(10),
            share_ceiling_bps: 35_000_000,
            share_ceiling_secs: 5,
            recv_buffer: DEFAULT_RECV_BUFFER,
            keyframe_interval: Duration::from_millis(500),
            ice_restart_timeout: Duration::from_secs(15),
            game: false,
            share_h264: false,
        }
    }
}

pub struct Sfu;

impl Sfu {
    /// Bind the UDP socket and start the SFU loop on its own thread.
    /// The loop stops once every [`SfuHandle`] clone is dropped.
    pub fn spawn(cfg: SfuConfig) -> std::io::Result<SfuHandle> {
        let socket = UdpSocket::bind(cfg.bind)?;
        let local_addr = socket.local_addr()?;
        socket::set_recv_buffer(&socket, cfg.recv_buffer);
        room::check_advertised(local_addr, &cfg.advertised);
        let (tx, rx) = mpsc::channel();
        let alive = Arc::new(AtomicBool::new(true));
        let guard = AliveGuard(alive.clone());
        let stats = Arc::new(Counters::default());
        let loop_stats = stats.clone();
        let keyframes = Arc::new(KeyframeCounters::default());
        let counters = keyframes.clone();
        let game = cfg.game;
        std::thread::Builder::new()
            .name("vesper-sfu".into())
            .spawn(move || {
                let _guard = guard; // dropped on return and on panic unwind
                room::run(socket, rx, cfg, &loop_stats, counters);
            })?;
        Ok(SfuHandle {
            tx,
            local_addr,
            alive,
            stats,
            keyframes,
            game,
        })
    }
}

/// Clears the liveness flag when the SFU thread ends, however it ends.
struct AliveGuard(Arc<AtomicBool>);

impl Drop for AliveGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
        if std::thread::panicking() {
            tracing::error!("SFU thread panicked: voice is down until the server restarts");
        }
    }
}

#[derive(Clone)]
pub struct SfuHandle {
    tx: mpsc::Sender<Command>,
    local_addr: SocketAddr,
    alive: Arc<AtomicBool>,
    stats: Arc<Counters>,
    keyframes: Arc<KeyframeCounters>,
    game: bool,
}

#[derive(Debug)]
pub struct JoinOk {
    pub answer_sdp: String,
    pub events: tmpsc::UnboundedReceiver<SfuEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SfuEvent {
    /// SFU-initiated renegotiation (tracks added or stopped); answer via [`SfuHandle::answer`].
    Offer(String),
    /// The session ended: ICE timeout, error, an offer left unanswered for
    /// [`SfuConfig::answer_timeout`], [`SfuHandle::leave`], or a new join by the same user.
    Closed,
    /// The SFU stopped forwarding this session's share: its video stayed over
    /// [`SfuConfig::share_ceiling_bps`]. Sent once; the session is no longer sharing, as after
    /// [`SfuHandle::set_sharing`] with `false`.
    ShareCut,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinError {
    BadOffer(String),
    Shutdown,
}

impl std::fmt::Display for JoinError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JoinError::BadOffer(e) => write!(f, "bad sdp offer: {e}"),
            JoinError::Shutdown => f.write_str("sfu has shut down"),
        }
    }
}

impl std::error::Error for JoinError {}

/// The offer checks [`SfuHandle::join`] makes first, without the SFU: a caller can refuse a bad
/// offer before it ends anything. `join` can still refuse an offer that passes. `game` as in [`SfuConfig`].
pub fn check_offer(offer_sdp: &str, game: bool) -> Result<OfferShape, JoinError> {
    offer::parse(offer_sdp, game).map(|o| OfferShape {
        video: o.video,
        sound: o.sound.is_some(),
        channel: o.channel,
    })
}

/// What a join offer has besides the voice m-line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OfferShape {
    /// The client can share and watch screens.
    pub video: bool,
    /// The client can send and hear the sound of a share.
    pub sound: bool,
    /// The client can send a gamepad.
    pub channel: bool,
}

/// What a session is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum As {
    Person,
    /// It is offered nothing.
    SendOnly,
    /// It is offered nothing, and may send H.264.
    Game,
}

pub(crate) enum Command {
    Join {
        room: String,
        user: String,
        offer: String,
        who: As,
        reply: oneshot::Sender<Result<JoinOk, JoinError>>,
    },
    Answer {
        user: String,
        sdp: String,
    },
    Leave {
        user: String,
    },
    SetMuted {
        user: String,
        muted: bool,
    },
    SetSharing {
        user: String,
        on: bool,
    },
    SetShareSound {
        user: String,
        on: bool,
    },
    Watch {
        viewer: String,
        sharer: String,
        on: bool,
    },
    SetPlayer {
        game: String,
        player: Option<String>,
    },
    SetAdvertised(Vec<SocketAddr>),
    Hold {
        user: String,
        on: bool,
    },
    RestartIce {
        user: String,
    },
    #[cfg(feature = "test-support")]
    Panic,
}

impl SfuHandle {
    /// Start a session for `user` in `room` from the client's SDP offer. A second join by the
    /// same user replaces (and closes) the first session. The offer must carry one audio m-line (the voice) and at most
    /// one video m-line (the screen), or those two and a second audio m-line after the first (the screen's sound), and no
    /// data channel (one with [`SfuConfig::game`]); anything else is [`JoinError::BadOffer`]. Only a client whose offer had a video m-line is offered
    /// others' video, and only one whose offer had the second audio m-line is offered others' share sound. A client with
    /// no microphone offers its voice m-line `inactive`: then the others get no voice track of it.
    pub async fn join(
        &self,
        room: String,
        user: String,
        offer_sdp: String,
    ) -> Result<JoinOk, JoinError> {
        self.join_as(room, user, offer_sdp, As::Person).await
    }

    /// [`SfuHandle::join`] for a session that only sends: it is never offered anyone's voice, screen or sound, whatever
    /// its offer says.
    pub async fn join_send_only(
        &self,
        room: String,
        user: String,
        offer_sdp: String,
    ) -> Result<JoinOk, JoinError> {
        self.join_as(room, user, offer_sdp, As::SendOnly).await
    }

    /// [`SfuHandle::join_send_only`] for a game: its picture may be H.264, and the pad of the one who plays
    /// ([`set_player`](Self::set_player)) comes to it on its data channel. Only with [`SfuConfig::game`].
    pub async fn join_game(
        &self,
        room: String,
        user: String,
        offer_sdp: String,
    ) -> Result<JoinOk, JoinError> {
        self.join_as(room, user, offer_sdp, As::Game).await
    }

    async fn join_as(
        &self,
        room: String,
        user: String,
        offer_sdp: String,
        who: As,
    ) -> Result<JoinOk, JoinError> {
        let (reply, rx) = oneshot::channel();
        self.send(Command::Join {
            room,
            user,
            offer: offer_sdp,
            who,
            reply,
        });
        rx.await.unwrap_or_else(|_| {
            // The loop always replies, so a dropped reply means its thread is dying: say so now,
            // before the unwind reaches the AliveGuard, so callers see is_alive() == false.
            self.alive.store(false, Ordering::Release);
            Err(JoinError::Shutdown)
        })
    }

    /// Answer to the latest [`SfuEvent::Offer`] sent to `user`. A malformed answer closes the
    /// session, and so does no answer within [`SfuConfig::answer_timeout`]: the SFU makes no
    /// further offers to a client while one is outstanding, so it cannot be left waiting forever.
    pub fn answer(&self, user: &str, answer_sdp: String) {
        self.send(Command::Answer {
            user: user.into(),
            sdp: answer_sdp,
        });
    }

    /// End `user`'s session; the other room members are offered SDP without its track.
    pub fn leave(&self, user: &str) {
        self.send(Command::Leave { user: user.into() });
    }

    /// Force-mute `user` or lift it: while muted, the SFU forwards none of their audio, their
    /// share's sound included. Keyed by
    /// user, not session, so it holds across leave and rejoin until lifted here.
    pub fn set_muted(&self, user: &str, muted: bool) {
        self.send(Command::SetMuted {
            user: user.into(),
            muted,
        });
    }

    /// Start or stop forwarding `user`'s video to the clients watching them. Keyed by session:
    /// a new join by `user` starts not sharing.
    pub fn set_sharing(&self, user: &str, on: bool) {
        self.send(Command::SetSharing {
            user: user.into(),
            on,
        });
    }

    /// Whether `user`'s share has sound: with it on, their second audio m-line goes to the clients watching them, while
    /// [`set_sharing`](Self::set_sharing) is on too. Keyed by session, like the share itself.
    pub fn set_share_sound(&self, user: &str, on: bool) {
        self.send(Command::SetShareSound {
            user: user.into(),
            on,
        });
    }

    /// Start or stop sending `sharer`'s video and share sound to `viewer`, while `sharer` is sharing. Keyed by the
    /// viewer's session: a new join by `viewer` starts watching nobody. Starting asks the sharer
    /// for a keyframe, so the viewer has a picture right away.
    pub fn watch(&self, viewer: &str, sharer: &str, on: bool) {
        self.send(Command::Watch {
            viewer: viewer.into(),
            sharer: sharer.into(),
            on,
        });
    }

    /// `player` plays `game` from now on, or nobody (`None`): the pad on their data channel goes to it, and nobody else's.
    /// The game is told at once to let go of what the one before held. Keyed by the player's session: a new join by
    /// `player` does not play. When their session ends, the game lets go too.
    pub fn set_player(&self, game: &str, player: Option<&str>) {
        self.send(Command::SetPlayer {
            game: game.into(),
            player: player.map(Into::into),
        });
    }

    /// Hold `user`'s session while its signaling is away (`on`), or end the hold. A held session is not closed for
    /// an unanswered offer: its client cannot get the offer until it is back. Ending the hold starts the answer
    /// timeout of an outstanding offer again, so the client has the whole of it once the offer is sent again.
    /// Keyed by session: a new join by `user` starts not held.
    pub fn hold(&self, user: &str, on: bool) {
        self.send(Command::Hold {
            user: user.into(),
            on,
        });
    }

    /// Restart ICE for `user`'s session (RFC 8445 section 9): its next [`SfuEvent::Offer`] carries new ICE
    /// credentials, right away or once the outstanding offer is answered. The client asks for it when its network
    /// changed or its media connection is lost; DTLS and the tracks stay, so media comes back without a rejoin. Once the
    /// answer is in, the session has [`SfuConfig::ice_restart_timeout`] to connect again, else it is closed.
    pub fn restart_ice(&self, user: &str) {
        self.send(Command::RestartIce { user: user.into() });
    }

    /// Replace the advertised candidate addresses. Applies to sessions created by later
    /// [`join`](Self::join) calls; existing sessions keep the candidates they were given.
    pub fn set_advertised(&self, addrs: Vec<SocketAddr>) {
        self.send(Command::SetAdvertised(addrs));
    }

    /// The address the media socket is actually bound to (useful when `bind` used port 0).
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// [`SfuConfig::game`].
    pub fn takes_games(&self) -> bool {
        self.game
    }

    /// False once the SFU thread has ended (a panic inside str0m, or every handle dropped).
    /// Joins then fail with [`JoinError::Shutdown`].
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// Packet, drop and session counts since the SFU started ([`SfuStats`]). Cheap: a few atomic loads.
    pub fn stats(&self) -> SfuStats {
        self.stats.snapshot()
    }

    /// Keyframe requests sent on to sharers and merged away since the SFU started (see
    /// [`SfuConfig::keyframe_interval`]).
    pub fn keyframe_stats(&self) -> KeyframeStats {
        self.keyframes.snapshot()
    }

    /// Make the SFU thread panic, to test what happens when it dies.
    #[cfg(feature = "test-support")]
    pub fn crash_for_test(&self) {
        self.send(Command::Panic);
    }

    fn send(&self, cmd: Command) {
        // A dead loop surfaces as JoinError::Shutdown on join; fire-and-forget calls just no-op.
        let _ = self.tx.send(cmd);
    }
}
