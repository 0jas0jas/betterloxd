-- Key/value app settings that are not secret (API keys live in the OS keychain).
CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- One row per film the user has interacted with on Letterboxd.
-- The export identifies films by name + year (diary URIs point at entries, not films),
-- so that pair is the natural key; the film's own Letterboxd URI is stored when known.
CREATE TABLE films (
    id              INTEGER PRIMARY KEY,
    name            TEXT    NOT NULL,
    year            INTEGER,
    letterboxd_uri  TEXT UNIQUE,
    tmdb_id         INTEGER,
    match_status    TEXT    NOT NULL DEFAULT 'pending'
                    CHECK (match_status IN ('pending', 'matched', 'manual', 'unmatched')),
    watched         INTEGER NOT NULL DEFAULT 0,
    rating          REAL CHECK (rating IS NULL OR (rating >= 0.5 AND rating <= 5.0)),
    liked           INTEGER NOT NULL DEFAULT 0,
    in_watchlist    INTEGER NOT NULL DEFAULT 0,
    watchlist_added TEXT,
    UNIQUE (name, year)
);
CREATE INDEX films_tmdb_id ON films (tmdb_id);

-- Diary entries and reviews, from the export ZIP or the RSS feed.
-- source_key dedupes across imports (entry URI from the export, guid from RSS).
CREATE TABLE diary_entries (
    id           INTEGER PRIMARY KEY,
    film_id      INTEGER NOT NULL REFERENCES films (id) ON DELETE CASCADE,
    watched_date TEXT,
    rating       REAL,
    rewatch      INTEGER NOT NULL DEFAULT 0,
    tags         TEXT,
    review       TEXT,
    source       TEXT    NOT NULL CHECK (source IN ('export', 'rss')),
    source_key   TEXT    NOT NULL UNIQUE
);
CREATE INDEX diary_entries_film ON diary_entries (film_id);

-- Cached TMDB movie details (for watched films and recommendation candidates alike).
CREATE TABLE tmdb_movies (
    tmdb_id        INTEGER PRIMARY KEY,
    title          TEXT NOT NULL,
    original_title TEXT,
    release_date   TEXT,
    runtime        INTEGER,
    overview       TEXT,
    poster_path    TEXT,
    backdrop_path  TEXT,
    vote_average   REAL,
    popularity     REAL,
    fetched_at     TEXT NOT NULL
);

-- Normalised features used by the taste profile and candidate scoring.
CREATE TABLE tmdb_features (
    tmdb_id    INTEGER NOT NULL REFERENCES tmdb_movies (tmdb_id) ON DELETE CASCADE,
    kind       TEXT    NOT NULL
               CHECK (kind IN ('genre', 'director', 'cast', 'keyword', 'country', 'language')),
    feature_id INTEGER NOT NULL,
    name       TEXT    NOT NULL,
    ord        INTEGER,
    PRIMARY KEY (tmdb_id, kind, feature_id)
);
CREATE INDEX tmdb_features_lookup ON tmdb_features (kind, feature_id);
