//! Soundboard clips ([ADR 0018](../../../docs/decisions/0018-soundboard-plays-on-each-client.md)). The store keeps
//! the transcoded audio as the server gives it; it never reads it.

use sqlx::FromRow;
use vesper_protocol::{SOUND_MAX_COUNT, Sound};

use crate::{Conflict, Result, Store, StoreError, constraint};

/// A clip to add.
pub struct NewSound<'a> {
    /// Already checked with `vesper_protocol::sound_name`.
    pub name: &'a str,
    /// Length of the audio.
    pub duration_ms: u32,
    /// The account adding it.
    pub added_by: &'a str,
    /// 16 hex of the audio's SHA-256.
    pub version: &'a str,
    /// Ogg Opus.
    pub audio: &'a [u8],
}

#[derive(FromRow)]
struct Row {
    id: i64,
    name: String,
    duration_ms: i64,
    added_by: Option<String>,
    version: String,
}

impl From<Row> for Sound {
    fn from(r: Row) -> Sound {
        Sound {
            id: r.id,
            name: r.name,
            duration_ms: u32::try_from(r.duration_ms).unwrap_or(0),
            added_by: r.added_by.unwrap_or_default(),
            version: r.version,
        }
    }
}

impl Store {
    /// Every clip, oldest first.
    pub async fn sounds(&self) -> Result<Vec<Sound>> {
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, name, duration_ms, added_by, version FROM sounds ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(Sound::from).collect())
    }

    /// One clip, or `NotFound`.
    pub async fn sound(&self, id: i64) -> Result<Sound> {
        let row: Option<Row> = sqlx::query_as(
            "SELECT id, name, duration_ms, added_by, version FROM sounds WHERE id = ?1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(Sound::from).ok_or(StoreError::NotFound)
    }

    /// Adds a clip. `Conflict(TooManySounds)` past `SOUND_MAX_COUNT`, `Conflict(SoundNameTaken)` when the name is
    /// used (ignoring case).
    pub async fn add_sound(&self, s: NewSound<'_>, now: i64) -> Result<Sound> {
        let mut tx = self.pool.begin().await?;
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sounds")
            .fetch_one(&mut *tx)
            .await?;
        if n >= SOUND_MAX_COUNT as i64 {
            return Err(StoreError::Conflict(Conflict::TooManySounds));
        }
        let row: Row = sqlx::query_as(
            "INSERT INTO sounds (name, duration_ms, added_by, version, audio, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) RETURNING id, name, duration_ms, added_by, version",
        )
        .bind(s.name)
        .bind(i64::from(s.duration_ms))
        .bind(s.added_by)
        .bind(s.version)
        .bind(s.audio)
        .bind(now)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| constraint(e, Conflict::SoundNameTaken))?;
        tx.commit().await?;
        Ok(row.into())
    }

    /// Renames a clip. `NotFound`, or `Conflict(SoundNameTaken)`.
    pub async fn rename_sound(&self, id: i64, name: &str) -> Result<Sound> {
        let row: Option<Row> = sqlx::query_as(
            "UPDATE sounds SET name = ?2 WHERE id = ?1 RETURNING id, name, duration_ms, added_by, version",
        )
        .bind(id)
        .bind(name)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| constraint(e, Conflict::SoundNameTaken))?;
        row.map(Sound::from).ok_or(StoreError::NotFound)
    }

    /// Removes a clip, or `NotFound`.
    pub async fn delete_sound(&self, id: i64) -> Result<()> {
        let done = sqlx::query("DELETE FROM sounds WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        if done.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    /// A clip's audio and its version, or `NotFound`.
    pub async fn sound_audio(&self, id: i64) -> Result<(Vec<u8>, String)> {
        let row: Option<(Vec<u8>, String)> =
            sqlx::query_as("SELECT audio, version FROM sounds WHERE id = ?1")
                .bind(id)
                .fetch_optional(&self.pool)
                .await?;
        row.ok_or(StoreError::NotFound)
    }
}
