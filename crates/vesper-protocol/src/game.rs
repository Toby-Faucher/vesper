//! Game night (ADR 0026): a game that runs on someone's own machine is in the call, and one person at a time plays it with
//! a gamepad. The pad itself is not here: it goes over the call's media connection (`vesper-sfu`'s `game.rs`).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The game in a call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Game {
    /// Who brought it in (`user_id`): they hand the pad out, and it goes when they leave the call.
    pub host: String,
    /// The participant that shows it (`user_id`), once its picture is there.
    pub screen: Option<String>,
    /// Who has the pad (`user_id`).
    pub player: Option<String>,
    /// Who could have it (`user_id`s): the people in the call whose app sends a gamepad.
    pub able: Vec<String>,
}

/// Server to the game's machine, on `/ws/game`. JSON, tagged by `type`. The machine is not an account and none of
/// [`crate::ClientMsg`] is open to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToGame {
    /// A call wants the game: answer with [`FromGame::Join`].
    Open,
    /// It is over: let go of the pad and leave the call.
    Close,
    /// The answer to its `join`.
    Answer { sdp: String },
    /// How many people watch.
    Watchers { count: u32 },
}

/// The game's machine to the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromGame {
    /// First message: a game runs there, so a call can have it.
    Ready,
    /// Join the call that wants it. The offer has a voice m-line it never sends on, the picture in H.264, its sound, and the
    /// data channel `pad`.
    Join { offer: String },
    /// The picture is running.
    Share { fps: u8, bitrate_kbps: u32 },
}
