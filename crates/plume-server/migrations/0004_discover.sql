-- Discover: response cache (stale-while-revalidate) and richer wishlist rows.
CREATE TABLE discover_cache (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,       -- JSON
    fetched_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
);

ALTER TABLE wishlist ADD COLUMN gog_id    INTEGER;
ALTER TABLE wishlist ADD COLUMN cover_url TEXT;
ALTER TABLE wishlist ADD COLUMN store_url TEXT;
