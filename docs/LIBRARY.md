# How the library works

**Can I put my games on my server and install them on any device as easily as Steam?** Yes, for
DRM-free games. The library is a folder on your server, not on the device you play on. You drop
games in, the server works out what they are, and every device you log in on lists them and
installs them with one click or `plume install <id>`. No `plume.toml`, no per-game setup.

```text
 server folder -> scan -> metadata, art, saves, launch detection -> clients list games
      -> install (resumable, verified, only changed files) -> play -> save sync
```

## 1. Put games in a folder on the server

The server watches `library_dir` (`/games` in Docker). Everything below can be mixed freely:

```text
/games
  hades/                             plain folder: files exactly as they came
    Hades.exe
    Content/...
  hollow-knight/                     plain folder, Unity layout
    Hollow Knight.exe
    Hollow Knight_Data/...
  setup_dead_cells_1.0_(64bit)_(51298).exe    GOG installer (loose file)
  setup_dead_cells_1.0_(64bit)_(51298)-1.bin  its second part
  Celeste v1.4.zip                   loose archive
  stardew_valley_1_6_9_24310_70161.sh      GOG Linux installer
  outer-wilds/                       folder that holds only an installer: slug = folder name
    setup_outer_wilds_1.1.13.exe
```

- A **folder** with game files is a game; its id (slug) is the folder name.
- A **loose archive or installer** becomes a game whose slug is derived from the file name
  (`Celeste v1.4.zip` -> `celeste`, `stardew_valley_1_6_9_24310_70161.sh` -> `stardew-valley`).
  If a folder with the same slug already exists, the folder wins and the file is ignored with a
  warning in the scan report.
- A **folder containing only installers/archives** (plus optional `plume.toml`, `.plume/`) is one
  game named after the folder.
- A **repack folder** (FitGirl, DODI, ElAmigos, ...: `setup.exe` with its own `.bin` archives such
  as `fitgirl-01.bin`, usually an `MD5/` folder) is one game named after the folder. Only running
  its installer rebuilds the game, so Plume installs it when `[unpack] run_installers` is on
  ([SELF_HOSTING.md](SELF_HOSTING.md#repacks)), and marks it `unsupported` otherwise.

Supported inputs: `.zip`, `.7z`, `.tar`, `.tar.gz`/`.tgz`, `.tar.xz`, `.tar.zst`, `.tar.bz2`,
`.rar`, GOG/Inno Setup `setup_*.exe` (including multi-part `.exe` + `-1.bin`, `-2.bin`), NSIS
`.exe`, `.iso` disc images holding one of those, and GOG Linux `.sh`. `.dmg`/`.pkg`, and
installers of other kinds, are recognised but marked `unsupported`: run those on a PC and put the
installed game's folder in the library. The details
(slug rules, external tools, safety, status) are in
[SELF_HOSTING.md](SELF_HOSTING.md#archives-and-installers).

### Updates and DLC

A game folder may hold add-ons in `update/` and `dlc/` subfolders (also `updates/`, `patch/`,
`patches/`, `dlcs/`), each item an installer or archive, or a release folder holding them. This is
how Questarr files a patch or DLC for a game it already has:

```text
/games
  Kaizen/
    Kaizen.v1.0.zip                    the game
    dlc/Kaizen.Extra.Levels/extra.zip  applied next
    update/Kaizen.Update.v1.9/u.rar    then the updates, in version order (v1.9 before v1.10)
    update/Kaizen.Update.v1.10/u.rar
```

Plume unpacks the game, then the DLC, then the updates over it, later files replacing earlier
ones, and serves the result. A new update arriving is a changed source: the game is unpacked again
and clients get only the changed files. This also works over a plain game folder (it is then
copied to the unpacked tree first) when its add-ons are installers or archives, or updates of
plain files in their own release folder (`update/Game.Update.v1.2/...`, how Questarr files them).
A plain `DLC/` folder, or plain files directly in `update/` or `patches/`, belong to the game, as
many games ship such folders, and are served as they are. A plain update is therefore not applied
when the game folder also has a plain `dlc/` folder: the update is then served as files in
`update/` (copy it over the game by hand, or use an archive). GOG patch installers that carry binary diffs cannot be applied this way; use
the full installer of the new version.

Unpacking happens once, in the background, on the server. The game shows up immediately with a
status (`pending`, `unpacking`, ...) and becomes installable when it is `ready`. While it unpacks,
the apps show how far it is; for installers that is an estimate from the game's expected size
([SELF_HOSTING.md](SELF_HOSTING.md#expected-game-sizes)).

## 2. The server learns about each game

After a scan (at startup, every `scan_interval_secs`, or `POST /api/v1/library/scan`), the server:

1. **Hashes the files** into a manifest (SHA-256 per file; only changed files are rehashed).
2. **Fetches metadata and art**: description, genres, cover/hero/logo/header from IGDB (optional
   keys) or the keyless Steam store. Wrong match? Fix it in the app or with `plume meta`.
3. **Finds save locations** from the community Ludusavi manifest; for games it does not know, the
   first play session on any device detects them for everyone.
4. **Detects what to launch**, so no `plume.toml` is needed. Priority: `plume.toml` > a choice
   you pinned > GOG metadata (`goggame-*.info` play tasks, Linux `start.sh`) > Ludusavi launch
   entries > file heuristics. Details: [Launch detection](SELF_HOSTING.md#launch-detection).
   The IDs it learns on the way (GOG id from `goggame-<id>.info`, Steam appid from
   `steam_appid.txt`) improve metadata matching, save paths, wishlist fulfilment and the
   "owned" marks on the Discover page.

You can always override with a `plume.toml`, or pick the executable in the app (*Choose
executable...*) or with `plume launch <id> --pin <exe>`.

## 3. Clients list and install

On any device: `plume login http://server:7878 --token ...`, or enter the URL and token in the
desktop app. The list shows every game with its art, size and source status. Installing downloads
the manifest and only the files that are missing or different:

- **Resumable**: interrupted downloads continue (`Range`), partial files are kept.
- **Verified**: every file is checked against its SHA-256.
- **Only what changed**: updates re-download changed files and delete removed ones (per-file;
  there is no rsync-style delta inside a file yet).
- Games still unpacking, failed or unsupported cannot be installed yet (`409 not_ready`; the CLI
  shows the status and message).

## 4. Play

`plume play <id>` (or Play in the app) pulls newer saves, launches, and pushes saves when the game
exits. On Windows it runs the executable directly. On Linux and SteamOS/Steam Deck, Windows builds
run through [umu-launcher](https://github.com/Open-Wine-Components/umu-launcher) (Proton) with a
managed prefix per game; native Linux builds run directly. Controller users get Big Picture mode
and one-command Steam shortcuts: [STEAMOS.md](STEAMOS.md). Save sync rules, including the
Local-vs-Cloud conflict dialog: [SAVE_SYNC.md](SAVE_SYNC.md).

## Live check: zero configuration

A real run against a library with **no** `plume.toml` or `.plume/` anywhere:

```text
Celeste v1.4.zip
hollow-knight/                       (Unity-style folder)
stardew_valley_1_6_9_24310_70161.sh  (GOG Linux installer)
```

| Slug | Source | Launch target | Why |
| --- | --- | --- | --- |
| `celeste` | archive | `Celeste.exe` | Ludusavi launch entry |
| `hollow-knight` | folder | `Hollow Knight.exe` | heuristics (Unity layout, title match) |
| `stardew-valley` | GOG Linux installer | `start.sh` | GOG layout |

All three matched Steam metadata and Ludusavi save paths. The client installed them and produced
`umu-run '.../Hollow Knight.exe'` for the Windows build and a native `start.sh` launch command for
Stardew Valley.

## Reaching your server from other devices

On the home network use `http://<server-ip>:7878`. From elsewhere, either put the server behind a
TLS reverse proxy (Caddy/nginx, with `Range` and large-download settings:
[SELF_HOSTING.md](SELF_HOSTING.md#reverse-proxy)) or keep it private on a VPN such as Tailscale or
WireGuard and use the VPN address. Always set a token if the server is reachable beyond a trusted
LAN.

## Discover

The client also has a store-like **Discover** page for games you do not own, backed by GOG and
Steam catalogue data fetched (and cached) by your server, with one-click wishlisting. See
[SELF_HOSTING.md](SELF_HOSTING.md#discover) and the [README](../README.md#discover).

## Things to know

- Disk use: an unpacked game exists twice on the server (original + unpacked copy) unless
  `[unpack] delete_source_after = true`. Unpacked games live in `<data_dir>/unpacked`.
- Plume distributes files you already own; it does not download, search for, or license games.
