-- Game files updated from the dashboard, with the previous files kept for a while.
CREATE TABLE game_updates (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    game_id      TEXT NOT NULL,
    created_at   INTEGER NOT NULL,
    -- 'full' (the files became exactly the new ones) or 'patch' (copied over the old ones)
    mode         TEXT NOT NULL,
    -- What the files came from, for people: "imports/Game v1.1.zip", "an upload".
    source       TEXT NOT NULL,
    version_from TEXT,
    version_to   TEXT,
    -- The kept previous files, relative to the updates folder; NULL once deleted.
    backup_dir   TEXT,
    backup_bytes INTEGER NOT NULL DEFAULT 0,
    -- When the kept files are deleted.
    expires_at   INTEGER NOT NULL,
    -- Someone marked the update as tested: devices may install it on their own.
    tested_at    INTEGER,
    -- 'kept' (previous files kept), 'done' (they were deleted), 'restored'
    status       TEXT NOT NULL,
    -- How to put the previous files back (see `updates::Record`).
    record_json  TEXT NOT NULL
);
CREATE INDEX game_updates_game ON game_updates (game_id, created_at);
