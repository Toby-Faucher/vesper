//! The TV's own machine (ADR 0023, docs/tv.md). Two programs in one, for two users of that machine: the browser's user
//! never sees the token, and the token's user runs no page.

mod above;
mod agent;
mod encode;
mod guard;
mod input;
#[path = "../../desktop/src/voice/layers.rs"]
mod layers;
mod rtc;
mod screen;
mod sound;
mod stage;
mod tabs;

use std::path::PathBuf;

/// The picture: 1080p at 30 frames a second.
pub const WIDTH: u16 = 1920;
pub const HEIGHT: u16 = 1080;
pub const FPS: u8 = 30;
/// The X display of the stage.
pub const DISPLAY: &str = ":7";

/// The folder both users can reach (`VESPER_TV_DIR`): the stage's socket, the sound server's, and the screen's memory.
pub fn shared_dir() -> PathBuf {
    std::env::var_os("VESPER_TV_DIR").map_or_else(|| "/run/vesper-tv".into(), PathBuf::from)
}

/// The read-only folder of videos (`VESPER_TV_VIDEOS`).
pub fn videos_dir() -> PathBuf {
    std::env::var_os("VESPER_TV_VIDEOS").map_or_else(|| "/videos".into(), PathBuf::from)
}

fn main() -> std::process::ExitCode {
    let r = match std::env::args().nth(1).as_deref() {
        Some("agent") => agent::run(),
        Some("stage") => stage::run(),
        Some("page") => stage::page(),
        Some("guard") => guard::run(),
        _ => Err("usage: vesper-tv agent|stage|page|guard".into()),
    };
    match r {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("vesper-tv: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
