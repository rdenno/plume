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
| `not_found` | 404 | Unknown game, revision, file, wishlist item or art; no metadata found for a match |
| `no_saves` | 404 | `saves/latest` for a game with no saves yet |
| `bad_request` | 400 | Invalid body, bundle, slug, header or parameter |
| `revision_mismatch` | 400 | `x-plume-revision` differs from the revision the server computed |
| `conflict` | 409 | Save upload parent is not the current head |
| `invalid_state` | 409 | A device command cannot make that status change; a save-only game has no files to install (`manifest`, install commands) or its id is taken |
| `not_ready` | 409 | The game comes from an archive/installer that is not unpacked yet (`pending`, `unpacking`, `failed`, `unsupported`); returned by `manifest` and `files`. `message` has the status and reason |
| `payload_too_large` | 413 | Save content exceeds `max_save_bytes` |
| `internal` | 500 | Unexpected server error |

## Endpoints

| Method | Path | Returns |
| --- | --- | --- |
| GET | `/info` | `ServerInfo` (no auth) |
| GET | `/games` | `GameInfo[]` sorted by title |
| GET | `/games/{id}` | `GameInfo` |
| DELETE | `/games/{id}` | `ScanReport` (deletes the game's folder, its archive/installer files and its unpacked copy, then rescans; `409` unless `manage_library` is on). For a save-only game: forgets it, as below |
| POST | `/save-only-games` | 201 `GameInfo` with `save_only: true` (body `{title, steam_appid?, igdb_id?}`; `409` when the game is in the library already) |
| DELETE | `/save-only-games/{id}` | 204 (forget a save-only game; its save history stays; `409` for a library game) |
| GET | `/games/{id}/manifest` | `GameManifest` |
| GET | `/games/{id}/files/{path}` | raw file; `Range`/`If-Range` supported |
| GET | `/games/{id}/cover` | image (alias of `art/cover`), or 404 |
| GET | `/games/{id}/art/{kind}` | image for `cover`, `hero`, `logo` or `header`, or 404 |
| POST | `/games/{id}/save-paths/detected` | 204 (client-detected save templates) |
| GET | `/games/{id}/launch/candidates` | `LaunchCandidate[]`, best first |
| POST | `/games/{id}/launch` | `GameInfo` (pin a launch executable) |
| DELETE | `/games/{id}/launch/{platform}` | `GameInfo` (remove the pin) |
| GET | `/metadata/search?q=` | `MetadataCandidate[]` |
| POST | `/games/{id}/metadata/match` | `GameInfo` (pin a metadata match) |
| POST | `/games/{id}/metadata/refresh` | `GameInfo` (refetch metadata and art) |
| POST | `/games/{id}/compat/refresh` | `LinuxCompat` (look the ProtonDB tier and Steam Deck review up now; `400` without a Steam app id) |
| GET | `/games/{id}/saves` | `SaveRevision[]`, newest first |
| GET | `/games/{id}/saves/latest` | `SaveRevision`, or 404 `no_saves` |
| GET | `/games/{id}/saves/{rev}` | bundle, `application/zstd` |
| PUT | `/games/{id}/saves` | `SaveUploadResponse` (200 or 201) |
| GET | `/games/{id}/playtime` | `Playtime` (totals, per device, per platform, recent sessions) |
| POST | `/games/{id}/playtime/sessions` | `PlaytimeSummary` (upload finished sessions) |
| PUT | `/games/{id}/playtime/now` | 204 ("now playing" heartbeat) |
| DELETE | `/games/{id}/playtime/now` | 204 (clear this device's heartbeat) |
| GET | `/games/{id}/achievements` | `GameAchievements` (SDK, definitions, progress) |
| POST | `/games/{id}/achievements` | `GameAchievements` (merge captured progress) |
| GET | `/games/{id}/achievements/{key}/icon` | image, 307 redirect, or 404 |
| GET | `/discover` | `DiscoverHome` (store front page) |
| GET | `/discover/browse` | `BrowsePage` |
| GET | `/discover/categories` | `DiscoverCategory[]` |
| GET | `/discover/items/{key}` | `DiscoverDetail` |
| POST | `/discover/items/{key}/wishlist` | `WishlistItem` (201 new, 200 existing) |
| PUT | `/discover/items/{key}/feedback` | `{kind: "not_interested"\|"more_like_this", title, genres}` -> `DiscoverFeedback` (replaces earlier feedback) |
| DELETE | `/discover/items/{key}/feedback` | 204 (undo) |
| GET | `/discover/feedback` | `DiscoverFeedback[]`, newest first |
| GET | `/wishlist` | `WishlistItem[]` |
| POST | `/wishlist` | 201 `WishlistItem` |
| PATCH | `/wishlist/{id}` | `WishlistItem` |
| DELETE | `/wishlist/{id}` | 204 |
| POST | `/library/scan` | `ScanReport` |
| GET | `/devices` | `Device[]` sorted by name |
| PUT | `/devices/{device_id}` | `Device` (heartbeat) |
| DELETE | `/devices/{device_id}` | 204 |
| POST | `/devices/{device_id}/commands` | `DeviceCommand` (201 new, 200 existing) |
| PATCH | `/devices/{device_id}/commands/{cmd_id}` | `DeviceCommand` |
| DELETE | `/devices/{device_id}/commands/{cmd_id}` | 204 |

### Info

```sh
curl $PLUME/api/v1/info
# {"name":"Plume","version":"0.1.0","api_version":"v1","auth_required":true}
```

### Games

`GameInfo`: `id`, `title`, `version`, `total_size`, `file_count`, `manifest_hash`, `has_cover`
(same as `art.cover`), `platforms` (`windows`/`linux`/`macos`, those with a launch target), `meta`
(parsed `plume.toml`, with empty fields filled from `metadata`), `latest_save` (a `SaveRevision` or
null), `art`, `metadata`, `save_paths`, `launch_sources`, `source`, `updated_at` (Unix seconds).

- `art`: `{cover, hero, logo, header: bool, screenshots: string[]}`. The booleans say which
  images can be fetched from `/games/{id}/art/{kind}`; `screenshots` are remote URLs (not proxied).
- `metadata`: null until a provider matched the game, else `{source: "igdb"|"steam"|"manual",
  title, igdb_id, steam_appid, summary, genres[], developers[], publishers[], release_year,
  rating (0-100), website, fetched_at}`.
- `save_paths`: `{source: "manifest"|"ludusavi"|"detected"|"none", ludusavi_name, windows[],
  linux[], macos[]}`: the effective Ludusavi-style templates the client should sync, decided per
  platform (priority `plume.toml` > Ludusavi > client-detected; see
  [SAVE_SYNC.md](SAVE_SYNC.md#finding-save-locations-automatic)). `source` is that of the first
  platform with templates; `ludusavi_name` is set when any platform came from Ludusavi.
- `launch_sources`: `{windows, linux, macos}`, each one of `manifest` (`plume.toml`), `pinned`,
  `gog`, `ludusavi`, `detected` (heuristics) or `none`. Says where the matching entry of
  `meta.launch` came from. `meta.launch` itself is already filled with the effective target per
  platform, so clients launch with no configuration. See
  [SELF_HOSTING.md](SELF_HOSTING.md#launch-detection).
- `source`: how the game arrived: `{kind: "directory"|"archive"|"installer", files[], status:
  "ready"|"pending"|"unpacking"|"failed"|"unsupported", message, progress}`. `files` are the archive or
  installer files relative to the library root (empty for plain folders). Only `ready` games can
  be installed; `manifest` and `files` answer `409 not_ready` otherwise. `progress` is only there
  while `unpacking`: `{phase: "unpacking"|"installing", percent, estimated, bytes_done,
  bytes_total}`, for the current step. `percent` (0-99) and `bytes_total` are `null` when the
  final size is not known; `estimated` means `bytes_total` was not read from the archive (for an
  installer it is the size the game's store gives).

```sh
curl -H "Authorization: Bearer $TOKEN" $PLUME/api/v1/games/hello-plume
```

### Manifest and files

For games that are still being unpacked (or failed/unsupported) both routes return `409`
`not_ready`.

The manifest lists every file (`path`, `size`, `sha256`) plus the manifest hash. Files can only be
fetched if their path is in the manifest.

```sh
curl -H "Authorization: Bearer $TOKEN" $PLUME/api/v1/games/hello-plume/manifest
# resume a partial download from byte 1048576
curl -H "Authorization: Bearer $TOKEN" -H "Range: bytes=1048576-" \
     -o game.bin.part -C - $PLUME/api/v1/games/big-game/files/data/game.bin
```

### Art

`kind` is `cover` (portrait), `hero` (wide background), `logo` (transparent) or `header`
(landscape capsule). A file in the game's `.plume/` directory (`<kind>.png|jpg|jpeg|webp`) is
served in preference to downloaded art. Responses carry `Cache-Control: public, max-age=86400`;
404 `not_found` when the game has no art of that kind (or `kind` is unknown).

```sh
curl -H "Authorization: Bearer $TOKEN" -o cover.png $PLUME/api/v1/games/celeste/art/cover
curl -H "Authorization: Bearer $TOKEN" -o hero.jpg  "$PLUME/api/v1/games/celeste/art/hero"
curl -H "Authorization: Bearer $TOKEN" -o cover.png $PLUME/api/v1/games/celeste/cover   # alias
```

### Launch targets

Detection is automatic (`plume.toml` > pinned > GOG > Ludusavi > heuristics). `LaunchCandidate`:
`platform`, `exe` (relative to the game root), `args`, `working_dir`, `source` (`gog`, `ludusavi`
or `detected`), `score` (higher is better) and `reason`.

```sh
curl -H "Authorization: Bearer $TOKEN" $PLUME/api/v1/games/hollow-knight/launch/candidates
# (illustrative values)
# [{"platform":"windows","exe":"Hollow Knight.exe","args":[],"working_dir":null,
#   "source":"detected","score":300.0,"reason":"Windows executable, matches title, Unity layout, PE executable"}, ...]
```

Pin an executable for one platform (`LaunchPin`: `platform`, `exe`, optional `args`, optional
`working_dir`). `exe` must be a file of the game's manifest (and `working_dir` a valid relative
path), at most 64 args of at most 4096 bytes each, otherwise 400 `bad_request`. Returns the updated
`GameInfo` (`launch_sources.<platform>` is `pinned`). Pins survive rescans and are overridden only
by `plume.toml`. Unpin with `DELETE` (platform: `windows`, `linux` or `macos`).

```sh
curl -X POST -H "Authorization: Bearer $TOKEN" -H "content-type: application/json" \
     -d '{"platform":"windows","exe":"Bin/Game64.exe","args":["-windowed"]}' \
     $PLUME/api/v1/games/hollow-knight/launch
curl -X DELETE -H "Authorization: Bearer $TOKEN" $PLUME/api/v1/games/hollow-knight/launch/windows
```

### Metadata and art

Server-side metadata (IGDB when configured, Steam otherwise or as a fallback; see
[SELF_HOSTING.md](SELF_HOSTING.md#metadata-and-art)). These routes return 400 `bad_request`
("online metadata is disabled") when `[metadata]` is off or has no provider.

Search candidates (up to 8 per provider, IGDB first). `MetadataCandidate`: `source`, `title`,
`igdb_id`, `steam_appid`, `release_year`, `cover_url`.

```sh
curl -G -H "Authorization: Bearer $TOKEN" --data-urlencode "q=celeste" \
     $PLUME/api/v1/metadata/search
# [{"source":"igdb","title":"Celeste","igdb_id":26226,"steam_appid":504230,
#   "release_year":2018,"cover_url":"https://images.igdb.com/..."}, ...]
```

Pin the match of a game and refetch its metadata and art synchronously. Send exactly one of
`igdb_id`, `steam_appid` or `search` (a title to search instead of the game's own; the first hit is
taken without the automatic similarity check), otherwise 400. Returns the updated `GameInfo`, or
404 when the game is unknown or the provider has nothing for that match. The pin survives
rescans. Fires `metadata.updated`.

```sh
curl -X POST -H "Authorization: Bearer $TOKEN" -H "content-type: application/json" \
     -d '{"igdb_id":26226}' $PLUME/api/v1/games/celeste/metadata/match
curl -X POST -H "Authorization: Bearer $TOKEN" -H "content-type: application/json" \
     -d '{"steam_appid":504230}' $PLUME/api/v1/games/celeste/metadata/match
curl -X POST -H "Authorization: Bearer $TOKEN" -H "content-type: application/json" \
     -d '{"search":"Celeste"}' $PLUME/api/v1/games/celeste/metadata/match
```

Refetch using the stored match (or the automatic lookup if none). Returns `GameInfo`; `metadata` is
still null if nothing was found.

```sh
curl -X POST -H "Authorization: Bearer $TOKEN" $PLUME/api/v1/games/celeste/metadata/refresh
```

### Detected save paths

Clients report save templates they derived by diffing folders around a play session (for games
Ludusavi does not know). The body is a `DetectedSavePaths`: `platform` (`windows` for Proton runs)
and `templates`. A report replaces the previous one for that game and platform; an empty list
clears it. Templates must start with `<base>`, `<home>`, `<win...>` or `<xdg...>`, must not
contain `..`, at most 64 per request, otherwise 400. Answer: 204. They show up in
`GameInfo.save_paths` (`source: "detected"`) unless `plume.toml` or Ludusavi already provide that
platform.

```sh
curl -X POST -H "Authorization: Bearer $TOKEN" -H "content-type: application/json" \
     -d '{"platform":"windows","templates":["<winAppData>/Studio/Game"]}' \
     $PLUME/api/v1/games/some-game/save-paths/detected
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

### Play time

Clients upload finished sessions; the server only adds them up. Session ids are client
UUIDs, so re-uploading is harmless.

```sh
curl -s -X POST -H "$AUTH" -H 'content-type: application/json' \
  "$PLUME/api/v1/games/celeste/playtime/sessions" -d '[{"id":"3f0c…","device_id":"deck-1",
  "device_name":"Steam Deck","platform":"proton","started_at":1760000000,
  "ended_at":1760003600,"secs":3540}]'
# {"total_secs":3540,"last_two_weeks_secs":3540,"last_played_at":1760003600,"sessions":1,"now_playing":[]}

curl -s -H "$AUTH" "$PLUME/api/v1/games/celeste/playtime"
# {"total_secs":…,"by_device":[{"device_id":"deck-1","device_name":"Steam Deck","total_secs":3540,…}],
#  "by_platform":{"proton":3540},"recent":[…]}
```

`PUT /playtime/now` takes a `NowPlaying` (`session_id`, `device_id`, `device_name`,
`platform`, `started_at`, `secs`); heartbeats older than 180 s are dropped from
`now_playing`. `DELETE /playtime/now` reads the device from `x-plume-device-id`. Every
`GameInfo` carries the summary as `playtime`.

### Achievements

`GET` returns the detected SDK (`goldberg`, `galaxy`, `steam`, `epic`, `none`), the
definitions with their origin (`override`, `library`, `client`, `steam`) and Steam rarity when
known, and the merged progress. `POST` merges a client's capture; unlocks are a union
(earliest time wins), so uploads in any order converge.

```sh
curl -s -X POST -H "$AUTH" -H 'x-plume-device-id: deck-1' -H 'content-type: application/json' \
  "$PLUME/api/v1/games/celeste/achievements" \
  -d '{"source":"goldberg","state":{"unlocks":[{"key":"ACH_WIN","unlocked_at":1760003000}],"stats":[]}}'
# {"sdk":"goldberg","schema":{"origin":"library","achievements":[…],"stats":[]},
#  "state":{"unlocks":[{"key":"ACH_WIN","unlocked_at":1760003000}],"stats":[]}}
```

A client may include `schema` (definitions it found in its install); it is stored only when
the server has none or only another client's. Every `GameInfo` carries an
`achievements` summary (`sdk`, `total`, `unlocked`, `schema_origin`, `last_unlocked_at`).
See [ACHIEVEMENTS.md](ACHIEVEMENTS.md) for how capture works.

### Discover

Store-like browsing of games you do not own, from the GOG catalogue and the Steam store, cached by
the server (see [SELF_HOSTING.md](SELF_HOSTING.md#discover)). All routes return 400 `bad_request`
("discover is disabled") when `[discover] enabled = false`, and 502-style failures surface as
`internal` ("Discover providers unavailable") only if every provider fails and nothing is cached.

An item's `key` is `gog:<id>` or `steam:<id>` (URL-safe). `DiscoverItem`: `key`, `title`,
`cover_url` (portrait), `header_url` (landscape), `hero_url`, `release_date`, `release_year`,
`coming_soon`, `genres`, `rating` (0-100), `drm_free`, `platforms`, `stores` (`[{store, url}]`, store pages for reference only), `igdb_id`,
`steam_appid`, `gog_id`, and two per-request annotations: `owned_game_id` (library game you
already have) and `wishlist_id`.

`GET /discover` returns `{sections, categories, providers, generated_at}`. Each section has `id`,
`title`, `layout` (`hero`, `shelf`, `capsules`), `items` and an optional `browse` query for "See
all". Section ids: `spotlight`, `trending`, `new`, `top_rated`, `upcoming`, `top_sellers`,
then four of `genre_rpg`, `genre_strategy`, `genre_adventure`, `genre_action`,
`genre_shooter`, `genre_simulation`, `genre_racing`, `genre_sports`, `tag_indie` (sparse
sections are omitted). Owned games are not listed on the home page (browse and search still
show them, annotated). A game appears in at most one section, and the selection changes daily.

```sh
curl -H "Authorization: Bearer $TOKEN" $PLUME/api/v1/discover
curl -H "Authorization: Bearer $TOKEN" $PLUME/api/v1/discover/categories
# (illustrative)
# [{"id":"genre:rpg","name":"Role-playing","kind":"genre"},
#  {"id":"tag:indie","name":"Indie","kind":"tag"},
#  {"id":"feature:single-player","name":"Single player","kind":"feature"}, ...]
```

`GET /discover/browse` takes query parameters (all optional; unknown values give 400):

| Parameter | Meaning |
| --- | --- |
| `category` | a `DiscoverCategory.id`: `genre:<slug>`, `tag:<slug>` or `feature:<slug>` (a bare slug means `genre:`) |
| `sort` | `trending` (default), `new`, `upcoming`, `rating`, `title` (anything else is 400) |
| `q` | search text (max 100 chars); page 1 of an uncategorised search also merges Steam results |
| `page` | 1-based |
| `drm_free_only` | `true` = GOG-sold DRM-free games only |

It returns `{items, page, total_pages, total_results}`.

```sh
curl -G -H "Authorization: Bearer $TOKEN" $PLUME/api/v1/discover/browse \
     --data-urlencode "category=genre:rpg" -d sort=rating -d page=1
curl -G -H "Authorization: Bearer $TOKEN" $PLUME/api/v1/discover/browse --data-urlencode "q=hollow knight"
```

`GET /discover/items/{key}` returns a `DiscoverDetail`: `item`, `description` (plain text),
`developers`, `publishers`, `tags`, `features`, `screenshots`, `videos` and `similar`. 404
`not_found` for an unknown key or a disabled provider.

`item.size` is the game's expected size, looked up when the page is opened: `{kind, bytes,
download_bytes, dlc_bytes, checked_at}`, for the Windows build in English without DLC. `kind` is
`installed` (Steam's files on disk), `stated` (the disk space the Steam page asks for) or `download`
(GOG's installer). Items in lists carry `size` only when it is already known. See
[SELF_HOSTING.md](SELF_HOSTING.md#expected-game-sizes).

```sh
curl -H "Authorization: Bearer $TOKEN" $PLUME/api/v1/discover/items/gog:1207658924
```

`POST /discover/items/{key}/wishlist` adds the item to the wishlist in one call, copying its title,
ids, `cover_url` and `store_url`. It is idempotent: an existing item (matched by GOG id, Steam
appid, IGDB id or title) is returned with 200, a new one with 201 and a `wishlist.added` webhook.
A game already in your library cannot be wishlisted: `409`.

```sh
curl -X POST -H "Authorization: Bearer $TOKEN" $PLUME/api/v1/discover/items/steam:504230/wishlist
```

### Wishlist

`WishlistItem`: `id`, `title`, `igdb_id`, `steam_appid`, `gog_id`, `platform`, `status`
(`wanted` | `downloading` | `available`), `game_id`, `notes`, `cover_url` (remote portrait image),
`store_url`, `size` (expected size as on Discover items, once looked up), `created_at`,
`updated_at`. `gog_id`, `cover_url` and `store_url` are set when an item
is added from Discover.

```sh
curl -X POST -H "Authorization: Bearer $TOKEN" -H "content-type: application/json" \
     -d '{"title":"Celeste","igdb_id":26226,"steam_appid":504230,"platform":"windows"}' \
     $PLUME/api/v1/wishlist

curl -X PATCH -H "Authorization: Bearer $TOKEN" -H "content-type: application/json" \
     -d '{"status":"downloading"}' $PLUME/api/v1/wishlist/1

curl -X DELETE -H "Authorization: Bearer $TOKEN" $PLUME/api/v1/wishlist/1
```

`POST` accepts `title` (required), `igdb_id`, `steam_appid`, `gog_id`, `platform`, `notes`,
`cover_url`, `store_url`. `PATCH` accepts
`title`, `status`, `game_id`, `notes`. Events: `wishlist.added`, `wishlist.updated`,
`wishlist.removed`.

### Library scan

Runs an incremental scan synchronously.

```sh
curl -X POST -H "Authorization: Bearer $TOKEN" $PLUME/api/v1/library/scan
# {"added":["celeste"],"updated":[],"removed":[],"unchanged":3,
#  "wishlist_fulfilled":[1],"errors":[],"duration_ms":42,"settling":[]}
```

`errors` holds per-game problems (`slug: message`), e.g. an invalid `plume.toml`. `settling` lists
games left as they were because their folder is still changing or just went missing (see
`settle_secs`); a rescan follows by itself. Wishlist items in `wanted`/`downloading` are fulfilled
and leave the wishlist (each with a `wishlist.removed` webhook, as `available` with its `game_id`)
when a playable game matches: by `gog_id`, `steam_appid` or `igdb_id` (from `plume.toml`, fetched
metadata, or learned from `goggame-*.info` / `steam_appid.txt`), else by slug or title with edition
words stripped, unless an id of the same kind differs. While a game's metadata has not been
fetched yet, a title alone does not fulfil an item that has ids. Discover's `owned_game_id` uses
the same matching.

### Updating game files

The dashboard's **Update files…** (see [Self-hosting](SELF_HOSTING.md#updating-a-games-files)).
All of it needs `manage_library`.

| Method and path | |
|---|---|
| `GET /updates` | `{enabled, roots, backup_days, running: {game_id: progress}}` |
| `GET /updates/browse?root=library\|imports&path=…` | A folder's entries: `{name, kind: dir\|archive\|installer\|file, size, modified}` |
| `POST /updates/uploads` | A new upload: `{id}` |
| `PUT /updates/uploads/{id}/{path}` | One file of the upload (raw body, any size) |
| `DELETE /updates/uploads/{id}` | Drop an upload (unused ones go after a day) |
| `POST /games/{id}/update` | Start: `{source: {kind: "path", root, path} \| {kind: "upload", id}, mode: "full"\|"patch", version?, delete_source?}`; `202`, then poll `GET` |
| `GET /games/{id}/update` | `{running: {phase, done_bytes, total_bytes, finished, error}, history: [...]}` |
| `DELETE /games/{id}/update` | Forget a finished update's result |
| `POST /games/{id}/update/restore` | Put the kept previous files back |
| `POST /games/{id}/update/tested` | End the trial: devices may install it on their own |
| `POST /games/{id}/update/keep` | Keep the previous files `backup_days` longer |
| `DELETE /games/{id}/update/backup` | Delete the kept previous files now |

A game's `file_update` (`{at, version_from, version_to, trial, backup_until}`) says when its files
were last updated this way; `trial` is true while the previous files are kept and no one marked
it as tested.

### Devices and remote installs

Clients report themselves here so that one device can manage the installs of another. **Any holder
of a server token can queue installs and uninstalls on every device that opted in**; see
[SELF_HOSTING.md](SELF_HOSTING.md#security-notes).

`PUT /devices/{device_id}` is the heartbeat. `device_id` is the client's stable id (at most 128
bytes, no `/`). The body is a `DeviceReport`:

```sh
curl -X PUT -H "Authorization: Bearer $TOKEN" -H "content-type: application/json" \
     -d '{"name":"Steam Deck","platform":"linux","accepts_commands":true,
          "installed":[{"game_id":"celeste","manifest_hash":"4be1...","size_bytes":1200000000}],
          "free_bytes":84000000000}' \
     $PLUME/api/v1/devices/7c1d5e0e-0000-4000-8000-000000000001
```

`platform` is `windows`, `linux`, `macos` or `android`; `free_bytes` may be null. Each report
replaces the previous one. A report with `accepts_commands: false` cancels the pending commands, so
nothing queued earlier runs if the device opts in again.

The response, and each entry of `GET /devices`, is a `Device`: the report's fields plus `id`,
`last_seen_at` (Unix seconds), `online` (seen within 90 s) and `commands`: every pending and running
`DeviceCommand` plus the 20 most recently finished, oldest first.

`DeviceCommand`: `id`, `device_id`, `action` (`install` | `uninstall`), `game_id`, `status`
(`pending` | `running` | `done` | `failed` | `cancelled`), `message` (string or null), `progress`
(0 to 1 or null), `created_at`, `updated_at`.

```sh
curl -X POST -H "Authorization: Bearer $TOKEN" -H "content-type: application/json" \
     -d '{"action":"install","game_id":"celeste"}' $PLUME/api/v1/devices/$DEVICE/commands
```

- Commands wait while the device is offline and run in id order.
- 201 for a new command. 200 with the existing one when the same action on the same game is already
  pending or running. A pending command with the opposite action on that game is cancelled.
- 404 `not_found` for an unknown device or game (a game that left the library can still be
  uninstalled from a device that reports it), 400 `bad_request` when the device does not accept
  commands.
- `install` also means "update" when the device has an older build. On an up-to-date game it does
  nothing.

The device moves a command along with `PATCH .../commands/{cmd_id}`, body
`{"status", "message"?, "progress"?}`. Omitted fields keep their value. Allowed changes:

| From | To |
| --- | --- |
| `pending` | `running`, `failed`, `cancelled` |
| `running` | `running` (progress), `done`, `failed`, `cancelled` |

Anything else is 409 `invalid_state`. A device must therefore claim a command (`running`) before
acting on it: if the claim is refused, the command was cancelled and must not run. A command found
`running` after a restart is executed again (both actions are safe to repeat).

`DELETE .../commands/{cmd_id}` cancels a pending command (204, also when already cancelled;
409 `invalid_state` once it is running or finished). `DELETE /devices/{device_id}` forgets a device
and its commands; a device that is still running reappears with its next heartbeat.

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
`library.game_updated`, `library.game_removed`, `save.uploaded`, `metadata.updated`,
`playtime.session`, `achievement.unlocked`. See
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
