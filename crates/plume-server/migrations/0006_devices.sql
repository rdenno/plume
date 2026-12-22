-- Devices that report to the server, and the installs/uninstalls queued for them.
CREATE TABLE devices (
    id               TEXT PRIMARY KEY,
    name             TEXT NOT NULL,
    platform         TEXT NOT NULL,       -- windows | linux | macos | android
    accepts_commands INTEGER NOT NULL DEFAULT 0,
    installed_json   TEXT NOT NULL DEFAULT '[]',
    free_bytes       INTEGER,
    last_seen_at     INTEGER NOT NULL
);

-- AUTOINCREMENT: an id is never reused, so a late update cannot hit a newer command.
CREATE TABLE device_commands (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    device_id  TEXT NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
    action     TEXT NOT NULL,             -- install | uninstall
    game_id    TEXT NOT NULL,
    status     TEXT NOT NULL,             -- pending | running | done | failed | cancelled
    message    TEXT,
    progress   REAL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX device_commands_device ON device_commands (device_id, status);
