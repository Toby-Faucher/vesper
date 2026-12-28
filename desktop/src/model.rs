//! Everything the app shows, and what it asks the network for. No GPUI here: the views read a `Model` and call its
//! methods, and the tests drive the same methods against a real server.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use vesper_protocol::compat::Features;
use vesper_protocol::{
    ClientMsg, CustomEmoji, EmojiAdders, EmojiList, ErrorCode, Feature, ForceMute, Message,
    POLL_OPTION_MAX, POLL_OPTIONS, POLL_QUESTION_MAX, Role, RoomKind, ServerMsg,
};

use crate::net::{Cmd, Event};
use crate::settings::Settings;
use crate::state::{AppState, Chat, RoomLog, merge_latest, merge_older};
use crate::uploads::Tray;
use crate::voice::capture::Source;
use crate::voice::share::Size;
use crate::voice::{Frame, Setup, ShareSetup, VoiceCmd, VoiceEvent, share_key, sound};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    /// Reading the stored session.
    Starting,
    SignIn,
    Main,
}

pub const SESSION_ENDED: &str = "Your session ended. Sign in again.";
pub const DISCONNECTED: &str = "A moderator disconnected you. Sign out and in again to come back.";
pub const NOT_REMEMBERED: &str = "There is no keyring on this computer, so Vesper will not remember this sign in after it closes.";
pub const HEADPHONES: &str =
    "Echo cancellation is off. Use headphones, or the others may hear themselves.";
pub const INSECURE: &str = "This address uses plain http, so your password and messages cross the network unencrypted. Use https unless the server is on this computer or your home network.";
pub const NOT_ONLINE: &str = "Not connected to the server. Wait a moment and try again.";
pub const CALL_ENDED: &str =
    "Your call ended. You may have joined from another device, or a moderator removed you.";
pub const ROOM_GONE: &str = "You no longer have access to that room.";
pub const REJOINING: &str = "Connection lost. You rejoin the call as soon as it is back.";
pub const CALL_DROPPED: &str = "Disconnected from the server.";
/// The web reloads on a new server build; a desktop app cannot, so it says so.
pub const UPDATE_APP: &str =
    "This server runs a newer Vesper. Update the app to use everything it has.";
pub const TOO_NEW: &str =
    "This server runs a newer Vesper that this app cannot talk to. Update the app.";
/// How long a call whose socket dropped waits for it to come back, like the web's `REJOIN_MS`.
pub const REJOIN_FOR: Duration = Duration::from_secs(60);
/// A resume that takes longer than this shows "Reconnecting" in the call bar, as on the web.
pub const RECONNECTING_AFTER: Duration = Duration::from_secs(4);
/// A share stops being watched this long after its view went away, like the web's `WATCH_GRACE_MS`, so a quick
/// look at another room costs no keyframe wait.
pub const WATCH_GRACE: Duration = Duration::from_secs(10);
/// Typing is sent once per keystroke, at most this often (the web's `TYPING_EVERY_MS`; the server takes a burst of 4,
/// then 4 a second).
pub const TYPING_EVERY: Duration = Duration::from_millis(250);
/// "X is typing" shows this long after a typing event (the web's `TYPING_MS`): a first one, or one from a client that
/// sends every 3 s (before 3.0).
pub const TYPING_FOR: Duration = Duration::from_secs(5);
/// While events come within a second of each other, the line ends this long after the last (`TYPING_QUIET_MS`).
pub const TYPING_QUIET: Duration = Duration::from_millis(1500);
/// The upload limit until the first `Me` says it, as the web.
const UPLOAD_MAX: i64 = 25 << 20;
pub const UPLOADS_BUSY: &str = "Wait for the files to finish uploading.";
/// The web's three quick reactions.
pub const EMOJIS: [&str; 3] = ["\u{1f44d}", "\u{1f602}", "\u{2764}\u{fe0f}"];
/// The web's text for `share_stopped`. Only a sharer gets it.
pub const SHARE_STOPPED: &str = "A moderator stopped your screen share.";
/// The web's texts for a share the server cut or refused.
pub const SHARE_CUT: &str = "Your screen share sent more than 35 Mbps and was stopped.";
pub const SHARE_DM: &str = "Screen share is only in group rooms.";
/// The server lowered my share to fit the room's budget.
pub fn share_lowered(kbps: u32) -> String {
    format!(
        "Your screen share was lowered to {:.1} Mbps so every share in the room fits.",
        f64::from(kbps) / 1000.
    )
}

/// The most a share's sound plays at, in percent: as it was sent, like the web's slider.
pub const SHARE_VOLUME_MAX: f32 = 100.;
/// In the share dialog, on a server from before share sound.
pub const NO_SHARE_SOUND: &str = "This server is too old to carry a share's sound.";

/// My own screen share, like the web's `shares.mine`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mine {
    pub fps: u8,
    pub kbps: u32,
    /// Sharp (text), else Smooth (motion): the preset chosen.
    pub sharp: bool,
    pub size: Size,
    pub watchers: u32,
    /// The screen is open and `share_start` went; before that the picker may still be up.
    pub open: bool,
    /// What is sent: width, height, frame rate and kbps, from the encoder every 2 s.
    pub figures: Option<(u32, u32, f32, f32)>,
    /// The screen or window chosen in the share dialog.
    pub source: Option<Source>,
    /// The share's sound goes with it.
    pub sound: bool,
}

impl Mine {
    /// The engine's settings: it encodes only while someone watches.
    fn setup(&self) -> ShareSetup {
        ShareSetup {
            fps: u32::from(self.fps),
            kbps: self.kbps,
            size: self.size,
            active: self.watchers > 0,
            source: self.source,
            sound: self.sound,
        }
    }

    fn start_msg(&self) -> Cmd {
        Cmd::Signal(ClientMsg::ShareStart {
            fps: self.fps,
            bitrate_kbps: self.kbps,
            sound: self.sound,
        })
    }
}

/// A point at a share shows this long (`MARKER_MS`).
pub const MARKER_FOR: Duration = Duration::from_secs(3);

/// Someone pointed at a spot of `share`'s screen: `x` and `y` from 0 to 1, shown until `until`.
#[derive(Debug, Clone, PartialEq)]
pub struct Marker {
    pub share: String,
    pub from: String,
    pub x: f32,
    pub y: f32,
    pub until: Instant,
}

/// Whether the server and the engine have been told to watch one share, like the web's `WatchGate`.
#[derive(Debug, Default)]
struct Gate {
    on: bool,
    /// When `watch off` goes, once the share is no longer wanted.
    off_at: Option<Instant>,
}

/// The server's socket error codes in plain words, as `SIGNAL_MESSAGES` in `web/src/lib/signaling.ts`.
/// How many older pages a search hit's jump loads at most (50 messages each).
pub const SEEK_PAGES: u8 = 40;

pub fn signal_text(code: ErrorCode) -> &'static str {
    match code {
        ErrorCode::RoomFull => "This room is full.",
        ErrorCode::Forbidden => "You cannot join this room.",
        ErrorCode::BadMessage => "The server did not accept that. Try again.",
        ErrorCode::RateLimited => "Too many tries. Wait a moment and try again.",
        ErrorCode::ShareCap => "Too many screens are being shared right now.",
        ErrorCode::Internal => "Something went wrong on the server. Try again in a moment.",
    }
}

/// Whether release `theirs` (`1.9.0`) is newer than `ours`. A pre-release tag is ignored; what does not parse is not newer.
pub fn newer(theirs: &str, ours: &str) -> bool {
    let nums = |v: &str| -> Option<Vec<u64>> {
        let core = v.split(['-', '+']).next()?;
        core.split('.').map(|n| n.parse().ok()).collect()
    };
    matches!((nums(theirs), nums(ours)), (Some(t), Some(o)) if t > o)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Idle,
    /// The engine is opening the devices and making the offer.
    Starting,
    /// `join` was sent.
    Joining,
    /// The server answered: in the call.
    Joined,
}

/// My voice call, like `voice.svelte.ts`.
#[derive(Debug)]
pub struct Call {
    pub phase: Phase,
    /// The call's room, from Join voice until the call ends.
    pub room: Option<i64>,
    /// Tags the engine's events, so a late one from an ended call is dropped.
    pub id: u64,
    /// Media flows.
    pub connected: bool,
    pub muted: bool,
    pub deafened: bool,
    pub force_muted: bool,
    /// When a timed force mute lifts on its own (Unix ms). None while one holds until lifted, or none holds.
    pub force_muted_until: Option<i64>,
    /// The engine watches the muted mic for speech (`Model::listen`).
    listening: bool,
    /// The mic heard speech while muted by hand: the call bar says "You are muted".
    pub muted_speech: bool,
    pub me_speaking: bool,
    /// User ids of the others speaking now.
    pub speaking: Vec<String>,
    /// The room to join again once the socket is back, and since when.
    pub rejoin: Option<(i64, Instant)>,
    /// The server's number for this call, from `joined`, for `resume` (0 from an older server: no resume).
    pub session: u64,
    /// The server takes `restart_ice` for this call (from `joined`; false from an older server).
    pub ice_restart: bool,
    /// The socket dropped mid-call, and since when: the call and its engine go on, and the next socket takes it back.
    pub resuming: Option<Instant>,
    /// Why the last call ended or what went wrong in this one.
    pub error: String,
    /// What the noise filter does, or why DeepFilterNet is not running.
    pub filter: String,
    /// Why echo cancellation turned off during this call.
    pub echo_off: String,
    /// A lost device ("Your microphone was disconnected."), empty when both are there.
    pub devices: String,
    /// The headphones note is shown (echo cancellation off).
    pub headphones: bool,
    headphones_seen: bool,
    /// The share panel is open (`shares.panelOpen` on the web): every share in it not hidden is watched.
    pub panel_open: bool,
    /// Shares hidden one by one (`shares.hidden`).
    pub hidden: HashSet<String>,
    /// The big one in Focus (`shares.focus`); the first shown one when it is not shown.
    pub focus: Option<String>,
    /// Chat beside the screens in Grid and Focus (`shares.chatOpen`).
    pub chat_open: bool,
    /// Points at a share, each shown until its time (`shares.markers`).
    pub markers: Vec<Marker>,
    /// The share view is on screen: the call's room is shown, not Settings. Set by the view.
    pub share_visible: bool,
    gates: HashMap<String, Gate>,
    /// The newest picture of each watched share. The view takes the pixels to draw; the next picture comes after.
    pub frames: HashMap<String, Frame>,
    /// Pictures of watched shares so far.
    pub pictures: u64,
    /// Watched shares that lose packets or frames.
    pub struggling: HashSet<String>,
    /// Each watched share's size, frame rate and kbps received, for its tile's figures line.
    pub seen: HashMap<String, (u32, u32, f32, f32)>,
    /// The share shown in its own window (`shares.popped`): watched while it is out, panel or not.
    pub popped: Option<String>,
    /// Why the watched share went away.
    pub share_notice: String,
    /// This call can send a share's sound and get others' (the server had `share_sound` when it started).
    pub can_sound: bool,
    /// Sharers whose share's sound I muted, for this call.
    pub quiet: HashSet<String>,
    /// The volume the engine plays each share's sound at, where it is not the one in the settings.
    share_volumes: HashMap<String, f32>,
    /// My own share, from Start sharing until it ends.
    pub mine: Option<Mine>,
    /// My share before the last `share_start` (`Some(None)`: it started one), to put back if the server refuses it.
    before: Option<Option<Mine>>,
    /// When the server last cut my share: its `rate_limited` error comes after.
    cut_at: Option<Instant>,
    /// The call's last round trip and loss, for the call bar's quality line; none before the first stats.
    pub quality: Option<crate::link::Sample>,
    /// Each other person's connection grade, by user id.
    pub links: HashMap<String, crate::link::Link>,
    /// Your own row's grade, from `quality`.
    pub own_link: crate::link::Link,
}

impl Default for Call {
    fn default() -> Self {
        Call {
            phase: Phase::Idle,
            room: None,
            id: 0,
            connected: false,
            muted: false,
            deafened: false,
            force_muted: false,
            force_muted_until: None,
            listening: false,
            muted_speech: false,
            me_speaking: false,
            speaking: vec![],
            rejoin: None,
            session: 0,
            ice_restart: false,
            resuming: None,
            error: String::new(),
            filter: String::new(),
            echo_off: String::new(),
            devices: String::new(),
            headphones: false,
            headphones_seen: false,
            panel_open: true,
            hidden: HashSet::new(),
            focus: None,
            chat_open: false,
            markers: vec![],
            share_visible: false,
            gates: HashMap::new(),
            frames: HashMap::new(),
            pictures: 0,
            struggling: HashSet::new(),
            seen: HashMap::new(),
            popped: None,
            share_notice: String::new(),
            can_sound: false,
            quiet: HashSet::new(),
            share_volumes: HashMap::new(),
            mine: None,
            before: None,
            cut_at: None,
            quality: None,
            links: HashMap::new(),
            own_link: crate::link::Link::default(),
        }
    }
}

impl Call {
    /// Deafen mutes too, as in Discord and the web (`call.ts`). `muted` is the choice by hand and is kept through a
    /// deafen, so undeafen brings it back. A force mute sets `muted` as it comes and blocks Mute while it holds, so
    /// undeafen never lifts it. This is what the mute button, its slash and your own row show, and what keeps the mic off.
    pub fn shown_muted(&self) -> bool {
        self.muted || self.deafened || self.force_muted
    }

    /// The `muted` that `set_voice_state` and `resume` send: peers see you muted while you are deafened.
    pub fn wire_muted(&self) -> bool {
        self.muted || self.deafened
    }

    /// Back to no call. What lasts across calls stays. The server forgets the watches with the session, so the
    /// gates go without a `watch off`.
    fn end(&mut self, error: &str) {
        *self = Call {
            id: self.id,
            headphones: self.headphones,
            headphones_seen: self.headphones_seen,
            share_visible: self.share_visible,
            error: error.into(),
            ..Call::default()
        };
    }

    /// The pixels of the newest pictures, for the view to draw. Taking them lets the next ones come.
    pub fn take_frames(&mut self) -> HashMap<String, Frame> {
        std::mem::take(&mut self.frames)
    }

    /// `id`'s share has a tile in the open panel, so it is watched while the view is on screen.
    pub fn shown(&self, id: &str) -> bool {
        self.panel_open && !self.hidden.contains(id)
    }

    /// `id`'s share is drawn somewhere: a tile in the open panel, or its own window.
    /// A resume has taken longer than `RECONNECTING_AFTER`: the call bar says "Reconnecting". A shorter gap shows nothing.
    pub fn reconnecting(&self, now: Instant) -> bool {
        self.resuming
            .is_some_and(|t| now.saturating_duration_since(t) >= RECONNECTING_AFTER)
    }

    pub fn wanted(&self, id: &str) -> bool {
        self.shown(id) || self.popped.as_deref() == Some(id)
    }

    /// When the next `watch off` is due, for the view's timer.
    pub fn watch_deadline(&self) -> Option<Instant> {
        self.gates.values().filter_map(|g| g.off_at).min()
    }
}

/// The `Event::Http` tag of the custom emoji list.
pub const EMOJI_LIST: &str = "emoji:list";

/// The New poll dialog's state; its text fields are the view's.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PollForm {
    pub busy: bool,
    pub error: String,
}

pub const POLL_QUESTION: &str = "Write a question of at most 200 characters.";
pub const POLL_COUNT: &str = "A poll needs 2 to 6 options.";
pub const POLL_OPTION_LONG: &str = "Each option can have at most 80 characters.";

#[derive(Debug)]
pub struct Model {
    pub screen: Screen,
    /// The server address, for the sign in field.
    pub server: String,
    /// Why the sign in screen is shown, or why the socket is not coming back.
    pub notice: String,
    /// The last thing that failed, in plain words.
    pub error: String,
    /// A sign in is in flight.
    pub busy: bool,
    /// No keyring: say so once.
    pub not_remembered: bool,
    pub state: AppState,
    pub chat: Chat,
    /// The room shown.
    pub active: Option<i64>,
    /// Between `hello` and the socket dropping.
    pub online: bool,
    /// The hellos so far. History is asked for with this number and answered with it: after the next hello, a page
    /// asked for before it may miss events, so it is dropped.
    pub socket: u32,
    /// The shown room is scrolled to its newest message.
    pub at_bottom: bool,
    /// The window has focus.
    pub focused: bool,
    /// Something covers the shown room (the Settings view): it is not on screen.
    covered: bool,
    pub loading_older: bool,
    /// The text of a send that failed, to put back in the composer.
    pub draft_back: Option<String>,
    /// The read marker sent per room, so it is sent once.
    read_sent: HashMap<i64, i64>,
    pub call: Call,
    /// Loaded at start and saved by the view; the model reads them when a call starts.
    pub settings: Settings,
    /// The push-to-talk key is held (or its release delay runs).
    pub ptt_open: bool,
    /// The message the next send replies to.
    pub reply_to: Option<Message>,
    /// My message open for editing, and why its last save failed.
    pub editing: Option<i64>,
    pub edit_error: String,
    /// The message whose delete waits for a confirm.
    pub confirm_delete: Option<i64>,
    /// The message whose reaction picker is open.
    pub picking: Option<i64>,
    /// Room id, then user id, then when the "is typing" line ends.
    pub typing: HashMap<i64, HashMap<String, Instant>>,
    /// Room id, then user id, then when their last typing event came: the typing dots hop on each.
    pub typing_at: HashMap<i64, HashMap<String, Instant>>,
    last_typing: Option<Instant>,
    pub tray: Tray,
    /// The pins panel: its room, and the pins once loaded.
    pub pins: Option<(i64, Option<Vec<Message>>)>,
    /// A loaded message the list scrolls to.
    pub jump: Option<i64>,
    /// A search hit to scroll to once loaded: room, message id, older pages it may still load.
    seeking: Option<(i64, i64, u8)>,
    /// Where the last saved file went.
    pub saved: Option<PathBuf>,
    /// When the socket tries again, while offline.
    pub retry_at: Option<Instant>,
    /// The features the server picked for this socket (`hello.features`, ADR 0017). Show a feature only while it is
    /// here: a server that does not serve it (an older one) leaves it out.
    pub features: Features,
    /// Whether this system can share sound (`sound::support`), asked when the share dialog opens.
    pub sound_support: Result<(), &'static str>,
    /// The group's own emoji (feature `custom_emoji`), by name: `GET /api/emoji` after a hello that has the feature,
    /// then each `emoji_changed`. Empty without the feature.
    pub emoji: Vec<CustomEmoji>,
    /// Who may add one (`VESPER_EMOJI_ADD`), and how many the server holds at most.
    pub emoji_adders: EmojiAdders,
    pub emoji_max: u32,
    /// The New poll dialog is open (feature `polls`): whether its post runs, and why the last one failed.
    pub new_poll: Option<PollForm>,
    /// Incoming DM calls (room, caller), oldest first: the first one shows.
    pub rings: Vec<(i64, String)>,
    /// A person card's request runs (`dm`, `force-mute`, ...), and why the last one failed.
    pub person_busy: &'static str,
    pub person_error: String,
    /// A DM the person card asked for is there: the view opens it.
    pub dm_opened: Option<i64>,
    /// Settings > Voice's input level and mic test.
    pub mic: MicCheck,
    /// A newer release, offered in a bar above the room (`update.rs`).
    pub update: Update,
    /// When to ask for a newer release again.
    pub update_checks: crate::update::Schedule,
    /// A `vesper://room` link's room, opened once the rooms are known.
    pub want_room: Option<i64>,
    /// A `vesper://invite` link's code: the sign in screen offers to create an account with it.
    pub invite: Option<vesper_protocol::Secret>,
    /// The soundboard (ADR 0018), while the socket has the `soundboard` feature.
    pub sounds: crate::sounds::Sounds,
    /// The call's TV (ADR 0022), while the socket has the `tv` feature.
    pub tv: crate::tv::TvLine,
}

/// Where an update is. Nothing shows until a build is downloaded and checked; `Failed` says why and offers it again.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Update {
    #[default]
    None,
    /// In the background, nothing shown.
    Downloading(crate::update::Offer),
    /// "Restart to update".
    Ready(crate::update::Staged),
    Installing(crate::update::Staged),
    Failed(crate::update::Staged, String),
    /// This copy can not replace itself (a package, a system folder): the bar only says the version is out.
    Out(crate::update::Offer),
}

impl Update {
    /// The version this state is about.
    fn version(&self) -> Option<&str> {
        match self {
            Update::None => None,
            Update::Downloading(o) | Update::Out(o) => Some(&o.version),
            Update::Ready(s) | Update::Installing(s) | Update::Failed(s, _) => {
                Some(&s.offer.version)
            }
        }
    }
}

/// `levelHint` of devices.ts over the last 30 levels (3 s).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Hint {
    #[default]
    Ok,
    Clipping,
    TooQuiet,
}

/// `MicCheck.svelte`: the input level, metered from the mic test or the call while Settings > Voice is open, and the
/// mic test (hear yourself). In a call both use the call's own capture; outside one the test opens the mic itself.
#[derive(Debug)]
pub struct MicCheck {
    /// Settings > Voice is open. Set by the view.
    pub open: bool,
    pub testing: bool,
    /// The level in dBFS, -100 for silence.
    pub db: f32,
    peaks: std::collections::VecDeque<f32>,
    pub hint: Hint,
    /// Why the test stopped or did not start.
    pub error: String,
}

impl Default for MicCheck {
    fn default() -> Self {
        MicCheck {
            open: false,
            testing: false,
            db: -100.0,
            peaks: Default::default(),
            hint: Hint::Ok,
            error: String::new(),
        }
    }
}

impl MicCheck {
    fn level(&mut self, db: f32) {
        self.db = db;
        self.peaks.push_back(db);
        if self.peaks.len() > 30 {
            self.peaks.pop_front();
        }
        let max = self.peaks.iter().copied().fold(-100f32, f32::max);
        self.hint = if self.peaks.len() < 30 {
            Hint::Ok
        } else if max >= -1.0 {
            Hint::Clipping
        } else if max < -40.0 {
            Hint::TooQuiet
        } else {
            Hint::Ok
        };
    }

    fn quiet(&mut self) {
        (self.db, self.hint) = (-100.0, Hint::Ok);
        self.peaks.clear();
    }
}

impl Default for Model {
    fn default() -> Self {
        Model {
            screen: Screen::Starting,
            server: String::new(),
            notice: String::new(),
            error: String::new(),
            busy: false,
            not_remembered: false,
            state: AppState::default(),
            chat: Chat::default(),
            active: None,
            online: false,
            socket: 0,
            at_bottom: true,
            focused: true,
            covered: false,
            loading_older: false,
            seeking: None,
            draft_back: None,
            read_sent: HashMap::new(),
            call: Call::default(),
            settings: Settings::default(),
            ptt_open: false,
            reply_to: None,
            editing: None,
            edit_error: String::new(),
            confirm_delete: None,
            picking: None,
            typing: HashMap::new(),
            typing_at: HashMap::new(),
            last_typing: None,
            tray: Tray::default(),
            pins: None,
            jump: None,
            saved: None,
            retry_at: None,
            features: Features::NONE,
            sound_support: Ok(()),
            emoji: vec![],
            emoji_adders: EmojiAdders::Members,
            emoji_max: vesper_protocol::EMOJI_MAX as u32,
            rings: vec![],
            new_poll: None,
            person_busy: "",
            person_error: String::new(),
            dm_opened: None,
            mic: MicCheck::default(),
            update: Update::None,
            update_checks: Default::default(),
            want_room: None,
            invite: None,
            sounds: crate::sounds::Sounds::default(),
            tv: crate::tv::TvLine::default(),
        }
    }
}

impl Model {
    /// The shown room's history.
    pub fn log(&self) -> Option<&RoomLog> {
        self.chat.rooms.get(&self.active?)
    }

    /// Back to nothing signed in. The server address and the keyring note stay.
    fn reset(&mut self, screen: Screen, notice: &str) {
        *self = Model {
            screen,
            notice: notice.into(),
            server: std::mem::take(&mut self.server),
            not_remembered: self.not_remembered,
            focused: self.focused,
            settings: std::mem::take(&mut self.settings),
            ptt_open: self.ptt_open,
            update: std::mem::take(&mut self.update),
            update_checks: std::mem::take(&mut self.update_checks),
            want_room: self.want_room.take(),
            // An invite is for signing up: gone once signed in.
            invite: self.invite.take().filter(|_| screen == Screen::SignIn),
            ..Model::default()
        };
    }

    pub fn apply(&mut self, ev: Event) -> Vec<Cmd> {
        let signed_in_only = !matches!(
            ev,
            Event::SignedIn { .. }
                | Event::SignedOut { .. }
                | Event::SignInFailed(_)
                | Event::NotRemembered
                | Event::UpdateChecked(_)
                | Event::UpdateDownloaded(_)
                | Event::UpdateInstalled { .. }
                | Event::UpdateFailed(_)
        );
        // Late events of a session that was signed out here.
        if signed_in_only && self.screen != Screen::Main {
            return vec![];
        }
        match ev {
            Event::SignedIn { me, server } => {
                self.reset(Screen::Main, "");
                self.server = server;
                self.state.me = Some(*me);
            }
            Event::SignedOut { server, notice } => {
                // A sign out here already reset; this only fills in what the network knows.
                if self.screen != Screen::SignIn || !notice.is_empty() {
                    self.reset(Screen::SignIn, &notice);
                }
                if let Some(s) = server {
                    self.server = s;
                }
            }
            Event::SignInFailed(e) => (self.busy, self.error) = (false, e),
            Event::NotRemembered => self.not_remembered = true,
            Event::UpdateChecked(r) => return self.update_checked(r),
            Event::UpdateDownloaded(r) => {
                let now = Instant::now();
                if let Update::Downloading(_) = self.update {
                    self.update_checks.done(r.is_ok(), now);
                    self.update = r.map_or(Update::None, Update::Ready);
                }
            }
            // Here only when the new app did not start (the view starts it and quits).
            Event::UpdateInstalled { .. } | Event::UpdateFailed(_) => {
                if let Update::Installing(o) = std::mem::take(&mut self.update) {
                    let why = match ev {
                        Event::UpdateFailed(e) => e,
                        _ => "Vesper was updated. Quit and start it again.".into(),
                    };
                    self.update = Update::Failed(o, why);
                }
            }
            Event::SessionEnded => {
                self.reset(Screen::SignIn, SESSION_ENDED);
                return vec![Cmd::Forget];
            }
            Event::Disconnected => {
                (self.online, self.notice) = (false, DISCONNECTED.into());
                return self.end_call(CALL_DROPPED, false);
            }
            Event::Offline { retry_in } => {
                self.online = false;
                if self.notice == UPDATE_APP || self.notice == TOO_NEW {
                    self.notice.clear(); // the next hello says it again
                }
                self.retry_at = Some(Instant::now() + retry_in);
                // The server keeps the call for a while and the media (UDP) runs on its own: the engine goes on, and
                // the next socket takes the call back. Past REJOIN_FOR (checked at each try) it is over.
                let c = &mut self.call;
                if c.phase == Phase::Joined && c.session > 0 {
                    let since = *c.resuming.get_or_insert_with(Instant::now);
                    if since.elapsed() < REJOIN_FOR {
                        return vec![];
                    }
                    return self.end_call(CALL_DROPPED, false);
                }
                // Without a call number the media goes with the socket; the call is joined again once a new one is up.
                let Some(room) = self.call.room else {
                    return vec![];
                };
                let cmds = self.end_call("", false);
                self.call.rejoin = Some((room, Instant::now()));
                return cmds;
            }
            Event::Voice { call, ev } => return self.voice_event(call, ev),
            Event::MicTest(ev) if self.mic.testing && self.call.phase == Phase::Idle => match ev {
                VoiceEvent::Level(db) => self.mic.level(db),
                VoiceEvent::Failed(why) => {
                    self.mic.testing = false;
                    self.mic.error = why;
                    self.mic.quiet();
                }
                _ => {}
            },
            Event::MicTest(_) => {} // a late one, after the test stopped
            Event::Server(m) => return self.server_msg(*m),
            Event::Latest { socket, .. }
            | Event::Older { socket, .. }
            | Event::LoadFailed { socket, .. }
                if socket != self.socket =>
            {
                return vec![];
            }
            Event::Latest { room, page, .. } => {
                let log = merge_latest(self.chat.rooms.get(&room), &page);
                self.chat.rooms.insert(room, log);
            }
            Event::Older {
                room, page, before, ..
            } => {
                self.loading_older = false;
                // Dropped when the slice no longer starts where this was asked from (a reload replaced it after a
                // gap): put in front of another one, it leaves a hole.
                if let Some(log) = self.chat.rooms.get_mut(&room)
                    && log.messages.first().is_some_and(|m| m.id == before)
                {
                    merge_older(log, &page);
                }
            }
            Event::LoadFailed { room, error, .. } => {
                self.loading_older = false;
                // A room that never loaded: the next open tries again.
                if self
                    .chat
                    .rooms
                    .get(&room)
                    .is_some_and(|l| l.messages.is_empty())
                {
                    self.chat.rooms.remove(&room);
                }
                self.error = error;
            }
            Event::Activity(list) => {
                // Live messages that came meanwhile are newer.
                for (room, id) in list {
                    self.state.activity.entry(room).or_insert(id);
                }
            }
            Event::Sent { message, keys } => {
                self.tray.sent(&keys);
                if message.poll.is_some() {
                    self.new_poll = None;
                }
                if self.reply_to.as_ref().map(|r| r.id) == message.reply_to.as_ref().map(|r| r.id) {
                    self.reply_to = None;
                }
                self.chat
                    .apply(&ServerMsg::MessageNew { message: *message });
            }
            Event::Changed(m) => return self.server_msg(ServerMsg::MessageUpdated { message: *m }),
            Event::Edited(m) => {
                if self.editing == Some(m.id) {
                    (self.editing, self.edit_error) = (None, String::new());
                }
                return self.server_msg(ServerMsg::MessageUpdated { message: *m });
            }
            Event::ChangeFailed(e) => self.error = e,
            Event::PollFailed(e) => {
                if let Some(f) = &mut self.new_poll {
                    (f.busy, f.error) = (false, e);
                }
            }
            Event::EditFailed(e) => {
                if self.editing.is_some() {
                    self.edit_error = e;
                } else {
                    self.error = e;
                }
            }
            // The server does not serve this app's protocol; the socket does not come back until the app is updated.
            Event::Incompatible => {
                (self.online, self.notice, self.retry_at) = (false, TOO_NEW.into(), None);
            }
            Event::SoundList(Ok(l)) => return self.sounds.listed(l),
            Event::SoundList(Err(e)) => self.sounds.say(&e, Instant::now()),
            Event::ClipFile { url, file } => {
                self.sounds.fetched(url, file, Instant::now());
            }
            Event::SoundAdded(r) => {
                self.sounds.adding = false;
                self.sounds.add_error = r.err().unwrap_or_default();
            }
            Event::Pins { room, pins } => match (&mut self.pins, pins) {
                (Some((r, list)), Ok(p)) if *r == room => *list = Some(p),
                (_, Ok(_)) => {}
                (_, Err(e)) => (self.pins, self.error) = (None, e),
            },
            Event::UploadProgress { key, progress } => self.tray.progress(key, progress),
            Event::Uploaded { key, attachment } => return self.tray.finished(key, attachment),
            Event::UploadFailed { key, fail } => {
                let max = self.upload_max();
                return self.tray.failed(key, fail, max);
            }
            // The view decodes nothing here; it keeps the pictures.
            Event::Image { .. }
            | Event::Full { .. }
            | Event::Avatar { .. }
            | Event::EmojiPicture { .. }
            | Event::Searched { .. } => {}
            Event::Downloaded { path, open } => {
                if !open {
                    self.saved = Some(path);
                }
            }
            Event::DownloadFailed(e) => self.error = e,
            Event::SendFailed {
                room,
                body,
                error,
                keys,
            } => {
                self.tray.set_sending(&keys, false);
                self.error = error;
                if self.active == Some(room) {
                    self.draft_back = Some(body);
                }
            }
            Event::ReadFailed { room } => {
                self.read_sent.remove(&room);
            }
            Event::Moderated(r) => {
                self.person_busy = "";
                self.person_error = r.err().unwrap_or_default();
            }
            // The pages' own requests: the view takes their answers.
            Event::Http { .. } => {}
            Event::DmOpened(room) => {
                self.person_busy = "";
                if !self.state.dms.iter().any(|d| d.id == room.id) {
                    self.state.apply(&ServerMsg::RoomsChanged {
                        rooms: self
                            .state
                            .rooms
                            .iter()
                            .chain(&self.state.dms)
                            .cloned()
                            .chain([*room.clone()])
                            .collect(),
                    });
                }
                self.dm_opened = Some(room.id);
            }
        }
        let mut cmds = self.seek_step();
        cmds.extend(self.maybe_read());
        cmds
    }

    fn server_msg(&mut self, m: ServerMsg) -> Vec<Cmd> {
        let now = Instant::now();
        // The soundboard's own messages, and an error that answers a play: not the call's business.
        match &m {
            ServerMsg::SoundsChanged { sounds } => return self.sounds.changed(sounds.clone()),
            ServerMsg::SoundPlay { sound_id, .. } => {
                let c = &self.call;
                let listening = c.phase == Phase::Joined && !c.deafened;
                return self.sounds.heard(*sound_id, listening, now);
            }
            ServerMsg::Error { code, .. } if self.sounds.claim(*code, now) => return vec![],
            ServerMsg::TvState { room_id, tv } => {
                self.tv.set(*room_id, tv.clone(), now);
                return vec![];
            }
            ServerMsg::Error { code, message } if self.tv.claim(*code, message, now) => {
                return vec![];
            }
            _ => {}
        }
        self.state.apply(&m);
        self.chat.apply(&m);
        let mut cmds = vec![];
        match &m {
            ServerMsg::EmojiChanged { emoji } => self.emoji = emoji.clone(),
            ServerMsg::Typing { room_id, user_id } => {
                let now = Instant::now();
                let at = self.typing_at.entry(*room_id).or_default();
                let fast = at
                    .insert(user_id.clone(), now)
                    .is_some_and(|last| now.duration_since(last) < Duration::from_secs(1));
                let until = now + if fast { TYPING_QUIET } else { TYPING_FOR };
                self.typing
                    .entry(*room_id)
                    .or_default()
                    .insert(user_id.clone(), until);
            }
            ServerMsg::MessageNew { message } => {
                if let Some(t) = self.typing.get_mut(&message.room_id) {
                    t.remove(&message.author_id);
                }
            }
            // A pin or unpin, here or elsewhere: the open panel loads again.
            ServerMsg::MessageUpdated { message } => {
                if let Some((room, Some(list))) = &self.pins
                    && *room == message.room_id
                    && message.pinned != list.iter().any(|p| p.id == message.id)
                {
                    cmds.push(Cmd::LoadPins(*room));
                }
            }
            _ => {}
        }
        let shown = self.active.filter(|id| self.state.find_room(*id).is_some());
        if let ServerMsg::Hello { features, .. } = &m {
            (self.online, self.notice, self.retry_at) = (true, String::new(), None);
            self.features = features.iter().copied().collect();
            if self.features.has(Feature::CustomEmoji) {
                cmds.push(Cmd::Http {
                    tag: EMOJI_LIST.into(),
                    method: reqwest::Method::GET,
                    path: "/api/emoji".into(),
                    body: None,
                });
            } else {
                self.emoji.clear();
            }
            // The list again on every socket: clips may have changed while it was down.
            self.sounds.clear();
            if self.features.has(Feature::Soundboard) {
                cmds.push(Cmd::LoadSounds);
            }
            let theirs = self.state.me.as_ref().map(|m| m.server.version.as_str());
            if theirs.is_some_and(|v| newer(v, vesper_protocol::VERSION)) {
                self.notice = UPDATE_APP.into();
            }
            self.typing.clear();
            // A ring_stop may have been lost while the socket was down (the web's ring store does the same).
            self.rings.clear();
            // Like resync(): events may have been missed while the socket was down, so drop the other rooms and
            // fetch the shown one's newest page again, merged into what is held. What is still in flight is dropped
            // when it comes (`socket`), an older page too.
            (self.socket, self.loading_older) = (self.socket + 1, false);
            let link = self
                .want_room
                .take()
                .filter(|id| self.state.find_room(*id).is_some());
            let keep = shown
                .or(link)
                .or_else(|| self.state.rooms.first().map(|r| r.id));
            let kept = keep.and_then(|id| self.chat.rooms.remove(&id));
            self.chat.rooms.clear();
            if let Some(id) = keep {
                self.chat.rooms.insert(id, kept.unwrap_or_default());
                self.active = Some(id);
                cmds.push(Cmd::LoadLatest(id, self.socket));
            }
            // Only an older server leaves a DM's newest id out of `hello`.
            let dms: Vec<i64> = self
                .state
                .dms
                .iter()
                .map(|r| r.id)
                .filter(|id| {
                    self.state
                        .unread
                        .get(id)
                        .is_none_or(|u| u.newest_id.is_none())
                })
                .collect();
            if !dms.is_empty() {
                cmds.push(Cmd::SeedActivity(dms));
            }
            if let Some(since) = self.call.resuming {
                let c = &self.call;
                if since.elapsed() < REJOIN_FOR {
                    cmds.push(Cmd::Signal(ClientMsg::Resume {
                        room_id: c.room.expect("a call has a room"),
                        session: c.session,
                        muted: c.wire_muted(),
                        deafened: c.deafened,
                    }));
                } else {
                    cmds.extend(self.end_call(CALL_DROPPED, false));
                }
            }
            if let Some((room, since)) = self.call.rejoin.take() {
                if since.elapsed() < REJOIN_FOR {
                    cmds.extend(self.join_voice(room));
                } else {
                    self.call.error = CALL_DROPPED.into();
                }
            }
        } else if shown.is_none() && self.active.is_some() {
            // The shown room went away (a member list or an archive).
            self.active = None;
            if let Some(id) = self.state.rooms.first().map(|r| r.id) {
                cmds.extend(self.open_room(id));
            }
        }
        cmds.extend(self.call_msg(&m));
        // A share that ended goes from the panel at once (its `watch off` waits for the grace).
        let sharing: HashSet<String> = self.sharers().into_iter().map(|(id, _)| id).collect();
        self.call.frames.retain(|id, _| sharing.contains(id));
        cmds.extend(self.sync_watches(Instant::now()));
        cmds.extend(self.maybe_read());
        cmds
    }

    /// The others sharing a screen in my call, as (user id, name).
    pub fn sharers(&self) -> Vec<(String, String)> {
        let me = self.state.my_id();
        self.state
            .voice
            .iter()
            .filter(|p| Some(p.room_id) == self.call.room && p.share.is_some() && p.user_id != me)
            .map(|p| (p.user_id.clone(), p.name.clone()))
            .collect()
    }

    /// Hide one share (`hide` in ShareTile.svelte) or show it again: a hidden share is not watched.
    pub fn hide_share(&mut self, user: &str, hide: bool, now: Instant) -> Vec<Cmd> {
        let c = &mut self.call;
        if hide {
            c.hidden.insert(user.into());
            c.frames.remove(user);
        } else {
            c.hidden.remove(user);
        }
        self.sync_watches(now)
    }

    /// Pop a share out into its own window, or back in (`None`): out, it is watched even with the panel closed.
    pub fn pop_out(&mut self, user: Option<String>, now: Instant) -> Vec<Cmd> {
        self.call.popped = user;
        self.sync_watches(now)
    }

    /// Open the share panel, or close it (Hide screens): closed, no share is watched but the one popped out.
    pub fn set_panel_open(&mut self, open: bool, now: Instant) -> Vec<Cmd> {
        let c = &mut self.call;
        c.panel_open = open;
        if !open {
            c.frames.retain(|id, _| c.popped.as_ref() == Some(id));
        }
        self.sync_watches(now)
    }

    /// Point at a spot of `user`'s share, `x` and `y` from 0 to 1 (`pointAt`).
    pub fn point_at(&self, user: &str, x: f32, y: f32) -> Vec<Cmd> {
        let user_id = user.into();
        vec![Cmd::Signal(ClientMsg::Point { user_id, x, y })]
    }

    /// `user`'s share has sound.
    pub fn share_has_sound(&self, user: &str) -> bool {
        self.call.can_sound
            && self
                .state
                .voice
                .iter()
                .any(|p| p.user_id == user && p.share.is_some_and(|s| s.sound))
    }

    /// The volume of `user`'s share sound in percent, apart from the one of their voice.
    pub fn share_volume(&self, user: &str) -> f32 {
        self.volume(&share_key(user))
    }

    /// Sets it, and unmutes: whoever moves the slider wants to hear it.
    pub fn set_share_volume(&mut self, user: &str, percent: f32, now: Instant) -> Vec<Cmd> {
        self.settings
            .volumes
            .insert(share_key(user), percent.clamp(0.0, SHARE_VOLUME_MAX));
        self.mute_share(user, false, now)
    }

    /// Mutes or unmutes `user`'s share sound, for this call.
    pub fn mute_share(&mut self, user: &str, on: bool, now: Instant) -> Vec<Cmd> {
        if on {
            self.call.quiet.insert(user.into());
        } else {
            self.call.quiet.remove(user);
        }
        self.sync_watches(now)
    }

    /// `user`'s share is heard: it has sound, is not hidden or muted, and its volume is up.
    fn hears_share(&self, user: &str) -> bool {
        self.share_has_sound(user)
            && self.call.wanted(user)
            && !self.call.quiet.contains(user)
            && self.share_volume(user) > 0.
    }

    /// Tells the engine each share's volume when it changed: 0 while muted, and as soon as the share is hidden (its
    /// `watch off` waits for the grace).
    fn sync_share_volumes(&mut self) -> Vec<Cmd> {
        if self.call.phase != Phase::Joined {
            return vec![];
        }
        let mut cmds = vec![];
        for (id, _) in self.sharers() {
            if !self.share_has_sound(&id) {
                continue;
            }
            let set = self.share_volume(&id);
            let percent = if self.hears_share(&id) { set } else { 0. };
            let last = self.call.share_volumes.insert(id.clone(), percent);
            // The engine starts a call with the volumes in the settings.
            if last.map_or(percent != set, |l| l != percent) {
                let user_id = share_key(&id);
                cmds.push(Cmd::Voice(VoiceCmd::Volume { user_id, percent }));
            }
        }
        cmds
    }

    /// The view tells whether the share view is on screen.
    pub fn set_share_visible(&mut self, visible: bool, now: Instant) -> Vec<Cmd> {
        if self.call.share_visible == visible {
            return vec![];
        }
        self.call.share_visible = visible;
        self.sync_watches(now)
    }

    /// Sends `watch` on or off for each sharer, like the web's `syncWatches`: on as soon as the share has a tile in
    /// the open panel and the view is on screen, or is popped out, or is heard (a share goes on playing behind a game or
    /// another room until it is hidden or muted), off only `WATCH_GRACE` after that stops. The engine is told too, so it
    /// decodes only what is watched. A share that ended keeps its gate, so the off still goes out.
    pub fn sync_watches(&mut self, now: Instant) -> Vec<Cmd> {
        let sharing: HashSet<String> = self.sharers().into_iter().map(|(id, _)| id).collect();
        let heard: HashSet<String> = (sharing.iter())
            .filter(|id| self.hears_share(id))
            .cloned()
            .collect();
        let c = &mut self.call;
        if c.popped.as_ref().is_some_and(|p| !sharing.contains(p)) {
            c.popped = None; // that share ended: its window closes
        }
        let ids: HashSet<String> = sharing.iter().chain(c.gates.keys()).cloned().collect();
        let mut cmds = self.sync_share_volumes();
        let c = &mut self.call;
        for id in ids {
            let popped = c.popped.as_ref() == Some(&id);
            // Sound keeps a watch going, but starts none: a share is on screen first.
            let heard = heard.contains(&id) && c.gates.get(&id).is_some_and(|g| g.on);
            let want = c.phase == Phase::Joined
                && (popped || c.share_visible && c.shown(&id) || heard)
                && sharing.contains(&id);
            let g = c.gates.entry(id.clone()).or_default();
            let on = if want && !g.on {
                true
            } else if !want && g.on && now >= *g.off_at.get_or_insert(now + WATCH_GRACE) {
                false
            } else {
                if want {
                    g.off_at = None;
                } else if !g.on {
                    c.gates.remove(&id);
                }
                continue;
            };
            if on {
                *g = Gate { on, off_at: None };
            } else {
                c.gates.remove(&id);
                c.seen.remove(&id);
            }
            cmds.push(Cmd::Signal(ClientMsg::Watch {
                user_id: id.clone(),
                on,
            }));
            cmds.push(Cmd::Voice(VoiceCmd::Watch { user_id: id, on }));
        }
        cmds
    }

    /// What a socket message does to my call, like `callEvent` in `web/src/lib/call.ts`.
    fn call_msg(&mut self, m: &ServerMsg) -> Vec<Cmd> {
        let c = &mut self.call;
        match m {
            ServerMsg::Joined {
                answer,
                session,
                ice_restart,
                ..
            } if c.phase == Phase::Joining => {
                (c.phase, c.session, c.ice_restart) = (Phase::Joined, *session, *ice_restart);
                let mut cmds = vec![Cmd::Voice(VoiceCmd::Answer(answer.clone()))];
                // A force mute that came while joining.
                if c.muted || c.deafened {
                    cmds.push(self.voice_state());
                }
                cmds
            }
            ServerMsg::Offer { sdp } if c.phase == Phase::Joined => {
                vec![Cmd::Voice(VoiceCmd::Offer(sdp.clone()))]
            }
            ServerMsg::Resumed { .. } if c.resuming.is_some() => {
                c.resuming = None;
                vec![]
            }
            // The server ended the call meanwhile: end it here and join the room again on this socket.
            ServerMsg::ResumeFailed if c.resuming.is_some() => {
                let room = c.room.expect("a call has a room");
                let mut cmds = self.end_call("", false);
                cmds.extend(self.join_voice(room));
                cmds
            }
            // My own id: another device took the call, a moderator removed me, or access was lost.
            ServerMsg::PeerLeft { user_id }
                if c.phase == Phase::Joined && *user_id == self.state.my_id() =>
            {
                self.end_call(CALL_ENDED, false)
            }
            ServerMsg::ForceMuted { muted, until_ms } => {
                // Lifting a force mute does not unmute, whether a moderator lifted it or its time ran out.
                (c.force_muted, c.muted) = (*muted, c.muted || *muted);
                c.force_muted_until = until_ms.filter(|_| *muted);
                if c.phase == Phase::Idle {
                    return vec![];
                }
                let mut cmds = vec![self.sending()];
                cmds.extend(self.listen());
                cmds
            }
            ServerMsg::ShareStopped => {
                c.share_notice = SHARE_STOPPED.into();
                c.error = SHARE_STOPPED.into();
                vec![]
            }
            ServerMsg::Watchers { count } => match c.mine.as_mut() {
                Some(m) => {
                    m.watchers = *count;
                    vec![Cmd::Voice(VoiceCmd::Share(Some(m.setup())))]
                }
                None => vec![],
            },
            // The server ended my share: a moderator, or it sent too much (its error follows).
            ServerMsg::PeerShare {
                user_id,
                share: None,
            } if *user_id == self.state.my_id() && c.mine.is_some_and(|m| m.open) => {
                (c.mine, c.before, c.cut_at) = (None, None, Some(Instant::now()));
                vec![Cmd::Voice(VoiceCmd::Share(None))]
            }
            // The server gave my share less than I asked for (the room's budget): send at that rate.
            ServerMsg::PeerShare {
                user_id,
                share: Some(info),
            } if *user_id == self.state.my_id()
                && c.mine.is_some_and(|m| m.open && info.bitrate_kbps < m.kbps) =>
            {
                let m = c.mine.as_mut().expect("checked");
                m.kbps = info.bitrate_kbps;
                c.error = share_lowered(m.kbps);
                vec![Cmd::Voice(VoiceCmd::Share(Some(m.setup())))]
            }
            ServerMsg::Error {
                code: code @ (ErrorCode::ShareCap | ErrorCode::Forbidden),
                ..
            } if c.phase == Phase::Joined && c.mine.is_some() && c.before.is_some() => {
                // The server refused my last share_start: a new share ends, new settings go back.
                c.error = if *code == ErrorCode::Forbidden {
                    SHARE_DM.into()
                } else {
                    signal_text(*code).into()
                };
                let now = c.mine.expect("checked");
                c.mine = c.before.take().flatten().map(|prev| Mine {
                    watchers: now.watchers,
                    figures: now.figures,
                    ..prev
                });
                vec![Cmd::Voice(VoiceCmd::Share(c.mine.map(|m| m.setup())))]
            }
            ServerMsg::Error {
                code: ErrorCode::RateLimited,
                ..
            } if c
                .cut_at
                .is_some_and(|t| t.elapsed() < Duration::from_secs(5)) =>
            {
                c.error = SHARE_CUT.into();
                vec![]
            }
            ServerMsg::Point {
                user_id,
                from,
                x,
                y,
            } if c.phase == Phase::Joined => {
                c.markers.push(Marker {
                    share: user_id.clone(),
                    from: from.clone(),
                    x: *x,
                    y: *y,
                    until: Instant::now() + MARKER_FOR,
                });
                vec![]
            }
            ServerMsg::RingStart { room_id, user_id } => {
                if !self.rings.iter().any(|r| r.0 == *room_id) {
                    self.rings.push((*room_id, user_id.clone()));
                }
                vec![]
            }
            ServerMsg::RingStop { room_id } => {
                self.rings.retain(|r| r.0 != *room_id);
                vec![]
            }
            ServerMsg::RoomsChanged { rooms }
                if c.room
                    .is_some_and(|id| !rooms.iter().any(|r| r.id == id && !r.archived)) =>
            {
                self.end_call(ROOM_GONE, true)
            }
            ServerMsg::Error { code, .. } => match c.phase {
                Phase::Starting | Phase::Joining => self.end_call(signal_text(*code), true),
                Phase::Joined => {
                    c.error = signal_text(*code).into();
                    vec![]
                }
                Phase::Idle => vec![],
            },
            _ => vec![],
        }
    }

    fn voice_event(&mut self, call: u64, ev: VoiceEvent) -> Vec<Cmd> {
        let c = &mut self.call;
        if call != c.id || c.phase == Phase::Idle {
            return vec![];
        }
        match ev {
            VoiceEvent::Offer(offer) if c.phase == Phase::Starting => {
                c.phase = Phase::Joining;
                let room_id = c.room.expect("a call has a room");
                vec![Cmd::Signal(ClientMsg::Join { room_id, offer })]
            }
            VoiceEvent::Answer(sdp) if c.phase == Phase::Joined => {
                vec![Cmd::Signal(ClientMsg::Answer { sdp })]
            }
            VoiceEvent::Connected => {
                c.connected = true;
                vec![]
            }
            // The engine lost the media or saw the network change. While the socket is away the
            // ask waits: the engine asks again every few seconds while the media is down.
            VoiceEvent::RestartIce
                if c.phase == Phase::Joined && c.ice_restart && c.resuming.is_none() =>
            {
                vec![Cmd::Signal(ClientMsg::RestartIce)]
            }
            // ICE restarts did not bring the media back (or the server takes none): join the room again, as after a
            // failed resume. Offline, the next hello joins it.
            VoiceEvent::Lost if c.phase == Phase::Joined => {
                let room = c.room.expect("a call has a room");
                let mut cmds = self.end_call("", false);
                if self.online {
                    cmds.extend(self.join_voice(room));
                } else {
                    self.call.rejoin = Some((room, Instant::now()));
                }
                cmds
            }
            // Before the server answered there is no call to join again; the engine has stopped.
            VoiceEvent::Lost => self.end_call(crate::voice::LOST, true),
            VoiceEvent::Speaking { me, peers } => {
                (c.me_speaking, c.speaking) = (me, peers);
                vec![]
            }
            VoiceEvent::MutedSpeech(on) => {
                c.muted_speech = on && c.listening;
                vec![]
            }
            VoiceEvent::Filter(text) => {
                c.filter = text;
                vec![]
            }
            VoiceEvent::Level(db) => {
                self.mic.level(db);
                vec![]
            }
            VoiceEvent::EchoOff(text) => {
                c.echo_off = text;
                vec![]
            }
            VoiceEvent::Devices(text) => {
                c.devices = text;
                vec![]
            }
            VoiceEvent::ShareSeen {
                user_id,
                width,
                height,
                fps,
                kbps,
            } => {
                if c.gates.contains_key(&user_id) {
                    c.seen.insert(user_id, (width, height, fps, kbps));
                }
                vec![]
            }
            VoiceEvent::Frame(f) => {
                // A late picture of a share no longer drawn is dropped.
                if c.wanted(&f.user_id) {
                    c.pictures += 1;
                    c.frames.insert(f.user_id.clone(), f);
                }
                vec![]
            }
            VoiceEvent::Struggling { user_id, on } => {
                if on {
                    c.struggling.insert(user_id);
                } else {
                    c.struggling.remove(&user_id);
                }
                vec![]
            }
            VoiceEvent::Stats { own, links } => {
                c.quality = Some(own);
                c.own_link = c.own_link.step(Some(own), false);
                let voice = &self.state.voice;
                for (user, s) in links {
                    let muted = voice
                        .iter()
                        .any(|p| p.user_id == user && (p.muted || p.force_muted));
                    let l = c.links.entry(user).or_default();
                    *l = l.step(Some(s), muted);
                }
                vec![]
            }
            VoiceEvent::ShareOpen => match c.mine.as_mut().filter(|m| !m.open) {
                Some(m) => {
                    m.open = true;
                    c.before = Some(None);
                    vec![m.start_msg()]
                }
                None => vec![],
            },
            VoiceEvent::ShareSoundLost => match c.mine.as_mut() {
                Some(m) => {
                    m.sound = false;
                    c.error = sound::LOST.into();
                    vec![m.start_msg()]
                }
                None => vec![],
            },
            VoiceEvent::ShareFigures {
                width,
                height,
                fps,
                kbps,
            } => {
                if let Some(m) = c.mine.as_mut() {
                    m.figures = Some((width, height, fps, kbps));
                }
                vec![]
            }
            VoiceEvent::ShareEnded(why) => {
                let Some(m) = c.mine.take() else {
                    return vec![];
                };
                c.before = None;
                if !why.is_empty() {
                    c.error = why;
                }
                if m.open {
                    vec![Cmd::Signal(ClientMsg::ShareStop)]
                } else {
                    vec![]
                }
            }
            VoiceEvent::Failed(e) => self.end_call(&e, true),
            _ => vec![],
        }
    }

    /// Share my screen (the share dialog's Start sharing), or change the running share's settings (its Save).
    /// The first opens the screen; `share_start` goes once it is open. The sound follows the setting, where it can.
    pub fn share(
        &mut self,
        fps: u8,
        kbps: u32,
        (sharp, size): (bool, Size),
        source: Option<Source>,
    ) -> Vec<Cmd> {
        let sound = self.settings.share_sound && self.sound_here().is_ok();
        let c = &mut self.call;
        if c.phase != Phase::Joined {
            return vec![];
        }
        match c.mine {
            None => {
                let m = Mine {
                    fps,
                    kbps,
                    sharp,
                    size,
                    watchers: 0,
                    open: false,
                    figures: None,
                    source,
                    sound,
                };
                (c.mine, c.error) = (Some(m), String::new());
                vec![Cmd::Voice(VoiceCmd::Share(Some(m.setup())))]
            }
            Some(m) if !m.open => vec![], // the picker is up
            Some(m) => {
                c.before = Some(Some(m));
                let m = Mine {
                    fps,
                    kbps,
                    sharp,
                    size,
                    sound,
                    ..m
                };
                c.mine = Some(m);
                vec![m.start_msg(), Cmd::Voice(VoiceCmd::Share(Some(m.setup())))]
            }
        }
    }

    /// Whether my share can have sound, else why not, for the share dialog.
    pub fn sound_here(&self) -> Result<(), &'static str> {
        if self.call.can_sound {
            self.sound_support
        } else {
            Err(NO_SHARE_SOUND)
        }
    }

    /// Stop sharing my screen.
    pub fn stop_share(&mut self) -> Vec<Cmd> {
        let Some(m) = self.call.mine.take() else {
            return vec![];
        };
        self.call.before = None;
        let mut cmds = vec![Cmd::Voice(VoiceCmd::Share(None))];
        if m.open {
            cmds.insert(0, Cmd::Signal(ClientMsg::ShareStop));
        }
        cmds
    }

    /// Ends my call, or a pending rejoin. `leave` tells the server, when it knows of the call.
    fn end_call(&mut self, error: &str, leave: bool) -> Vec<Cmd> {
        let phase = self.call.phase;
        if phase == Phase::Idle && self.call.rejoin.is_none() {
            return vec![];
        }
        self.call.end(error);
        let mut cmds = vec![];
        if self.mic.testing {
            self.mic.testing = false; // the test was the call's: it ends with it, as on the web
        }
        self.mic.quiet();
        if leave && matches!(phase, Phase::Joining | Phase::Joined) {
            cmds.push(Cmd::Signal(ClientMsg::Leave));
        }
        if phase != Phase::Idle {
            cmds.push(Cmd::Voice(VoiceCmd::Stop));
        }
        cmds
    }

    fn voice_state(&self) -> Cmd {
        Cmd::Signal(ClientMsg::SetVoiceState {
            muted: self.call.wire_muted(),
            deafened: self.call.deafened,
        })
    }

    /// Whether the mic sends: not muted (deafened mutes too), and with push to talk on, the key held. Like the web's
    /// `trackLive`.
    pub fn live(&self) -> bool {
        !self.call.shown_muted() && (!self.settings.push_to_talk || self.ptt_open)
    }

    /// What the other apps on this computer should do (`duck`): lowered while someone I can hear speaks (or I speak and
    /// send, as the setting says), during a call with media flowing, not deafened. Back up otherwise.
    pub fn duck(&self) -> crate::duck::Want {
        use crate::settings::DuckWhen;
        let (s, c) = (&self.settings, &self.call);
        let in_call = c.phase == Phase::Joined && c.connected && !c.deafened;
        let others = c.speaking.iter().any(|id| self.volume(id) > 0.0);
        let me = c.me_speaking && self.live() && !c.force_muted;
        let trigger = match s.duck_when {
            DuckWhen::Others => others,
            DuckWhen::Me => me,
            DuckWhen::Both => others || me,
        };
        crate::duck::Want {
            active: s.duck && in_call && trigger,
            amount: s.duck_amount as f32 / 100.0,
            down: Duration::from_millis(s.duck_down_ms.into()),
            up: Duration::from_millis(s.duck_up_ms.into()),
        }
    }

    /// The engine's side of `live`.
    fn sending(&self) -> Cmd {
        Cmd::Voice(VoiceCmd::Muted(!self.live()))
    }

    /// Tells the engine whether to watch the muted mic for speech, when that changes: muted by hand (a moderator's
    /// mute has its own notice), not deafened, and the setting on. Not listening hides the notice.
    fn listen(&mut self) -> Option<Cmd> {
        let c = &mut self.call;
        let want = c.phase != Phase::Idle
            && c.muted
            && !c.force_muted
            && !c.deafened
            && self.settings.muted_notice;
        if want == c.listening {
            return None;
        }
        c.listening = want;
        c.muted_speech &= want;
        Some(Cmd::Voice(VoiceCmd::Listen(want)))
    }

    /// The push-to-talk key opened or closed the mic.
    pub fn set_ptt(&mut self, open: bool) -> Vec<Cmd> {
        let was = self.live();
        self.ptt_open = open;
        if self.call.phase == Phase::Idle || was == self.live() {
            return vec![];
        }
        vec![self.sending()]
    }

    /// New settings. Push to talk applies at once; the rest at the next call.
    pub fn set_settings(&mut self, s: Settings) -> Vec<Cmd> {
        let was = self.live();
        if !s.push_to_talk {
            self.ptt_open = false;
        }
        self.settings = s.clamped();
        let mut cmds = vec![];
        if self.call.phase != Phase::Idle && was != self.live() {
            cmds.push(self.sending());
        }
        cmds.extend(self.listen());
        cmds
    }

    /// Join voice in `room`. A call in another room ends first.
    pub fn join_voice(&mut self, room: i64) -> Vec<Cmd> {
        if !self.online {
            self.call.error = NOT_ONLINE.into();
            return vec![];
        }
        if self.call.phase != Phase::Idle && self.call.room == Some(room) {
            return vec![];
        }
        self.rings.retain(|r| r.0 != room);
        let mut cmds = self.end_call("", true);
        self.call.end(""); // a new call starts unmuted; the server sends a force mute again if it holds
        let c = &mut self.call;
        (c.phase, c.room, c.id) = (Phase::Starting, Some(room), c.id + 1);
        c.can_sound = self.features.has(Feature::ShareSound);
        let s = &self.settings;
        if !s.echo_cancel && !c.headphones_seen {
            (c.headphones, c.headphones_seen) = (true, true);
        }
        cmds.push(Cmd::Voice(VoiceCmd::Start {
            call: c.id,
            setup: Setup {
                bitrate_kbps: s.bitrate_kbps.clamp(32, 510),
                volumes: s.volumes.clone(),
                denoise: s.denoise,
                echo: s.echo_cancel,
                input: s.input_device.clone(),
                output: s.output_device.clone(),
                gate_db: Some(s.gate_db as f32),
                share_sound: c.can_sound,
            },
        }));
        if !self.live() {
            cmds.push(self.sending()); // push to talk: silent until the key
        }
        if self.mic.testing {
            self.mic.testing = false; // the test outside the call: the call takes the mic (net ends the test)
            self.mic.quiet();
        }
        if self.mic.open {
            cmds.push(Cmd::Voice(VoiceCmd::Meter(true)));
        }
        cmds
    }

    /// The view shows Settings > Voice, or stopped showing it: the call meters while it shows, and the mic test ends
    /// when it goes (as `MicCheck.svelte` stops its test when it is unmounted).
    pub fn set_mic_open(&mut self, open: bool) -> Vec<Cmd> {
        if self.mic.open == open {
            return vec![];
        }
        self.mic.open = open;
        let mut cmds = vec![];
        if !open && self.mic.testing {
            cmds = self.mic_test();
        }
        self.mic.quiet();
        if self.call.phase != Phase::Idle {
            cmds.push(Cmd::Voice(VoiceCmd::Meter(open)));
        }
        cmds
    }

    /// Mic test (hear yourself) or Stop mic test: in a call, on the call's capture; else on its own.
    pub fn mic_test(&mut self) -> Vec<Cmd> {
        let m = &mut self.mic;
        m.testing = !m.testing;
        m.error.clear();
        if !m.testing {
            m.quiet();
        }
        if self.call.phase != Phase::Idle {
            return vec![Cmd::Voice(VoiceCmd::Hear(self.mic.testing))];
        }
        let s = &self.settings;
        let setup = self.mic.testing.then(|| Setup {
            denoise: s.denoise,
            input: s.input_device.clone(),
            output: s.output_device.clone(),
            gate_db: Some(s.gate_db as f32),
            ..Setup::default()
        });
        vec![Cmd::MicTest(setup)]
    }

    pub fn leave_voice(&mut self) -> Vec<Cmd> {
        self.end_call("", true)
    }

    /// Accept the first ring: leave any call, and join the DM's. The view opens the room.
    pub fn accept_ring(&mut self, room: i64) -> Vec<Cmd> {
        if !self.online {
            self.call.error = NOT_ONLINE.into(); // the current call stays
            return vec![];
        }
        self.rings.retain(|r| r.0 != room);
        let mut cmds = self.leave_voice();
        cmds.extend(self.join_voice(room));
        cmds
    }

    /// Decline a ring: it stops here; the caller stays in the call.
    pub fn decline_ring(&mut self, room: i64) -> Vec<Cmd> {
        self.rings.retain(|r| r.0 != room);
        vec![Cmd::Signal(ClientMsg::DeclineRing { room_id: room })]
    }

    /// A person card's moderator action (`force-mute`, `stop-share`, `kick`, `disconnect`) or `dm`. One at a time.
    pub fn person_act(
        &mut self,
        user_id: &str,
        what: &'static str,
        mute: Option<ForceMute>,
    ) -> Vec<Cmd> {
        if !self.person_busy.is_empty() {
            return vec![];
        }
        (self.person_busy, self.person_error) = (what, String::new());
        vec![if what == "dm" {
            Cmd::OpenDm(user_id.into())
        } else {
            Cmd::Moderate {
                user_id: user_id.into(),
                action: what,
                mute,
            }
        }]
    }

    /// The server's voice_target rule (`canModerate`): a moderator acts on members, the owner on anyone lower.
    pub fn outranks(&self, user_id: &str) -> bool {
        let rank = |r: vesper_protocol::Role| match r {
            vesper_protocol::Role::Member => 0,
            vesper_protocol::Role::Moderator => 1,
            vesper_protocol::Role::Owner => 2,
        };
        let me = self.state.me.as_ref().map(|m| rank(m.user.role));
        let them = self.state.users.get(user_id).map(|u| rank(u.role));
        matches!((me, them), (Some(a), Some(b)) if a > b)
    }

    /// Mute or unmute. Unmuting while deafened undeafens too (Discord does). Not while a moderator holds a force mute.
    pub fn toggle_mute(&mut self) -> Vec<Cmd> {
        let c = &mut self.call;
        if c.phase == Phase::Idle || c.force_muted {
            return vec![];
        }
        let mut cmds = vec![];
        if c.deafened {
            (c.muted, c.deafened) = (false, false);
            cmds.push(Cmd::Voice(VoiceCmd::Deafened(false)));
        } else {
            c.muted = !c.muted;
        }
        cmds.push(self.sending());
        cmds.extend(self.listen());
        cmds.extend(self.voice_state_once_joining());
        cmds
    }

    /// The server answers a voice state before `join` with an error that ends the call; `Joined` sends it then.
    fn voice_state_once_joining(&self) -> Option<Cmd> {
        (self.call.phase != Phase::Starting).then(|| self.voice_state())
    }

    /// Deafen silences everyone and mutes the mic too, as in the web app. Undeafen gives back the mute you had by hand.
    pub fn toggle_deafen(&mut self) -> Vec<Cmd> {
        let c = &mut self.call;
        if c.phase == Phase::Idle {
            return vec![];
        }
        c.deafened = !c.deafened;
        let mut cmds = vec![Cmd::Voice(VoiceCmd::Deafened(c.deafened)), self.sending()];
        cmds.extend(self.listen());
        cmds.extend(self.voice_state_once_joining());
        cmds
    }

    /// One person's volume in percent, 100 when not set.
    pub fn volume(&self, user_id: &str) -> f32 {
        self.settings.volumes.get(user_id).copied().unwrap_or(100.0)
    }

    /// One person's volume, 0 to 400 percent. Kept in the settings, which the view saves.
    pub fn set_volume(&mut self, user_id: &str, percent: f32) -> Vec<Cmd> {
        let percent = percent.clamp(0.0, crate::voice::mix::MAX_VOLUME);
        self.settings.volumes.insert(user_id.into(), percent);
        if self.call.phase == Phase::Idle {
            return vec![];
        }
        vec![Cmd::Voice(VoiceCmd::Volume {
            user_id: user_id.into(),
            percent,
        })]
    }

    /// Marks the shown room read when its newest message is on screen in a focused window, like the web timeline.
    fn maybe_read(&mut self) -> Vec<Cmd> {
        if self.screen != Screen::Main || !self.focused || self.covered || !self.at_bottom {
            return vec![];
        }
        let Some(room) = self.active else {
            return vec![];
        };
        let Some(last) = self.log().and_then(|l| l.messages.last()).map(|m| m.id) else {
            return vec![];
        };
        let read = self.state.unread.get(&room).map_or(0, |u| u.last_read_id);
        if read >= last || self.read_sent.get(&room).is_some_and(|&s| s >= last) {
            return vec![];
        }
        self.read_sent.insert(room, last);
        vec![Cmd::MarkRead { room, id: last }]
    }

    pub fn sign_in(&mut self, server: &str, username: &str, password: &str) -> Vec<Cmd> {
        if self.busy {
            return vec![];
        }
        if server.trim().is_empty() || username.trim().is_empty() || password.is_empty() {
            self.error = "Fill in the server address, your username and your password.".into();
            return vec![];
        }
        (self.busy, self.error, self.notice) = (true, String::new(), String::new());
        self.server = server.trim().into();
        vec![Cmd::Login {
            server: self.server.clone(),
            username: username.trim().into(),
            password: password.into(),
        }]
    }

    /// Asks for a newer release when one is due (`update::Schedule`) and the setting is on. The view calls it once a
    /// minute.
    pub fn tick_update(&mut self, now: Instant) -> Vec<Cmd> {
        if self.settings.check_updates && self.update_checks.due(now) {
            vec![Cmd::CheckUpdate]
        } else {
            vec![]
        }
    }

    fn update_checked(&mut self, r: Result<Option<crate::update::Offer>, String>) -> Vec<Cmd> {
        let now = Instant::now();
        let o = match r {
            Ok(Some(o)) => o,
            r => {
                self.update_checks.done(r.is_ok(), now);
                return vec![];
            }
        };
        let v = crate::update::version;
        let newer = self
            .update
            .version()
            .is_none_or(|have| v(&o.version) > v(have));
        if !newer || matches!(self.update, Update::Installing(_)) {
            self.update_checks.done(true, now);
            return vec![];
        }
        if o.build.is_some() {
            // Busy until the download ends.
            self.update = Update::Downloading(o.clone());
            vec![Cmd::DownloadUpdate(o)]
        } else {
            self.update_checks.done(true, now);
            self.update = Update::Out(o);
            vec![]
        }
    }

    /// "Restart to update" was clicked.
    pub fn install_update(&mut self) -> Vec<Cmd> {
        match std::mem::take(&mut self.update) {
            Update::Ready(s) | Update::Failed(s, _) => {
                self.update = Update::Installing(s.clone());
                vec![Cmd::InstallUpdate(s)]
            }
            u => {
                self.update = u;
                vec![]
            }
        }
    }

    /// Create your account, with the invite of a `vesper://invite` link.
    pub fn sign_up(
        &mut self,
        server: &str,
        username: &str,
        display_name: &str,
        password: &str,
    ) -> Vec<Cmd> {
        let Some(invite) = self.invite.clone().filter(|_| !self.busy) else {
            return vec![];
        };
        if [server, username, display_name]
            .iter()
            .any(|f| f.trim().is_empty())
            || password.is_empty()
        {
            self.error =
                "Fill in the server address, a username, a display name and a password.".into();
            return vec![];
        }
        (self.busy, self.error, self.notice) = (true, String::new(), String::new());
        self.server = server.trim().into();
        vec![Cmd::Signup {
            server: self.server.clone(),
            invite,
            username: username.trim().into(),
            display_name: display_name.trim().into(),
            password: password.into(),
        }]
    }

    /// A `vesper://` link. Returns a room to show now; else it waits for the rooms, or for the sign in screen.
    pub fn open_link(&mut self, link: crate::single::Link) -> Option<i64> {
        use crate::single::Link;
        match link {
            Link::Room(id) if self.screen == Screen::Main && self.state.find_room(id).is_some() => {
                return Some(id);
            }
            Link::Room(id) => self.want_room = Some(id),
            // Signed in already: an invite is for someone new, so the link only shows the window.
            Link::Invite { .. } if self.screen == Screen::Main => {}
            Link::Invite { code, server } => {
                self.invite = Some(code);
                if let Some(s) = server {
                    self.server = s;
                }
                self.error.clear();
            }
        }
        None
    }

    /// The answer to `GET /api/emoji` (tag [`EMOJI_LIST`]). Kept only while the socket has the feature.
    pub fn emoji_loaded(&mut self, list: EmojiList) {
        if self.features.has(Feature::CustomEmoji) {
            (self.emoji, self.emoji_adders, self.emoji_max) = (list.emoji, list.adders, list.max);
        }
    }

    /// Whether this person may add a custom emoji now: the feature, `VESPER_EMOJI_ADD`, and room under the cap.
    pub fn can_add_emoji(&self) -> bool {
        let role = self.state.me.as_ref().map(|m| m.user.role);
        self.features.has(Feature::CustomEmoji)
            && (self.emoji_adders == EmojiAdders::Members
                || matches!(role, Some(Role::Owner | Role::Moderator)))
            && self.emoji.len() < self.emoji_max as usize
    }

    /// The custom emoji called `name`, when the server has it.
    pub fn find_emoji(&self, name: &str) -> Option<&CustomEmoji> {
        self.emoji.iter().find(|e| e.name == name)
    }

    /// A press on the TV's line. The answer is a new `tv_state`, or an error whose words show there.
    pub fn tv_send(&mut self, m: ClientMsg) -> Vec<Cmd> {
        vec![Cmd::Signal(self.tv.ask(m, Instant::now()))]
    }

    /// Holder: starts or pauses the TV's clock where it is now.
    pub fn tv_play(&mut self) -> Vec<Cmd> {
        let now = Instant::now();
        let Some((tv, since)) = self.tv.of(self.call.room, now) else {
            return vec![];
        };
        let set = ClientMsg::TvSet {
            playing: !tv.clock.playing,
            position_ms: crate::tv::position(&tv.clock, since),
        };
        self.tv_send(set)
    }

    /// The soundboard is on this socket: the board's button shows in a call.
    pub fn has_sounds(&self) -> bool {
        self.features.has(Feature::Soundboard)
    }

    /// Play a clip for the call (the board, or Alt+1 to Alt+9 with `id` from `sound_at`). Only in a call.
    pub fn play_sound(&mut self, id: i64) -> Vec<Cmd> {
        if !self.has_sounds() || self.call.phase != Phase::Joined {
            return vec![];
        }
        self.sounds.play(id, Instant::now())
    }

    /// Alt+1 to Alt+9: the clip at `n` (0 to 8) in board order.
    pub fn sound_at(&self, n: usize) -> Option<i64> {
        (n < 9)
            .then(|| self.sounds.list.get(n).map(|s| s.id))
            .flatten()
    }

    /// Add clip: the file at `path`, named `name`. The server transcodes it; `sounds_changed` brings it to the board.
    pub fn add_sound(&mut self, name: &str, path: std::path::PathBuf) -> Vec<Cmd> {
        let Some(name) = vesper_protocol::sound_name(name) else {
            self.sounds.add_error = "A name is 1 to 32 characters.".into();
            return vec![];
        };
        if self.sounds.adding {
            return vec![];
        }
        (self.sounds.adding, self.sounds.add_error) = (true, String::new());
        vec![Cmd::AddSound { name, path }]
    }

    pub fn sign_out(&mut self) -> Vec<Cmd> {
        self.reset(Screen::SignIn, "");
        vec![Cmd::Logout]
    }

    /// Shows a room: its newest page, unless it is held already.
    pub fn open_room(&mut self, id: i64) -> Vec<Cmd> {
        if self.active == Some(id) {
            return vec![];
        }
        (self.active, self.at_bottom, self.loading_older, self.error) =
            (Some(id), true, false, String::new());
        // What belongs to the room left. Its uploads go on and wait there.
        (
            self.reply_to,
            self.editing,
            self.confirm_delete,
            self.picking,
            self.pins,
        ) = (None, None, None, None, None);
        let mut cmds = vec![];
        // An empty log first, so a message pushed while the page is in flight is held and then merged.
        if let std::collections::hash_map::Entry::Vacant(e) = self.chat.rooms.entry(id) {
            e.insert(RoomLog::default());
            cmds.push(Cmd::LoadLatest(id, self.socket));
        }
        cmds.extend(self.maybe_read());
        cmds
    }

    /// The message list moved. At the top, the next older page loads.
    pub fn scrolled(&mut self, at_top: bool, at_bottom: bool) -> Vec<Cmd> {
        self.at_bottom = at_bottom;
        let mut cmds = self.maybe_read();
        let (Some(room), Some(log)) = (self.active, self.log()) else {
            return cmds;
        };
        if at_top
            && log.more_before
            && !self.loading_older
            && let Some(first) = log.messages.first()
        {
            cmds.push(Cmd::LoadOlder {
                room,
                before: first.id,
                socket: self.socket,
            });
            self.loading_older = true;
        }
        cmds
    }

    pub fn set_focused(&mut self, focused: bool) -> Vec<Cmd> {
        self.focused = focused;
        self.maybe_read()
    }

    pub fn set_covered(&mut self, covered: bool) -> Vec<Cmd> {
        self.covered = covered;
        self.maybe_read()
    }

    /// Sends the composer's text to the shown room, with the finished files and the reply. Blank text and no files
    /// sends nothing; files still uploading wait.
    pub fn send(&mut self, body: &str) -> Vec<Cmd> {
        let (Some(room), body) = (self.active, body.trim()) else {
            return vec![];
        };
        if self.tray.busy(room) {
            self.error = UPLOADS_BUSY.into();
            return vec![];
        }
        let attachments = self.tray.done(room);
        // A message of files has no text: the body stays empty.
        if body.is_empty() && attachments.is_empty() {
            return vec![];
        }
        let body = body.to_string();
        self.error.clear();
        let keys: Vec<u64> = attachments.iter().map(|a| a.0).collect();
        self.tray.set_sending(&keys, true);
        vec![Cmd::Send {
            room,
            body,
            reply_to: self.reply_to.as_ref().map(|r| r.id),
            attachments,
        }]
    }

    /// The composer's text changed: `typing` goes out at most every `TYPING_EVERY`, only for real text.
    pub fn typed(&mut self, text: &str, now: Instant) -> Vec<Cmd> {
        let Some(room) = self.active else {
            return vec![];
        };
        if text.trim().is_empty()
            || !self.online
            || self
                .last_typing
                .is_some_and(|t| now.duration_since(t) < TYPING_EVERY)
        {
            return vec![];
        }
        self.last_typing = Some(now);
        vec![Cmd::Signal(ClientMsg::Typing { room_id: room })]
    }

    /// The names of the others typing in `room` at `now`, sorted.
    pub fn typers(&self, room: i64, now: Instant) -> Vec<String> {
        let mut v: Vec<String> = self
            .typer_ids(room, now)
            .iter()
            .map(|id| self.state.name_of(id))
            .collect();
        v.sort();
        v
    }

    /// The user ids of the others typing in `room` at `now`, by name.
    pub fn typer_ids(&self, room: i64, now: Instant) -> Vec<String> {
        let me = self.state.my_id();
        let mut v: Vec<String> = self
            .typing
            .get(&room)
            .into_iter()
            .flatten()
            .filter(|(id, until)| **until > now && *id != me)
            .map(|(id, _)| id.clone())
            .collect();
        v.sort_by_key(|id| self.state.name_of(id));
        v
    }

    /// When the last typing event of someone else came in `room`: the typing dots hop from then.
    pub fn typing_beat(&self, room: i64) -> Option<Instant> {
        let me = self.state.my_id();
        self.typing_at
            .get(&room)?
            .iter()
            .filter(|(id, _)| *id != me)
            .map(|(_, at)| *at)
            .max()
    }

    /// When the soonest "is typing" line still shown ends, for the view's timer.
    pub fn typing_deadline(&self, now: Instant) -> Option<Instant> {
        self.typing
            .values()
            .flat_map(|t| t.values())
            .filter(|t| **t > now)
            .min()
            .copied()
    }

    pub fn is_mod(&self) -> bool {
        self.state
            .me
            .as_ref()
            .is_some_and(|m| matches!(m.user.role, Role::Owner | Role::Moderator))
    }

    pub fn mine(&self, m: &Message) -> bool {
        m.author_id == self.state.my_id()
    }

    /// The author deletes, and a moderator or the owner deletes anyone's, as the server allows.
    /// My own live message, and not a poll: a poll has no Edit.
    pub fn can_edit(&self, m: &Message) -> bool {
        self.mine(m) && !m.deleted && m.poll.is_none()
    }

    /// Whether this socket has polls (`hello.features`).
    pub fn polls(&self) -> bool {
        self.features.has(Feature::Polls)
    }

    /// A click on a poll's option `i`: my vote there, or taken back when it is mine already.
    pub fn vote(&mut self, id: i64, i: usize) -> Vec<Cmd> {
        let me = self.state.my_id();
        let Some(poll) = self
            .find(id)
            .filter(|m| !m.deleted)
            .and_then(|m| m.poll.as_ref())
        else {
            return vec![];
        };
        if i >= poll.options.len() {
            return vec![];
        }
        let mine = poll
            .options
            .iter()
            .position(|o| o.voters.iter().any(|v| v == me));
        let option = if mine == Some(i) {
            None
        } else {
            u8::try_from(i).ok()
        };
        vec![Cmd::Vote { id, option }]
    }

    /// Opens or closes the New poll dialog.
    pub fn show_new_poll(&mut self, open: bool) {
        self.new_poll = (open && self.polls() && self.active.is_some()).then(PollForm::default);
    }

    /// Post poll: the question and the options that are not empty, trimmed. Refused here with words when they do not
    /// fit (the server checks the same).
    pub fn post_poll(&mut self, question: &str, options: &[String]) -> Vec<Cmd> {
        let Some(room) = self.active else {
            return vec![];
        };
        let Some(f) = &mut self.new_poll else {
            return vec![];
        };
        if f.busy {
            return vec![];
        }
        let question = question.trim().to_string();
        let options: Vec<String> = options
            .iter()
            .map(|o| o.trim().to_string())
            .filter(|o| !o.is_empty())
            .collect();
        f.error = if question.is_empty() || question.chars().count() > POLL_QUESTION_MAX {
            POLL_QUESTION.into()
        } else if !POLL_OPTIONS.contains(&options.len()) {
            POLL_COUNT.into()
        } else if options.iter().any(|o| o.chars().count() > POLL_OPTION_MAX) {
            POLL_OPTION_LONG.into()
        } else {
            String::new()
        };
        if !f.error.is_empty() {
            return vec![];
        }
        f.busy = true;
        vec![Cmd::SendPoll {
            room,
            poll: vesper_protocol::NewPoll { question, options },
        }]
    }

    pub fn can_delete(&self, m: &Message) -> bool {
        !m.deleted && (self.mine(m) || self.is_mod())
    }

    /// Anyone who sees a room pins; a DM has no pins.
    pub fn can_pin(&self) -> bool {
        self.active
            .and_then(|id| self.state.find_room(id))
            .is_some_and(|r| r.kind == RoomKind::Room)
    }

    pub fn upload_max(&self) -> i64 {
        self.state.me.as_ref().map_or(UPLOAD_MAX, |m| m.upload_max)
    }

    pub fn find(&self, id: i64) -> Option<&Message> {
        self.log()?.messages.iter().find(|m| m.id == id)
    }

    pub fn reply(&mut self, id: i64) {
        self.reply_to = self.find(id).filter(|m| !m.deleted).cloned();
    }

    pub fn cancel_reply(&mut self) {
        self.reply_to = None;
    }

    /// Opens my message `id` for editing; the body to put in the edit box.
    pub fn start_edit(&mut self, id: i64) -> Option<String> {
        let m = self.find(id).filter(|m| self.can_edit(m))?;
        let body = m.body.clone();
        (self.editing, self.edit_error, self.confirm_delete) = (Some(id), String::new(), None);
        Some(body)
    }

    /// Up in an empty composer: my newest loaded message that is not deleted.
    pub fn edit_last(&mut self) -> Option<(i64, String)> {
        let me = self.state.my_id();
        let id = self
            .log()?
            .messages
            .iter()
            .rev()
            .find(|m| m.author_id == me && !m.deleted && m.poll.is_none())?
            .id;
        Some((id, self.start_edit(id)?))
    }

    pub fn save_edit(&mut self, body: &str) -> Vec<Cmd> {
        let (Some(id), body) = (self.editing, body.trim()) else {
            return vec![];
        };
        if body.is_empty() {
            return vec![];
        }
        self.edit_error.clear();
        vec![Cmd::Edit {
            id,
            body: body.into(),
        }]
    }

    pub fn cancel_edit(&mut self) {
        (self.editing, self.edit_error) = (None, String::new());
    }

    /// Delete asks first; `confirmed` sends it.
    pub fn delete(&mut self, id: i64, confirmed: bool) -> Vec<Cmd> {
        if confirmed {
            self.confirm_delete = None; // also when it was deleted elsewhere meanwhile
        }
        if !self.find(id).is_some_and(|m| self.can_delete(m)) {
            return vec![];
        }
        if !confirmed {
            (self.confirm_delete, self.picking) = (Some(id), None);
            return vec![];
        }
        vec![Cmd::Delete(id)]
    }

    pub fn cancel_delete(&mut self) {
        self.confirm_delete = None;
    }

    /// Adds my `emoji` to message `id`, or takes it off when it is there.
    pub fn react(&mut self, id: i64, emoji: &str) -> Vec<Cmd> {
        let me = self.state.my_id();
        let Some(m) = self.find(id).filter(|m| !m.deleted) else {
            return vec![];
        };
        let on = !m
            .reactions
            .iter()
            .any(|r| r.emoji == emoji && r.user_ids.iter().any(|u| u == me));
        self.picking = None;
        vec![Cmd::React {
            id,
            emoji: emoji.into(),
            on,
        }]
    }

    pub fn pin(&mut self, id: i64) -> Vec<Cmd> {
        match self.find(id).filter(|m| !m.deleted) {
            Some(m) if self.can_pin() => vec![Cmd::Pin { id, on: !m.pinned }],
            _ => vec![],
        }
    }

    /// Opens or closes the pins of the shown room.
    pub fn toggle_pins(&mut self) -> Vec<Cmd> {
        match (self.pins.take(), self.active) {
            (None, Some(room)) if self.can_pin() => {
                self.pins = Some((room, None));
                vec![Cmd::LoadPins(room)]
            }
            _ => vec![],
        }
    }

    /// Scrolls to a message when it is loaded in the shown room. Returns whether it is.
    pub fn jump_to(&mut self, id: i64) -> bool {
        let found = self.find(id).is_some();
        if found {
            self.jump = Some(id);
        }
        found
    }

    /// A search hit: opens its room and scrolls to it, loading older pages until it is there (at most `SEEK_PAGES`;
    /// the web loads the page around it instead, which this timeline cannot hold yet).
    pub fn seek(&mut self, room: i64, id: i64) -> Vec<Cmd> {
        let mut cmds = self.open_room(room);
        self.seeking = Some((room, id, SEEK_PAGES));
        cmds.extend(self.seek_step());
        cmds
    }

    /// The next step of `seek`: scroll there when loaded, else the next older page.
    fn seek_step(&mut self) -> Vec<Cmd> {
        let Some((room, id, left)) = self.seeking else {
            return vec![];
        };
        let Some(log) = self
            .chat
            .rooms
            .get(&room)
            .filter(|_| self.active == Some(room))
        else {
            self.seeking = None;
            return vec![];
        };
        if log.messages.iter().any(|m| m.id == id) {
            (self.jump, self.seeking) = (Some(id), None);
            return vec![];
        }
        let Some(first) = log.messages.first().map(|m| m.id) else {
            return vec![]; // the first page is on its way
        };
        if !log.more_before || left == 0 || first < id {
            self.seeking = None;
            return vec![];
        }
        if self.loading_older {
            return vec![]; // the page in flight comes back here
        }
        (self.seeking, self.loading_older) = (Some((room, id, left - 1)), true);
        vec![Cmd::LoadOlder {
            room,
            before: first,
            socket: self.socket,
        }]
    }

    /// Files (path, size) for the shown room's tray.
    pub fn attach(&mut self, files: Vec<(PathBuf, u64)>) -> Vec<Cmd> {
        let Some(room) = self.active else {
            return vec![];
        };
        let max = self.upload_max();
        self.tray.add(room, files, max)
    }

    pub fn remove_upload(&mut self, key: u64) -> Vec<Cmd> {
        self.tray.remove(key)
    }

    pub fn retry_upload(&mut self, key: u64) -> Vec<Cmd> {
        self.tray.retry(key)
    }
}

#[cfg(test)]
mod tests {
    /// The same commands, by what they print: `Cmd` has no equality.
    macro_rules! same {
        ($a:expr, $b:expr $(,)?) => {
            assert_eq!(format!("{:?}", $a), format!("{:?}", $b))
        };
    }

    use super::*;
    use crate::state::tests::{hello, msg};
    use std::assert_matches;
    use vesper_protocol::MessagePage;

    fn signed_in() -> Model {
        let mut m = Model::default();
        let ServerMsg::Hello { me, .. } = hello() else {
            unreachable!()
        };
        m.apply(Event::SignedIn {
            me: Box::new(me),
            server: "https://v.example".into(),
        });
        m
    }

    fn page(ids: &[i64], more_before: bool) -> MessagePage {
        MessagePage {
            messages: ids.iter().map(|&i| msg(i, 1, "b", "x")).collect(),
            more_before,
            more_after: false,
        }
    }

    #[test]
    fn hello_opens_the_first_room_and_seeds_dms() {
        let mut m = signed_in();
        let cmds = m.apply(Event::Server(Box::new(hello())));
        assert!(m.online);
        assert_eq!(m.active, Some(1));
        assert_matches!(
            cmds.as_slice(), [Cmd::LoadLatest(1, _), Cmd::SeedActivity(d)] if d == &[3, 4]
        );
    }

    /// `hello()` with an entry for each DM (3 with Bob, 4 with Cy) and its newest id: none from an older server.
    fn hello_with_newest(bob: Option<i64>, cy: Option<i64>) -> ServerMsg {
        let mut h = hello();
        if let ServerMsg::Hello { unread, .. } = &mut h {
            unread.extend([(3, bob), (4, cy)].map(|(room_id, newest_id)| {
                vesper_protocol::Unread {
                    room_id,
                    last_read_id: 0,
                    unread: 0,
                    mentions: 0,
                    newest_id,
                }
            }));
        }
        h
    }

    fn dm_names(m: &Model) -> Vec<&str> {
        let dms = m.state.sorted_dms();
        dms.iter().map(|r| r.name.as_str()).collect()
    }

    #[test]
    fn dms_order_from_hello_without_asking_and_as_an_older_server_gets_it() {
        let mut new = signed_in();
        let cmds = new.apply(Event::Server(Box::new(hello_with_newest(Some(0), Some(9)))));
        assert_matches!(cmds.as_slice(), [Cmd::LoadLatest(1, ..)]);
        assert_eq!(dm_names(&new), ["Cy", "Bob"]);
        let mut old = signed_in();
        let cmds = old.apply(Event::Server(Box::new(hello_with_newest(None, None))));
        assert_matches!(cmds.as_slice(), [Cmd::LoadLatest(1, ..), Cmd::SeedActivity(d)] if d == &[3, 4]);
        old.apply(Event::Activity(vec![(3, 0), (4, 9)]));
        assert_eq!(dm_names(&old), dm_names(&new));
    }

    #[test]
    fn a_message_that_arrives_meanwhile_beats_the_dms_newest_id() {
        let new_message = ServerMsg::MessageNew {
            message: msg(12, 3, "a", "mine"),
        };
        let mut new = signed_in();
        new.apply(Event::Server(Box::new(hello_with_newest(Some(5), Some(9)))));
        new.apply(Event::Server(Box::new(new_message.clone())));
        assert_eq!(dm_names(&new), ["Bob", "Cy"]);
        // An older server: the answers may come after the message.
        let mut old = signed_in();
        old.apply(Event::Server(Box::new(hello_with_newest(None, None))));
        old.apply(Event::Server(Box::new(new_message)));
        old.apply(Event::Activity(vec![(3, 5), (4, 9)]));
        assert_eq!(dm_names(&old), ["Bob", "Cy"]);
    }

    #[test]
    fn newest_page_marks_read_once_when_at_bottom_and_focused() {
        let mut m = signed_in();
        m.apply(Event::Server(Box::new(hello())));
        let cmds = m.apply(Event::Latest {
            room: 1,
            page: page(&[10, 11, 12], true),
            socket: 1,
        });
        assert_matches!(cmds.as_slice(), [Cmd::MarkRead { room: 1, id: 12 }]);
        assert!(m.apply(Event::Activity(vec![])).is_empty(), "sent once");
        m.set_focused(false);
        m.apply(Event::Server(Box::new(ServerMsg::MessageNew {
            message: msg(13, 1, "b", "x"),
        })));
        assert_matches!(
            m.set_focused(true).as_slice(),
            [Cmd::MarkRead { room: 1, id: 13 }]
        );
    }

    #[test]
    fn scrolling_up_loads_older_once() {
        let mut m = signed_in();
        m.apply(Event::Server(Box::new(hello())));
        m.apply(Event::Latest {
            room: 1,
            page: page(&[10, 11], true),
            socket: 1,
        });
        let cmds = m.scrolled(true, false);
        assert_matches!(
            cmds.as_slice(),
            [Cmd::LoadOlder {
                room: 1,
                before: 10,
                ..
            }]
        );
        assert!(m.scrolled(true, false).is_empty(), "one at a time");
        m.apply(Event::Older {
            room: 1,
            page: page(&[8, 9], false),
            before: 10,
            socket: 1,
        });
        assert_eq!(m.log().unwrap().messages.len(), 4);
        assert!(m.scrolled(true, false).is_empty(), "nothing more before");
    }

    #[test]
    fn reconnect_resyncs_the_shown_room_and_drops_the_others() {
        let mut m = signed_in();
        m.apply(Event::Server(Box::new(hello())));
        m.apply(Event::Latest {
            room: 1,
            page: page(&[10], false),
            socket: 1,
        });
        assert_matches!(m.open_room(3).as_slice(), [Cmd::LoadLatest(3, _)]);
        m.apply(Event::Offline {
            retry_in: std::time::Duration::from_secs(1),
        });
        assert!(!m.online);
        let cmds = m.apply(Event::Server(Box::new(hello())));
        assert_eq!(m.active, Some(3));
        assert_matches!(cmds.first(), Some(Cmd::LoadLatest(3, _)));
        assert_eq!(m.chat.rooms.keys().collect::<Vec<_>>(), [&3]);
    }

    fn reconnect(m: &mut Model) -> Vec<Cmd> {
        m.apply(Event::Offline {
            retry_in: std::time::Duration::from_secs(1),
        });
        m.apply(Event::Server(Box::new(hello())))
    }

    fn shown_ids(m: &Model) -> Vec<i64> {
        m.log()
            .map_or(vec![], |l| l.messages.iter().map(|x| x.id).collect())
    }

    #[test]
    fn a_late_page_of_a_room_dropped_by_a_reconnect_is_not_kept() {
        let mut m = signed_in();
        m.apply(Event::Server(Box::new(hello())));
        m.open_room(3);
        m.open_room(1);
        reconnect(&mut m);
        m.apply(Event::Latest {
            room: 3,
            page: page(&[10], false),
            socket: 1,
        });
        assert!(!m.chat.rooms.contains_key(&3));
        assert_matches!(m.open_room(3).as_slice(), [Cmd::LoadLatest(3, _)]);
    }

    #[test]
    fn an_older_page_from_before_a_reconnect_is_not_put_in_front_of_a_newer_slice() {
        let mut m = signed_in();
        m.apply(Event::Server(Box::new(hello())));
        m.apply(Event::Latest {
            room: 1,
            page: page(&[10, 11], true),
            socket: 1,
        });
        m.scrolled(true, false);
        reconnect(&mut m);
        m.apply(Event::Latest {
            room: 1,
            page: page(&[100, 101], true),
            socket: 2,
        });
        m.apply(Event::Older {
            room: 1,
            page: page(&[8, 9], true),
            before: 10,
            socket: 1,
        });
        assert_eq!(shown_ids(&m), [100, 101]);
    }

    #[test]
    fn a_load_that_failed_before_a_reconnect_leaves_the_reload_alone() {
        let mut m = signed_in();
        m.apply(Event::Server(Box::new(hello())));
        m.open_room(3);
        reconnect(&mut m);
        m.apply(Event::LoadFailed {
            room: 3,
            error: "Could not reach the server.".into(),
            socket: 1,
        });
        assert!(m.chat.rooms.contains_key(&3), "the reload's placeholder");
        assert_eq!(m.error, "");
    }

    #[test]
    fn a_search_hit_being_looked_for_goes_on_after_a_reconnect() {
        let mut m = signed_in();
        m.apply(Event::Server(Box::new(hello())));
        m.apply(Event::Latest {
            room: 1,
            page: page(&[10], true),
            socket: 1,
        });
        assert_matches!(
            m.seek(1, 5).as_slice(),
            [.., Cmd::LoadOlder { socket: 1, .. }]
        );
        reconnect(&mut m);
        assert!(!m.loading_older, "the page asked for will not count");
        let cmds = m.apply(Event::Latest {
            room: 1,
            page: page(&[10], true),
            socket: 2,
        });
        assert_matches!(
            cmds.as_slice(),
            [
                Cmd::LoadOlder {
                    before: 10,
                    socket: 2,
                    ..
                },
                ..
            ]
        );
    }

    #[test]
    fn an_older_page_asked_after_the_hello_is_dropped_when_the_reload_replaces_the_slice() {
        let mut m = signed_in();
        m.apply(Event::Server(Box::new(hello())));
        m.apply(Event::Latest {
            room: 1,
            page: page(&[10, 11], true),
            socket: 1,
        });
        reconnect(&mut m);
        // Scrolled to the top (or "Load older") before the reload answers.
        assert_matches!(
            m.scrolled(true, false).as_slice(),
            [.., Cmd::LoadOlder { before: 10, .. }]
        );
        m.apply(Event::Latest {
            room: 1,
            page: page(&[100, 101], true),
            socket: 2,
        });
        m.apply(Event::Older {
            room: 1,
            page: page(&[8, 9], true),
            before: 10,
            socket: 2,
        });
        assert_eq!(shown_ids(&m), [100, 101]);
        assert_matches!(
            m.scrolled(true, false).as_slice(),
            [.., Cmd::LoadOlder { before: 100, .. }],
            "the dropped page does not stay in flight"
        );
    }

    #[test]
    fn a_search_hit_asked_for_before_the_reload_is_looked_for_in_the_new_slice() {
        let mut m = signed_in();
        m.apply(Event::Server(Box::new(hello())));
        m.apply(Event::Latest {
            room: 1,
            page: page(&[10], true),
            socket: 1,
        });
        m.seek(1, 5);
        reconnect(&mut m);
        // Any event before the reload looks again, from the old slice.
        assert_matches!(
            m.apply(Event::Activity(vec![])).as_slice(),
            [Cmd::LoadOlder { before: 10, .. }, ..]
        );
        m.apply(Event::Latest {
            room: 1,
            page: page(&[100, 101], true),
            socket: 2,
        });
        let cmds = m.apply(Event::Older {
            room: 1,
            page: page(&[8, 9], true),
            before: 10,
            socket: 2,
        });
        assert_eq!(shown_ids(&m), [100, 101]);
        assert_matches!(cmds.as_slice(), [Cmd::LoadOlder { before: 100, .. }, ..]);
    }

    #[test]
    fn session_end_and_sign_out_go_back_to_sign_in() {
        let mut m = signed_in();
        m.apply(Event::Server(Box::new(hello())));
        let cmds = m.apply(Event::SessionEnded);
        assert_matches!(cmds.as_slice(), [Cmd::Forget]);
        assert_eq!(
            (m.screen, m.notice.as_str()),
            (Screen::SignIn, SESSION_ENDED)
        );
        assert!(m.state.me.is_none() && m.chat.rooms.is_empty());
        assert_eq!(
            m.server, "https://v.example",
            "the address stays for the next sign in"
        );
        assert!(
            m.apply(Event::Server(Box::new(hello()))).is_empty(),
            "late events are dropped"
        );
        let mut m = signed_in();
        assert_matches!(m.sign_out().as_slice(), [Cmd::Logout]);
        assert_eq!(m.screen, Screen::SignIn);
    }

    #[test]
    fn a_room_link_waits_for_the_rooms_and_an_invite_for_the_sign_in_screen() {
        use crate::single::Link;
        let mut m = Model::default();
        assert_eq!(m.open_link(Link::Room(3)), None);
        let code: vesper_protocol::Secret = "c".repeat(64).into();
        m.open_link(Link::Invite {
            code: code.clone(),
            server: Some("https://v.example".into()),
        });
        m.apply(Event::SignedOut {
            server: Some("https://old.example".into()),
            notice: String::new(),
        });
        assert_eq!(m.invite, Some(code.clone()), "kept on the sign in screen");
        assert!(m.sign_up("https://v.example", "ann", "", "pw").is_empty());
        let cmds = m.sign_up("https://v.example", "ann", "Ann", "test-password-1");
        assert_matches!(&cmds[..], [Cmd::Signup { invite, .. }] if *invite == code);
        assert!(
            m.sign_up("https://v.example", "ann", "Ann", "test-password-1")
                .is_empty(),
            "busy"
        );
        assert!(
            !format!("{cmds:?}").contains(&*code),
            "the code is never printed"
        );
        m.apply(Event::SignedIn {
            me: Box::new(match crate::state::tests::hello() {
                ServerMsg::Hello { me, .. } => me,
                _ => unreachable!(),
            }),
            server: "https://v.example".into(),
        });
        assert_eq!(m.invite, None, "gone once signed in");
        m.apply(Event::Server(Box::new(crate::state::tests::hello())));
        assert_eq!(m.active, Some(3), "the link's room, not the first");
        // Signed in: a room link opens at once, an invite does nothing.
        assert_eq!(m.open_link(Link::Room(1)), Some(1));
        m.open_link(Link::Invite { code, server: None });
        assert_eq!(m.invite, None);
    }

    fn an_offer(v: &str, build: bool) -> crate::update::Offer {
        crate::update::Offer {
            version: v.into(),
            notes: String::new(),
            build: build.then(|| crate::update::Build {
                platform: "linux-x64".into(),
                name: "vesper-desktop-linux-x64.tar.gz".into(),
                url: "https://x/v".into(),
                size: 1,
                sha256: "a".repeat(64),
                signature: String::new(),
            }),
        }
    }

    #[test]
    fn an_update_downloads_quietly_and_installs_only_on_the_click() {
        let now = Instant::now();
        let mut m = signed_in();
        assert_matches!(m.tick_update(now).as_slice(), [Cmd::CheckUpdate]);
        assert!(m.tick_update(now).is_empty(), "one at a time");
        let o = an_offer("99.0.0", true);
        assert_matches!(
            m.apply(Event::UpdateChecked(Ok(Some(o.clone()))))
                .as_slice(),
            [Cmd::DownloadUpdate(_)]
        );
        assert_eq!(m.update, Update::Downloading(o.clone()));
        assert!(m.install_update().is_empty(), "nothing to install yet");
        let s = crate::update::Staged {
            offer: o.clone(),
            file: "/tmp/x".into(),
        };
        m.apply(Event::UpdateDownloaded(Ok(s.clone())));
        assert_eq!(m.update, Update::Ready(s.clone()));
        m.sign_out();
        assert_eq!(m.update, Update::Ready(s.clone()), "kept over a sign out");
        // The same version again: nothing new.
        assert!(m.apply(Event::UpdateChecked(Ok(Some(o)))).is_empty());
        assert_matches!(m.install_update().as_slice(), [Cmd::InstallUpdate(_)]);
        assert!(m.install_update().is_empty(), "once");
        assert!(
            m.apply(Event::UpdateChecked(Ok(Some(an_offer("100.0.0", true)))))
                .is_empty(),
            "a check does not stop it"
        );
        assert_eq!(m.update, Update::Installing(s.clone()));
        m.apply(Event::UpdateFailed("The download is gone.".into()));
        assert_eq!(m.update, Update::Failed(s, "The download is gone.".into()));
        assert_matches!(m.install_update().as_slice(), [Cmd::InstallUpdate(_)]);
    }

    #[test]
    fn a_failed_check_or_download_retries_sooner_and_shows_nothing() {
        let now = Instant::now();
        let mut m = signed_in();
        m.tick_update(now);
        m.apply(Event::UpdateChecked(Err("the download failed".into())));
        assert_eq!((m.update_checks.fails, &m.update), (1, &Update::None));
        assert!(m.tick_update(now + Duration::from_secs(60)).is_empty());
        assert!(!m.tick_update(now + Duration::from_secs(16 * 60)).is_empty());
        m.apply(Event::UpdateChecked(Ok(Some(an_offer("99.0.0", true)))));
        m.apply(Event::UpdateDownloaded(Err(
            "the signature does not match the release key".into(),
        )));
        assert_eq!((m.update_checks.fails, &m.update), (2, &Update::None));
        // Off in Settings: never asks.
        m.settings.check_updates = false;
        assert!(m.tick_update(now + crate::update::EVERY * 2).is_empty());
    }

    #[test]
    fn a_copy_that_can_not_replace_itself_only_says_the_version_is_out() {
        let mut m = signed_in();
        m.tick_update(Instant::now());
        let o = an_offer("99.0.0", false);
        assert!(
            m.apply(Event::UpdateChecked(Ok(Some(o.clone()))))
                .is_empty()
        );
        assert_eq!(m.update, Update::Out(o));
        assert!(m.install_update().is_empty());
        assert!(!m.update_checks.busy);
    }

    #[test]
    fn sign_in_checks_the_fields_and_sends_once() {
        let mut m = Model::default();
        assert!(m.sign_in("", "ann", "pw").is_empty());
        assert!(!m.error.is_empty());
        assert_matches!(
            m.sign_in(" v.example ", "ann", "pw").as_slice(),
            [Cmd::Login { .. }]
        );
        assert!(m.sign_in("v.example", "ann", "pw").is_empty(), "busy");
        m.apply(Event::SignInFailed("Wrong username or password.".into()));
        assert!(!m.busy);
        assert_eq!(m.error, "Wrong username or password.");
    }

    fn voice(m: &mut Model, ev: VoiceEvent) -> Vec<Cmd> {
        let call = m.call.id;
        m.apply(Event::Voice { call, ev })
    }

    fn server(m: &mut Model, msg: ServerMsg) -> Vec<Cmd> {
        m.apply(Event::Server(Box::new(msg)))
    }

    /// The mic test runs on its own outside a call and on the call's capture in one; the meter follows Settings >
    /// Voice; a call ends the test that was its own.
    #[test]
    fn the_mic_test_and_meter() {
        let mut m = signed_in();
        server(&mut m, hello());
        assert!(m.set_mic_open(true).is_empty(), "no call: nothing to meter");
        let cmds = m.mic_test();
        assert_matches!(
            cmds.as_slice(), [Cmd::MicTest(Some(Setup { gate_db: Some(g), .. }))] if *g == -50.0,
            "{cmds:?}"
        );
        for _ in 0..30 {
            m.apply(Event::MicTest(VoiceEvent::Level(-60.0)));
        }
        assert_eq!((m.mic.db, m.mic.hint), (-60.0, Hint::TooQuiet));
        m.apply(Event::MicTest(VoiceEvent::Level(-0.5)));
        assert_eq!(m.mic.hint, Hint::Clipping);
        m.apply(Event::MicTest(VoiceEvent::Failed(
            "No microphone was found.".into(),
        )));
        assert!(!m.mic.testing);
        assert_eq!(
            (m.mic.db, m.mic.error.as_str()),
            (-100.0, "No microphone was found.")
        );

        assert_matches!(m.mic_test().as_slice(), [Cmd::MicTest(Some(_))]);
        let cmds = m.join_voice(1);
        assert!(!m.mic.testing, "the call takes the mic");
        assert_matches!(
            cmds.last(),
            Some(Cmd::Voice(VoiceCmd::Meter(true))),
            "{cmds:?}"
        );
        assert_matches!(m.mic_test().as_slice(), [Cmd::Voice(VoiceCmd::Hear(true))]);
        voice(&mut m, VoiceEvent::Level(-20.0));
        assert_eq!(m.mic.db, -20.0);
        let cmds = m.set_mic_open(false);
        assert_matches!(
            cmds.as_slice(),
            [
                Cmd::Voice(VoiceCmd::Hear(false)),
                Cmd::Voice(VoiceCmd::Meter(false))
            ],
            "leaving Settings > Voice stops the test: {cmds:?}"
        );
        m.set_mic_open(true);
        m.mic_test();
        m.leave_voice();
        assert!(!m.mic.testing, "the call's test ends with it");
    }

    /// Signed in, online, and in the call in room 1.
    fn in_call() -> Model {
        let mut m = signed_in();
        server(&mut m, hello());
        assert_matches!(
            m.join_voice(1).as_slice(),
            [Cmd::Voice(VoiceCmd::Start {
                setup: Setup {
                    bitrate_kbps: 64,
                    ..
                },
                ..
            })]
        );
        let cmds = voice(&mut m, VoiceEvent::Offer("o".into()));
        assert_matches!(
            cmds.as_slice(), [Cmd::Signal(ClientMsg::Join { room_id: 1, offer })] if offer == "o"
        );
        let joined = ServerMsg::Joined {
            user_id: "a".into(),
            answer: "ans".into(),
            peers: vec![],
            session: 0,
            ice_restart: false,
        };
        assert_matches!(
            server(&mut m, joined).as_slice(), [Cmd::Voice(VoiceCmd::Answer(a))] if a == "ans"
        );
        assert_eq!(m.call.phase, Phase::Joined);
        m
    }

    #[test]
    fn other_apps_lower_while_someone_i_hear_speaks() {
        use crate::settings::DuckWhen;
        let mut m = in_call();
        let speak = |m: &mut Model, me: bool, peers: &[&str]| {
            let peers = peers.iter().map(|p| p.to_string()).collect();
            voice(m, VoiceEvent::Speaking { me, peers });
            m.duck().active
        };
        voice(&mut m, VoiceEvent::Connected);
        assert!(!speak(&mut m, false, &["b"]), "off by default");
        let on = Settings {
            duck: true,
            duck_amount: 60,
            duck_down_ms: 100,
            duck_up_ms: 900,
            ..m.settings.clone()
        };
        m.set_settings(on);
        let w = m.duck();
        assert!(w.active, "b speaks");
        assert_eq!(
            (w.amount, w.down.as_millis(), w.up.as_millis()),
            (0.6, 100, 900)
        );
        assert!(!speak(&mut m, true, &[]), "only others by default");
        assert!(speak(&mut m, false, &["b"]));
        m.set_volume("b", 0.0);
        assert!(
            !m.duck().active,
            "someone I turned all the way down does not count"
        );
        m.set_volume("b", 100.0);
        m.toggle_deafen();
        assert!(!m.duck().active, "deafened: back up");
        m.toggle_deafen();
        assert!(m.duck().active);

        let mut s = m.settings.clone();
        s.duck_when = DuckWhen::Me;
        m.set_settings(s.clone());
        assert!(!speak(&mut m, false, &["b"]));
        assert!(speak(&mut m, true, &[]), "I speak");
        m.toggle_mute();
        assert!(!m.duck().active, "muted: I send nothing");
        m.toggle_mute();
        s.duck_when = DuckWhen::Both;
        m.set_settings(s.clone());
        assert!(speak(&mut m, false, &["b"]) && speak(&mut m, true, &[]));
        s.duck = false;
        m.set_settings(s.clone());
        assert!(!m.duck().active, "turned off: back up");
        s.duck = true;
        m.set_settings(s);
        assert!(m.duck().active);
        m.leave_voice();
        assert!(!m.duck().active, "left: back up");
    }

    #[test]
    fn stats_grade_the_call_and_each_person_and_end_with_it() {
        use crate::link::{Grade, Sample};
        let mut m = in_call();
        let own = Sample {
            rtt_ms: Some(420.),
            ..Sample::default()
        };
        let bob = Sample {
            loss_pct: Some(0.),
            jitter_ms: Some(4.),
            rtt_ms: None,
            packets: Some(50),
        };
        for _ in 0..2 {
            let links = vec![("b".to_string(), bob)];
            voice(&mut m, VoiceEvent::Stats { own, links });
        }
        assert_eq!(
            crate::link::quality(m.call.quality.as_ref()),
            Some(Grade::Poor)
        );
        assert_eq!(m.call.links["b"].grade, Some(Grade::Good));
        assert_eq!(m.call.own_link.grade, Some(Grade::Poor));
        m.leave_voice();
        assert!(
            m.call.quality.is_none() && m.call.links.is_empty(),
            "a new call measures again"
        );
    }

    #[test]
    fn rings_come_and_go_and_moderation_waits_for_its_answer() {
        let mut m = signed_in();
        server(&mut m, hello());
        let ring = |room| ServerMsg::RingStart {
            room_id: room,
            user_id: "b".into(),
        };
        server(&mut m, ring(3));
        server(&mut m, ring(3));
        assert_eq!(m.rings, [(3, "b".to_string())], "one per room");
        server(&mut m, ServerMsg::RingStop { room_id: 3 });
        assert!(m.rings.is_empty());

        assert_eq!(m.person_act("b", "kick", None).len(), 1);
        assert!(m.person_act("b", "kick", None).is_empty(), "one at a time");
        m.apply(Event::Moderated(Err("Not allowed.".into())));
        assert_eq!(
            (m.person_busy, m.person_error.as_str()),
            ("", "Not allowed.")
        );
    }

    #[test]
    fn join_offer_answer_and_renegotiation() {
        let mut m = signed_in();
        assert!(m.join_voice(1).is_empty(), "not before hello");
        assert_eq!(m.call.error, NOT_ONLINE);
        let mut m = in_call();
        assert!(!m.call.headphones, "echo cancellation is on");
        assert!(m.join_voice(1).is_empty(), "already in it");
        let cmds = server(&mut m, ServerMsg::Offer { sdp: "re".into() });
        assert_matches!(cmds.as_slice(), [Cmd::Voice(VoiceCmd::Offer(s))] if s == "re");
        let cmds = voice(&mut m, VoiceEvent::Answer("ra".into()));
        assert_matches!(cmds.as_slice(), [Cmd::Signal(ClientMsg::Answer { sdp })] if sdp == "ra");
        voice(&mut m, VoiceEvent::Connected);
        voice(
            &mut m,
            VoiceEvent::Speaking {
                me: true,
                peers: vec!["b".into()],
            },
        );
        assert!(m.call.connected && m.call.me_speaking && m.call.speaking == ["b"]);
        // An event of an older call is dropped.
        assert!(
            m.apply(Event::Voice {
                call: 0,
                ev: VoiceEvent::Failed("old".into())
            })
            .is_empty()
        );
        assert_eq!(m.call.phase, Phase::Joined);
        // Another room: leave this call, start the next.
        let cmds = m.join_voice(3);
        assert_matches!(
            cmds.as_slice(),
            [
                Cmd::Signal(ClientMsg::Leave),
                Cmd::Voice(VoiceCmd::Stop),
                Cmd::Voice(VoiceCmd::Start { .. })
            ]
        );
        assert_eq!((m.call.room, m.call.phase), (Some(3), Phase::Starting));
    }

    #[test]
    fn deafen_mutes_the_mic_and_peers_see_muted_undeafen_gives_back_the_mute() {
        let mut m = in_call();
        let cmds = m.toggle_deafen();
        assert_matches!(
            cmds.as_slice(),
            [
                Cmd::Voice(VoiceCmd::Deafened(true)),
                Cmd::Voice(VoiceCmd::Muted(true)),
                Cmd::Signal(ClientMsg::SetVoiceState {
                    muted: true,
                    deafened: true
                })
            ]
        );
        assert!(!m.call.muted && m.call.shown_muted() && !m.live());
        let cmds = m.toggle_deafen();
        assert_matches!(
            cmds.as_slice(),
            [
                Cmd::Voice(VoiceCmd::Deafened(false)),
                Cmd::Voice(VoiceCmd::Muted(false)),
                Cmd::Signal(ClientMsg::SetVoiceState {
                    muted: false,
                    deafened: false
                })
            ]
        );
        assert!(m.live(), "not muted before: the mic is back");
        m.toggle_mute();
        m.toggle_deafen();
        let cmds = m.toggle_deafen();
        assert!(
            m.call.muted && !m.live(),
            "muted by hand before: still muted"
        );
        assert_matches!(
            cmds.last(),
            Some(Cmd::Signal(ClientMsg::SetVoiceState {
                muted: true,
                deafened: false
            }))
        );
    }

    #[test]
    fn unmuting_while_deafened_undeafens_too() {
        let mut m = in_call();
        m.toggle_mute();
        m.toggle_deafen();
        let cmds = m.toggle_mute();
        assert!(!m.call.muted && !m.call.deafened && m.live());
        assert_matches!(
            cmds.as_slice(),
            [
                Cmd::Voice(VoiceCmd::Deafened(false)),
                Cmd::Voice(VoiceCmd::Muted(false)),
                ..,
                Cmd::Signal(ClientMsg::SetVoiceState {
                    muted: false,
                    deafened: false
                })
            ]
        );
    }

    #[test]
    fn undeafen_does_not_lift_a_force_mute() {
        let mut m = in_call();
        m.toggle_deafen();
        server(
            &mut m,
            ServerMsg::ForceMuted {
                muted: true,
                until_ms: None,
            },
        );
        assert!(
            m.toggle_mute().is_empty(),
            "mute cannot undeafen while forced"
        );
        assert!(m.call.deafened);
        m.toggle_deafen();
        assert!(m.call.force_muted && m.call.muted && !m.live());
        assert!(m.call.shown_muted());
    }

    #[test]
    fn mute_deafen_volume_and_leave() {
        let mut m = in_call();
        let cmds = m.toggle_mute();
        assert_matches!(
            cmds.as_slice(),
            [
                Cmd::Voice(VoiceCmd::Muted(true)),
                Cmd::Voice(VoiceCmd::Listen(true)),
                Cmd::Signal(ClientMsg::SetVoiceState {
                    muted: true,
                    deafened: false
                })
            ]
        );
        let cmds = m.toggle_deafen();
        assert_matches!(
            cmds.as_slice(),
            [
                Cmd::Voice(VoiceCmd::Deafened(true)),
                Cmd::Voice(VoiceCmd::Muted(true)),
                Cmd::Voice(VoiceCmd::Listen(false)),
                Cmd::Signal(ClientMsg::SetVoiceState {
                    muted: true,
                    deafened: true
                })
            ]
        );
        let cmds = m.set_volume("b", 900.0);
        assert_matches!(
            cmds.as_slice(), [Cmd::Voice(VoiceCmd::Volume { percent, .. })] if *percent == 400.0
        );
        let cmds = m.leave_voice();
        assert_matches!(
            cmds.as_slice(),
            [Cmd::Signal(ClientMsg::Leave), Cmd::Voice(VoiceCmd::Stop)]
        );
        assert_eq!(m.call.phase, Phase::Idle);
        assert_eq!(m.volume("b"), 400.0, "volumes outlive the call");
        assert_eq!(
            m.settings.volumes["b"], 400.0,
            "in the settings, which the view saves"
        );
        assert!(m.toggle_mute().is_empty());
        let cmds = m.join_voice(1);
        assert_matches!(
            &cmds[..], [Cmd::Voice(VoiceCmd::Start { setup, .. })] if setup.volumes["b"] == 400.0
        );
        assert!(
            !m.call.muted && !m.call.deafened,
            "a new call starts unmuted"
        );
    }

    #[test]
    fn push_to_talk_opens_the_mic_only_while_held_and_never_when_muted() {
        let muted = |cmds: &[Cmd]| match cmds {
            [Cmd::Voice(VoiceCmd::Muted(m))] => Some(*m),
            [] => None,
            other => panic!("{other:?}"),
        };
        let mut m = in_call();
        assert!(m.live(), "voice activity: open while not muted");
        let ptt = Settings {
            push_to_talk: true,
            ..Settings::default()
        };
        assert_eq!(
            muted(&m.set_settings(ptt.clone())),
            Some(true),
            "push to talk on closes it"
        );
        assert_eq!(muted(&m.set_ptt(true)), Some(false), "press");
        assert_eq!(muted(&m.set_ptt(true)), None);
        assert_eq!(muted(&m.set_ptt(false)), Some(true), "release");

        // Mute wins over the key, and the key does not unmute.
        m.set_ptt(true);
        assert_matches!(
            m.toggle_mute().as_slice(),
            [Cmd::Voice(VoiceCmd::Muted(true)), ..]
        );
        assert_eq!(muted(&m.set_ptt(false)), None);
        assert_eq!(muted(&m.set_ptt(true)), None);
        assert!(!m.live());
        assert_matches!(
            m.toggle_mute().as_slice(),
            [Cmd::Voice(VoiceCmd::Muted(false)), ..]
        );
        // A force mute closes it while the key is held.
        assert_eq!(
            muted(&server(
                &mut m,
                ServerMsg::ForceMuted {
                    muted: true,
                    until_ms: None
                }
            )),
            Some(true)
        );
        server(
            &mut m,
            ServerMsg::ForceMuted {
                muted: false,
                until_ms: None,
            },
        );
        m.toggle_mute();
        assert!(m.live());

        // Turning push to talk off opens the mic again; a new call with it on starts closed.
        let off = Settings::default();
        m.set_ptt(false);
        assert_eq!(muted(&m.set_settings(off)), Some(false));
        m.set_settings(ptt);
        m.leave_voice();
        let cmds = m.join_voice(1);
        assert_matches!(
            cmds.as_slice(),
            [
                Cmd::Voice(VoiceCmd::Start { .. }),
                Cmd::Voice(VoiceCmd::Muted(true))
            ]
        );
        assert!(m.set_ptt(true).len() == 1 && m.live());
    }

    #[test]
    fn the_call_starts_with_the_settings_and_shows_the_filter() {
        let mut m = in_call();
        voice(&mut m, VoiceEvent::Filter("Noise filter: off.".into()));
        assert_eq!(m.call.filter, "Noise filter: off.");
        m.set_settings(Settings {
            denoise: crate::settings::Denoise::Gate,
            bitrate_kbps: 1000,
            input_device: Some("USB".into()),
            ..Settings::default()
        });
        m.leave_voice();
        assert!(m.call.filter.is_empty(), "cleared with the call");
        let cmds = m.join_voice(1);
        let [Cmd::Voice(VoiceCmd::Start { setup, .. })] = cmds.as_slice() else {
            panic!("{cmds:?}")
        };
        assert_eq!(
            (setup.bitrate_kbps, setup.denoise, setup.input.as_deref()),
            (510, crate::settings::Denoise::Gate, Some("USB"))
        );
        assert!(setup.echo && !m.call.headphones);
    }

    #[test]
    fn echo_off_shows_the_headphones_note_once_and_notices_clear_with_the_call() {
        let mut m = in_call();
        voice(
            &mut m,
            VoiceEvent::Devices("Your speakers were disconnected.".into()),
        );
        voice(&mut m, VoiceEvent::EchoOff("slow".into()));
        assert_eq!(
            (m.call.devices.as_str(), m.call.echo_off.as_str()),
            ("Your speakers were disconnected.", "slow")
        );
        m.set_settings(Settings {
            echo_cancel: false,
            ..Settings::default()
        });
        m.leave_voice();
        assert!(m.call.devices.is_empty() && m.call.echo_off.is_empty());
        let cmds = m.join_voice(1);
        assert_matches!(&cmds[..], [Cmd::Voice(VoiceCmd::Start { setup, .. })] if !setup.echo);
        assert!(m.call.headphones);
        m.call.headphones = false;
        m.leave_voice();
        m.join_voice(1);
        assert!(!m.call.headphones, "once");
    }

    #[test]
    fn the_engine_listens_for_speech_only_while_muted_by_hand() {
        let listen = |cmds: &[Cmd]| {
            cmds.iter().find_map(|c| match c {
                Cmd::Voice(VoiceCmd::Listen(on)) => Some(*on),
                _ => None,
            })
        };
        let mut m = in_call();
        assert_eq!(listen(&m.toggle_mute()), Some(true));
        voice(&mut m, VoiceEvent::MutedSpeech(true));
        assert!(m.call.muted_speech);
        assert_eq!(listen(&m.toggle_mute()), Some(false), "unmuted");
        assert!(!m.call.muted_speech, "hidden at once");
        voice(&mut m, VoiceEvent::MutedSpeech(true));
        assert!(!m.call.muted_speech, "a late event while not listening");

        // Deafened is away; a moderator's mute has its own notice.
        m.toggle_mute();
        assert_eq!(listen(&m.toggle_deafen()), Some(false));
        assert_eq!(listen(&m.toggle_deafen()), Some(true));
        let forced = ServerMsg::ForceMuted {
            muted: true,
            until_ms: None,
        };
        assert_eq!(listen(&server(&mut m, forced)), Some(false));
        let lifted = ServerMsg::ForceMuted {
            muted: false,
            until_ms: None,
        };
        assert_eq!(
            listen(&server(&mut m, lifted)),
            Some(true),
            "still muted, now by hand"
        );

        // The setting off stops it at once, and on starts it again.
        let off = Settings {
            muted_notice: false,
            ..m.settings.clone()
        };
        voice(&mut m, VoiceEvent::MutedSpeech(true));
        assert_eq!(listen(&m.set_settings(off)), Some(false));
        assert!(!m.call.muted_speech);
        assert_eq!(listen(&m.toggle_mute()), None, "off: never told");
        assert_eq!(listen(&m.toggle_mute()), None);
        let on = Settings::default();
        assert_eq!(listen(&m.set_settings(on)), Some(true));
        m.leave_voice();
        assert!(!m.call.listening, "a new call starts afresh");
    }

    #[test]
    fn force_mute_holds_and_lifting_does_not_unmute() {
        let mut m = in_call();
        let cmds = server(
            &mut m,
            ServerMsg::ForceMuted {
                muted: true,
                until_ms: None,
            },
        );
        assert_matches!(cmds.as_slice(), [Cmd::Voice(VoiceCmd::Muted(true))]);
        assert!(m.toggle_mute().is_empty());
        server(
            &mut m,
            ServerMsg::ForceMuted {
                muted: false,
                until_ms: None,
            },
        );
        assert!(m.call.muted && !m.call.force_muted);
        assert_eq!(
            m.toggle_mute().len(),
            3,
            "muted, listen and the voice state"
        );
    }

    #[test]
    fn a_timed_force_mute_keeps_its_end_until_it_lifts() {
        let mut m = in_call();
        let timed = ServerMsg::ForceMuted {
            muted: true,
            until_ms: Some(1_000_000),
        };
        server(&mut m, timed);
        assert_eq!(m.call.force_muted_until, Some(1_000_000));
        assert!(m.toggle_mute().is_empty(), "held");
        let lifted = ServerMsg::ForceMuted {
            muted: false,
            until_ms: None,
        };
        server(&mut m, lifted);
        assert!(m.call.muted && !m.call.force_muted);
        assert_eq!(m.call.force_muted_until, None);
    }

    #[test]
    fn the_call_ends_on_my_peer_left_a_lost_room_or_an_engine_failure() {
        let mut m = in_call();
        assert!(
            server(
                &mut m,
                ServerMsg::PeerLeft {
                    user_id: "b".into()
                }
            )
            .is_empty()
        );
        let cmds = server(
            &mut m,
            ServerMsg::PeerLeft {
                user_id: "a".into(),
            },
        );
        assert_matches!(cmds.as_slice(), [Cmd::Voice(VoiceCmd::Stop)]);
        assert_eq!(m.call.error, CALL_ENDED);

        let mut m = in_call();
        let cmds = server(
            &mut m,
            ServerMsg::RoomsChanged {
                rooms: vec![crate::state::tests::room(
                    3,
                    "dm",
                    vesper_protocol::RoomKind::Dm,
                    &["a", "b"],
                )],
            },
        );
        assert_matches!(
            cmds.as_slice(),
            [Cmd::Signal(ClientMsg::Leave), Cmd::Voice(VoiceCmd::Stop)]
        );
        assert_eq!(m.call.error, ROOM_GONE);

        let mut m = in_call();
        voice(
            &mut m,
            VoiceEvent::Failed("No microphone was found.".into()),
        );
        assert_eq!(m.call.error, "No microphone was found.");
        assert_eq!(m.call.phase, Phase::Idle);

        // Refused at join: the server's reason.
        let mut m = signed_in();
        server(&mut m, hello());
        m.join_voice(1);
        voice(&mut m, VoiceEvent::Offer("o".into()));
        server(
            &mut m,
            ServerMsg::Error {
                code: ErrorCode::RoomFull,
                message: String::new(),
            },
        );
        assert_eq!(
            (m.call.phase, m.call.error.as_str()),
            (Phase::Idle, "This room is full.")
        );
    }

    /// The engine's restart asks go to the server only when `joined` said it takes them, and not while the socket is
    /// away (the engine asks again).
    #[test]
    fn restart_ice_goes_out_only_to_a_server_that_takes_it() {
        let mut m = in_call();
        assert!(
            voice(&mut m, VoiceEvent::RestartIce).is_empty(),
            "an older server"
        );
        m.call.ice_restart = true;
        let cmds = voice(&mut m, VoiceEvent::RestartIce);
        assert_matches!(cmds.as_slice(), [Cmd::Signal(ClientMsg::RestartIce)]);
        m.call.session = 5;
        m.apply(Event::Offline {
            retry_in: std::time::Duration::from_secs(1),
        });
        assert!(
            voice(&mut m, VoiceEvent::RestartIce).is_empty(),
            "socket away"
        );
    }

    /// The engine gave up on the media: the call is joined again, at once when online, else after the next hello.
    #[test]
    fn lost_media_joins_the_call_again() {
        let mut m = in_call();
        let cmds = voice(&mut m, VoiceEvent::Lost);
        assert_matches!(cmds.first(), Some(Cmd::Voice(VoiceCmd::Stop)), "{cmds:?}");
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, Cmd::Signal(ClientMsg::Leave)))
        );
        assert!(
            cmds.iter()
                .any(|c| matches!(c, Cmd::Voice(VoiceCmd::Start { .. })))
        );
        assert_eq!((m.call.phase, m.call.room), (Phase::Starting, Some(1)));
        assert!(m.call.error.is_empty());

        let mut m = in_call();
        m.online = false;
        let cmds = voice(&mut m, VoiceEvent::Lost);
        assert_matches!(cmds.as_slice(), [Cmd::Voice(VoiceCmd::Stop)]);
        assert!(m.call.rejoin.is_some_and(|(r, _)| r == 1));
    }

    #[test]
    fn a_dropped_socket_rejoins_after_the_next_hello() {
        let mut m = in_call();
        let cmds = m.apply(Event::Offline {
            retry_in: std::time::Duration::from_secs(1),
        });
        assert_matches!(cmds.as_slice(), [Cmd::Voice(VoiceCmd::Stop)]);
        assert!(m.call.rejoin.is_some_and(|(r, _)| r == 1));
        assert!(
            m.apply(Event::Offline {
                retry_in: std::time::Duration::from_secs(2)
            })
            .is_empty()
        );
        let cmds = server(&mut m, hello());
        assert!(
            cmds.iter()
                .any(|c| matches!(c, Cmd::Voice(VoiceCmd::Start { .. })))
        );
        assert_eq!((m.call.phase, m.call.room), (Phase::Starting, Some(1)));
        assert!(m.call.rejoin.is_none());

        // Too late: give up.
        let mut m = in_call();
        m.apply(Event::Offline {
            retry_in: std::time::Duration::from_secs(1),
        });
        m.call.rejoin = m.call.rejoin.map(|(r, t)| (r, t - REJOIN_FOR));
        let cmds = server(&mut m, hello());
        assert!(!cmds.iter().any(|c| matches!(c, Cmd::Voice(_))));
        assert_eq!(m.call.error, CALL_DROPPED);
    }

    /// In a call the server numbered (session 5), with the socket just dropped.
    fn resuming() -> Model {
        let mut m = in_call();
        m.call.session = 5;
        let cmds = m.apply(Event::Offline {
            retry_in: std::time::Duration::from_secs(1),
        });
        assert!(cmds.is_empty(), "the engine goes on: {cmds:?}");
        m
    }

    #[test]
    fn a_dropped_socket_resumes_the_call_quietly() {
        let mut m = resuming();
        // The call goes on as it was: no stop, no error, no rejoin, no banner, and no "Reconnecting" yet.
        assert_eq!((m.call.phase, m.call.room), (Phase::Joined, Some(1)));
        assert!(m.call.error.is_empty() && m.call.rejoin.is_none());
        let at = m.call.resuming.expect("resuming");
        assert!(!m.call.reconnecting(at + Duration::from_secs(1)));
        assert!(m.call.reconnecting(at + RECONNECTING_AFTER));
        // Further tries change nothing.
        assert!(
            m.apply(Event::Offline {
                retry_in: std::time::Duration::from_secs(2)
            })
            .is_empty()
        );
        m.toggle_mute(); // while away: the resume carries it
        let cmds = server(&mut m, hello());
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                Cmd::Signal(ClientMsg::Resume {
                    room_id: 1,
                    session: 5,
                    muted: true,
                    deafened: false
                })
            )),
            "{cmds:?}"
        );
        assert!(!cmds.iter().any(|c| matches!(c, Cmd::Voice(_))), "{cmds:?}");
        let cmds = server(&mut m, ServerMsg::Resumed { peers: vec![] });
        assert!(!cmds.iter().any(|c| matches!(c, Cmd::Voice(_))), "{cmds:?}");
        assert!(m.call.resuming.is_none());
        assert_eq!(m.call.phase, Phase::Joined);
        // Offers on the new socket reach the same engine.
        let cmds = server(&mut m, ServerMsg::Offer { sdp: "o2".into() });
        assert_matches!(cmds.as_slice(), [Cmd::Voice(VoiceCmd::Offer(s))] if s == "o2");
    }

    #[test]
    fn a_failed_resume_ends_the_call_and_joins_again() {
        let mut m = resuming();
        server(&mut m, hello());
        let cmds = server(&mut m, ServerMsg::ResumeFailed);
        assert!(
            cmds.iter().any(|c| matches!(c, Cmd::Voice(VoiceCmd::Stop))),
            "{cmds:?}"
        );
        assert!(
            cmds.iter()
                .any(|c| matches!(c, Cmd::Voice(VoiceCmd::Start { .. }))),
            "{cmds:?}"
        );
        assert_eq!((m.call.phase, m.call.room), (Phase::Starting, Some(1)));
        assert!(m.call.resuming.is_none());
    }

    #[test]
    fn a_resume_too_late_ends_the_call() {
        let mut m = resuming();
        m.call.resuming = m.call.resuming.map(|t| t - REJOIN_FOR);
        let cmds = server(&mut m, hello());
        assert!(cmds.iter().any(|c| matches!(c, Cmd::Voice(VoiceCmd::Stop))));
        assert!(!cmds.iter().any(|c| matches!(c, Cmd::Signal(_))));
        assert_eq!(m.call.error, CALL_DROPPED);
        // The same at a later try while still offline.
        let mut m = resuming();
        m.call.resuming = m.call.resuming.map(|t| t - REJOIN_FOR);
        let cmds = m.apply(Event::Offline {
            retry_in: std::time::Duration::from_secs(2),
        });
        assert!(cmds.iter().any(|c| matches!(c, Cmd::Voice(VoiceCmd::Stop))));
        assert_eq!(m.call.error, CALL_DROPPED);
    }

    #[test]
    fn send_trims_and_a_failed_send_gives_the_text_back() {
        let mut m = signed_in();
        m.apply(Event::Server(Box::new(hello())));
        assert!(m.send("  \n ").is_empty());
        assert_matches!(
            m.send(" hi\n").as_slice(), [Cmd::Send { room: 1, body, .. }] if body == "hi"
        );
        m.apply(Event::SendFailed {
            room: 1,
            body: "hi".into(),
            error: "Too many tries.".into(),
            keys: vec![],
        });
        assert_eq!(m.draft_back.as_deref(), Some("hi"));
    }

    fn share(m: &mut Model, user: &str, on: bool) -> Vec<Cmd> {
        let share = on.then_some(vesper_protocol::ShareInfo {
            sound: false,
            fps: 60,
            bitrate_kbps: 8000,
        });
        let user_id = user.into();
        server(m, ServerMsg::PeerShare { user_id, share })
    }

    /// The `watch` message and the engine's `Watch` for each turn, in order.
    fn watches(cmds: &[Cmd]) -> Vec<(String, bool)> {
        let mut out = vec![];
        for c in cmds {
            match c {
                Cmd::Signal(ClientMsg::Watch { user_id, on }) => out.push((user_id.clone(), *on)),
                Cmd::Voice(VoiceCmd::Watch { user_id, on }) => {
                    assert_eq!(
                        out.last(),
                        Some(&(user_id.clone(), *on)),
                        "the engine follows"
                    );
                }
                _ => {}
            }
        }
        out
    }

    fn picture(user: &str) -> VoiceEvent {
        VoiceEvent::Frame(Frame {
            user_id: user.into(),
            width: 2,
            height: 1,
            bgra: std::sync::Arc::new(vec![0; 8]),
        })
    }

    /// Cy joins my call (room 1).
    fn join_cy(m: &mut Model) {
        let peer = serde_json::from_value(
            serde_json::json!({ "user_id": "c", "name": "Cy", "room_id": 1,
            "muted": false, "deafened": false, "force_muted": false, "share": null }),
        )
        .unwrap();
        server(m, ServerMsg::PeerJoined { peer });
    }

    fn sorted(mut v: Vec<(String, bool)>) -> Vec<(String, bool)> {
        v.sort();
        v
    }

    /// A popped out share is watched with the panel closed and the window off screen, like the web's `wantsWatch`,
    /// keeps its pictures and figures, and goes back in when the share ends.
    #[test]
    fn a_popped_out_share_is_watched_anywhere_until_it_ends() {
        let mut m = in_call();
        let t = Instant::now();
        share(&mut m, "b", true);
        m.set_panel_open(false, t);
        assert_eq!(
            watches(&m.pop_out(Some("b".into()), t)),
            [("b".into(), true)]
        );
        voice(&mut m, picture("b"));
        assert!(m.call.frames.contains_key("b"), "its pictures come");
        let seen = VoiceEvent::ShareSeen {
            user_id: "b".into(),
            width: 1920,
            height: 1080,
            fps: 30.,
            kbps: 4000.,
        };
        voice(&mut m, seen.clone());
        assert_eq!(m.call.seen.get("b"), Some(&(1920, 1080, 30., 4000.)));

        // Back in, with the panel closed: off after the grace, and its figures go.
        assert!(m.pop_out(None, t).is_empty());
        assert_eq!(
            watches(&m.sync_watches(t + WATCH_GRACE)),
            [("b".into(), false)]
        );
        assert!(m.call.seen.is_empty());
        voice(&mut m, seen);
        assert!(m.call.seen.is_empty(), "figures of a share not watched");

        // Out again, then the share ends: it is no longer out.
        m.pop_out(Some("b".into()), t);
        share(&mut m, "b", false);
        assert_eq!(m.call.popped, None);
    }

    #[test]
    fn every_shown_share_is_watched_while_the_view_is_on_screen() {
        let mut m = in_call();
        let t = Instant::now();
        assert!(m.sharers().is_empty());
        assert!(
            watches(&share(&mut m, "b", true)).is_empty(),
            "the view is not on screen yet"
        );
        assert_eq!(m.sharers(), [("b".to_string(), "Bob".to_string())]);

        // On screen: watch on, once. A second share is watched as soon as it starts: every tile is.
        assert_eq!(watches(&m.set_share_visible(true, t)), [("b".into(), true)]);
        assert!(m.sync_watches(t).is_empty());
        join_cy(&mut m);
        assert_eq!(watches(&share(&mut m, "c", true)), [("c".into(), true)]);

        // The newest picture of each is kept for the view.
        voice(&mut m, picture("b"));
        voice(&mut m, picture("c"));
        voice(&mut m, picture("b"));
        assert_eq!(m.call.pictures, 3);
        let mut got: Vec<String> = m.call.take_frames().into_keys().collect();
        got.sort();
        assert_eq!(got, ["b", "c"]);
        assert!(m.call.take_frames().is_empty());

        // Hidden: its pictures are dropped, and its off goes after the grace. Shown again: on at once.
        assert!(m.hide_share("c", true, t).is_empty());
        voice(&mut m, picture("c"));
        assert!(m.call.frames.is_empty());
        assert_eq!(
            watches(&m.sync_watches(t + WATCH_GRACE)),
            [("c".into(), false)]
        );
        assert_eq!(watches(&m.hide_share("c", false, t)), [("c".into(), true)]);

        // Off screen: off only after the grace; back within it: nothing sent at all.
        assert!(m.set_share_visible(false, t).is_empty());
        assert_eq!(m.call.watch_deadline(), Some(t + WATCH_GRACE));
        assert!(m.set_share_visible(true, t + WATCH_GRACE / 2).is_empty());
        assert_eq!(m.call.watch_deadline(), None);

        // Hide screens: every share goes off after the grace; Show: all on again.
        assert!(m.set_panel_open(false, t).is_empty());
        assert!(m.sync_watches(t + WATCH_GRACE / 2).is_empty());
        assert_eq!(
            sorted(watches(&m.sync_watches(t + WATCH_GRACE))),
            [("b".into(), false), ("c".into(), false)]
        );
        assert!(m.sync_watches(t + WATCH_GRACE * 2).is_empty(), "sent once");
        assert_eq!(
            sorted(watches(&m.set_panel_open(true, t))),
            [("b".into(), true), ("c".into(), true)]
        );

        // Struggling, as the engine says.
        voice(
            &mut m,
            VoiceEvent::Struggling {
                user_id: "b".into(),
                on: true,
            },
        );
        assert!(m.call.struggling.contains("b"));
        voice(
            &mut m,
            VoiceEvent::Struggling {
                user_id: "b".into(),
                on: false,
            },
        );
        assert!(m.call.struggling.is_empty());
    }

    /// Someone else's share with sound: its own volume and mute, silent as soon as it is hidden, and heard on behind another
    /// room or a game until then.
    #[test]
    fn a_shares_sound_has_its_own_volume_and_keeps_the_watch() {
        let (mut m, t) = (in_call(), Instant::now());
        m.call.can_sound = true;
        let share = |m: &mut Model, sound| {
            let share = Some(vesper_protocol::ShareInfo {
                fps: 30,
                bitrate_kbps: 4000,
                sound,
            });
            let user_id = "b".into();
            server(m, ServerMsg::PeerShare { user_id, share })
        };
        let volumes = |cmds: &[Cmd]| -> Vec<f32> {
            cmds.iter()
                .filter_map(|c| match c {
                    Cmd::Voice(VoiceCmd::Volume { user_id, percent }) => {
                        assert_eq!(user_id, "share:b");
                        Some(*percent)
                    }
                    _ => None,
                })
                .collect()
        };
        assert!(volumes(&share(&mut m, false)).is_empty());
        assert!(!m.share_has_sound("b"));
        assert!(volumes(&share(&mut m, true)).is_empty(), "the engine knows");
        assert!(m.share_has_sound("b"));
        // Never on screen yet: its sound alone starts no watch.
        assert!(watches(&m.sync_watches(t)).is_empty());
        assert_eq!(watches(&m.set_share_visible(true, t)), [("b".into(), true)]);
        // Another room, or behind a game: it plays on.
        let later = t + WATCH_GRACE * 3;
        assert!(m.set_share_visible(false, t).is_empty());
        assert!(watches(&m.sync_watches(later)).is_empty());
        assert_eq!(volumes(&m.set_share_volume("b", 40., later)), [40.]);
        assert_eq!(m.volume("b"), 100., "the voice keeps its own");
        assert_eq!(volumes(&m.mute_share("b", true, later)), [0.]);
        assert_eq!(
            watches(&m.sync_watches(later + WATCH_GRACE)),
            [("b".into(), false)]
        );
        assert_eq!(volumes(&m.set_share_volume("b", 300., later)), [100.]);
        assert!(!m.call.quiet.contains("b"), "the slider unmutes");
        // Hidden: silent at once.
        assert_eq!(volumes(&m.hide_share("b", true, later)), [0.]);
        assert_eq!(volumes(&m.hide_share("b", false, later)), [100.]);
    }

    /// Share sound follows the setting, the server and the system, and a capture that stops leaves the picture shared.
    #[test]
    fn my_share_has_sound_where_it_can() {
        let start = |sound| {
            Cmd::Signal(ClientMsg::ShareStart {
                fps: 30,
                bitrate_kbps: 4000,
                sound,
            })
        };
        let share = |m: &mut Model| {
            m.share(30, 4000, (true, Size::P1440), None);
            voice(m, VoiceEvent::ShareOpen)
        };
        let mut m = in_call();
        assert_eq!(m.sound_here(), Err(NO_SHARE_SOUND), "an older server");
        same!(share(&mut m), [start(false)]);
        let mut m = in_call();
        m.call.can_sound = true;
        m.sound_support = Err("not here");
        assert_eq!(m.sound_here(), Err("not here"));
        same!(share(&mut m), [start(false)]);
        let mut m = in_call();
        m.call.can_sound = true;
        same!(share(&mut m), [start(true)]);
        same!(voice(&mut m, VoiceEvent::ShareSoundLost), [start(false)]);
        assert_eq!(m.call.error, sound::LOST);
        assert!(m.call.mine.is_some_and(|m| m.open && !m.sound));
    }

    /// My own share, like the web's `startShare`, `onShareMsg` and `shareRefused`.
    #[test]
    fn my_share_starts_once_open_follows_its_watchers_and_ends() {
        // Cmd has no PartialEq: compare what it prints.
        let mut m = in_call();
        let me = m.state.my_id().to_string();
        let setup = |active| ShareSetup {
            sound: false,
            fps: 30,
            kbps: 4000,
            size: Size::P1440,
            active,
            source: Some(Source::Window(7)),
        };
        let start = ClientMsg::ShareStart {
            sound: false,
            fps: 30,
            bitrate_kbps: 4000,
        };
        // The screen opens first (the picker); only then does share_start go.
        same!(
            m.share(30, 4000, (true, Size::P1440), Some(Source::Window(7))),
            [Cmd::Voice(VoiceCmd::Share(Some(setup(false))))]
        );
        assert!(
            m.share(60, 4000, (true, Size::P1440), None).is_empty(),
            "the picker is up"
        );
        same!(voice(&mut m, VoiceEvent::ShareOpen), [Cmd::Signal(start)]);
        // Watched: the encoder runs; nobody left: it stops.
        let w = |n| ServerMsg::Watchers { count: n };
        same!(
            server(&mut m, w(2)),
            [Cmd::Voice(VoiceCmd::Share(Some(setup(true))))]
        );
        // The server lowered it to fit the room: sent at that rate, and said.
        let granted = ServerMsg::PeerShare {
            user_id: me.clone(),
            share: Some(vesper_protocol::ShareInfo {
                sound: false,
                fps: 30,
                bitrate_kbps: 2500,
            }),
        };
        let lowered = ShareSetup {
            sound: false,
            kbps: 2500,
            ..setup(true)
        };
        same!(
            server(&mut m, granted),
            [Cmd::Voice(VoiceCmd::Share(Some(lowered)))]
        );
        assert_eq!(m.call.error, share_lowered(2500));
        assert!(m.call.error.contains("2.5 Mbps"));
        // New settings refused (share_cap): the old ones come back, the share goes on.
        m.share(60, 9000, (false, Size::P1080), None);
        let refused = ServerMsg::Error {
            code: ErrorCode::ShareCap,
            message: String::new(),
        };
        same!(
            server(&mut m, refused),
            [Cmd::Voice(VoiceCmd::Share(Some(lowered)))]
        );
        assert_eq!(m.call.mine.map(|x| (x.fps, x.kbps)), Some((30, 2500)));
        // Stop: share_stop, then the engine.
        same!(
            m.stop_share(),
            [
                Cmd::Signal(ClientMsg::ShareStop),
                Cmd::Voice(VoiceCmd::Share(None))
            ]
        );
        assert!(m.call.mine.is_none());

        // A cancelled picker ends it quietly; a failed capture says so.
        m.share(30, 4000, (true, Size::P1440), None);
        assert!(voice(&mut m, VoiceEvent::ShareEnded(String::new())).is_empty());
        assert!(m.call.mine.is_none());
        m.share(30, 4000, (true, Size::P1440), None);
        voice(&mut m, VoiceEvent::ShareOpen);
        let cmds = voice(
            &mut m,
            VoiceEvent::ShareEnded("The screen capture stopped.".into()),
        );
        same!(cmds, [Cmd::Signal(ClientMsg::ShareStop)]);
        assert_eq!(m.call.error, "The screen capture stopped.");

        // A new share refused in a DM room ends here with the web's text.
        m.share(30, 4000, (true, Size::P1440), None);
        voice(&mut m, VoiceEvent::ShareOpen);
        let refused = ServerMsg::Error {
            code: ErrorCode::Forbidden,
            message: String::new(),
        };
        same!(server(&mut m, refused), [Cmd::Voice(VoiceCmd::Share(None))]);
        assert_eq!((m.call.mine, m.call.error.as_str()), (None, SHARE_DM));

        // The server cut it: it ends here, and its rate_limited error reads as the cut.
        m.share(30, 4000, (true, Size::P1440), None);
        voice(&mut m, VoiceEvent::ShareOpen);
        let cut = ServerMsg::PeerShare {
            user_id: me,
            share: None,
        };
        let cmds = server(&mut m, cut);
        assert!(
            cmds.iter()
                .any(|c| matches!(c, Cmd::Voice(VoiceCmd::Share(None))))
        );
        let limited = ServerMsg::Error {
            code: ErrorCode::RateLimited,
            message: String::new(),
        };
        server(&mut m, limited);
        assert_eq!((m.call.mine, m.call.error.as_str()), (None, SHARE_CUT));
    }

    #[test]
    fn a_share_ending_clears_its_picture_and_a_call_ending_forgets_the_watches() {
        let mut m = in_call();
        share(&mut m, "b", true);
        let t = Instant::now();
        assert_eq!(watches(&m.set_share_visible(true, t)), [("b".into(), true)]);
        voice(&mut m, picture("b"));

        // Bob stops: the picture goes at once; the off goes after the grace.
        assert!(watches(&share(&mut m, "b", false)).is_empty());
        assert!(m.call.frames.is_empty());
        assert!(m.call.watch_deadline().is_some());
        let later = Instant::now() + WATCH_GRACE;
        assert_eq!(watches(&m.sync_watches(later)), [("b".into(), false)]);

        // Watching again, one hidden, then the call ends: the server forgets watches with the session, so nothing is
        // sent, and the panel's state goes with the call.
        share(&mut m, "b", true);
        join_cy(&mut m);
        share(&mut m, "c", true);
        m.hide_share("c", true, t);
        m.call.chat_open = true;
        let cmds = m.leave_voice();
        assert!(watches(&cmds).is_empty());
        let c = &m.call;
        assert!(
            c.hidden.is_empty() && c.panel_open && !c.chat_open && c.watch_deadline().is_none()
        );
        assert!(m.call.share_visible, "the view's state stays");

        // share_stopped goes only to a sharer; its text is the web's.
        let mut m = in_call();
        server(&mut m, ServerMsg::ShareStopped);
        assert_eq!(m.call.share_notice, SHARE_STOPPED);

        // A point goes to the server; one at a share shows for `MARKER_FOR`.
        let cmds = m.point_at("b", 0.5, 0.25);
        assert_matches!(
            cmds.as_slice(), [Cmd::Signal(ClientMsg::Point { user_id, x, y })] if user_id == "b" && *x == 0.5 && *y == 0.25,
            "{cmds:?}"
        );
        let before = Instant::now();
        let (user_id, from) = ("b".to_string(), "c".to_string());
        server(
            &mut m,
            ServerMsg::Point {
                user_id,
                from,
                x: 0.1,
                y: 0.9,
            },
        );
        let mk = &m.call.markers[0];
        assert_eq!(
            (mk.share.as_str(), mk.from.as_str(), mk.x, mk.y),
            ("b", "c", 0.1, 0.9)
        );
        assert!(mk.until >= before + MARKER_FOR);
    }

    fn chat() -> Model {
        let mut m = signed_in();
        m.apply(Event::Server(Box::new(hello())));
        let mut mine = msg(11, 1, "a", "mine");
        mine.reactions = vec![vesper_protocol::Reaction {
            emoji: EMOJIS[0].into(),
            user_ids: vec!["a".into()],
        }];
        m.apply(Event::Latest {
            room: 1,
            page: MessagePage {
                messages: vec![msg(10, 1, "b", "theirs"), mine, msg(12, 1, "b", "last")],
                more_before: false,
                more_after: false,
            },
            socket: 1,
        });
        m
    }

    #[test]
    fn typing_goes_out_at_most_every_250_ms_and_shows_for_5_s() {
        let mut m = chat();
        let t0 = Instant::now();
        assert!(m.typed("  ", t0).is_empty(), "blank text is not typing");
        let typing = |c: &[Cmd]| matches!(c, [Cmd::Signal(ClientMsg::Typing { room_id: 1 })]);
        assert!(typing(&m.typed("h", t0)));
        assert!(m.typed("hi", t0 + Duration::from_millis(249)).is_empty());
        assert!(typing(&m.typed("hi!", t0 + TYPING_EVERY)));
        m.online = false;
        assert!(
            m.typed("hi!!", t0 + 2 * TYPING_EVERY).is_empty(),
            "not while offline"
        );

        let now = Instant::now();
        server(
            &mut m,
            ServerMsg::Typing {
                room_id: 1,
                user_id: "b".into(),
            },
        );
        server(
            &mut m,
            ServerMsg::Typing {
                room_id: 1,
                user_id: "a".into(),
            },
        );
        assert_eq!(m.typers(1, now), ["Bob"], "not me");
        assert_eq!(
            m.typers(1, now + TYPING_FOR + Duration::from_millis(10)),
            Vec::<String>::new()
        );
        assert!(m.typing_deadline(now).is_some());
        assert!(
            m.typing_deadline(now + TYPING_FOR + Duration::from_millis(10))
                .is_none()
        );
        server(
            &mut m,
            ServerMsg::MessageNew {
                message: msg(13, 1, "b", "sent"),
            },
        );
        assert!(m.typers(1, now).is_empty(), "a message ends it");
    }

    #[test]
    fn a_fast_typist_s_line_ends_soon_after_the_last_event_and_each_event_is_a_beat() {
        let mut m = chat();
        let typing = || ServerMsg::Typing {
            room_id: 1,
            user_id: "b".into(),
        };
        server(&mut m, typing());
        let first = m.typing_beat(1).unwrap();
        server(&mut m, typing());
        let now = Instant::now();
        assert!(m.typing_beat(1).unwrap() >= first, "a new beat");
        assert_eq!(m.typer_ids(1, now), ["b"]);
        assert!(
            m.typers(1, now + TYPING_QUIET + Duration::from_millis(10))
                .is_empty()
        );
    }

    fn a_poll(voters: [&[&str]; 3]) -> vesper_protocol::Poll {
        vesper_protocol::Poll {
            question: "Which game tonight?".into(),
            options: ["The co-op one", "Racing", "Something new"]
                .iter()
                .zip(voters)
                .map(|(t, v)| vesper_protocol::PollOption {
                    text: t.to_string(),
                    voters: v.iter().map(|s| s.to_string()).collect(),
                })
                .collect(),
        }
    }

    #[test]
    fn polls_vote_follow_poll_updated_and_have_no_edit() {
        let mut m = chat();
        let mut p = msg(14, 1, "a", "Which game tonight?");
        p.poll = Some(a_poll([&[], &["b"], &[]]));
        m.apply(Event::Sent {
            message: Box::new(p),
            keys: vec![],
        });
        // A poll has no Edit, and Up skips it for my message before.
        let poll_msg = m.find(14).unwrap().clone();
        assert!(!m.can_edit(&poll_msg));
        assert!(m.start_edit(14).is_none());
        assert_ne!(m.edit_last().map(|e| e.0), Some(14));

        // A click votes; a click on mine takes it back; another option changes it.
        assert_matches!(
            m.vote(14, 0).as_slice(),
            [Cmd::Vote {
                id: 14,
                option: Some(0)
            }]
        );
        assert!(m.vote(14, 9).is_empty(), "no such option");
        assert!(m.vote(999, 0).is_empty(), "no such message");
        server(
            &mut m,
            ServerMsg::PollUpdated {
                room_id: 1,
                message_id: 14,
                poll: a_poll([&["a"], &["b"], &[]]),
            },
        );
        let held = m.find(14).unwrap();
        assert_eq!(held.poll.as_ref().unwrap().options[0].voters, ["a"]);
        assert_eq!(
            held.updated_at, 14,
            "updated_at stays, so a later copy still wins"
        );
        assert_matches!(
            m.vote(14, 0).as_slice(),
            [Cmd::Vote {
                id: 14,
                option: None
            }]
        );
        assert_matches!(
            m.vote(14, 2).as_slice(),
            [Cmd::Vote {
                id: 14,
                option: Some(2)
            }]
        );
        // A poll in a room not loaded is left alone.
        server(
            &mut m,
            ServerMsg::PollUpdated {
                room_id: 77,
                message_id: 14,
                poll: a_poll([&[], &[], &[]]),
            },
        );
        assert_eq!(
            m.find(14).unwrap().poll.as_ref().unwrap().options[0].voters,
            ["a"]
        );
    }

    #[test]
    fn a_new_poll_needs_a_question_and_2_to_6_options() {
        let mut m = chat();
        m.show_new_poll(true);
        assert!(m.new_poll.is_none(), "no polls feature, no dialog");
        m.features = [Feature::Polls].into_iter().collect();
        m.show_new_poll(true);
        assert!(m.new_poll.is_some());
        let opts = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(m.post_poll("  ", &opts(&["a", "b"])).is_empty());
        assert_eq!(m.new_poll.as_ref().unwrap().error, POLL_QUESTION);
        assert!(m.post_poll("q", &opts(&["a", " "])).is_empty());
        assert_eq!(m.new_poll.as_ref().unwrap().error, POLL_COUNT);
        let long = "x".repeat(81);
        assert!(m.post_poll("q", &opts(&["a", &long])).is_empty());
        assert_eq!(m.new_poll.as_ref().unwrap().error, POLL_OPTION_LONG);
        let cmds = m.post_poll(" Which? ", &opts(&[" a ", "", "b"]));
        assert_matches!(
            cmds.as_slice(), [Cmd::SendPoll { room: 1, poll }]
                if poll.question == "Which?" && poll.options == ["a", "b"],
            "{cmds:?}"
        );
        assert!(m.new_poll.as_ref().unwrap().busy);
        assert!(
            m.post_poll("q", &opts(&["a", "b"])).is_empty(),
            "one at a time"
        );
        m.apply(Event::PollFailed("Too many tries.".into()));
        let f = m.new_poll.clone().unwrap();
        assert!(!f.busy && f.error == "Too many tries.");
        let mut p = msg(15, 1, "a", "Which?");
        p.poll = Some(a_poll([&[], &[], &[]]));
        m.apply(Event::Sent {
            message: Box::new(p),
            keys: vec![],
        });
        assert!(m.new_poll.is_none(), "posted: the dialog closes");
    }

    #[test]
    fn reply_edit_delete_react_and_pin() {
        let mut m = chat();
        m.reply(10);
        let cmds = m.send("ok");
        assert_matches!(
            cmds.as_slice(),
            [Cmd::Send {
                reply_to: Some(10),
                ..
            }],
            "{cmds:?}"
        );
        let mut sent = msg(14, 1, "a", "ok");
        sent.reply_to = Some(vesper_protocol::ReplyPreview {
            id: 10,
            author_id: "b".into(),
            excerpt: "theirs".into(),
        });
        m.apply(Event::Sent {
            message: Box::new(sent),
            keys: vec![],
        });
        assert!(m.reply_to.is_none());

        // Up in an empty composer opens my newest message.
        assert_eq!(m.edit_last(), Some((14, "ok".into())));
        assert!(m.start_edit(10).is_none(), "not someone else's");
        assert_matches!(
            m.save_edit(" fixed ").as_slice(), [Cmd::Edit { id: 14, body }] if body == "fixed"
        );
        m.apply(Event::ChangeFailed("A reaction failed.".into()));
        assert_eq!(
            (m.edit_error.as_str(), m.error.as_str()),
            ("", "A reaction failed."),
            "a failed reaction is not the edit's error"
        );
        m.apply(Event::EditFailed(
            "Too many tries. Wait a minute and try again.".into(),
        ));
        assert_eq!(m.editing, Some(14));
        assert!(!m.edit_error.is_empty());
        let mut edited = msg(14, 1, "a", "fixed");
        edited.updated_at = 99;
        m.apply(Event::Edited(Box::new(edited)));
        assert_eq!(
            (
                m.editing,
                m.log().unwrap().messages.last().unwrap().body.as_str()
            ),
            (None, "fixed")
        );

        // Delete asks first; a member cannot delete someone else's.
        assert!(m.delete(11, false).is_empty());
        assert_eq!(m.confirm_delete, Some(11));
        assert_matches!(m.delete(11, true).as_slice(), [Cmd::Delete(11)]);
        assert!(m.delete(10, false).is_empty() && m.confirm_delete.is_none());
        m.state.me.as_mut().unwrap().user.role = Role::Moderator;
        assert_matches!(
            m.delete(10, true).as_slice(),
            [Cmd::Delete(10)],
            "a moderator can"
        );

        // My reaction comes off, a new one goes on.
        assert_matches!(
            m.react(11, EMOJIS[0]).as_slice(),
            [Cmd::React {
                id: 11,
                on: false,
                ..
            }]
        );
        assert_matches!(
            m.react(11, EMOJIS[1]).as_slice(),
            [Cmd::React {
                id: 11,
                on: true,
                ..
            }]
        );
        assert_matches!(m.pin(10).as_slice(), [Cmd::Pin { id: 10, on: true }]);
        assert_matches!(m.toggle_pins().as_slice(), [Cmd::LoadPins(1)]);
        m.apply(Event::Pins {
            room: 1,
            pins: Ok(vec![]),
        });
        let mut pinned = msg(10, 1, "b", "theirs");
        (pinned.pinned, pinned.updated_at) = (true, 50);
        let cmds = m.apply(Event::Changed(Box::new(pinned)));
        assert_matches!(
            cmds.as_slice(),
            [Cmd::LoadPins(1)],
            "the open panel loads again: {cmds:?}"
        );
        assert!(m.jump_to(10) && m.jump == Some(10));
        assert!(!m.jump_to(999));
        m.open_room(3);
        assert!(m.pins.is_none() && !m.can_pin(), "a DM has no pins");
    }

    #[test]
    fn files_send_with_the_message_once_uploaded() {
        let mut m = chat();
        m.state.me.as_mut().unwrap().upload_max = 1 << 20;
        let cmds = m.attach(vec![("/tmp/a.txt".into(), 3)]);
        assert_matches!(
            cmds.as_slice(),
            [Cmd::Upload {
                key: 1,
                room: 1,
                ..
            }]
        );
        assert!(m.send("x").is_empty());
        assert_eq!(m.error, UPLOADS_BUSY);
        let att = vesper_protocol::Attachment {
            id: "u1".into(),
            name: "a.txt".into(),
            mime: "application/octet-stream".into(),
            size: 3,
            kind: vesper_protocol::AttachmentKind::File,
            width: None,
            height: None,
        };
        m.apply(Event::Uploaded {
            key: 1,
            attachment: att,
        });
        let cmds = m.send("");
        assert_matches!(
            cmds.as_slice(), [Cmd::Send { body, attachments, .. }] if body.is_empty() && attachments == &[(1, "u1".to_string())],
            "{cmds:?}"
        );
        m.apply(Event::Sent {
            message: Box::new(msg(20, 1, "a", "a.txt")),
            keys: vec![1],
        });
        assert!(m.tray.items.is_empty());
        // The server's upload_max is checked before sending.
        assert!(m.attach(vec![("/tmp/big".into(), 2 << 20)]).is_empty());
        assert_eq!(m.tray.items[0].error, "Files can be up to 1 MB.");
    }

    #[test]
    fn a_newer_server_is_named_and_an_unreadable_hello_too() {
        assert!(newer("1.9.0", "1.8.3") && newer("2.0.0", "1.8.3"));
        assert!(!newer("1.8.3", "1.8.3") && !newer("1.8.2", "1.8.3"));
        assert!(!newer("1.8.4-rc1", "1.8.4") && !newer("dev", "1.8.3"));

        let mut m = signed_in();
        server(&mut m, hello());
        assert!(m.notice.is_empty(), "the test server is older");
        let mut hi = hello();
        if let ServerMsg::Hello { me, .. } = &mut hi {
            me.server.version = "99.0.0".into();
        }
        server(&mut m, hi);
        assert_eq!((m.online, m.notice.as_str()), (true, UPDATE_APP));
        m.apply(Event::Offline {
            retry_in: Duration::from_secs(1),
        });
        assert!(
            m.notice.is_empty(),
            "the banner says the connection is lost"
        );
        m.apply(Event::Incompatible);
        assert_eq!((m.online, m.notice.as_str()), (false, TOO_NEW));
    }

    #[test]
    fn the_soundboard_loads_on_hello_and_plays_only_in_a_call() {
        use vesper_protocol::{Feature, Sound, SoundList};
        let clip = Sound {
            id: 7,
            name: "bruh".into(),
            duration_ms: 1000,
            added_by: "b".repeat(32),
            version: "abc".into(),
        };
        let mut m = in_call();
        let mut hi = hello();
        if let ServerMsg::Hello { features, .. } = &mut hi {
            *features = vec![Feature::Soundboard];
        }
        let cmds = server(&mut m, hi);
        assert!(
            cmds.iter().any(|c| matches!(c, Cmd::LoadSounds)),
            "{cmds:?}"
        );
        let cmds = m.apply(Event::SoundList(Ok(SoundList {
            sounds: vec![clip],
            can_add: true,
            can_manage: false,
            max_ms: 5000,
            max_bytes: 1 << 19,
        })));
        assert_matches!(cmds.as_slice(), [Cmd::FetchClip(u)] if u == "/api/sounds/7/audio?v=abc");
        m.apply(Event::ClipFile {
            url: "/api/sounds/7/audio?v=abc".into(),
            file: Ok(b"OggS".to_vec()),
        });
        assert_eq!(m.sound_at(0), Some(7));
        assert_eq!(m.sound_at(1), None);
        let cmds = m.play_sound(7);
        assert_matches!(
            cmds.as_slice(),
            [Cmd::Signal(ClientMsg::PlaySound { sound_id: 7 })]
        );
        // The server's answer is the board's, not a call error.
        server(
            &mut m,
            ServerMsg::Error {
                code: ErrorCode::RateLimited,
                message: "Too many clips.".into(),
            },
        );
        assert!(m.call.error.is_empty(), "{}", m.call.error);
        let play = ServerMsg::SoundPlay {
            sound_id: 7,
            user_id: "b".repeat(32),
        };
        server(&mut m, play.clone());
        assert_eq!(m.sounds.to_play.len(), 1, "in the call: it plays");
        m.sounds.to_play.clear();
        m.call.deafened = true;
        server(&mut m, play.clone());
        assert!(m.sounds.to_play.is_empty(), "deafened: it does not");
        // Out of a call nothing is sent or played.
        let mut out = signed_in();
        out.sounds = std::mem::take(&mut m.sounds);
        assert!(out.play_sound(7).is_empty());
        server(&mut out, play);
        assert!(out.sounds.to_play.is_empty());
    }

    #[test]
    fn hello_says_which_features_this_socket_has() {
        use vesper_protocol::Feature;
        let mut m = signed_in();
        assert_eq!(m.features, Features::NONE, "from a server before 3.0");
        let mut hi = hello();
        if let ServerMsg::Hello { features, .. } = &mut hi {
            *features = vec![Feature::Polls, Feature::Soundboard];
        }
        server(&mut m, hi);
        assert!(m.features.has(Feature::Polls) && m.features.has(Feature::Soundboard));
        assert!(!m.features.has(Feature::CustomEmoji));
        server(&mut m, hello());
        assert_eq!(m.features, Features::NONE, "a later hello replaces them");
    }

    #[test]
    fn custom_emoji_load_only_with_the_feature_and_follow_emoji_changed() {
        use vesper_protocol::{CustomEmoji, EmojiAdders, EmojiList, Feature};
        let e = |n: &str| CustomEmoji {
            name: n.into(),
            version: "v".into(),
            added_by: "b".into(),
            created_at: 1,
        };
        let list = |adders| EmojiList {
            emoji: vec![e("pog")],
            adders,
            max: 200,
        };
        let mut m = signed_in();
        let cmds = server(&mut m, hello());
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, Cmd::Http { tag, .. } if tag == EMOJI_LIST)),
            "no feature, no list"
        );
        m.emoji_loaded(list(EmojiAdders::Members));
        assert!(
            m.emoji.is_empty(),
            "a late answer without the feature is not kept"
        );
        assert!(!m.can_add_emoji());

        let mut hi = hello();
        if let ServerMsg::Hello { features, .. } = &mut hi {
            *features = vec![Feature::CustomEmoji];
        }
        let cmds = server(&mut m, hi);
        assert!(cmds.iter().any(|c| matches!(c, Cmd::Http { tag, path, .. } if tag == EMOJI_LIST && path == "/api/emoji")));
        m.emoji_loaded(list(EmojiAdders::Moderators));
        assert_eq!(m.find_emoji("pog"), Some(&e("pog")));
        assert!(!m.can_add_emoji(), "a member, with moderators only");
        m.emoji_loaded(list(EmojiAdders::Members));
        assert!(m.can_add_emoji());
        server(
            &mut m,
            ServerMsg::EmojiChanged {
                emoji: vec![e("a1"), e("b2")],
            },
        );
        assert_eq!(m.emoji.len(), 2);
        assert_eq!(m.find_emoji("pog"), None);
        // A later hello without the feature clears them.
        server(&mut m, hello());
        assert!(m.emoji.is_empty());
    }

    #[test]
    fn a_reconnect_and_a_join_drop_old_rings() {
        let mut m = signed_in();
        server(&mut m, hello());
        let ring = |room| ServerMsg::RingStart {
            room_id: room,
            user_id: "b".into(),
        };
        server(&mut m, ring(3));
        server(&mut m, hello());
        assert!(m.rings.is_empty(), "its ring_stop may have been lost");
        server(&mut m, ring(3));
        server(&mut m, ring(4));
        m.join_voice(3);
        assert_eq!(m.rings, [(4, "b".to_string())]);
    }

    #[test]
    fn accepting_a_ring_offline_keeps_the_call() {
        let mut m = in_call();
        server(
            &mut m,
            ServerMsg::RingStart {
                room_id: 3,
                user_id: "b".into(),
            },
        );
        m.online = false;
        assert!(m.accept_ring(3).is_empty());
        assert_eq!((m.call.phase, m.call.room), (Phase::Joined, Some(1)));
        assert_eq!(m.call.error, NOT_ONLINE);
    }

    #[test]
    fn mute_before_the_join_waits_for_joined() {
        let mut m = signed_in();
        server(&mut m, hello());
        m.join_voice(1);
        assert_eq!(m.call.phase, Phase::Starting);
        let sent = |c: &[Cmd]| {
            c.iter()
                .any(|c| matches!(c, Cmd::Signal(ClientMsg::SetVoiceState { .. })))
        };
        assert!(
            !sent(&m.toggle_mute()),
            "the server would answer join first"
        );
        assert!(!sent(&m.toggle_deafen()));
        voice(&mut m, VoiceEvent::Offer("o".into()));
        let joined = ServerMsg::Joined {
            user_id: "a".into(),
            answer: "ans".into(),
            peers: vec![],
            session: 0,
            ice_restart: false,
        };
        assert!(sent(&server(&mut m, joined)), "Joined sends it");
        assert!(sent(&m.toggle_mute()));
    }

    #[test]
    fn a_delete_confirm_closes_when_the_message_went_elsewhere() {
        let mut m = chat();
        m.delete(11, false);
        assert_eq!(m.confirm_delete, Some(11));
        let mut gone = msg(11, 1, "a", "");
        gone.deleted = true;
        server(&mut m, ServerMsg::MessageUpdated { message: gone });
        assert!(m.delete(11, true).is_empty());
        assert_eq!(m.confirm_delete, None);
    }

    #[test]
    fn a_second_send_does_not_attach_the_same_files() {
        let mut m = chat();
        m.state.me.as_mut().unwrap().upload_max = 1 << 20;
        m.attach(vec![("/tmp/a.txt".into(), 3)]);
        let att = vesper_protocol::Attachment {
            id: "u1".into(),
            name: "a.txt".into(),
            mime: "text/plain".into(),
            size: 3,
            kind: vesper_protocol::AttachmentKind::File,
            width: None,
            height: None,
        };
        m.apply(Event::Uploaded {
            key: 1,
            attachment: att,
        });
        assert_matches!(
            m.send("one").as_slice(), [Cmd::Send { attachments, .. }] if attachments.len() == 1
        );
        assert_matches!(
            m.send("two").as_slice(), [Cmd::Send { attachments, .. }] if attachments.is_empty(),
            "the files are in the first send"
        );
        assert!(m.send("").is_empty(), "no files left to send alone");
        m.apply(Event::SendFailed {
            room: 1,
            body: "one".into(),
            error: "x".into(),
            keys: vec![1],
        });
        assert_matches!(
            m.send("again").as_slice(), [Cmd::Send { attachments, .. }] if attachments.len() == 1,
            "a failed send gives them back"
        );
    }
}
