-- Online metadata + art per game. `pin_*` survive re-scans and refreshes ("fix match").
CREATE TABLE game_metadata (
    game_id         TEXT PRIMARY KEY,
    metadata_json   TEXT,                       -- plume_core::api::GameMetadata, NULL = no match
    art_json        TEXT NOT NULL DEFAULT '{}', -- {"cover":"cover.jpg",...,"screenshots":[urls]}
    pin_igdb_id     INTEGER,
    pin_steam_appid INTEGER,
    pin_search      TEXT,
    fetched_at      INTEGER NOT NULL DEFAULT 0,
    attempted_at    INTEGER NOT NULL DEFAULT 0
);

-- Result of matching a game against the Ludusavi manifest (templates per platform).
CREATE TABLE game_save_paths (
    game_id       TEXT PRIMARY KEY,
    ludusavi_name TEXT,
    steam_appid   INTEGER,                      -- Steam id the Ludusavi entry carries
    windows_json  TEXT NOT NULL DEFAULT '[]',
    linux_json    TEXT NOT NULL DEFAULT '[]',
    macos_json    TEXT NOT NULL DEFAULT '[]',
    updated_at    INTEGER NOT NULL DEFAULT 0
);

-- Templates reported by clients that watched a play session.
CREATE TABLE detected_save_paths (
    game_id        TEXT NOT NULL,
    platform       TEXT NOT NULL,
    templates_json TEXT NOT NULL,
    updated_at     INTEGER NOT NULL,
    PRIMARY KEY (game_id, platform)
);
