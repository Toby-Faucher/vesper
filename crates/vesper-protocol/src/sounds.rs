//! The soundboard's REST bodies ([ADR 0018](../../../docs/decisions/0018-soundboard-plays-on-each-client.md)). Its
//! socket messages (`play_sound`, `sound_play`, `sounds_changed`) are in the crate root and need
//! [`crate::Feature::Soundboard`].

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Longest clip the server takes, after decoding (ms).
pub const SOUND_MAX_MS: u32 = 5_000;
/// Largest file the server takes for a clip, before transcoding (bytes).
pub const SOUND_MAX_BYTES: u32 = 512 * 1024;
/// Longest clip name, in characters.
pub const SOUND_NAME_MAX: usize = 32;
/// Most clips one server keeps.
pub const SOUND_MAX_COUNT: usize = 100;

/// One clip. Its audio is `GET /api/sounds/{id}/audio?v={version}`: Ogg Opus, mono, 48 kHz.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Sound {
    #[ts(type = "number")]
    pub id: i64,
    pub name: String,
    pub duration_ms: u32,
    /// The account id of who added it.
    pub added_by: String,
    /// Changes when the audio does; the audio URL with it is immutable.
    pub version: String,
}

/// `GET /api/sounds`: every clip, oldest first, and what this user may do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SoundList {
    pub sounds: Vec<Sound>,
    /// This user may add clips (`VESPER_SOUNDS_ADD`).
    pub can_add: bool,
    /// This user may rename and remove clips: admins.
    pub can_manage: bool,
    pub max_ms: u32,
    pub max_bytes: u32,
}

/// `PATCH /api/sounds/{id}`: a new name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SoundPatch {
    pub name: String,
}

/// A clip name as stored: trimmed, inner whitespace runs made one space. `None` when empty or longer than
/// [`SOUND_NAME_MAX`] characters, or when it holds a control character.
pub fn sound_name(s: &str) -> Option<String> {
    let name = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let n = name.chars().count();
    ((1..=SOUND_NAME_MAX).contains(&n) && !name.chars().any(char::is_control)).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_trimmed_and_bounded() {
        assert_eq!(sound_name("  sad   trombone "), Some("sad trombone".into()));
        assert_eq!(sound_name("   "), None);
        assert_eq!(
            sound_name(&"a".repeat(SOUND_NAME_MAX)).map(|s| s.len()),
            Some(32)
        );
        assert_eq!(sound_name(&"a".repeat(SOUND_NAME_MAX + 1)), None);
        assert_eq!(sound_name("bell\u{7}"), None);
    }
}
