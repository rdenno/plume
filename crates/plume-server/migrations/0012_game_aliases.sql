-- A save-only game taken over by a library game with another id (same Steam/IGDB/GOG id or
-- title): its old id, so devices that synced it under that id follow it to the new one.
CREATE TABLE game_aliases (
    old_id     TEXT PRIMARY KEY,
    game_id    TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX game_aliases_game ON game_aliases (game_id);
