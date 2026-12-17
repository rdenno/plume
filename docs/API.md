# HTTP API reference (v1)

Base path: `/api/v1`. All bodies are JSON unless stated otherwise. Types are defined in
`crates/plume-core/src/api.rs`.

```sh
export PLUME=http://localhost:7878
export TOKEN=change-me
```

## Authentication

Send `Authorization: Bearer <token>` on every request, or `?token=<token>` (useful for cover
images and downloads in a browser). Only `GET /api/v1/info` and the dashboard `GET /` are
unauthenticated. When the server has no tokens configured, auth is disabled.

```sh
curl -H "Authorization: Bearer $TOKEN" $PLUME/api/v1/games
```

## Errors

Non-2xx responses carry an `ApiError` body:

```json
{ "code": "conflict", "message": "parent revision does not match the current head", "head": { "...": "SaveRevision" } }
```

`head` is only set for save-upload conflicts.

| `code` | HTTP | Meaning |
| --- | --- | --- |
| `unauthorized` | 401 | Missing or invalid token |
| `not_found` | 404 | Unknown game, revision, file, wishlist item or cover |
| `no_saves` | 404 | `saves/latest` for a game with no saves yet |
| `bad_request` | 400 | Invalid body, bundle, slug, header or parameter |
| `revision_mismatch` | 400 | `x-plume-revision` differs from the revision the server computed |
| `conflict` | 409 | Save upload parent is not the current head |
| `payload_too_large` | 413 | Save content exceeds `max_save_bytes` |
| `internal` | 500 | Unexpected server error |

## Endpoints

| Method | Path | Returns |
| --- | --- | --- |
| GET | `/info` | `ServerInfo` (no auth) |
| GET | `/games` | `GameInfo[]` sorted by title |
| GET | `/games/{id}` | `GameInfo` |
| GET | `/games/{id}/manifest` | `GameManifest` |
| GET | `/games/{id}/files/{path}` | raw file; `Range`/`If-Range` supported |
| GET | `/games/{id}/cover` | image, or 404 |
| GET | `/games/{id}/saves` | `SaveRevision[]`, newest first |
| GET | `/games/{id}/saves/latest` | `SaveRevision`, or 404 `no_saves` |
| GET | `/games/{id}/saves/{rev}` | bundle, `application/zstd` |
| PUT | `/games/{id}/saves` | `SaveUploadResponse` (200 or 201) |
| GET | `/wishlist` | `WishlistItem[]` |
| POST | `/wishlist` | 201 `WishlistItem` |
| PATCH | `/wishlist/{id}` | `WishlistItem` |
| DELETE | `/wishlist/{id}` | 204 |
| POST | `/library/scan` | `ScanReport` |

### Info

```sh
curl $PLUME/api/v1/info
# {"name":"Plume","version":"0.1.0","api_version":"v1","auth_required":true}
```

### Games

`GameInfo`: `id`, `title`, `version`, `total_size`, `file_count`, `manifest_hash`, `has_cover`,
`platforms` (`windows`/`linux`/`macos`, those with a launch target), `meta` (parsed `plume.toml`),
`latest_save` (a `SaveRevision` or null), `updated_at` (Unix seconds).

```sh
curl -H "Authorization: Bearer $TOKEN" $PLUME/api/v1/games/hello-plume
```

### Manifest and files

The manifest lists every file (`path`, `size`, `sha256`) plus the manifest hash. Files can only be
fetched if their path is in the manifest.

```sh
curl -H "Authorization: Bearer $TOKEN" $PLUME/api/v1/games/hello-plume/manifest
# resume a partial download from byte 1048576
curl -H "Authorization: Bearer $TOKEN" -H "Range: bytes=1048576-" \
     -o game.bin.part -C - $PLUME/api/v1/games/big-game/files/data/game.bin
```

### Cover

```sh
curl -H "Authorization: Bearer $TOKEN" -o cover.png $PLUME/api/v1/games/celeste/cover
```

### Saves

`SaveRevision`: `game_id`, `revision_id`, `parent_rev`, `device_id`, `device_name`, `created_at`,
`size_bytes` (compressed), `content_size` (uncompressed), `file_count`.

```sh
curl -H "Authorization: Bearer $TOKEN" $PLUME/api/v1/games/hello-plume/saves
curl -H "Authorization: Bearer $TOKEN" $PLUME/api/v1/games/hello-plume/saves/latest
curl -H "Authorization: Bearer $TOKEN" -o save.tar.zst \
     $PLUME/api/v1/games/hello-plume/saves/<revision_id>
```

#### Upload headers

| Header | Required | Meaning |
| --- | --- | --- |
| `x-plume-device-id` | yes | Stable device UUID |
| `x-plume-device-name` | no | Display name, e.g. `Steam Deck` |
| `x-plume-parent-rev` | no | Revision the upload was built on; absent or empty = none |
| `x-plume-revision` | no | Revision the client computed; server rejects on mismatch |
| `x-plume-force` | no | `true` = replace the head regardless of parent ("Keep Local") |

The body is the bundle (`tar.zst`) with `Content-Type: application/zstd`.

```sh
curl -X PUT -H "Authorization: Bearer $TOKEN" \
     -H "x-plume-device-id: 7c1d5e0e-0000-4000-8000-000000000001" \
     -H "x-plume-device-name: laptop" \
     -H "x-plume-parent-rev: $PARENT" \
     -H "content-type: application/zstd" \
     --data-binary @save.tar.zst $PLUME/api/v1/games/hello-plume/saves
# {"status":"created","revision":{...}}
```

Bundles must be built the Plume way (alias-prefixed entries, sorted), so use the client for real
uploads; `curl` is for debugging.

#### Save upload algorithm

1. Inspect the body with `plume_core::bundle::inspect_bundle(body, max_save_bytes)`: it validates
   every entry name, bounds the uncompressed size and computes the revision. Invalid bundle:
   400 `bad_request` (413 `payload_too_large` if over the limit). If `x-plume-revision` is present
   and differs: 400 `revision_mismatch`.
2. If the revision equals the current head: 200 `{"status":"unchanged"}`.
3. Unless `x-plume-force: true`, the parent must equal the current head (both none counts as
   equal). Otherwise 409 `conflict` with `head` set.
4. If the revision already exists in this game's history it becomes the head: 200
   `{"status":"restored"}`. Otherwise the blob and row are stored: 201 `{"status":"created"}`.
   Revisions beyond `save_retention` are pruned (never the head). `save.uploaded` webhook fires.

### Wishlist

`WishlistItem`: `id`, `title`, `igdb_id`, `steam_appid`, `platform`, `status`
(`wanted` | `downloading` | `available`), `game_id`, `notes`, `created_at`, `updated_at`.

```sh
curl -X POST -H "Authorization: Bearer $TOKEN" -H "content-type: application/json" \
     -d '{"title":"Celeste","igdb_id":26226,"steam_appid":504230,"platform":"windows"}' \
     $PLUME/api/v1/wishlist

curl -X PATCH -H "Authorization: Bearer $TOKEN" -H "content-type: application/json" \
     -d '{"status":"downloading"}' $PLUME/api/v1/wishlist/1

curl -X DELETE -H "Authorization: Bearer $TOKEN" $PLUME/api/v1/wishlist/1
```

`POST` accepts `title` (required), `igdb_id`, `steam_appid`, `platform`, `notes`. `PATCH` accepts
`title`, `status`, `game_id`, `notes`. Events: `wishlist.added`, `wishlist.updated`,
`wishlist.removed`.

### Library scan

Runs an incremental scan synchronously.

```sh
curl -X POST -H "Authorization: Bearer $TOKEN" $PLUME/api/v1/library/scan
# {"added":["celeste"],"updated":[],"removed":[],"unchanged":3,
#  "wishlist_fulfilled":[1],"errors":[],"duration_ms":42}
```

`errors` holds per-game problems (`slug: message`), e.g. an invalid `plume.toml`. Wishlist items in
`wanted`/`downloading` become `available` (with `game_id`) when a game matches by `igdb_id`,
`steam_appid`, slug or normalised title (lowercase alphanumerics only).

## Webhooks

Configure in the server TOML (see [SELF_HOSTING.md](SELF_HOSTING.md)):

```toml
[[webhooks]]
url = "http://bridge:8080/plume"
events = ["wishlist.added"]   # empty or omitted = all events
secret = "hmac-secret"        # optional
```

Delivery is `POST` with a JSON `WebhookPayload` body, 10 s timeout, fire-and-forget with up to 3
retries and backoff. Make receivers idempotent.

| Header | Value |
| --- | --- |
| `x-plume-event` | event name |
| `x-plume-signature` | `sha256=<hex>`; HMAC-SHA256 of the raw body with `secret` (only when a secret is set) |
| `content-type` | `application/json` |

```json
{ "event": "wishlist.added", "timestamp": 1760000000,
  "data": { "id": 7, "title": "Celeste", "igdb_id": 26226, "status": "wanted" } }
```

Events: `wishlist.added`, `wishlist.removed`, `wishlist.updated`, `library.game_added`,
`library.game_updated`, `library.game_removed`, `save.uploaded`. See
[INTEGRATIONS.md](INTEGRATIONS.md) for what `data` contains per event.

### Verifying the signature

Always compute the HMAC over the raw request bytes, before any JSON parsing, and compare in
constant time.

Python:

```python
import hmac, hashlib

def verify(secret: bytes, body: bytes, header: str) -> bool:
    expected = "sha256=" + hmac.new(secret, body, hashlib.sha256).hexdigest()
    return hmac.compare_digest(expected, header or "")
```

Shell (for testing):

```sh
body='{"event":"wishlist.added","timestamp":1,"data":{}}'
sig="sha256=$(printf '%s' "$body" | openssl dgst -sha256 -hmac 'hmac-secret' -hex | sed 's/^.* //')"
curl -X POST -H "x-plume-event: wishlist.added" -H "x-plume-signature: $sig" \
     -H "content-type: application/json" -d "$body" http://localhost:8080/plume
```
