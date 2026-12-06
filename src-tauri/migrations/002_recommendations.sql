-- The current For You feed. Rebuilt as a whole on each refresh.
CREATE TABLE recommendations (
    tmdb_id INTEGER PRIMARY KEY REFERENCES tmdb_movies (tmdb_id),
    rank    INTEGER NOT NULL,
    -- Local taste score, roughly "stars above your average".
    score   REAL    NOT NULL,
    -- Claude's explanation; NULL when Claude wasn't used.
    reason  TEXT,
    -- JSON array of the user's films whose TMDB recommendations included this one.
    because TEXT    NOT NULL DEFAULT '[]'
);

-- Films the user said "not interested" to. Never recommended again.
CREATE TABLE dismissed (
    tmdb_id      INTEGER PRIMARY KEY,
    dismissed_at TEXT NOT NULL DEFAULT (datetime('now'))
);
