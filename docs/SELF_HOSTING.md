# Self-hosting

## Configuration

Settings come from (highest priority first): command-line flags, environment variables, the TOML
file, built-in defaults.

| TOML key | Flag | Env | Default | Meaning |
| --- | --- | --- | --- | --- |
| n/a | `--config <file>` | `PLUME_CONFIG` | none | TOML config file |
| `bind` | `--bind <addr>` | `PLUME_BIND` | `0.0.0.0:7878` | Listen address |
| `library_dir` | `--library <dir>` | `PLUME_LIBRARY` | `./games` | Game library root |
| `data_dir` | `--data-dir <dir>` | `PLUME_DATA_DIR` | `./data` | `plume.db` and `saves/<game_id>/<rev>.tar.zst` |
| `tokens` | `--token <t>` (repeatable) | `PLUME_TOKENS` (comma separated) | none | Accepted bearer tokens; none = auth disabled (warning logged) |
| `scan_interval_secs` | n/a | n/a | `300` | Periodic rescan; `0` disables |
| `max_save_bytes` | n/a | n/a | `536870912` | Max uncompressed content per save upload |
| `save_retention` | n/a | n/a | `50` | Revisions kept per game; the head is always kept |
| `[[webhooks]]` | n/a | n/a | none | `url`, `events`, `secret` |
| `[metadata] enabled` | `--metadata <bool>` | `PLUME_METADATA` | `true` | Fetch online metadata and art |
| `[metadata] igdb_client_id` | `--igdb-client-id` | `PLUME_IGDB_CLIENT_ID` | none | Twitch client id for IGDB |
| `[metadata] igdb_client_secret` | `--igdb-client-secret` | `PLUME_IGDB_CLIENT_SECRET` | none | Twitch client secret for IGDB |
| `[metadata] steam` | n/a | n/a | `true` | Keyless Steam store provider / fallback |
| `[metadata] refresh_days` | n/a | n/a | `30` | Days before metadata is refetched |
| `[metadata] request_delay_ms` | n/a | n/a | `250` | Pause after each enrichment job |
| `[ludusavi] enabled` | `--ludusavi <bool>` | `PLUME_LUDUSAVI` | `true` | Download and refresh the Ludusavi save-path manifest |
| `[ludusavi] url` | n/a | n/a | upstream `manifest.yaml` on GitHub | Manifest URL (mirrors) |
| `[ludusavi] refresh_hours` | n/a | n/a | `168` | Hours between conditional refreshes; `0` = only at startup |

A commented example is in [`examples/server/plume-server.toml`](../examples/server/plume-server.toml).
Generate a token with `openssl rand -hex 24`. The `[metadata]` and `[ludusavi]` tables also accept
undocumented endpoint overrides (`igdb_base_url`, `twitch_token_url`, ...) meant for tests and
mirrors.

## Metadata and save paths

Both features work with no configuration. The server needs outbound HTTPS to
`raw.githubusercontent.com` (Ludusavi manifest), `store.steampowered.com` and Steam's CDN, and
optionally `api.igdb.com`, `id.twitch.tv` and `images.igdb.com`. Everything is fetched by the
server; clients never contact these services. Nothing blocks startup or scans if they are
unreachable.

### Save paths: no setup

The server downloads the [Ludusavi manifest](https://github.com/mtkennerly/ludusavi-manifest) to
`<data_dir>/ludusavi/manifest.yaml`, refreshes it with ETag conditional requests every
`refresh_hours`, matches every game (explicit name, Steam id, title, directory name) and hands the
resulting save paths to clients. For games Ludusavi does not know, the first device that plays the
game detects the save folders and reports them for all other devices. `plume.toml` `[saves]` is
only an override. Details and priority order: [SAVE_SYNC.md](SAVE_SYNC.md#finding-save-locations-automatic).

```toml
[ludusavi]
enabled = true          # false: do not download (a manifest already in data_dir/ludusavi is still used)
refresh_hours = 168     # 0 = only at startup
```

Air-gapped servers: copy `manifest.yaml` to `<data_dir>/ludusavi/` and set `enabled = false`.

### Metadata and art

For each game the server looks up title, summary, genres, developers, publishers, release year,
rating, website and artwork (`cover`, `hero`, `logo`, `header`) and stores images under
`<data_dir>/art/<game_id>/`. Providers:

- **Steam store** (no key, enabled by default): works out of the box, mostly for games that exist
  on Steam. Art comes from Steam's CDN.
- **IGDB** (optional, better coverage and descriptions): needs free Twitch application
  credentials, a one-time, server-wide setup:
  1. Sign in at [dev.twitch.tv/console](https://dev.twitch.tv/console) (Twitch account with
     two-factor authentication enabled).
  2. **Register Your Application**: any name, OAuth Redirect URL `http://localhost`, category
     *Application Integration*, client type *Confidential*.
  3. Open **Manage** on the new app, copy the **Client ID** and **New Secret**.
  4. Give both to the server: `PLUME_IGDB_CLIENT_ID` / `PLUME_IGDB_CLIENT_SECRET` (or
     `--igdb-client-id` / `--igdb-client-secret`, or `[metadata] igdb_client_id` /
     `igdb_client_secret`). The server fetches and caches its Twitch app tokens itself.

  With IGDB configured it is queried first and Steam fills any gaps (missing fields, extra art
  fallbacks). Users never need accounts or keys.

```toml
[metadata]
enabled = true
igdb_client_id = "..."
igdb_client_secret = "..."
steam = true
refresh_days = 30
```

Docker Compose only passes `PLUME_TOKENS` through; add the two variables to the service's
`environment:` section (or use an `env_file`) to enable IGDB.

How it behaves:

- New games are queued after a scan; an hourly sweep (and each scan) also queues games whose
  metadata is missing, failed more than a day ago or older than `refresh_days`. Two workers pause
  `request_delay_ms` between jobs.
- **Lookup order:** a pinned match (see below), then `igdb_id` / `steam_appid` from `plume.toml`,
  then the Steam id learned from Ludusavi, then a title search using the title (the `plume.toml`
  title or the slug-derived one).
- **Match acceptance** (automatic title searches only): a result is accepted when its normalized
  title equals the query, else when it is at least 85% similar (Levenshtein over normalized
  titles), else when it is the only result and the query (4+ characters) is a prefix of it.
  Otherwise there is no match and the game is retried after a day. Searches you start yourself
  (`search` in a match request) take the first hit without this check.
- **Merge rules:** `plume.toml` always wins. Empty `description`, `developer`, `publisher`,
  `release_year`, `genres`, `igdb_id` and `steam_appid` are filled from metadata in
  `GameInfo.meta`; the raw provider data is in `GameInfo.metadata`. The title shown is the
  `plume.toml` title, else the provider title, else the slug-derived one.
- **Art override:** put `cover`, `hero`, `logo` or `header` (`.png`, `.jpg`, `.jpeg`, `.webp`)
  into the game's `.plume/` directory (for example `.plume/hero.jpg`). A local file always beats
  downloaded art and is never part of the game download.
- **Fixing a wrong match:** dashboard (`/`) *Fix match...*, desktop app *Fix match*, or
  `plume meta search "<title>"` then `plume meta match <id> --igdb N | --steam N | --search "..."`.
  A pinned match is remembered and its art is re-downloaded. `plume meta refresh <id>` refetches
  using the stored match. REST equivalents are in [API.md](API.md#metadata-and-art).
- Set `[metadata] enabled = false` (or `PLUME_METADATA=false`) to turn all of this off; the
  metadata routes then answer `400`. `plume.toml` data and local art keep working.
- `metadata.updated` webhooks fire after each successful fetch.

## Library layout

```text
/games
  celeste/
    plume.toml            optional metadata (excluded from the manifest)
    .plume/cover.png      optional art override: cover/hero/logo/header, png/jpg/jpeg/webp (excluded)
    Celeste.exe
    Content/...
  hello-plume/
    ...
```

- The directory name is the game id. It must match `[a-z0-9._-]+`, may not start with `.` and is at
  most 128 characters. Other directories are skipped with a warning.
- Everything except `plume.toml` and `.plume/` is part of the game and is served to clients.
- Without `plume.toml` the title is derived from the slug (`hollow-knight` -> `Hollow Knight`) and
  the game has no launch targets, so it can be installed but not launched.
- Scans are incremental. Add or change a game, then wait for the next scan or call
  `POST /api/v1/library/scan` / `plume scan`.

## `plume.toml` reference

```toml
title = "Celeste"             # default: from slug
version = "1.4.0.0"
description = "..."
developer = "Maddy Makes Games"
publisher = "..."
release_year = 2018
genres = ["Platformer"]
igdb_id = 26226               # wishlist matching; pins the IGDB metadata match
steam_appid = 504230          # wishlist + metadata matching; default umu GAMEID umu-<appid>

[launch.windows]              # also launch.linux, launch.macos
exe = "Celeste.exe"           # relative to the install dir, '/' separated
args = []
working_dir = "."             # default: the exe's directory
env = { SOME_VAR = "1" }

[compat]                      # only used when a Windows build runs via Wine/Proton
umu_game_id = "umu-504230"    # default: umu-<steam_appid>, else umu-default
proton = "GE-Proton"          # PROTONPATH; default: client default_proton, else GE-Proton
store = "gog"                 # umu STORE: gog, egs, none, ...
env = { PROTON_USE_WINED3D = "0" }

[saves]
# Everything in [saves] is optional: save paths are found automatically (Ludusavi on the server,
# detection on first play). Set these only to override.
ludusavi = "Celeste"          # force a Ludusavi entry name (default: automatic matching)
windows = ["<winAppData>/Celeste/Saves"]   # explicit templates take priority
linux = ["<xdgData>/Celeste/Saves"]
macos = []
include_config = false        # also sync paths Ludusavi tags as config
disabled = false              # turn cloud saves off for this game
```

Path placeholders (Ludusavi syntax): `<base>`, `<root>`, `<game>`, `<home>`, `<storeUserId>`,
`<winAppData>`, `<winLocalAppData>`, `<winLocalAppDataLow>`, `<winDocuments>`, `<winPublic>`,
`<winProgramData>`, `<winDir>`, `<xdgData>`, `<xdgConfig>`. Under Wine/Proton the `win*`
placeholders resolve inside the game's prefix (`drive_c/users/steamuser/...`). Templates with other
placeholders (such as `<regHkcu>`) are ignored. `<storeUserId>` expands to `*`.

### Example: Windows-only game via Proton

```toml
title = "Hollow Knight"
version = "1.5.78.11833"
steam_appid = 367520

[launch.windows]
exe = "hollow_knight.exe"

[compat]
proton = "GE-Proton"

[saves]
windows = ["<winLocalAppDataLow>/Team Cherry/Hollow Knight"]
```

On Linux Plume runs `umu-run hollow_knight.exe` in `~/.local/share/plume/prefixes/hollow-knight/`
with `GAMEID=umu-367520`. On Windows it runs the exe directly and the same template resolves to the
real `%LOCALAPPDATA%Low` folder.

### Example: native Linux game

```toml
title = "Hello Plume"
[launch.linux]
exe = "hello.sh"
[saves]
linux = ["<xdgData>/hello-plume"]
```

### Example: save paths override

Normally you write no `[saves]` at all: the server finds save paths via Ludusavi, and clients
detect them for unknown games ([SAVE_SYNC.md](SAVE_SYNC.md#finding-save-locations-automatic)). Use
`[saves]` only to override or to fix a wrong or missing automatic result:

```toml
title = "Stardew Valley"
[saves]
ludusavi = "Stardew Valley"    # force this Ludusavi entry name (default: automatic matching)
windows = ["<winAppData>/StardewValley/Saves"]   # explicit templates beat Ludusavi and detection
```

Explicit lists apply per platform; a platform you leave empty still uses Ludusavi or detection.
`include_config = true` also syncs paths Ludusavi tags as config, `disabled = true` turns cloud
saves off for the game.

### Art and covers

Artwork is fetched automatically (see [Metadata and art](#metadata-and-art)). To use your own, put
`cover`, `hero`, `logo` and/or `header` images (`.png`, `.jpg`, `.jpeg`, `.webp`) in
`<game>/.plume/`, for example `.plume/cover.png`. They are served at
`/api/v1/games/{id}/art/{kind}` (`/cover` is an alias for `cover`) and shown in the apps. The
`.plume` directory is never part of the downloaded game.

## Docker

```sh
export PLUME_TOKENS=$(openssl rand -hex 24)
docker compose up -d --build
```

The compose file mounts `./games` at `/games` (read-only is fine) and `./data` at `/data`.
The container runs as an unprivileged user (uid 10001); make `./data` writable by it:
`sudo chown -R 10001 data`.

## Backups

Everything stateful is in `data_dir`:

- `plume.db`: SQLite (revision history, heads, wishlist, metadata, detected save paths). Do not copy it while the server is
  writing; use `sqlite3 data/plume.db ".backup 'plume-backup.db'"`, or stop the server.
- `saves/`: immutable `tar.zst` blobs; safe to copy at any time (e.g. `rsync`, restic, borg).
- `art/` (downloaded artwork) and `ludusavi/` (manifest cache) are re-creatable and need no backup.

Back up the pair together. The game library is just your files; back it up like any media
collection. Each client also keeps `save-backups/` (see [SAVE_SYNC.md](SAVE_SYNC.md)).

Restore: stop the server, put `plume.db` and `saves/` back, start it.

## Reverse proxy

Plume speaks plain HTTP. Terminate TLS in a proxy. Requirements: pass `Range`/`If-Range`, do not
buffer or time out large downloads, and allow save uploads up to `max_save_bytes` (compressed size
is smaller, but allow at least that).

Caddy:

```caddyfile
plume.example.com {
    reverse_proxy 127.0.0.1:7878 {
        flush_interval -1
    }
}
```

Caddy has no request body limit and forwards `Range` by default.

nginx:

```nginx
server {
    listen 443 ssl http2;
    server_name plume.example.com;
    # ssl_certificate ...

    client_max_body_size 1g;            # save uploads
    location / {
        proxy_pass http://127.0.0.1:7878;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $remote_addr;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_request_buffering off;    # stream uploads
        proxy_buffering off;            # stream multi-GB game files
        proxy_read_timeout 1h;
        proxy_send_timeout 1h;
    }
}
```

Do not enable response caching or compression for `/api/v1/games/*/files/`; the files are often
already compressed and `Range` must map to the original bytes.

## Security notes

- Always set at least one token on anything reachable beyond a trusted LAN, and use HTTPS: tokens
  are bearer secrets and also travel in `?token=` URLs if you use them.
- Tokens are shared; there are no per-user accounts or scopes. Anyone with a token can read all
  games, upload saves and modify the wishlist. Rotate by changing `tokens` and restarting.
- `GET /api/v1/info` and the dashboard are public by design. They reveal the server version and
  whether auth is required.
- File serving only accepts paths present in the manifest; traversal is rejected.
- Save bundles are validated (entry names, total size) before being stored or extracted.
- Webhook targets are server-configured, not user-supplied. Set `secret` and verify
  `x-plume-signature` in receivers ([API.md](API.md#verifying-the-signature)).
- Run the server unprivileged, with the library mounted read-only if nothing else writes to it
  (`plume.toml` and local art are only read).
