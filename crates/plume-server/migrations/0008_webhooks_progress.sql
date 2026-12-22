-- Webhook receivers registered at runtime (PUT /api/v1/webhooks/{name}), next to plume.toml's.
-- An integration such as the Questarr bridge registers itself, so nobody copies URLs and secrets.
CREATE TABLE webhooks (
    name        TEXT PRIMARY KEY,
    url         TEXT NOT NULL,
    events_json TEXT NOT NULL DEFAULT '[]',
    secret      TEXT,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
);

-- What an acquisition tool is doing for a wishlist item or a library game (searching,
-- downloading 43 %, importing, an update on its way). Reported by the tool, shown by clients.
-- `target` is `wishlist:<id>` or `game:<id>`.
CREATE TABLE acquisition_progress (
    target      TEXT PRIMARY KEY,
    stage       TEXT NOT NULL,
    percent     REAL,
    eta_secs    INTEGER,
    detail      TEXT,
    source      TEXT,
    updated_at  INTEGER NOT NULL
);
