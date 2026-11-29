-- Soundboard clips (ADR 0018). Additive only.

-- One row per clip. audio is the clip as the server transcoded it: Ogg Opus, mono, 48 kHz, at most
-- 5 s (about 40 kB), so it lives in the row like a profile picture. version is 16 hex of the audio's
-- SHA-256, the cache key in its URL. Names are unique ignoring case. Deleting the account that added
-- a clip keeps the clip.
CREATE TABLE sounds (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE CHECK (length(name) BETWEEN 1 AND 32),
    duration_ms INTEGER NOT NULL CHECK (duration_ms BETWEEN 1 AND 5000),
    added_by TEXT NULL REFERENCES accounts (id) ON DELETE SET NULL,
    version TEXT NOT NULL,
    audio BLOB NOT NULL CHECK (length(audio) BETWEEN 1 AND 262144),
    created_at INTEGER NOT NULL
) STRICT;
