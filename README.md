<p align="center"><img src="assets/plume-icon.svg" alt="Plume" width="128"></p>

<h1 align="center">Plume</h1>

<p align="center">A self-hosted, DRM-free game library with Steam-Cloud-style save sync.</p>

Plume is a small server you run at home and a launcher (CLI and Tauri desktop app) you run on
your devices. The server hosts your DRM-free game builds. The launcher installs them, runs them
(through Wine/Proton on Linux when needed) and keeps your saves in sync between devices.

## Features

- **Self-hosted distribution.** The server scans a folder of games, builds SHA-256 file
  manifests and serves files over HTTP with `Range` support. Clients download only missing or
  changed files and can resume interrupted downloads.
- **Automatic Wine/Proton.** Windows builds on Linux/SteamOS run through
  [umu-launcher](https://github.com/Open-Wine-Components/umu-launcher) with a managed
  per-game prefix.
- **Pre/post-launch save sync.** Before launch Plume checks the server for a newer save; after
  exit it uploads the new one. Fast-forwards are automatic. Divergent saves show a
  Local vs. Cloud dialog. See [docs/SAVE_SYNC.md](docs/SAVE_SYNC.md).
- **Safe by construction.** Save revisions are content-addressed, an empty local save never
  overwrites the cloud, and the losing side of a conflict is kept in a local backup for 30 days.
- **Zero-config save paths.** The server downloads and indexes the community
  [Ludusavi](https://github.com/mtkennerly/ludusavi-manifest) manifest and matches every game
  (name, Steam id, title, install dir). For games it does not know, the first play session
  detects the save folders and every other device reuses them. `plume.toml` `[saves]` is only an
  override.
- **Metadata and art.** The server fetches descriptions, genres and cover/hero/logo/header art
  from IGDB (optional Twitch credentials) or, with no setup, the Steam store. Wrong match? Fix it
  from the dashboard, the desktop app or `plume meta`. Local `.plume/*` images always win.
- **Controller / SteamOS mode.** A fullscreen Big Picture layout (auto-enabled on Steam Deck),
  and one-command "add to Steam" shortcuts that keep cloud saves working in Gaming Mode. See
  [docs/STEAMOS.md](docs/STEAMOS.md).
- **Wishlist and webhooks.** A small REST API plus HMAC-signed webhooks let tools such as
  Questarr hand finished downloads to Plume. See [docs/INTEGRATIONS.md](docs/INTEGRATIONS.md).
- **Token auth** on every API route except `GET /api/v1/info`.
- **One SQLite file** plus plain files on disk; trivial to back up.

Non-goals: no indexer/torrent/Usenet support, no DRM, no manual snapshot UI.

## Screenshots

| | |
| --- | --- |
| ![Big Picture shelves](apps/desktop/docs/screenshots/bigpicture-shelves.png) | ![Game detail in the desktop app](apps/desktop/docs/screenshots/desktop-detail.png) |
| Big Picture mode (controller / Steam Deck) | Desktop game detail with metadata and art |
| ![Save conflict in Big Picture](apps/desktop/docs/screenshots/bigpicture-conflict.png) | ![Launch screen used by Steam shortcuts](apps/desktop/docs/screenshots/play-launching.png) |
| Local vs. Cloud save conflict | `--play` launch screen from Steam |

## Architecture

```text
+-------------------------------------------------------------------+
|                         plume-server (axum)                       |
|  library scanner      save store (SQLite + blobs)   wishlist/hooks |
|  /games/<slug>/       data/plume.db, data/saves/    REST + webhooks |
+---------------+--------------------+--------------------+---------+
                | manifest, Range    | PUT/GET saves      | JSON / webhook
+---------------v--------------------v--------------------v---------+
|            plume-client  (library + `plume` CLI)                  |
|  downloader        launcher + sync state machine      umu / direct |
+---------------^-------------------------------------------------+
                | Tauri commands
+---------------+---------------------------------------------------+
|                  apps/desktop (Tauri v2 + web UI)                 |
+-------------------------------------------------------------------+
        all of the above share  plume-core  (manifests, bundles,
        sync decision table, save paths, plume.toml, API types)
```

Details: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Quick start

### Server with Docker Compose

```sh
git clone https://github.com/rdenno/plume && cd plume
mkdir -p games data
export PLUME_TOKENS=$(openssl rand -hex 24)   # or put it in a .env file
docker compose up -d --build
curl http://localhost:7878/api/v1/info
```

Put each game in `games/<slug>/` (lowercase letters, digits, `-`, `_`, `.`), optionally with a
`plume.toml`. Try the demo games: `cp -r examples/library/* games/`, then
`curl -X POST -H "Authorization: Bearer $PLUME_TOKENS" http://localhost:7878/api/v1/library/scan`.

### Server with cargo

```sh
cargo run --release -p plume-server -- \
  --library ./examples/library --data-dir ./data --token change-me
```

Without any `--token` auth is disabled (the server logs a warning). See
[docs/SELF_HOSTING.md](docs/SELF_HOSTING.md) for all options.

Metadata/art (Steam store) and Ludusavi save paths work out of the box. For IGDB, create a free
Twitch application once at <https://dev.twitch.tv/console> and set `PLUME_IGDB_CLIENT_ID` and
`PLUME_IGDB_CLIENT_SECRET` ([how](docs/SELF_HOSTING.md#metadata-and-art)).

### Client CLI

```sh
cargo install --path crates/plume-client      # installs the `plume` binary
plume login http://192.168.1.10:7878 --token change-me
plume games
plume install hello-plume
plume play hello-plume           # pulls saves, launches, pushes saves on exit
plume saves hello-plume          # revision history
```

### CLI reference

```text
plume login <url> [--token T] [--device-name N]
plume config show | config set <key> <value>
plume games | info <id> | status | scan
plume install <id> | verify <id> | uninstall <id> [--prefix]
plume play <id> [--skip-sync] [--dry-run]
plume sync <id> | saves <id>
plume paths <id>                 # alias: saves-paths; source, templates and folders of a game's saves
plume meta search <query>
plume meta match <id> (--igdb N | --steam N | --search TITLE)
plume meta refresh <id>
plume steam status
plume steam add <id>... | --all [--cli]
plume steam remove <id>... | --all
plume wishlist [list] | wishlist add <title> [--igdb N] [--steam N] [--platform P] | wishlist rm <id>
```

Global flags: `--config <file>` (env `PLUME_CLIENT_CONFIG`) and `-y/--yes` (non-interactive: launch
when offline, abort on save conflicts). Config keys for `config set`: `server_url`, `token`,
`device_name`, `library_dir`, `prefixes_dir`, `data_dir`, `umu_run`, `default_proton`,
`ludusavi_manifest` (optional offline fallback; normally unneeded because the server owns the
Ludusavi manifest), `download_concurrency`. The config file lives in the platform config dir
(`~/.config/plume/config.toml` on Linux); data (games, prefixes, `save-backups/`, `state.json`)
in `~/.local/share/plume/`.

### Desktop app

```sh
cd apps/desktop
npm ci
npm run tauri dev       # development
npm run tauri build     # installers
```

Linux needs `webkit2gtk-4.1`, `libayatana-appindicator3`, `librsvg2` and `libxdo` development
packages. Running Windows games on Linux requires `umu-run` on `PATH`. The app switches to a
controller-first Big Picture layout on Steam Deck/SteamOS (or with `--big-picture`, F11, Select);
`plume-desktop --play <id>` is the entry point for Steam shortcuts. See
[docs/STEAMOS.md](docs/STEAMOS.md).

## Repository layout

```text
crates/plume-core     shared types: manifests, save bundles, sync decisions, plume.toml
crates/plume-server   axum + SQLite server (binary: plume-server)
crates/plume-client   client library and `plume` CLI
apps/desktop          Tauri v2 desktop app (web UI in apps/desktop/src)
docs/                 architecture, API, self-hosting, save sync, integrations, SteamOS
examples/             sample server config and demo library
assets/               logo
```

## Development

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cd apps/desktop && npm ci && npm run check && npm run build
docker build -t plume-server .
```

See [CONTRIBUTING.md](CONTRIBUTING.md).

## Status and roadmap

Working prototype: server, client library, CLI and desktop app implement the full loop
(scan, install, launch, save sync with conflict handling, wishlist, webhooks, token auth).

Done:

- Controller / SteamOS Big Picture mode, `--play` launch screen and Steam shortcuts with grid art
- IGDB and Steam metadata and art, with match fixing
- Automatic save detection: server-side Ludusavi matching plus client detection for unknown games

Not yet done:

- PCGamingWiki metadata
- Delta (rsync-style) updates; today updates are per-file
- Per-user accounts (tokens are shared secrets)
- Mirroring save blobs to S3/Backblaze
- macOS launch support is parsed from `plume.toml` but untested

## License

AGPL-3.0-or-later; see [LICENSE](LICENSE).
