-- Play time and achievements (docs/CONTRACTS.md §6).

-- Append-only play session log; ids are client-generated so uploads are idempotent.
CREATE TABLE play_sessions (
    id          TEXT PRIMARY KEY,
    game_id     TEXT NOT NULL,
    device_id   TEXT NOT NULL,
    device_name TEXT,
    platform    TEXT NOT NULL,              -- windows | linux | macos | proton
    started_at  INTEGER NOT NULL,
    ended_at    INTEGER NOT NULL,
    secs        INTEGER NOT NULL,
    received_at INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX play_sessions_game ON play_sessions (game_id, ended_at);

-- Heartbeats of running sessions (one row per game and device).
CREATE TABLE now_playing (
    game_id      TEXT NOT NULL,
    device_id    TEXT NOT NULL,
    device_name  TEXT,
    platform     TEXT NOT NULL,
    session_id   TEXT NOT NULL,
    started_at   INTEGER NOT NULL,
    secs         INTEGER NOT NULL,
    heartbeat_at INTEGER NOT NULL,
    PRIMARY KEY (game_id, device_id)
);

-- Achievement/stat definitions from the library (.plume override, steam_settings) or a client.
CREATE TABLE achievement_schemas (
    game_id     TEXT PRIMARY KEY,
    origin      TEXT NOT NULL,              -- override | library | client
    schema_json TEXT NOT NULL,              -- plume_core::achievements::AchievementSchema
    total       INTEGER NOT NULL DEFAULT 0,
    updated_at  INTEGER NOT NULL DEFAULT 0
);

-- Steam's public global unlock percentages (rarity; names-only schema for Galaxy builds).
CREATE TABLE achievement_rarity (
    game_id          TEXT PRIMARY KEY,
    steam_appid      INTEGER NOT NULL,
    percentages_json TEXT NOT NULL DEFAULT '[]',
    total            INTEGER NOT NULL DEFAULT 0,
    fetched_at       INTEGER NOT NULL DEFAULT 0,
    error            TEXT
);

CREATE TABLE achievement_unlocks (
    game_id     TEXT NOT NULL,
    key         TEXT NOT NULL,
    unlocked_at INTEGER NOT NULL,
    device_id   TEXT,
    received_at INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (game_id, key)
);

CREATE TABLE game_stats (
    game_id    TEXT NOT NULL,
    key        TEXT NOT NULL,
    value      REAL NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (game_id, key)
);

-- Achievement SDKs found by launch detection (plume_core::achievements::SdkDetection).
ALTER TABLE game_launch ADD COLUMN achievement_sdk TEXT NOT NULL DEFAULT 'none';
ALTER TABLE game_launch ADD COLUMN achievements_json TEXT NOT NULL DEFAULT '{}';
