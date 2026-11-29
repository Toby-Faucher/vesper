-- The group's own emoji (v3.0, feature custom_emoji). Like avatars, the bytes live in the database: at most 200 small
-- pictures (256 KiB each, 128 px a side), gone with their row. mime is what the server sniffed, never the client's
-- claim. version is hex of the bytes' hash, in the picture's URL. A reaction keeps its `:name:` token after the emoji
-- is deleted; clients then show the name.
CREATE TABLE custom_emoji (
    name TEXT PRIMARY KEY CHECK (length(name) BETWEEN 2 AND 32 AND name NOT GLOB '*[^a-z0-9_]*'),
    mime TEXT NOT NULL CHECK (mime IN ('image/png', 'image/jpeg', 'image/webp')),
    data BLOB NOT NULL CHECK (length(data) <= 262144),
    version TEXT NOT NULL,
    added_by TEXT NOT NULL REFERENCES accounts (id),
    created_at INTEGER NOT NULL
) STRICT;
