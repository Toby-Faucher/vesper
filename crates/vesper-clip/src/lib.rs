#![forbid(unsafe_code)]
//! Soundboard clips ([ADR 0018](../../../docs/decisions/0018-soundboard-plays-on-each-client.md)).
//!
//! A clip is an Ogg Opus file (RFC 7845): mono, 48 kHz, 20 ms packets. [`ogg`] writes and reads that file with no
//! dependencies, so the desktop app can read clips. [`transcode`] (feature `transcode`, the server's) turns an upload
//! into one.

pub mod ogg;
#[cfg(feature = "transcode")]
pub mod transcode;

/// Clips are 48 kHz.
pub const RATE: u32 = 48_000;
/// Samples in one 20 ms packet.
pub const FRAME: usize = 960;
