-- Archives / installers that the server unpacks into games (docs/CONTRACTS.md §5.3).
CREATE TABLE unpack_jobs (
    slug                 TEXT PRIMARY KEY,
    kind                 TEXT NOT NULL,              -- archive | installer
    files_json           TEXT NOT NULL,              -- every source file, relative to the library root
    primaries_json       TEXT NOT NULL,              -- files that are actually unpacked, in order
    fingerprint          TEXT NOT NULL,              -- hash of source names + sizes + mtimes
    status               TEXT NOT NULL,              -- pending | unpacking | ready | failed | unsupported
    message              TEXT,
    unpacked_fingerprint TEXT,                       -- fingerprint of the content currently unpacked
    source_deleted       INTEGER NOT NULL DEFAULT 0, -- sources removed after unpacking (delete_source_after)
    updated_at           INTEGER NOT NULL DEFAULT 0
);

-- Launch targets chosen by a user (POST /games/{id}/launch); survive rescans.
CREATE TABLE launch_pins (
    game_id     TEXT NOT NULL,
    platform    TEXT NOT NULL,
    exe         TEXT NOT NULL,
    args_json   TEXT NOT NULL DEFAULT '[]',
    working_dir TEXT,
    updated_at  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (game_id, platform)
);

-- Output of plume_core::launch_detect per game.
CREATE TABLE game_launch (
    game_id         TEXT PRIMARY KEY,
    launch_json     TEXT NOT NULL DEFAULT '{}',   -- plume_core::meta::LaunchConfig
    sources_json    TEXT NOT NULL DEFAULT '{}',   -- plume_core::api::LaunchSources
    candidates_json TEXT NOT NULL DEFAULT '[]',   -- Vec<LaunchCandidate>
    gog_id          INTEGER,                      -- from goggame-<id>.info
    steam_appid     INTEGER,                      -- from steam_appid.txt
    ludusavi_name   TEXT,                         -- entry whose launch list was used
    detected_at     INTEGER NOT NULL DEFAULT 0
);
