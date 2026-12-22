# Play time and achievements

Plume tracks play time for every game and captures achievements where a DRM-free build gives it
something to capture. It never signs in to GOG, Steam or any other store, and it never installs,
downloads or modifies `steam_api` libraries or other DRM components.

## Play time

Every launch through Plume (CLI, desktop app, Steam shortcut) is a session:

- Time is measured with a monotonic clock, so a suspended Steam Deck does not count.
- On Linux the game runs in its own process group and the session lasts until every game process
  has exited. Launchers that start the real game and quit are still timed correctly. Wine/Proton
  helpers (`wineserver`, `services.exe`, `pressure-vessel`, …) are ignored.
- Totals are added up across devices on the server: total, last two weeks, last played, per
  device and per platform (Windows, Linux, macOS, Proton). While a game runs, other devices show
  "playing now on <device>".
- Sessions are queued locally and uploaded when the server is reachable, so offline play counts.
  If Plume or the machine dies mid-session, the session is recovered at the next start from a
  checkpoint written every minute.

Where to see it: `plume playtime`, `plume playtime <id>`, `plume info <id>`, the game page in the
desktop app, the dashboard API (`GET /api/v1/games/{id}/playtime`).

## Achievements

A game only reports achievements to the store SDK it was built with. Plume can capture two
of them:

| Build | How Plume captures | What it needs |
| --- | --- | --- |
| GOG build with the Galaxy SDK (`Galaxy64.dll`) | A local stand-in for the Galaxy service, on this computer, for the session | The game's achievement definitions (see below) |
| Steam build with a Steam API emulator you set up (`steam_settings/` next to `steam_api64.dll`) | Reads the emulator's own files | Nothing: found automatically |
| Steam build without an emulator, Epic (EOS) builds | Not possible: the game talks to the Steam/Epic client | — |
| Games without an achievement SDK | Nothing to capture | — |

The game page shows which case applies.

### Steam API emulator setups (Goldberg, gbe_fork)

If you own a game and run its Steam build with an emulator you configured yourself, Plume picks
it up with no setup. At every launch it looks through the install for a `steam_settings/` folder
next to a Steam API library (so a setup added after installing counts too) and follows the
emulator's own rules to find its progress file: the app id from `steam_appid.txt`, and the save
folder from `GseSavePath`, `local_save_path` in `steam_settings/configs.*.ini`, `local_save.txt`
or the default `GSE Saves` / `Goldberg SteamEmu Saves` folder in `%APPDATA%` (inside the
Wine/Proton prefix) or `~/.local/share`.

- Before launch, unlocks from your other devices are added to the emulator's progress file, so
  the game shows them as unlocked. Plume only adds entries and never removes anything.
- While the game runs, the file is checked every few seconds and new unlocks show a
  notification.
- After the game exits, unlocks are uploaded together with the definitions from
  `steam_settings/achievements.json` (names, descriptions, icons).

Plume only reads and merges these files. It does not ship, download, update or configure the
emulator.

### GOG Galaxy builds

GOG builds call the Galaxy SDK, which looks for GOG Galaxy's local service on
`127.0.0.1:9977`. For the length of the session Plume listens there instead and answers as a
signed-in local user: it serves the achievement list, records unlocks and stats, and reports
your play time. No GOG account is involved and nothing is sent to GOG.

The SDK can only unlock achievements it was told about, by key. GOG serves the list only to
signed-in users, so Plume gets it from one of these, best first:

1. `<game>/.plume/achievements.json` in the server's library (optionally `stats.json`), in the
   Goldberg format: `[{"name": "KEY", "displayName": "...", "description": "...",
   "hidden": "0", "icon": "icons/key.png", "icongray": "icons/key_gray.png"}]`. Icons are
   relative to `.plume/`.
2. `steam_settings/achievements.json` shipped inside the game files.
3. Steam's public achievement list for the game's Steam app id (names only). Many developers
   use the same keys on both stores, but not all; this is shown as "names from Steam".

Without any of these the stand-in does not start and the game runs as before.

Other details:

- The SDK loads GOG's "GalaxyPeer" library from the folder the service names. Plume downloads it
  once from GOG's public component CDN (no account), checks its SHA-256 and rechecks for updates
  daily. If it cannot be downloaded, the game runs without the stand-in.
- If GOG Galaxy (or another launcher's replacement) already uses the port, Plume leaves it alone.
- Turn it off with `plume config set galaxy_stand_in false` or in the desktop app's settings.

### Sync and display

Progress is merged on the server: unlocks are a union (the earliest time wins) and
increment-only stats keep the highest value, so devices can sync in any order and offline
unlocks upload later. With a Steam app id, the server also shows how rare each achievement is
(Steam's public global percentages, `[achievements] steam_rarity`).

Where to see it: `plume achievements <id>`, `plume info <id>`, the game page in the desktop app
(with icons and a toast on unlock), `GET /api/v1/games/{id}/achievements`, and the
`achievement.unlocked` webhook.

## Limitations

- **GOG builds need definitions.** Without `.plume/achievements.json`, shipped
  `steam_settings/`, or matching Steam keys, unlocks of GOG builds cannot be captured. The
  Steam-name guess fails when the developer used different keys on GOG, and then those unlocks
  are lost.
- **Some GOG builds may not connect.** Certain Galaxy SDK versions (Cuphead, for example) first
  try to start a Windows service called `GalaxyCommunication` and give up when it does not
  exist. Plume does not register Windows services. The stand-in has not been tested against
  every SDK version.
- **No overlay.** Unlock notifications appear in Plume (desktop toast, CLI line), not over the
  game. In Steam Deck Gaming Mode you see them after returning to Plume.
- **Stats from emulator setups are not synced**, only unlocks. GOG builds sync stats.
- **Clearing an achievement does not propagate.** Merging is a union, like Steam's offline
  behaviour, so an achievement cleared on one device comes back from another.
- **Play time process tracking is Linux-only.** On Windows and macOS only the started process
  is timed, so a launcher that exits right away ends the session early. On Linux a background
  process the game leaves running (other than known Wine helpers) keeps the session open.
- **Up to one minute can be lost** if the machine loses power mid-session.
- **Rarity needs outbound access** to `api.steampowered.com` from the server; turn it off with
  `[achievements] steam_rarity = false`.
