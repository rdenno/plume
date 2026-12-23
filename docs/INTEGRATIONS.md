# Integrations (Questarr and other downloaders)

Plume does not search for or download games. It is the downstream target: a downloader tells
Plume what is wanted, and tells it when a finished build is in place.

```text
Questarr / script  --POST /wishlist-->  Plume        (status: wanted)
Questarr / script  <--webhook----------  Plume        (wishlist.added)
Questarr           --PATCH /wishlist/N-> Plume        (status: downloading)
post-processing    --move build to /games/<slug>/
post-processing    --POST /library/scan-> Plume       (fulfilled item leaves the wishlist, wishlist_fulfilled=[N])
```

All calls need `Authorization: Bearer <token>` (see [API.md](API.md)).

## Wishlist endpoints

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/api/v1/wishlist` | List items |
| POST | `/api/v1/wishlist` | Add `{title, igdb_id?, steam_appid?, gog_id?, platform?, notes?, cover_url?, store_url?}` |
| POST | `/api/v1/discover/items/{key}/wishlist` | Add a Discover item (`gog:<id>` / `steam:<id>`) with its ids, cover and store URL; idempotent |
| PATCH | `/api/v1/wishlist/{id}` | Update `title`, `status`, `game_id`, `notes` |
| DELETE | `/api/v1/wishlist/{id}` | Remove |
| POST | `/api/v1/library/scan` | Rescan now; fulfils matching items |

Status values: `wanted`, `downloading`, `available`. A scan fulfils matching `wanted`/`downloading`
items: they leave the wishlist, and the `wishlist.removed` webhook carries each as `available` with
its `game_id` (an item still marked `available` is removed on the next scan). Matching order: `igdb_id`, `steam_appid`, `gog_id`, slug, then the
normalised title (lowercase letters and digits only: `"Hollow Knight: Silksong"` matches
`hollowknightsilksong`). To make matching reliable, put `igdb_id`/`steam_appid` in the game's
`plume.toml` and send them when adding wishlist items.

## Progress

A downloader can tell Plume what it is doing, and clients show it on the wishlist item or the
game (a bar with percentage and time left, or a short status):

| Method | Path | Purpose |
| --- | --- | --- |
| PUT | `/api/v1/wishlist/{id}/progress` | Report progress for a wishlist item |
| DELETE | `/api/v1/wishlist/{id}/progress` | Clear it |
| PUT | `/api/v1/games/{id}/progress` | Report progress for a library game (an update on its way) |
| DELETE | `/api/v1/games/{id}/progress` | Clear it |

Body: `{stage, percent?, eta_secs?, detail?, source?}`. `stage` is one of `searching`,
`needs_attention`, `not_found`, `queued`, `downloading`, `paused`, `importing`,
`update_available`, `failed`; `percent` is 0-100, `detail` a short text (release name, error),
`source` who reports it (`questarr`). It shows up as `progress` on `WishlistItem` and as
`acquisition` on `GameInfo`. A report not refreshed for 30 minutes is no longer shown, so send it
again while it applies (the bridge does every 20 seconds while it changes, at least every 5
minutes otherwise). Progress of an item is not shown once it is `available`; a fulfilled item leaves the wishlist.

## Webhook events

Configure receivers in the server config ([SELF_HOSTING.md](SELF_HOSTING.md)), or let an
integration register its own at runtime:

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/api/v1/webhooks` | List receivers (`source` is `config` or `api`; secrets are never returned) |
| PUT | `/api/v1/webhooks/{name}` | Register or replace `{url, events?, secret?}` under a name (letters, digits, `-`, `_`, `.`) |
| DELETE | `/api/v1/webhooks/{name}` | Remove a registered receiver |

Registered receivers are kept in the database. When one has the same URL as a `[[webhooks]]`
entry of the config file, only the registered one gets the event (with its secret). Events:

| Event | Fired when | `data` |
| --- | --- | --- |
| `wishlist.added` | `POST /wishlist` | the `WishlistItem` |
| `wishlist.updated` | `PATCH /wishlist/{id}` (including scan fulfilment) | the `WishlistItem` |
| `wishlist.removed` | `DELETE /wishlist/{id}` | the removed `WishlistItem` |
| `library.game_added` | scan finds a new game directory | `{game_id, title, version, manifest_hash}` |
| `library.game_updated` | scan finds a changed manifest | `{game_id, title, version, manifest_hash}` |
| `library.game_removed` | game directory disappeared (and stayed away for `settle_secs`), or the game was deleted from the dashboard | `{game_id, deleted}`; `deleted` is `true` for a dashboard delete, which also carries `title` and `library_paths` (the top-level library entries deleted) |
| `library.unpack_failed` | a game's archive or installer could not be unpacked | `{game_id, title, status, message, library_paths}`: `status` is `unsupported` (Plume has no way to unpack it, such as an installer of an unknown kind) or `failed` (a damaged archive, a full disk, ...); `library_paths` are the top-level library entries the game came from |
| `metadata.updated` | metadata and art were fetched or re-matched for a game (automatic fetch, `metadata/match`, `metadata/refresh`) | `{game_id, source, title}`: `source` is `igdb` or `steam` |
| `save.uploaded` | a save revision was created or restored | `{game_id, revision, status}`: `revision` is the `SaveRevision`, `status` is `created` or `restored` |
| `playtime.session` | a client uploaded a finished play session (once per session) | `{game_id, device_id, device_name, platform, secs, ended_at, total_secs}`: `total_secs` is the game's new total across devices |
| `achievement.unlocked` | a client reported achievements unlocked for the first time | `{game_id, keys, names}`: API names and display names, in the same order |

Envelope, headers, signature verification and retry behaviour: [API.md](API.md#webhooks).

Items added from the Discover page (`wishlist.added` fires for them too) carry `gog_id`,
`cover_url` and `store_url`, so a downloader can tell which store product was meant. The `gog_id`
of a library game is learned automatically from its `goggame-<id>.info` file, so a GOG build
fulfils the wishlist item without any `plume.toml`.

## Post-processing script

Since Plume now unpacks archives and installers and detects launch targets itself, the simplest
post-processing step is to move the finished download into the library as is (a folder, a `.zip`,
a GOG `setup_*.exe` + `.bin` parts, ...) and call `POST /library/scan`. The script below is still
useful when you want an explicit `plume.toml`.

Moves a finished download into the library, writes a minimal `plume.toml`, and asks Plume to
rescan. Usage: `plume-import.sh <download-dir> "<Title>" <exe-relative-path> [igdb_id]`.

```bash
#!/usr/bin/env bash
# plume-import.sh: import a finished DRM-free build into a Plume library.
set -euo pipefail

SRC=${1:?download dir}
TITLE=${2:?title}
EXE=${3:?exe relative to the build, e.g. Game.exe}
IGDB=${4:-}

GAMES_DIR=${PLUME_GAMES_DIR:-/games}
PLUME_URL=${PLUME_URL:-http://localhost:7878}
PLUME_TOKEN=${PLUME_TOKEN:?set PLUME_TOKEN}

# slug: lowercase, non-alphanumerics -> '-', trimmed
SLUG=$(printf '%s' "$TITLE" | tr '[:upper:]' '[:lower:]' | sed -E 's/[^a-z0-9]+/-/g; s/^-+|-+$//g')
DEST="$GAMES_DIR/$SLUG"

[ -e "$DEST" ] && { echo "$DEST already exists" >&2; exit 1; }
mkdir -p "$GAMES_DIR"
mv "$SRC" "$DEST"
[ -f "$DEST/$EXE" ] || { echo "warning: $EXE not found in $DEST" >&2; }

# only write plume.toml if the build did not ship one
if [ ! -f "$DEST/plume.toml" ]; then
  {
    printf 'title = "%s"\n' "$TITLE"
    [ -n "$IGDB" ] && printf 'igdb_id = %s\n' "$IGDB"
    printf '\n[launch.windows]\nexe = "%s"\n' "$EXE"
  } > "$DEST/plume.toml"
fi

curl -fsS -X POST -H "Authorization: Bearer $PLUME_TOKEN" "$PLUME_URL/api/v1/library/scan"
echo
```

For a native Linux build replace `[launch.windows]` with `[launch.linux]`. No `[saves]` section is
needed: the server matches the game against the Ludusavi manifest and clients detect saves for
unknown games ([SAVE_SYNC.md](SAVE_SYNC.md#finding-save-locations-automatic)). Likewise the server
fetches description, genres and art itself after the scan (`metadata.updated` fires when done); an
`igdb_id` / `steam_appid` in `plume.toml` makes that match exact. See
[SELF_HOSTING.md](SELF_HOSTING.md#plumetoml-reference).

To mark an item as downloading when the download starts:

```sh
curl -X PATCH -H "Authorization: Bearer $PLUME_TOKEN" -H 'content-type: application/json' \
     -d '{"status":"downloading"}' "$PLUME_URL/api/v1/wishlist/$ITEM_ID"
```

## Ready-made Questarr bridge

[`contrib/plume-questarr`](../contrib/plume-questarr/README.md) is an optional, separate program
that sends `wanted` wishlist items to Questarr and, on Questarr's `download.completed` /
`download.failed` webhooks, updates wishlist items and triggers library scans. Neither project
depends on the other. Removals are not mirrored (Questarr's import never deletes).

Setting up the whole chain (Questarr version, shared library folder, Questarr import and
downloader settings, webhooks, networking between containers) and the problems to expect:
[QUESTARR.md](QUESTARR.md).

## Minimal webhook receiver

Python, standard library only. It verifies the signature and starts a search for newly wishlisted
games (replace `handle_added`).

```python
#!/usr/bin/env python3
import hashlib, hmac, json, os
from http.server import BaseHTTPRequestHandler, HTTPServer

SECRET = os.environ["PLUME_WEBHOOK_SECRET"].encode()

def handle_added(item):
    print("wanted:", item["title"], item.get("igdb_id"))   # call Questarr here

class Hook(BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("content-length", 0)))
        want = "sha256=" + hmac.new(SECRET, body, hashlib.sha256).hexdigest()
        if not hmac.compare_digest(want, self.headers.get("x-plume-signature", "")):
            self.send_response(401); self.end_headers(); return
        event = json.loads(body)
        if event["event"] == "wishlist.added":
            handle_added(event["data"])
        self.send_response(204); self.end_headers()

HTTPServer(("0.0.0.0", 8080), Hook).serve_forever()
```

Server config for it:

```toml
[[webhooks]]
url = "http://questarr-bridge:8080/plume"
events = ["wishlist.added", "wishlist.removed"]
secret = "hmac-secret"
```

Deliveries are retried up to 3 times when the receiver returns non-2xx, so reply quickly and make
handlers idempotent.
