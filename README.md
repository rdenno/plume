<p align="center"><img src="assets/plume-icon.svg" alt="Plume" width="128"></p>

<h1 align="center">Plume</h1>

<p align="center">A self-hosted, DRM-free game library with Steam-Cloud-style save sync.</p>

Plume is a small server you run at home and a launcher (CLI and Tauri desktop app) you run on
your devices. The server hosts your DRM-free game builds. The launcher installs them, runs them
(through Wine/Proton on Linux when needed) and keeps your saves in sync between devices.

**New to Plume? Read [How the library works](docs/LIBRARY.md):** put your DRM-free games (folders,
zips, GOG installers) on your server and install them on any device as easily as on Steam.

## Features

- **Drop in anything, no config.** Plain folders, loose archives (`.zip`, `.7z`, `.tar.*`, `.rar`),
  GOG installers (`setup_*.exe` + `.bin`, Linux `.sh`) and installer-only folders all become
  games; the server unpacks them in the background. See
  [docs/LIBRARY.md](docs/LIBRARY.md).
- **Automatic launch detection.** No `plume.toml` needed: the server finds the executable from
  GOG metadata, Ludusavi launch entries or file heuristics. Wrong pick? Choose another
  executable in the app or with `plume launch`.
- **Discover.** A store-like page of games you do not own (trending, new, top rated, categories,
  search) from GOG and Steam, cached by your server, with one-click wishlisting. See
  [Discover](#discover).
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
- **Play time, Steam style.** Every launch is timed (sleep excluded, launchers that exit early
  still counted) and added up across devices: total, last two weeks, last played, per device and
  platform, and "playing now on…". Offline sessions upload later.
- **Achievements without accounts.** GOG builds report to a local stand-in for the Galaxy
  service, and Steam API emulator setups you configured yourself (`steam_settings/`) are found and
  read automatically. Unlocks sync between devices and show Steam rarity. Plume never signs in to
  a store and never touches `steam_api` files. See [docs/ACHIEVEMENTS.md](docs/ACHIEVEMENTS.md).
- **Metadata and art.** The server fetches descriptions, genres and cover/hero/logo/header art
  from IGDB (optional Twitch credentials) or, with no setup, the Steam store. Wrong match? Fix it
  from the dashboard, the desktop app or `plume meta`. Local `.plume/*` images always win.
- **Manage other devices.** See what is installed on your other machines and install or uninstall
  games there, from the desktop app or `plume devices`. Opt-in per device; requests wait while a
  device is offline. See [Other devices](#other-devices).
- **Controller / SteamOS mode.** A fullscreen Big Picture layout (auto-enabled on Steam Deck),
  and one-command "add to Steam" shortcuts that keep cloud saves working in Gaming Mode. See
  [docs/STEAMOS.md](docs/STEAMOS.md).
- **Android app.** Manages the games on your other devices, or installs them onto the phone or
  tablet: native APKs directly, Windows games with a built-in Winlator (Wine + Box64, set up on
  first use) or handed to an app such as GameNative. Early; see
  [docs/ANDROID.md](docs/ANDROID.md) for what does and does not work.
- **Wishlist and webhooks.** A small REST API plus HMAC-signed webhooks let tools such as
  Questarr hand finished downloads to Plume. See [docs/INTEGRATIONS.md](docs/INTEGRATIONS.md);
  setting up Plume with Questarr: [docs/QUESTARR.md](docs/QUESTARR.md).
- **Token auth** on every API route except `GET /api/v1/info`.
- **One SQLite file** plus plain files on disk; trivial to back up.

Non-goals: no indexer/torrent/Usenet support, no DRM, no manual snapshot UI.

## Screenshots

| | |
| --- | --- |
| ![Library in the Graphite theme](apps/desktop/docs/screenshots/desktop-library.jpg) | ![Library in the Classic theme](apps/desktop/docs/screenshots/classic-library.jpg) |
| Library in Graphite, the default theme | The same library in the Classic theme |
| ![Big Picture shelves](apps/desktop/docs/screenshots/bigpicture-shelves.jpg) | ![Game detail in the desktop app](apps/desktop/docs/screenshots/desktop-detail.jpg) |
| Big Picture mode (controller / Steam Deck) | Desktop game detail with metadata and art |
| ![Save conflict in Big Picture](apps/desktop/docs/screenshots/bigpicture-conflict.jpg) | ![Launch screen used by Steam shortcuts](apps/desktop/docs/screenshots/play-launching.jpg) |
| Local vs. Cloud save conflict | `--play` launch screen from Steam |
| ![Discover home](apps/desktop/docs/screenshots/discover-home.jpg) | ![Discover store page](apps/desktop/docs/screenshots/discover-item.jpg) |
| Discover: games you do not own | Store page with one-click wishlist |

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

Put each game in `games/<slug>/` (lowercase letters, digits, `-`, `_`, `.`), or just drop a
`.zip`/`.7z` archive or a GOG installer into `games/` and let the server unpack it. A `plume.toml`
is optional. Try the demo games: `cp -r examples/library/* games/`, then
`curl -X POST -H "Authorization: Bearer $PLUME_TOKENS" http://localhost:7878/api/v1/library/scan`.

### Server with cargo

```sh
cargo run --release -p plume-server -- \
  --library ./examples/library --data-dir ./data --token change-me
```

Without any `--token` auth is disabled (the server logs a warning). See
[docs/SELF_HOSTING.md](docs/SELF_HOSTING.md) for all options.

Metadata/art (Steam store), Ludusavi save paths, launch detection and Discover work out of the box.
Unpacking GOG installers needs `innoextract` and RAR/NSIS needs `7z`/`unrar` on the server; the
Docker image includes `innoextract` and `7z`. For IGDB, create a free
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
plume playtime [id]              # play time across devices (all games, or one in detail)
plume achievements <id> [--all]  # definitions, unlocks, rarity and where they come from
plume paths <id>                 # alias: saves-paths; source, templates and folders of a game's saves
plume meta search <query>
plume meta match <id> (--igdb N | --steam N | --search TITLE)
plume meta refresh <id>
plume steam status
plume steam add <id>... | --all [--cli]
plume steam remove <id>... | --all
plume launch <id>                # current launch targets and scored candidates
plume launch <id> --pin EXE [--platform P] [-- ARGS...]   # pin an executable (path in the game)
plume launch <id> --unpin [--platform P]
plume discover [--section ID]    # store front page (trending, new, top rated, ...)
plume discover browse [--category C] [--sort S] [--drm-free] [--page N] [QUERY...]
plume discover show <key> | want <key> | categories     # key: gog:ID or steam:ID
plume wishlist [list] | wishlist add <title> [--igdb N] [--steam N] [--platform P] | wishlist rm <id>
plume save-only add <title> [--steam-appid N] [--igdb N]  # keep the saves of a game installed elsewhere
plume save-only remove <id>      # forget it (cloud saves stay); sync one with `plume sync <id>`
plume devices [list] | devices install <device> <game> | devices uninstall <device> <game>
plume devices cancel <device> <command> | devices forget <device>
plume agent [--interval SECS] [--once]    # headless: stay online and run queued commands
```

`--platform` is `windows`, `linux` or `macos` (default: this device). `--sort` is `trending`,
`new`, `upcoming`, `rating` or `title`; categories look like `genre:rpg`,
`tag:indie`, `feature:...` (see `plume discover categories`). `plume games` shows the unpack status
of games that are not ready yet.

Global flags: `--config <file>` (env `PLUME_CLIENT_CONFIG`) and `-y/--yes` (non-interactive: launch
when offline, abort on save conflicts). Config keys for `config set`: `server_url`, `token`,
`device_name`, `library_dir`, `prefixes_dir`, `data_dir`, `umu_run`, `default_proton`,
`ludusavi_manifest` (optional offline fallback; normally unneeded because the server owns the
Ludusavi manifest), `download_concurrency`, `remote_manage` (`true`/`false`, default `false`),
`galaxy_stand_in` (`true`/`false`: capture achievements of GOG builds, default `true`),
`app_updates` (`auto`/`ask`/`off`), `run_in_tray` and `auto_sync_saves` (desktop app, both
default `true`).
The config file lives in the platform config dir
(`~/.config/plume/config.toml` on Linux); data (games, prefixes, `save-backups/`, `state.json`)
in `~/.local/share/plume/`.

### Other devices

Every device running the desktop app or `plume agent` appears on the *Devices* page and in
`plume devices`, with its installed games and free space. To let others manage a device, turn on
*Settings -> Remote management* there, or:

```sh
plume config set remote_manage true
plume agent                      # not needed while the desktop app is open
```

Then, from anywhere: `plume devices install "Steam Deck" celeste`. A remote uninstall never deletes
Wine prefixes or saves: it uploads changed saves first (and refuses if it cannot), then removes only
the files Plume downloaded that are still unchanged.

**Security:** server tokens are shared secrets. Anyone who has one (or anyone who can reach a
server with authentication disabled) can queue installs and uninstalls on every opted-in device.

### Discover

The *Discover* page (desktop app, Big Picture mode and `plume discover`) shows games you do not
own, like a store front: featured games, trending, new arrivals, top rated, coming soon, popular on
Steam and genre shelves, plus categories, sorting and search. The front page changes every day,
never shows the same game twice, leaves out games you already own and picks genre shelves from
what your library actually has. Wishlisted items are marked, and one click adds a game to your wishlist (the same wishlist that
[Questarr and other tools](docs/INTEGRATIONS.md) fulfil). Data comes from the keyless GOG catalogue
and Steam store APIs.

Privacy: only your server queries GOG and Steam, and it caches the answers; no account or
credentials are involved. (The desktop app loads store cover images directly from the stores'
CDNs.) Turn it off with `[discover] enabled = false`, `PLUME_DISCOVER=false` or
`--discover false` ([details](docs/SELF_HOSTING.md#discover)).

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
`plume-desktop --play <id>` is the entry point for Steam shortcuts. Closing the window keeps the
app running in the system tray (Settings → Background: tray, start at login with `--tray`,
background save sync, see [docs/SAVE_SYNC.md](docs/SAVE_SYNC.md#background-sync-desktop-app)),
and a second start brings the running one forward. See
[docs/STEAMOS.md](docs/STEAMOS.md).

## Repository layout

```text
crates/plume-core     shared types: manifests, save bundles, sync decisions, plume.toml
crates/plume-server   axum + SQLite server (binary: plume-server)
crates/plume-client   client library and `plume` CLI
apps/desktop          Tauri v2 desktop and Android app (web UI in apps/desktop/src)
docs/                 library guide, architecture, API, self-hosting, save sync, integrations,
                      SteamOS, Android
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

- Archive and installer unpacking (zip/7z/tar/rar, GOG and Inno Setup/NSIS installers, GOG Linux `.sh`)
- Zero-config launch detection (GOG, Ludusavi, heuristics) with pinning
- Discover store page (GOG + Steam) with one-click wishlist
- Controller / SteamOS Big Picture mode, `--play` launch screen and Steam shortcuts with grid art
- IGDB and Steam metadata and art, with match fixing
- Automatic save detection: server-side Ludusavi matching plus client detection for unknown games
- Play time across devices and achievements from GOG Galaxy builds and Steam API emulator setups

Not yet done:

- Discover: IGDB-backed sections, filters beyond category/sort/DRM-free
- `.dmg`/`.pkg` installers (marked `unsupported`)
- PCGamingWiki metadata
- Delta (rsync-style) updates; today updates are per-file
- Per-user accounts (tokens are shared secrets)
- Mirroring save blobs to S3/Backblaze
- macOS launch support is parsed from `plume.toml` but untested

## License

AGPL-3.0-or-later; see [LICENSE](LICENSE). The Android app includes
[Winlator](https://github.com/brunodev85/winlator) (LGPL-2.1), with its source and Plume's
changes in [apps/desktop/src-tauri/gen/android/winlator](apps/desktop/src-tauri/gen/android/winlator/PLUME.md).
