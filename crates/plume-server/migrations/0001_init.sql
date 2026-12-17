CREATE TABLE games (
    id            TEXT PRIMARY KEY,
    title         TEXT NOT NULL,
    version       TEXT,
    meta_json     TEXT NOT NULL,
    manifest_json TEXT NOT NULL,
    manifest_hash TEXT NOT NULL,
    total_size    INTEGER NOT NULL,
    file_count    INTEGER NOT NULL,
    cover_file    TEXT,
    igdb_id       INTEGER,
    steam_appid   INTEGER,
    added_at      INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL
);

-- Per-file cache used for incremental rehashing; mirrors the stored manifest.
CREATE TABLE game_files (
    game_id    TEXT NOT NULL,
    path       TEXT NOT NULL,
    size       INTEGER NOT NULL,
    mtime_ns   INTEGER NOT NULL,
    sha256     TEXT NOT NULL,
    executable INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (game_id, path)
);

CREATE TABLE save_states (
    game_id      TEXT NOT NULL,
    revision_id  TEXT NOT NULL,
    parent_rev   TEXT,
    device_id    TEXT NOT NULL,
    device_name  TEXT,
    created_at   INTEGER NOT NULL,
    blob_path    TEXT NOT NULL,
    size_bytes   INTEGER NOT NULL,
    content_size INTEGER NOT NULL,
    file_count   INTEGER NOT NULL,
    PRIMARY KEY (game_id, revision_id)
);

CREATE TABLE save_heads (
    game_id     TEXT PRIMARY KEY,
    revision_id TEXT NOT NULL
);

CREATE TABLE wishlist (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    title       TEXT NOT NULL,
    igdb_id     INTEGER,
    steam_appid INTEGER,
    platform    TEXT,
    status      TEXT NOT NULL DEFAULT 'wanted',
    game_id     TEXT,
    notes       TEXT,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
);
