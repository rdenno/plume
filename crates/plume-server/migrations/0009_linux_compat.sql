-- ProtonDB tiers and Steam Deck reviews, by Steam app id (shared by library games and Discover).
CREATE TABLE linux_compat (
    steam_appid       INTEGER PRIMARY KEY,
    proton_tier       TEXT,
    proton_trending   TEXT,
    proton_confidence TEXT,
    proton_reports    INTEGER,
    deck_status       TEXT,
    deck_notes_json   TEXT NOT NULL DEFAULT '[]',
    checked_at        INTEGER NOT NULL
);
