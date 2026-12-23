# Architecture

Plume is a self-hosted, DRM-free game distribution server plus a cross-platform launcher. It
reproduces the parts of the Steam ownership experience that matter for a home library:
one-click installs, automatic Wine/Proton, and strict pre/post-launch cloud save sync, without
being an indexer or downloader. This document is the original design adapted to what is built;
deviations from the first design are collected in [Deviations](#deviations-from-the-original-design).

## Goals and non-goals

Goals:

1. Serve DRM-free builds from a home server with resumable downloads.
2. Manage Wine/Proton prefixes automatically on Linux/SteamOS via `umu-launcher`.
3. Sync saves like Steam Cloud: check before launch, warn when offline, auto fast-forward, show a
   Local vs. Cloud dialog when two devices diverge.
4. Give acquisition tools (Questarr and similar) a small wishlist + webhook + rescan contract.

Non-goals: indexers, torrent/Usenet clients, manual snapshot UIs, DRM, online-only requirements
for installed games.

## Components

| Crate / app | Role |
| --- | --- |
| `plume-core` | Shared by everything: file manifests and SHA-256 hashing, deterministic save bundles, the sync decision state machine, save-path placeholders, `plume.toml` parsing, API DTOs and webhook event names. |
| `plume-server` | `axum` + `tokio` HTTP server, SQLite (`sqlx`) for metadata, plain files for games and save blobs. |
| `plume-client` | Library (`plume_client::Plume`) and the `plume` CLI: config, downloader, launcher, compatibility manager, save sync. |
| `apps/desktop` | Tauri v2 app: a thin UI over `plume_client`. All logic stays in the Rust crates. |

```text
+-------------------------------------------------------------------+
|                         plume-server (axum)                       |
|  [Library scanner]      [Save store]           [Wishlist + hooks] |
|  /games/<slug>/         SQLite + tar.zst       REST, HMAC webhooks|
|  incremental manifests  saves/<game>/<rev>     scan -> fulfilment |
+---------------+--------------------+--------------------+---------+
                | HTTP Range         | PUT/GET saves      | JSON
+---------------v--------------------v--------------------v---------+
|                  plume-client (CLI / Tauri)                       |
|  [Downloader]        [Launch wrapper]        [Compat manager]     |
|  SHA-256 verify      pre/post-launch sync    direct exec, or      |
|  resume              conflict dialog         umu-run + prefix     |
+-------------------------------------------------------------------+
```

## Library and installs

The server watches `library_dir`; each subdirectory is a game whose id (slug) is the directory
name (lowercase ASCII letters, digits, `-`, `_`, `.`), or a slug derived from it when the name
has other characters (`Kaizen - A Factory Story` → `kaizen-a-factory-story`). Optional `plume.toml` and
`.plume/cover.*` are metadata and are excluded from manifests.

- A **manifest** lists every relative path, size and SHA-256. The manifest hash (SHA-256 over the
  sorted listing) identifies a version of the game.
- Scans are **incremental**: only files whose size or mtime changed are rehashed. They run at
  startup, every `scan_interval_secs`, and on `POST /api/v1/library/scan`.
- Install/update: the client fetches the manifest, compares it with local files, downloads only
  missing or mismatched files (concurrently, with `Range` resume of `.plume-part` files), verifies
  hashes, and removes files no longer in the manifest.
- Install state (`state.json`) records the manifest hash, so the UI can show "update available".

### Archives and installers

`unpack/` lets the library contain loose archives (`.zip`, `.7z`, `.tar.*`, `.rar`) and installers
(GOG/Inno `setup_*.exe` with `.bin` parts, NSIS, GOG Linux `.sh`) as well as plain folders. Each
scan calls `unpack::plan` to find sources and derive slugs (`unpack/slug.rs`), reconciles them with
the `unpack_jobs` table (a fingerprint of names, sizes and mtimes triggers a re-unpack), and a
single background worker extracts one game at a time into `<data_dir>/unpacked/<slug>/` through a
staging directory and an atomic rename. In-process extractors handle zip, 7z, tar variants and the
MojoSetup zip embedded in GOG `.sh` files; `innoextract`, `7z` and `unrar` are external tools. All
extractors reject `..`/absolute paths, skip links and honour `max_unpack_bytes`. The scanner then
treats the unpacked directory as the game root; `plume.toml` and `.plume/` are still read from
`<library>/<slug>/`. `unpack::progress` measures the directory being filled while a job
runs, against the archive's listed size or the store's (`sizes`, cached in `game_sizes`). Until
`ready`, the game is listed with `GameInfo.source.status` and
manifest/file routes return `409 not_ready`. User guide: [LIBRARY.md](LIBRARY.md); operation:
[SELF_HOSTING.md](SELF_HOSTING.md#archives-and-installers).

### Launch detection

`plume_core::launch_detect` is a pure function over a game's file list (plus `goggame-*.info`,
`steam_appid.txt` and a few magic bytes) that returns scored candidates per platform and any GOG
id / Steam appid it found. The server (`launch.rs`) runs it after scans and Ludusavi reloads
(feeding in Ludusavi `launch` entries), stores candidates and learned ids in `game_launch`, and
user pins in `launch_pins`. `gameinfo.rs` resolves the effective `meta.launch` per platform as
`plume.toml` > pin > detected and reports the origin in `launch_sources`. Routes:
`launch/candidates`, `POST launch`, `DELETE launch/{platform}`. Scoring:
[SELF_HOSTING.md](SELF_HOSTING.md#launch-detection).

Client data layout (`dirs::data_dir()/plume/`): `games/<id>/` (installs), `prefixes/<id>/`
(Wine prefixes), `save-backups/<id>/` (safety copies), `state.json`.

## Launching

- **Windows host:** the executable from `[launch.windows]` is spawned directly.
- **Linux/macOS native build:** if `[launch.<os>]` exists it is run directly.
- **Windows build on Linux:** `umu-run` is invoked with `WINEPREFIX=<prefixes>/<id>`,
  `GAMEID` (from `[compat] umu_game_id`, else `umu-<steam_appid>`, else `umu-default`),
  `PROTONPATH` (`[compat] proton`, else client `default_proton`, else `GE-Proton`) and optionally
  `STORE`. umu downloads Proton on first use.
- Windows save templates (from `GameInfo.save_paths`) resolve inside
  `<prefix>/drive_c/users/steamuser/...` when running under Wine/Proton.
- On SteamOS / controller setups the desktop app runs in Big Picture mode and games can be added
  to Steam as shortcuts that start `plume-desktop --play <id>`; see [STEAMOS.md](STEAMOS.md).

## Save path resolution

Clients need no per-game configuration. The server owns the knowledge of where saves live:

```text
plume.toml [saves]  ->  Ludusavi match  ->  client-detected  ->  none
   (override)           (server index)      (first play, any device)
```

- **Ludusavi on the server** (`ludusavi.rs`, `savepaths.rs`): the community manifest is cached in
  `<data_dir>/ludusavi/`, refreshed by ETag every `refresh_hours`, parsed on a blocking thread into
  a compact index (title, Steam ids incl. `steamExtra`, `installDir` names) and matched per game by
  explicit name, Steam id, normalized title, then normalized slug. Results live in a table and are
  recomputed after a manifest refresh or a metadata change. Parsing the real manifest takes about
  0.55 s and about 50 MiB.
- **Detected paths** (`plume-client/src/detect.rs`): when nothing is known for a game, the client
  snapshots candidate folders before and after the first play, derives templates and reports them
  (`POST /games/{id}/save-paths/detected`); the server stores one set per game and platform.
- The effective set per platform (`plume_core::api::SavePathSet`, with `source`) is merged in
  `GameInfo.save_paths`. The client's own `ludusavi_manifest` is only an offline fallback.

Rules and details: [SAVE_SYNC.md](SAVE_SYNC.md#finding-save-locations-automatic).

## Metadata and art

`enrich.rs` and `metadata/` run background enrichment: a de-duplicating queue with two workers,
fed by scans and an hourly sweep (missing, failed-a-day-ago or older than `refresh_days`). Providers
are IGDB (Twitch client credentials, optional) and the keyless Steam store; IGDB results are
filled in from Steam. Candidate titles must pass an acceptance check (equal, at least 85% similar,
or a lone prefix match) unless the user pinned a match (`POST /games/{id}/metadata/match`). Metadata
rows and pins are in SQLite; images are stored in `<data_dir>/art/<game_id>/`. `GameInfo` is
assembled in `gameinfo.rs`: `plume.toml` values win, empty fields are filled from metadata, and a
local `.plume/<kind>.*` file beats downloaded art. Operation: [SELF_HOSTING.md](SELF_HOSTING.md#metadata-and-art).

## Discover

`discover/` (`gog.rs`, `steam.rs`, `mod.rs`) builds a store front for games you do not own from the
keyless GOG catalogue/API and Steam store endpoints. Results pass through a two-level cache
(`cache.rs`: memory + the `discover_cache` SQLite table) with per-kind TTLs, stale-while-
revalidate, single-flight fetches and a failure cooldown, so a provider outage degrades the page
instead of breaking it. GOG and Steam items are merged by normalised title; `annotate.rs` adds
`owned_game_id` / `wishlist_id` per request from the library (including GOG/Steam ids learned by
launch detection) and the wishlist. `POST /discover/items/{key}/wishlist` turns an item into a
wishlist row. Only the server talks to the stores' APIs. Prices are never parsed or exposed; store links are reference only. Config `[discover]`; routes in
[API.md](API.md#discover).

## Controller and SteamOS mode

The desktop app has a controller-first **Big Picture** layout (auto-enabled on Steam Deck/SteamOS/
gamescope) and a compact `--play <id>` launch screen used by Steam shortcuts. `plume-client`
writes the shortcuts (`steam.rs`, binary `shortcuts.vdf` plus grid art). See
[STEAMOS.md](STEAMOS.md).

## Play time and achievements

The client times each launch (monotonic clock; on Linux the game's whole process group,
ignoring Wine helpers), checkpoints running sessions to `playtime-active.json` and queues
finished ones in `state.json` until the server accepts them (`plume-client/src/playtime.rs`).
The server keeps an append-only session log and derives Steam-style totals
(`plume-server/src/playtime.rs`).

Achievements use a store-agnostic model in `plume_core::achievements`: definitions
(`AchievementSchema`, with an origin), progress (`AchievementState`) and a conflict-free merge.
Capture happens on the client (`plume-client/src/achievements/`): Goldberg-style setups are
found on disk and their files read and merged; GOG Galaxy builds talk to a local stand-in for
the Galaxy service (`plume-client/src/galaxy/`, a small hand-written protobuf codec). The server
stores schemas and merged progress and fetches Steam's public rarity data
(`plume-server/src/achievements.rs`). See [ACHIEVEMENTS.md](ACHIEVEMENTS.md).

## Save sync

The protocol is a Git-style fast-forward check without Git concepts in the UI. Full user and
technical description: [SAVE_SYNC.md](SAVE_SYNC.md).

### Content-addressed revisions

A save set is a list of roots (directories resolved from path templates, each with a stable
alias such as `winAppData_Foo_Saves`). Archive entries are named `<alias>/<relative path>`, so the
same save taken on Windows and on Linux/Proton maps to identical entries.

The **revision id** is SHA-256 over the sorted lines `entry\0size\0sha256\n` of the save set. It
is not a hash of the archive bytes, so it does not depend on zstd version, compression level,
timestamps or platform. Every device and the server compute the same id for the same content. An
empty save set has the well-known id `EMPTY_REV` (SHA-256 of the empty string).

The bundle itself is a `tar.zst` with entries in sorted order and normalised ownership/mtime. The
server recomputes the revision from the bundle (`inspect_bundle`) and rejects mismatches, absolute
or `..` paths, and bundles whose uncompressed size exceeds `max_save_bytes`.

### Server schema

Revisions are immutable rows; the current head is a separate pointer, so a game can return to an
older revision without rewriting history:

```text
save_states     game_id, revision_id, parent_rev, device_id, device_name, created_at,
                size_bytes, content_size, file_count, blob_path      PK (game_id, revision_id)
save_heads      game_id PRIMARY KEY, revision_id                     current head per game
```

(The design doc keyed `save_states` by revision id alone. Content addressing means
the same revision can legitimately recur, for example after "Keep Local" re-uploads an older
state; the head pointer makes that a cheap `restored` instead of a duplicate.)

### Upload algorithm

`PUT /api/v1/games/{id}/saves` with `x-plume-parent-rev`: unchanged if the revision is already the
head; `409 conflict` (with the current head) if the parent is not the head, unless
`x-plume-force: true`; if the revision exists in history it becomes head again (`restored`);
otherwise the blob and row are stored (`created`). Old revisions beyond `save_retention` are
pruned; the head is never pruned. Details in [API.md](API.md#save-upload-algorithm).

### Client state machine

Per game the client stores `last_synced_rev`, `last_synced_at` and `pending_upload`. At launch it
computes `local_rev` and asks the server for the head. `plume_core::sync::decide` returns one of
`OfflineWarning`, `UpToDate`, `Pull`, `Push`, `Conflict`. Two rules go beyond the original table:

1. **An empty local save set never overwrites the cloud.** If `local_rev` is `EMPTY_REV` and the
   server has a head, the client pulls. A wiped prefix or fresh install cannot destroy progress.
   (`post_exit_upload` likewise never uploads an empty set.)
2. **First sync.** A device that never synced and has no local saves pulls; with local saves that
   differ from the server's it is a conflict (we cannot know which is newer); with no server
   saves it pushes.

On a conflict the losing side is archived to `save-backups/<id>/` and kept for 30 days. If the
post-exit upload fails, the game is marked `pending_upload` and handled at the next launch.

## Remote management

One device can install and uninstall games on another. Nothing connects to a device: each one polls.
It sends a heartbeat (`PUT /api/v1/devices/{id}`) with its installed games, and the reply carries
the commands queued for it, so this works behind NAT and commands simply wait while it is off. The
device claims a command before acting (`pending` -> `running`), runs the normal install engine,
reports progress and finishes with `done` or `failed`.

The device decides whether to obey: `remote_manage` is off by default and is checked before every
command. Like a local one, a remote uninstall uploads changed saves first (or refuses); it is also
more careful: prefixes are never touched, and only unchanged downloaded files are deleted. Routes are in
[API.md](API.md#devices-and-remote-installs), details in [CONTRACTS.md](CONTRACTS.md#62-remote-uninstall).

## Wishlist and integrations

`/api/v1/wishlist` stores desired games (`wanted`, `downloading`, `available`) with `igdb_id`,
`steam_appid`, `platform`, `notes`. Webhooks (`wishlist.*`, `library.*`, `save.uploaded`, `metadata.updated`) are POSTed
as JSON, optionally HMAC-SHA256 signed. A scan removes `wanted`/`downloading` items from the
wishlist (fulfilled, like a bought game on Steam) when a playable game matches by `gog_id`, `steam_appid` or `igdb_id`, or by slug or title when no id contradicts it (`library_match`, shared with Discover). Items can
also be created from Discover (with `gog_id`, `cover_url`, `store_url`). See
[INTEGRATIONS.md](INTEGRATIONS.md).

## Security

Static bearer tokens (`tokens` / `PLUME_TOKENS`) are already implemented: every route except
`GET /api/v1/info` and the dashboard requires `Authorization: Bearer <token>` (or `?token=`). If no
token is configured, auth is disabled and the server warns. TLS is expected to be terminated by a
reverse proxy ([SELF_HOSTING.md](SELF_HOSTING.md#reverse-proxy)). Paths served from the library are
validated against the manifest, so traversal is not possible.

Tokens have no scopes, so any token holder can queue installs and uninstalls on every device that
opted in to [remote management](#remote-management). A command can only name a game and one of those
two actions; it cannot run a program or choose a path.

## Deviations from the original design

| Original design | As built | Why |
| --- | --- | --- |
| `revision_id` = SHA-256 of the `tar.zst` | SHA-256 over the sorted `entry\0size\0sha256` listing | Stable across zstd versions and platforms; identical saves always match. |
| `save_states` keyed by revision id | keyed by (game, revision) + a `save_heads` pointer table; `restored` upload status | Re-uploading a historic revision moves the head instead of duplicating it. |
| Table has fast-forward cases only | Added: empty local never clobbers cloud; explicit first-sync rules | Prevents data loss on wiped prefixes and new devices. |
| Unbounded history | `save_retention` (default 50) per game, head always kept | Bounded disk usage. |
| Token auth listed under "hardening" | Implemented from the start | Cheap, and the API is meant to be exposed on a LAN. |
| Webhooks: added/removed | Also `wishlist.updated`, `library.game_*`, `save.uploaded`; HMAC signature; 3 retries | Needed for useful integrations. |
| `PATCH /wishlist/{id}` not listed | Implemented | Downloaders update status (`downloading`). |
| Optional IGDB/PCGamingWiki scrape | Server-side IGDB (optional) and keyless Steam store metadata and art, with local `.plume/` overrides; PCGamingWiki not implemented | Zero-config library polish; see [Metadata and art](#metadata-and-art). |
| Save paths from `plume.toml` or a client-side Ludusavi file | Server-owned Ludusavi index plus client detection; `plume.toml` `[saves]` is an override | No manual work per game or per device. |
| Games are folders in the library | Folders, loose archives and installers; launch targets detected without `plume.toml` | The library should work with whatever you downloaded; see [LIBRARY.md](LIBRARY.md). |
| S3/Backblaze mirroring | Not implemented | Back up `data_dir` instead ([SELF_HOSTING.md](SELF_HOSTING.md#backups)). |
