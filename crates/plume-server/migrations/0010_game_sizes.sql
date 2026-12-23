-- Expected game sizes by store id ("steam:<appid>", "gog:<product id>"), shared by Discover, the
-- wishlist and unpack progress. A row without `bytes` means the store was asked and did not know.
CREATE TABLE game_sizes (
    key            TEXT PRIMARY KEY,
    kind           TEXT,
    bytes          INTEGER,
    download_bytes INTEGER,
    dlc_bytes      INTEGER,
    -- 1 when a better source did not answer: looked up again sooner.
    partial        INTEGER NOT NULL DEFAULT 0,
    checked_at     INTEGER NOT NULL
);
