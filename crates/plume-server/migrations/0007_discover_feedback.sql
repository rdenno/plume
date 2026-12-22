-- Discover feedback ("Not interested" / "More like this"), the taste signals besides the library.
-- `key` is a DiscoverItem key; title and genres are kept so the signal survives cache refreshes.
CREATE TABLE discover_feedback (
    key         TEXT PRIMARY KEY,
    kind        TEXT NOT NULL CHECK (kind IN ('not_interested', 'more_like_this')),
    title       TEXT NOT NULL DEFAULT '',
    genres_json TEXT NOT NULL DEFAULT '[]',
    created_at  INTEGER NOT NULL
);
