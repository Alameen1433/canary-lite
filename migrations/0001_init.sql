-- All timestamps are unix seconds, UTC.

CREATE TABLE tokens (
    id                 INTEGER PRIMARY KEY,
    secret             TEXT    NOT NULL UNIQUE, -- the unguessable part of the URL
    note               TEXT    NOT NULL,        -- where the token was planted
    created_at         INTEGER NOT NULL,
    revoked_at         INTEGER,                 -- NULL while active
    last_alert_at      INTEGER,                 -- start of the current alert cooldown
    -- Hits over the per-minute storage limit are counted here instead of stored.
    overflow_total     INTEGER NOT NULL DEFAULT 0,
    overflow_unalerted INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE TABLE hits (
    id         INTEGER PRIMARY KEY,
    token_id   INTEGER NOT NULL REFERENCES tokens (id),
    hit_at     INTEGER NOT NULL,
    ip         TEXT    NOT NULL,
    user_agent TEXT,                            -- NULL if the header was absent
    alerted_at INTEGER                          -- NULL until Discord accepts an alert covering this hit
) STRICT;

CREATE INDEX hits_by_token ON hits (token_id, hit_at);

-- Partial index: it only holds unsent hits, so finding pending work stays fast.
CREATE INDEX hits_unalerted ON hits (token_id) WHERE alerted_at IS NULL;
