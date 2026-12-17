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
- **Ludusavi save paths.** Use the community Ludusavi manifest for save locations or list them
  explicitly in `plume.toml`.
- **Wishlist and webhooks.** A small REST API plus HMAC-signed webhooks let tools such as
  Questarr hand finished downloads to Plume. See [docs/INTEGRATIONS.md](docs/INTEGRATIONS.md).
- **Token auth** on every API route except `GET /api/v1/info`.
- **One SQLite file** plus plain files on disk; trivial to back up.

Non-goals: no indexer/torrent/Usenet support, no DRM, no manual snapshot UI.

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
plume wishlist [list] | wishlist add <title> [--igdb N] [--steam N] [--platform P] | wishlist rm <id>
```

Global flags: `--config <file>` (env `PLUME_CLIENT_CONFIG`) and `-y/--yes` (non-interactive: launch
when offline, abort on save conflicts). Config keys for `config set`: `server_url`, `token`,
`device_name`, `library_dir`, `prefixes_dir`, `data_dir`, `umu_run`, `default_proton`,
`ludusavi_manifest`, `download_concurrency`. The config file lives in the platform config dir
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
packages. Running Windows games on Linux requires `umu-run` on `PATH`.

## Repository layout

```text
crates/plume-core     shared types: manifests, save bundles, sync decisions, plume.toml
crates/plume-server   axum + SQLite server (binary: plume-server)
crates/plume-client   client library and `plume` CLI
apps/desktop          Tauri v2 desktop app (web UI in apps/desktop/src)
docs/                 architecture, API, self-hosting, save sync, integrations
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

Not yet done:

- IGDB / PCGamingWiki metadata fetching (covers are local files for now)
- Delta (rsync-style) updates; today updates are per-file
- Per-user accounts (tokens are shared secrets)
- Mirroring save blobs to S3/Backblaze
- macOS launch support is parsed from `plume.toml` but untested
- Controller-friendly / SteamOS gaming-mode UI

## License

AGPL-3.0-or-later; see [LICENSE](LICENSE).
