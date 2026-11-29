-- Polls (v3.0, feature polls). A poll is a message: its body is the question. Its options are rows here, by index
-- (0 to 5), and each person has at most one vote per poll. Both go when the message is deleted (the server empties a
-- deleted message's poll as it does its reactions).
CREATE TABLE poll_options (
    message_id INTEGER NOT NULL REFERENCES messages (id),
    idx INTEGER NOT NULL CHECK (idx BETWEEN 0 AND 5),
    text TEXT NOT NULL CHECK (length(text) BETWEEN 1 AND 80),
    PRIMARY KEY (message_id, idx)
) STRICT, WITHOUT ROWID;

CREATE TABLE poll_votes (
    message_id INTEGER NOT NULL,
    account_id TEXT NOT NULL REFERENCES accounts (id),
    idx INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (message_id, account_id),
    FOREIGN KEY (message_id, idx) REFERENCES poll_options (message_id, idx)
) STRICT, WITHOUT ROWID;
