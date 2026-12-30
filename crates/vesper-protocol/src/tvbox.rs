//! What the server and the TV's own machine say to each other on `/ws/tv` (ADR 0023). JSON, tagged by `type`, as on
//! `/ws`, but a set of its own: the machine is not an account and none of [`crate::ClientMsg`] is open to it.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{TvKind, TvTab, TvTabTo};

/// Longest `key` of a [`TvInput::Key`], in bytes. The longest names browsers send are under 20.
pub const TV_KEY_MAX: usize = 32;

/// What the person with the remote does to the TV's browser.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum TvInput {
    /// The pointer, as a part of the picture: 0 to 1 from the left and from the top.
    Move { x: f32, y: f32 },
    /// A mouse button, as the DOM numbers them: 0 left, 1 middle, 2 right.
    Button { button: u8, down: bool },
    /// Wheel steps: positive is down and right.
    Wheel { dx: i8, dy: i8 },
    /// A key, as the DOM's `KeyboardEvent.key` names it: "a", "A", "Enter", "ArrowLeft".
    Key { key: String, down: bool },
    /// The browser's own buttons, which the picture does not show.
    Nav { to: TvNav },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TvNav {
    Back,
    Forward,
    Reload,
    /// Close the page in front, if another is behind it.
    ClosePage,
}

impl TvInput {
    /// In range, so the TV's machine can use it as it is.
    pub fn valid(&self) -> bool {
        match self {
            TvInput::Move { x, y } => (0. ..=1.).contains(x) && (0. ..=1.).contains(y),
            TvInput::Button { button, .. } => *button <= 2,
            TvInput::Wheel { dx, dy } => dx.unsigned_abs() <= 10 && dy.unsigned_abs() <= 10,
            TvInput::Key { key, .. } => !key.is_empty() && key.len() <= TV_KEY_MAX,
            TvInput::Nav { .. } => true,
        }
    }
}

/// Server to the TV's machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToTv {
    /// Show this, in a new browser with an empty profile. `kind` is `web` or `file`.
    Open {
        kind: TvKind,
        target: String,
        /// The number of this browser, for the machine's [`FromTv::Tabs`]. A server from before tabs says none, and is sent no
        /// tabs.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page: Option<u32>,
    },
    /// Show this in the browser that runs: in a new tab, or in the one on the screen. Only to a machine with tabs.
    Go {
        kind: TvKind,
        target: String,
        new_tab: bool,
    },
    /// Show or close a tab. Only to a machine with tabs.
    Tab {
        tab: u32,
        to: TvTabTo,
    },
    /// End the browser and leave the call.
    Close,
    /// The answer to its `join`.
    Answer {
        sdp: String,
    },
    /// Send the picture at this rate at most.
    Rate {
        kbps: u32,
    },
    /// How many people watch. With none it need not encode.
    Watchers {
        count: u32,
    },
    Input {
        input: TvInput,
    },
    /// The remote changed hands: let go of every key and button.
    Release,
}

/// The TV's machine to the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromTv {
    /// First message: the video files it can open, and the most tabs its browser takes. 0: a machine from before tabs.
    Ready {
        files: Vec<String>,
        #[serde(default)]
        tabs: u32,
    },
    /// The browser's tabs changed. `page` is the one of its [`ToTv::Open`].
    Tabs { page: u32, tabs: Vec<TvTab> },
    /// Join the call that opened it. The offer has a voice m-line it never sends on, the picture and its sound.
    Join { offer: String },
    /// The picture is running.
    Share { fps: u8, bitrate_kbps: u32 },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_outside_the_picture_is_not_valid() {
        let at = |x, y| TvInput::Move { x, y };
        assert!(at(0., 1.).valid());
        for bad in [
            at(-0.1, 0.),
            at(0., 1.01),
            at(f32::NAN, 0.),
            at(0., f32::INFINITY),
        ] {
            assert!(!bad.valid(), "{bad:?}");
        }
        let key = |n: usize| TvInput::Key {
            key: "x".repeat(n),
            down: true,
        };
        assert_eq!(
            [0, 1, TV_KEY_MAX, TV_KEY_MAX + 1].map(|n| key(n).valid()),
            [false, true, true, false]
        );
        let button = |button| TvInput::Button { button, down: true };
        assert!(button(2).valid() && !button(3).valid());
        assert!(!TvInput::Wheel { dx: 0, dy: -128 }.valid());
    }
}
