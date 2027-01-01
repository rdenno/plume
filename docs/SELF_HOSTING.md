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
| `settle_secs` | n/a | n/a | `120` | A new or changed game folder is listed once nothing in it changed for this long, and a game whose folder disappeared is removed once it stayed away this long ([Library layout](#library-layout)); `0` = at once |
| `manage_library` | `--manage-library` | `PLUME_MANAGE_LIBRARY` | `false` | Delete games from the dashboard and remove leftover folders ([Deleting games](#deleting-games)); needs a writable library |
| `imports_dir` | `--imports` | `PLUME_IMPORTS` | none | A folder the dashboard may pick game update files from, besides the library ([Updating a game's files](#updating-a-games-files)); read-only is fine |
| `[updates] backup_days` | n/a | n/a | `3` | Days a game's previous files are kept after an update, for **Restore previous version** |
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
| `[discover] enabled` | `--discover <bool>` | `PLUME_DISCOVER` | `true` | Store browsing (GOG / Steam) for the Discover page |
| `[discover] country` / `locale` | n/a | n/a | `US` / `en-US` | Store region and language |
| `[discover] gog` / `steam` | n/a | n/a | `true` / `true` | Enable each catalogue provider |
| `[unpack] enabled` | n/a | n/a | `true` | Unpack archives and installers found in the library |
| `[unpack] dir` | n/a | n/a | `<data_dir>/unpacked` | Where unpacked games are stored |
| `[unpack] delete_source_after` | n/a | n/a | `false` | Delete the archive/installer files after a successful unpack |
| `[unpack] max_unpack_bytes` | n/a | n/a | `549755813888` (512 GiB) | Cap on the extracted size of one game (alias `max_bytes`) |
| `[unpack] innoextract` / `sevenzip` / `unrar` | n/a | n/a | `innoextract` / `7z` / `unrar` | External tools: name on `PATH` or absolute path |
| `[unpack] run_installers` | n/a | n/a | `false` | Install [repacks](#repacks) by running their installer (under Wine on Linux) |
| `[unpack] wine` / `xvfb_run` | n/a | n/a | `wine` / `xvfb-run` | Wine, and the virtual display it runs installers in (not used when `DISPLAY` is set) |
| `[unpack] installer_timeout_secs` | n/a | n/a | `14400` (4 h) | How long one installer may run |
| `[unpack] installer_stall_secs` | n/a | n/a | `1800` (30 min) | Stop an installer that has written nothing for this long (`0`: never) |

A commented example is in [`examples/server/plume-server.toml`](../examples/server/plume-server.toml).
Generate a token with `openssl rand -hex 24`. The `[metadata]`, `[ludusavi]` and `[discover]`
tables also accept undocumented endpoint overrides (`igdb_base_url`, `twitch_token_url`,
`gog_catalog_base_url`, ...) meant for tests and mirrors.

## Metadata and save paths

Both features work with no configuration. The server needs outbound HTTPS to
`raw.githubusercontent.com` (Ludusavi manifest), `store.steampowered.com` and Steam's CDN, and
optionally `api.igdb.com`, `id.twitch.tv` and `images.igdb.com`, and for
[expected game sizes](#expected-game-sizes) `api.steamcmd.net` and `api.gog.com`. Everything is fetched by the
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

## Archives and installers

You do not have to unpack anything by hand. The server turns these into games (details of how
this fits the whole workflow: [LIBRARY.md](LIBRARY.md)):

| Dropped into the library | Slug |
| --- | --- |
| a loose file `<Name>.<ext>` in the library root | slugified file name |
| a folder that contains only archives/installers (plus optional `plume.toml`, `.plume/`, `.txt`/`.nfo`/images) | the folder name (must be a valid slug) |
| multi-part GOG installer: `setup_x.exe` + `setup_x-1.bin`, `-2.bin`... | one game |

Slug derivation strips the extension, bracketed groups (`(64bit)`, `(GOG)`, `[x]`), version
numbers (`v1.4`, `1.5.78.11833`, `build 123`), platform/noise words (`setup`, `gog`, `win`, `linux`,
`64bit`, `installer`, ...) and trailing build numbers. Examples:

- `setup_hollow_knight_1.5.78.11833_(64bit)_(51298).exe` -> `hollow-knight`
- `Celeste v1.4.zip` -> `celeste`
- `stardew_valley_1_6_9_24310_70161.sh` -> `stardew-valley`

A file whose slug cannot be derived is skipped with a warning; if a plain game folder with the same
slug exists it wins and the file is ignored (warning in `errors` of the scan report).

Formats: `.zip`, `.7z`, `.tar`, `.tar.gz`/`.tgz`, `.tar.xz`, `.tar.zst`, `.tar.bz2` are unpacked
in-process. These need an external tool on the server:

| Input | Tool | Notes |
| --- | --- | --- |
| GOG / Inno Setup `.exe` (`setup_*.exe`, or an exe that contains the Inno marker) | `innoextract` | GOG `app/` becomes the game root; `__redist`, `tmp`, `commonappdata` are dropped |
| other `.exe` installers (NSIS) | `7z` | an installer that is neither is marked `unsupported` |
| `.iso` disc images | `7z` | the installer or archive on the disc is unpacked; autorun files and the disc's other folders are left out. A disc without one is marked `unsupported` |
| `.rar` | `unrar`, else `7z` | `7z` only works if it was built with the RAR codec; Debian's `p7zip-full` is not |
| GOG Linux `.sh` (MojoSetup) | none | built in; `data/noarch/` becomes the root |
| `.dmg`, `.pkg` | n/a | always `unsupported` |

The **Docker image already includes `innoextract`, `p7zip-full` (`7z`) and `unrar`**. On a
bare-metal install, install the tools you need: `apt install innoextract p7zip-full`, plus
`unrar` from Debian's `non-free` component for `.rar` (Debian's `7z` lists RAR but cannot
extract it: every file fails with `Unsupported Method`; `unrar-free` does not read RAR5).
Override locations with `[unpack] innoextract`, `sevenzip`, `unrar`. A bare `game.exe` is a game, not an installer: loose `.exe` files only count when their
name contains `setup`/`install` or they have `-N.bin` parts.

### Repacks

A repack (FitGirl, DODI, ElAmigos, ...) is a `setup.exe` that rebuilds the game from its own
compressed `.bin` archives, which only that installer can open; innoextract would only get the
installer's own files. Plume recognises a folder holding a `setup*.exe`, `.bin` files that are not
the installer's own parts, and a repack marker (`fitgirl-*.bin`, `fg-*.bin`, `dodi*.bin`,
`elamigos*.bin`, a "Verify BIN files" script or an `MD5/` folder). The folder is one game; every file
in it belongs to the source.

With `[unpack] run_installers = true` the unpack worker runs the installer unattended with its
default choices (`/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /NOCANCEL /SP- /DIR=...`), waits for it
(at most `installer_timeout_secs`), and the installed folder becomes the game, minus the
uninstaller. A non-zero exit code or an empty install marks the game `failed`, and so does an installer
that writes nothing for `installer_stall_secs`: a repack's own error box (a damaged download, a
full disk) waits for a click that never comes. Wine runs with a UTF-8 locale, so files with
non-ASCII names can be created.

After unpacking, a repack often starts helpers that wait for a click: QuickSFV, which checks the
installed files against the repack's `.md5` list, and redistributable installers (DirectX, Visual
C++, .NET). Plume watches the processes of the installer's own Wine prefix: when QuickSFV starts it
checks the `.md5` list itself and ends QuickSFV (a file that does not match fails the game with its
name), and it ends redistributable installers, which would only install into the throwaway
prefix. The installer then finishes and the game is added. (Linux only; a Windows server runs the
installer directly.) On Linux this runs
under Wine in a virtual display (`xvfb-run`): build the image with
`docker build --build-arg WINE=true` (about 2 GB more: 32-bit Wine, which Inno Setup installers
need, and Xvfb). Each install gets a new Wine prefix, deleted afterwards. On a Windows server the
installer runs directly.

**This runs a program you downloaded on your server.** The Wine prefix only shows the installer
its own folder (`D:`) and the staging directory (`E:`) as drives, instead of the whole filesystem
(Wine's default `Z:`), which keeps an ordinary installer in its lane. It is not a sandbox: Wine
does not isolate programs, so a malicious installer can still reach whatever the server's user
can (the library, `data_dir`) and the network. Only turn this on for sources you trust as much as
software you would run yourself, and keep backups of `data_dir`.

Where things go: files are unpacked to `<data_dir>/unpacked/<slug>/` (or `[unpack] dir`) via a
staging directory and an atomic rename; an archive that wraps everything in one top-level folder
is unwrapped.

Archives that wrap an installer: many releases are an archive holding the real installer
(`Game.v1.0.GOG/setup_game_1.0.exe`, maybe with `-N.bin` parts) next to a README, `.nfo` or `.url`
links. When an extracted archive holds nothing but installers/archives and such ignorable files,
those are unpacked too (two levels at most: an archive in an archive holding an installer), so
the game is the installed tree, not the installer. A game archive that also ships its own exe
(`Game.exe` next to `Setup.exe`) is left as it is. Unpacking runs on a single background worker, one game at a time. **Disk use:**
you keep the original archive and the unpacked copy, so budget for both, unless you set
`delete_source_after = true` (the originals are deleted after a successful unpack; this needs a
writable library, so drop `:ro` from the Docker volume).

Status (`GameInfo.source.status`, shown by `plume games` and the apps):

| Status | Meaning |
| --- | --- |
| `pending` | queued |
| `unpacking` | being extracted or installed; `source.progress` says how far it is |
| `failed` | extraction error (`source.message`); retried after a server restart or when the files change |
| `unsupported` | format recognised but the tool is missing (message says which) |
| `ready` | installable |

Manifest and file routes answer `409 not_ready` for games that are not `ready`, and `plume install`
refuses them. Interrupted jobs and `failed`/`unsupported` ones are retried at startup (so installing
a missing tool and restarting fixes them).

Re-unpacking: the server fingerprints names, sizes and mtimes of the source files; if they change
the game is unpacked again, and the old tree is kept until the new one is ready. Removing the
source removes the unpacked game (unless it was deleted by `delete_source_after`).

Safety: entry paths must be relative with no `..` (zip-slip guard), symlinks and hard links are
skipped, and the total extracted size is capped by `max_unpack_bytes`. External tools get the same
checks on their output.

Metadata overlay: an unpacked game's `plume.toml` and `.plume/` art live next to the source, in
`<library>/<slug>/` (a folder holding nothing but those files is treated as the overlay for the
same-named loose archive or installer). The scanner reads them from there and falls back to a
`plume.toml` inside the unpacked tree. They never become part of the download.

```toml
[unpack]
enabled = true
# dir = "/data/unpacked"
delete_source_after = false
# max_unpack_bytes = 549755813888
# innoextract = "innoextract"   # sevenzip = "7z", unrar = "unrar"
```

## Launch detection

You do not have to write `[launch.*]`. For every platform the server picks the executable in this
order, and reports the origin in `GameInfo.launch_sources` (`manifest`, `pinned`, `gog`, `ludusavi`,
`detected`, `none`):

1. `plume.toml` `[launch.<platform>]`
2. an executable **pinned** by a user (desktop *Choose executable...*, `plume launch`, or
   `POST /games/{id}/launch`); survives rescans
3. **GOG layout**: the primary (or other `game`-category) play task of `goggame-<id>.info`
   (Windows), or `start.sh` in the root (Linux)
4. **Ludusavi** `launch` entries of the matched game whose path exists in the build (64-bit and
   matching OS preferred)
5. **Heuristics** over every candidate file

Heuristic scoring (additive; the best candidate per platform wins, the rest are listed as
candidates): base 100; `.exe` files need PE magic, Linux candidates are ELF files, `*.x86_64`,
`*.x86` or executable `*.sh`, macOS `*.app/Contents/MacOS/*`. Skipped: files under `redist`,
`_CommonRedist`, `DirectX`, `support`, `tools`, `installers`, ... Penalised: installers, uninstallers,
redistributables and crash handlers (-300), `*report*` (-200), `*server*`/`*editor*`/`*benchmark*`
(-80), `*config*`/`*settings*` (-60), `*launcher*` (-30; some games need it). Rewarded: file name
equal to the title or slug (+120), containing it (+70) or resembling it (+40); shallow depth
(-8 per level, max -40); Unity layout `X.exe` + `X_Data/` (+60); Unreal root stub next to
`*/Binaries/*/*-Shipping.exe` (+80, the shipping exe itself +20); size (+4 per doubling over
1 MiB, max +20); 64-bit markers (+15) over 32-bit (-15). Candidates scoring 0 or less are dropped.
GOG primary tasks score 1000, other GOG tasks 400, Ludusavi entries 800 (+20 for 64-bit).

Inspect or override from the CLI: `plume launch <id>` lists candidates with scores and reasons.

While reading the build the detector also learns the GOG product id (`goggame-<id>.info`) and
Steam appid (`steam_appid.txt`). These feed metadata matching (`steam_appid` is filled into the
game when empty), Ludusavi save paths, wishlist fulfilment (by `gog_id`) and the "owned" marks
in Discover.

## Discover

Discover is a store-like page of games you do **not** own, built from keyless public endpoints:
the GOG catalogue (`catalog.gog.com`, `api.gog.com`) and the Steam store
(`store.steampowered.com` and its CDN). Home sections (sparse ones are skipped): `spotlight`,
`recommended` (below), `trending`, `new`, `top_rated`, `upcoming`, `top_sellers` (Steam) and four genre shelves. Items
from both stores are merged by normalised title (GOG data wins). Each item is annotated per
request as owned (`owned_game_id`) or wishlisted (`wishlist_id`), and can be added to the
wishlist in one click. Item keys are `gog:<id>` or `steam:<id>`.

**Recommended for you** ranks candidate games against a taste profile built on the server; it
needs no other app. Candidates are the games Discover already fetched and, **when IGDB is
configured**, the games IGDB lists as similar to your library games (up to 10, strongest first)
plus well-rated games (rating 75+, 20+ ratings) in your top genres and themes, each linked to its
GOG or Steam page (IGDB games sold on neither are left out). IGDB results are cached for 6 hours.
Signals:

- every library game's genres (from its metadata), weighted by play time: an unplayed game counts
  0.6, ten hours or more 1.0;
- Discover feedback from the "..." menu on a game: **More like this** adds its genres, **Not
  interested** counts them against the profile and hides that game from Discover (searches still
  show it, so it can be undone).

Genre names from IGDB, Steam and GOG are put on one scale (`Role-playing (RPG)`, `RPG` and
`Role-playing` match); with IGDB, library games' themes count too. A candidate scores its genre
match (x3) and theme match (x2), a large bonus when IGDB lists it as similar to a library game
(x3, by that game's weight), and a bonus when critics rate it 80 or more. Owned, wishlisted and
hidden games are left out; the row takes picks in turns from each library game, and each pick
says why it is there ("Similar to Kaizen", "Because you play Undertale").

IGDB only helps once library games have IGDB metadata: games matched before IGDB was configured
keep their Steam metadata until it is refreshed (`[metadata] refresh_days`, or **Refresh
metadata** on the game). With no library metadata and no feedback the row
is not shown. Feedback is stored in `discover_feedback` (`GET /api/v1/discover/feedback`).

The home page is curated per request from cached, ranked provider pools (48 deep): a game
appears in at most one section (spotlight picks first), the selection rotates daily (each
pool's ranking is jittered by a date-seeded offset, so popular games stay near the top but the
mix changes every day and is stable within a day), games already in the library are left out,
and the four genre shelves are the library's most common genres first (rotating daily without
a library). Shelves with fewer than 4 items are dropped. Adult-only games (GOG `nsfw` /
`hentai` tags) are hidden unless `[discover] hide_adult = false`.

Plume never shows or transmits prices: Discover is for finding and wishlisting games, and the
store links on an item (`stores`) are for reference only.

**Privacy:** all catalogue and store-page requests are made by your server; clients only talk to
your server for them. No account, credential or personal data is sent, just catalogue queries
(plus the region parameters below). One caveat: Discover items carry remote image URLs
(`cover_url`, `header_url`, screenshots) and the desktop app loads those images directly from the
stores' CDNs, so those image requests come from the device. IGDB is not used by Discover.

**Caching:** responses are cached in memory and in SQLite (`discover_cache`) with these TTLs:
home 1 h, browse 30 min, details 24 h, categories 24 h; pages built while a provider failed are
cached for 5 min. Stale entries (up to 7 days past expiry) are served immediately and refreshed
in the background; a failing provider is not retried for 60 s, and one provider failing does not
fail the page.

```toml
[discover]
enabled = true
country = "US"       # store region
locale = "en-US"
gog = true           # either provider can be switched off
steam = true
hide_adult = true    # leave out adult-only games (GOG nsfw/hentai tags)
```

**Disable:** `[discover] enabled = false`, `PLUME_DISCOVER=false` or `--discover false`. The
`/discover*` routes then answer `400 bad_request` ("discover is disabled"). Setting only `gog = false` / `steam = false` disables one provider. The server
needs outbound HTTPS to `catalog.gog.com`, `api.gog.com` and `store.steampowered.com` when enabled (the apps also fetch
images from the stores' CDNs). API: [API.md](API.md#discover).

## Play time and achievements

Nothing to set up for play time: clients upload sessions and the server adds them up
([API](API.md#play-time)).

Achievements are captured on the clients ([ACHIEVEMENTS.md](ACHIEVEMENTS.md)); the server
stores definitions and merged progress. It can show how rare each achievement is, using
Steam's public global unlock percentages (no key, no account). Only games whose files show a
capturable SDK and that have a Steam app id (from `plume.toml`, `steam_appid.txt` or metadata)
are looked up.

```toml
[achievements]
steam_rarity = true   # fetch Steam's public unlock percentages (api.steampowered.com)
refresh_days = 7      # how often they are refetched
```

With `steam_rarity = false` the server makes no achievement-related requests. For a GOG build
whose achievement keys are not otherwise known, the Steam list also serves as a names-only
guess (marked as such); to give exact definitions, put a Goldberg-format
`achievements.json` (and optionally `stats.json`) into `<game>/.plume/`. Icons referenced
there are relative to `.plume/`.

## Linux compatibility ratings

Game pages and Discover pages of Steam games show the game's
[ProtonDB](https://www.protondb.com) tier (players' reports of how it runs with Proton) and its
Steam Deck review by Valve (Verified, Playable, Unsupported, with what the review flagged). The
server looks them up by Steam app id, with no key: library games in the background (a few each
hour), a Discover item when it is opened. Ratings are kept and looked up again after
`refresh_days`; `POST /api/v1/games/{id}/compat/refresh` does it now.
The desktop app shows them by default only on Linux (Steam Deck included); turn them on or off
on any device under Settings → Linux.

```toml
[compat]
enabled = true      # look up ProtonDB and Steam Deck ratings
refresh_days = 14
```

Neither ProtonDB nor the Deck report has a documented API (they are what those sites' own pages
use), so a change on their side can stop the lookups; a source that fails keeps its last answer.

## Expected game sizes

Discover pages and the wishlist show how big a game is before you add or download it. The server
looks it up by store id, with no key, and says where the number comes from:

| Shown as | Source |
| --- | --- |
| `52.3 GB installed` | Steam's own file lists, through [steamcmd.net](https://www.steamcmd.net) (a community service) |
| `about 60 GB` | the "Storage" line of the Steam page's system requirements, when the first has no answer |
| `107 GB download` | GOG's Windows installer, for games not on Steam |

Sizes are for the Windows build in English; DLC is listed apart. A size is looked up when a store
page is opened, and for wishlist items in the background; it is kept and looked up again after
`refresh_days`. Browsing sends no size requests: lists show only sizes already known.

The same number drives the progress bar of a game being installed from a repack or a GOG installer,
which do not say how much they will write. It is an estimate (a repack may hold DLC or leave
languages out), so it stops at 99 % until the installer is done. Zip and 7z archives list their
contents, so their progress is exact; for `.rar` and compressed `.tar` files only the amount written
so far is shown.

```toml
[sizes]
enabled = true      # look up expected sizes
refresh_days = 30
```

## Library layout

```text
/games
  celeste/
    plume.toml            optional metadata (excluded from the manifest)
    .plume/cover.png      optional art override: cover/hero/logo/header, png/jpg/jpeg/webp (excluded)
    .plume/achievements.json  optional achievement definitions (Goldberg format, excluded)
    Celeste.exe
    Content/...
  hello-plume/
    ...
```

- The directory name is the game id. It must match `[a-z0-9._-]+`, may not start with `.` and is at
  most 128 characters. Other directories are skipped with a warning.
- Everything except `plume.toml` and `.plume/` is part of the game and is served to clients.
- Without `plume.toml` the title is derived from the slug (`hollow-knight` -> `Hollow Knight`) and
  the launch target is detected automatically ([Launch detection](#launch-detection)).
- Loose archives, installers and installer-only folders become games too
  ([Archives and installers](#archives-and-installers)).
- Scans are incremental. Add or change a game, then wait for the next scan or call
  `POST /api/v1/library/scan` / `plume scan`.
- A game folder that is still changing (an import copying into it) is left alone until nothing in
  it changed for `settle_secs` (2 minutes): a new game shows up then, and devices keep the
  previous build of a changed one until the new one is complete. Plume looks again by itself.
  A game whose folder disappears stays listed for the same time, so one that is being replaced
  keeps its launch choices, match and save paths. While a game is being replaced its old listing
  stays, so a device installing it just then may fail its file checks; install it again once the new
  build is listed.
- If the library folder is missing or empty while two or more games are listed (a volume that did
  not mount, say), nothing is removed and the scan reports an error. Delete games from the
  dashboard to remove them all on purpose.
- A folder with no game files (empty, or only release info, checksums, links or images such as
  `codex.nfo`) is not a game: it is not listed and does not fulfil a wishlist item.
- A wishlisted game that arrives in the library leaves the wishlist, like a bought game on Steam;
  one you already have cannot be wishlisted. Store ids decide whether it is the same game (GOG,
  Steam, IGDB, from `plume.toml`, fetched metadata or files such as `steam_appid.txt`); the title
  decides only when no id contradicts it, with edition words such as "Ultimate Edition" ignored.
  Discover's **In library** uses the same rule. An archive or installer counts once it is
  unpacked (`ready`).

### Deleting games

Clients only uninstall their own copy; removing a game from the server is done on the server.
Two ways, both leaving nothing behind:

- **The dashboard** (`http://<server>:7878/`): **Delete from server…** on the game's card, after a
  confirmation. The game's folder goes, and so do any archive or installer files it was unpacked
  from and its unpacked copy (also when the archive was already deleted after unpacking); the
  dashboard reports an error if anything stayed. Every device's library drops it on its next
  refresh; a device that has it installed keeps showing it as **Removed from server**, with
  **Uninstall**. With the [Questarr bridge](QUESTARR.md) set up, Questarr forgets the game too, so
  its update searches do not download it again. Same as `DELETE /api/v1/games/{id}`.
- **Questarr** (remove the game with **Delete files**). Questarr removes what it imported, which for
  a single-file download is only that file, leaving its folder. Plume removes such a folder by
  itself: one with no game files in which nothing changed for an hour (so a folder an import is
  still filling is never touched).

Both need `manage_library = true` (`PLUME_MANAGE_LIBRARY=true`) and the library mounted writable
(drop `:ro` from the Docker volume). With it off, deleting from the dashboard is refused with an
explanation and leftover folders are only hidden.

### Updating a game's files

**Update files…** on a game's card in the dashboard replaces its files with a new version, from
any computer with a browser:

- **On the server**: pick a folder, an archive or an installer in the library or in the imports
  folder (`imports_dir` / `PLUME_IMPORTS`, mounted into the container, for example
  `- /downloads/games:/imports:ro`). Archives and installers are unpacked as usual. Files picked
  in the library are moved into the game, so they leave the library (a new version dropped there
  as a folder of its own, listed as a second game, is merged this way). Files in the imports
  folder are copied, and deleted afterwards only if you tick that.
- **Upload from this device**: a folder or an archive/installer from the computer the browser
  runs on. For a big game, copying it to the imports folder is faster.

Two modes: **Full version** (the game becomes exactly the new files; files it no longer has are
removed) and **Patch** (the new files are copied over the old ones). An optional version label
goes into the game's `plume.toml`, and devices show it with the update.

The new files are prepared first, and the game changes only once that worked. The previous files
are kept in `<library>/.plume-updates/backups` (moved, not copied) for `[updates] backup_days`
(3): the card offers **Restore previous version**, **Keep 3 more days** and **Delete previous
files**. While they are kept the update is *on trial*: devices show it but install it only when
asked, not on their own, unless you press **Mark as tested**. A game that came from archives or
installers becomes a plain folder in the library; restoring puts its archives and unpacked copy
back as they were.

Needs `manage_library = true` and a writable library, like deleting games. Same as
`POST /api/v1/games/{id}/update` ([API](API.md#updating-game-files)).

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

The compose file mounts `./games` at `/games` (read-only is fine, unless you enable
`[unpack] delete_source_after`) and `./data` at `/data`. Unpacked games are stored in `/data/unpacked`, so size that
volume for them. The image includes `innoextract`, `p7zip-full` and `unrar`.
The container runs as an unprivileged user (uid 10001); make `./data` writable by it:
`sudo chown -R 10001 data`.

The compose file configures the server through environment variables only. To use settings that
only exist in the TOML file (such as `[[webhooks]]`), put a `plume.toml` in `./data` and point
`PLUME_CONFIG` at it, for example in a `docker-compose.override.yml` next to the compose file
(Compose reads it automatically, and it keeps `docker-compose.yml` unchanged for updates):

```yaml
services:
  plume-server:
    environment:
      PLUME_CONFIG: /data/plume.toml
```

Without `PLUME_CONFIG` the file is ignored silently: webhook receivers then never get an event.

## Backups

Everything stateful is in `data_dir`:

- `plume.db`: SQLite (revision history, heads, wishlist, metadata, detected save paths). Do not copy it while the server is
  writing; use `sqlite3 data/plume.db ".backup 'plume-backup.db'"`, or stop the server.
- `saves/`: immutable `tar.zst` blobs; safe to copy at any time (e.g. `rsync`, restic, borg).
- `art/` (downloaded artwork), `ludusavi/` (manifest cache) and `unpacked/` (re-created from the
  original archives/installers, unless you delete them with `delete_source_after`) need no backup
  as long as the sources are kept.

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
- Anyone with a token can also queue installs and uninstalls on every device that turned on remote
  management (`remote_manage`, off by default), fill its disk up to what your library holds, and
  see each device's name, installed games and free space. With no tokens configured, that is anyone
  who can reach the server, including web pages open in a browser on your network.
- `GET /api/v1/info` and the dashboard are public by design. They reveal the server version and
  whether auth is required.
- File serving only accepts paths present in the manifest; traversal is rejected.
- Save bundles are validated (entry names, total size) before being stored or extracted.
- Webhook targets are server-configured, not user-supplied. Set `secret` and verify
  `x-plume-signature` in receivers ([API.md](API.md#verifying-the-signature)).
- Run the server unprivileged, with the library mounted read-only if nothing else writes to it
  (`plume.toml` and local art are only read).
