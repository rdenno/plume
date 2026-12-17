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

A commented example is in [`examples/server/plume-server.toml`](../examples/server/plume-server.toml).
Generate a token with `openssl rand -hex 24`.

## Library layout

```text
/games
  celeste/
    plume.toml            optional metadata (excluded from the manifest)
    .plume/cover.png      optional cover: png, jpg, jpeg or webp (excluded)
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
igdb_id = 26226               # used for wishlist matching
steam_appid = 504230          # wishlist matching; default umu GAMEID umu-<appid>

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
ludusavi = "Celeste"          # title to look up in the Ludusavi manifest (default: game title)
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

### Example: Ludusavi lookup

```toml
title = "Stardew Valley"
[launch.windows]
exe = "Stardew Valley.exe"
[launch.linux]
exe = "StardewValley"
[saves]
ludusavi = "Stardew Valley"
```

The client needs the Ludusavi manifest (`ludusavi_manifest` in its config points at a local copy
of `manifest.yaml`). Explicit `windows`/`linux`/`macos` lists in `[saves]` take priority over
Ludusavi results; use them for games missing from the manifest.

### Covers

Place `.plume/cover.png` (or `.jpg`, `.jpeg`, `.webp`) in the game directory. It is served at
`/api/v1/games/{id}/cover` and shown in the desktop app. The `.plume` directory is never part of
the downloaded game.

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

- `plume.db`: SQLite (revision history, heads, wishlist). Do not copy it while the server is
  writing; use `sqlite3 data/plume.db ".backup 'plume-backup.db'"`, or stop the server.
- `saves/`: immutable `tar.zst` blobs; safe to copy at any time (e.g. `rsync`, restic, borg).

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
  (`plume.toml`/covers are only read).
