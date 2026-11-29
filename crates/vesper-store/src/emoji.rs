//! Custom emoji: the group's own pictures, used as `:name:`. The bytes live in the table, like avatars.

use vesper_protocol::{CustomEmoji, EMOJI_MAX};

use crate::{Conflict, Result, Store, StoreError, constraint};

#[derive(sqlx::FromRow)]
struct Row {
    name: String,
    version: String,
    added_by: String,
    created_at: i64,
}

impl From<Row> for CustomEmoji {
    fn from(r: Row) -> Self {
        CustomEmoji {
            name: r.name,
            version: r.version,
            added_by: r.added_by,
            created_at: r.created_at,
        }
    }
}

/// A new custom emoji. `mime` is the sniffed type.
pub struct NewEmoji<'a> {
    /// 2 to 32 of `a-z`, `0-9` and `_`.
    pub name: &'a str,
    /// The sniffed type: png, jpeg or webp.
    pub mime: &'a str,
    /// The picture, at most 256 KiB.
    pub data: &'a [u8],
    /// Hex of the bytes' hash.
    pub version: &'a str,
    /// The account that adds it.
    pub added_by: &'a str,
    /// Unix ms.
    pub now: i64,
}

impl Store {
    /// Every custom emoji, by name.
    pub async fn emoji(&self) -> Result<Vec<CustomEmoji>> {
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT name, version, added_by, created_at FROM custom_emoji ORDER BY name",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    /// Whether `name` is a custom emoji now.
    pub async fn emoji_exists(&self, name: &str) -> Result<bool> {
        Ok(
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM custom_emoji WHERE name = ?1)")
                .bind(name)
                .fetch_one(&self.pool)
                .await?,
        )
    }

    /// Adds one. A taken name is `EmojiExists`; with `EMOJI_MAX` already there, `TooManyEmoji`.
    pub async fn add_emoji(&self, e: &NewEmoji<'_>) -> Result<CustomEmoji> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM custom_emoji")
            .fetch_one(&mut *tx)
            .await?;
        if n >= EMOJI_MAX as i64 {
            return Err(StoreError::Conflict(Conflict::TooManyEmoji));
        }
        sqlx::query(
            "INSERT INTO custom_emoji (name, mime, data, version, added_by, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(e.name)
        .bind(e.mime)
        .bind(e.data)
        .bind(e.version)
        .bind(e.added_by)
        .bind(e.now)
        .execute(&mut *tx)
        .await
        .map_err(|err| constraint(err, Conflict::EmojiExists))?;
        tx.commit().await?;
        Ok(CustomEmoji {
            name: e.name.into(),
            version: e.version.into(),
            added_by: e.added_by.into(),
            created_at: e.now,
        })
    }

    /// The emoji's row, or `NotFound`.
    pub async fn emoji_info(&self, name: &str) -> Result<CustomEmoji> {
        let row: Option<Row> = sqlx::query_as(
            "SELECT name, version, added_by, created_at FROM custom_emoji WHERE name = ?1",
        )
        .bind(name)
        .fetch_optional(&self.pool)
        .await?;
        row.map(Into::into).ok_or(StoreError::NotFound)
    }

    /// Deletes one; `NotFound` when there is none. Reactions keep its token.
    pub async fn delete_emoji(&self, name: &str) -> Result<()> {
        let n = sqlx::query("DELETE FROM custom_emoji WHERE name = ?1")
            .bind(name)
            .execute(&self.pool)
            .await?
            .rows_affected();
        if n == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    /// The picture: (mime, bytes, version). `NotFound` when there is none.
    pub async fn emoji_image(&self, name: &str) -> Result<(String, Vec<u8>, String)> {
        sqlx::query_as("SELECT mime, data, version FROM custom_emoji WHERE name = ?1")
            .bind(name)
            .fetch_optional(&self.pool)
            .await?
            .ok_or(StoreError::NotFound)
    }
}
