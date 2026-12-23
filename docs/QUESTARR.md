# Plume with Questarr: setup and troubleshooting

[Questarr](https://github.com/Doezer/Questarr) finds and downloads games; Plume serves them.
The [`plume-questarr`](../contrib/plume-questarr/README.md) bridge connects the two:

```text
Plume wishlist --wishlist.added--> bridge --wishlist import--> Questarr (game is "wanted")
Plume wishlist --wishlist.removed--> bridge --removes the game--> Questarr (if it is not had yet)
Plume dashboard --library.game_removed (deleted)--> bridge --removes the game--> Questarr
Plume unpacker --library.unpack_failed (unsupported)--> bridge --blacklists the release, deletes it, searches again--> Questarr
Questarr: auto-search -> download (torrent client or debrid) -> import into Plume's library folder
Questarr --download.completed--> bridge --library scans--> Plume (game in the library; it leaves the wishlist)
```

Plume and Questarr never talk to each other directly, and each works without the other. This page
collects the settings that every piece needs, in the order you set them up, and the problems a
real setup ran into.

## Quick start: everything in one file

[`contrib/stack`](../contrib/stack/docker-compose.yml) runs Plume, Questarr, Prowlarr,
FlareSolverr and the bridge on one Docker network:

```sh
cd contrib/stack
cp .env.example .env     # PLUME_TOKEN, PROWLARR_API_KEY, QUESTARR_USERNAME, QUESTARR_PASSWORD
docker compose up -d --build
```

On its first start the bridge creates the Questarr account, its API key and both webhooks, applies
the import settings of step 3, sets updates to `auto` (step 8) and imports Prowlarr's indexers with
FlareSolverr as their proxy. `http://localhost:7879/healthz` (published only if you add a port)
or `docker compose logs plume-questarr` show each step. Two things stay manual:

1. **Indexers** in Prowlarr (`http://localhost:9696`); tag the ones behind Cloudflare with
   `flaresolverr`. Restart the bridge afterwards, or use Questarr's **Sync from Prowlarr**, to
   import them.
2. **A download client** in Questarr (`http://localhost:5000`, log in with `QUESTARR_USERNAME`),
   and the auto-download switches of step 5. For a debrid service use the staging path of step 4.

Then point the desktop app at `http://<server>:7878` with `PLUME_TOKEN`. The sections below are
what the stack sets for you, for running the pieces separately.

## 1. Questarr version

The bridge sends wishlist items to `POST /api/integration/wishlist/import`. Questarr **v1.7.2 and
older do not have this route**: the bridge logs `POST /wishlist/import returned HTTP 404` and
nothing reaches Questarr. Use a later release (at the time of writing only the `dev` image had it).

Pin an explicit image tag (`ghcr.io/doezer/questarr:v1.7.3`, or `:dev`) rather than `:latest`:
the `latest` tag on GHCR has lagged several releases behind, so `docker pull` reported "up to date"
on an old version.

## 2. One library folder, mounted into both

Questarr must import finished games into Plume's library directory. Mount the same host folder into
both containers:

```yaml
# Plume (read-only is fine: Plume unpacks into /data/unpacked)
volumes: ["./games:/games:ro", "./data:/data"]
# Questarr (it writes the imports)
volumes: ["/path/to/plume/games:/games", "./questarr-data:/app/data"]
```

Questarr's file pickers only see paths inside its own container: use `/games`, not the host path.

## 3. Questarr import settings

**Settings -> Import**:

| Setting | Value | Why |
| --- | --- | --- |
| Post-Processing | on | otherwise finished downloads stay where the download client put them |
| Library Root | `/games` (the mount from step 2) | Questarr's default, `/data`, is not writable by its container user |
| Naming Pattern | `{Title}` | the default `{Platform}/{Title} ({Region})` creates `/games/PC/...`, and Plume treats every top-level folder as one game (you would get a game called "PC") |
| Transfer mode | `move` or `copy` | hardlinks cannot cross two separate bind mounts (the download folder and the library) |
| Auto-unpack | off | Plume unpacks archives and installers itself, including installers wrapped in an archive ([SELF_HOSTING.md](SELF_HOSTING.md#archives-and-installers)) |

A download that finished before import was set up is not imported later on its own: run Questarr's
manual import for it.

## 4. Downloaders

**Debrid services (TorBox, Real-Debrid, AllDebrid).** In the downloader's settings turn on **Fetch
files to this server** and set the **staging path** to a folder Questarr's container user (`node`)
can write, inside its data volume: `/app/data/debrid-staging`. A path such as `/data/...` fails
with `EACCES: permission denied, mkdir '/data'` in Questarr's log while the download sits at 0
(Questarr shows a fixed 50% until the copy starts). Staging is retried after 1, 2, 4 and 8 minutes
and then given up. In link-only mode nothing is ever copied, so nothing reaches Plume.

Questarr's Downloads page lists every torrent of the debrid account, also ones added by other apps.
Its **Questarr only** filter hides them (it is not remembered between visits).

## 5. Searching and auto-download

Questarr searches wanted games on a timer: a check every hour, gated by **Search interval**
(6 hours by default). Lower the interval to 1 hour, or let the bridge start a search right after an
import (`QUESTARR_USERNAME` / `QUESTARR_PASSWORD`, see the
[bridge README](../contrib/plume-questarr/README.md)).

Downloading needs two switches in Questarr's settings:

- **Auto-Download Single Releases** is the main switch. Without it Questarr only reports results.
- **Auto-download the best-scored release** lets it choose when there are several results;
  without it you get a "Multiple Results Found" notification instead of a download.

Set **Min seeders** (download rules) to 5-10. Questarr's score does not weight seeders: they only
break ties after score and indexer priority, so without a minimum a release with 1 seeder can win.
Indexer priority, likewise, only decides between releases with the same score.

## 6. The bridge

Give the bridge your Questarr login, one of Plume's tokens and the URL at which both reach it, and
it connects everything itself (details in the [bridge README](../contrib/plume-questarr/README.md#setup)):

```yaml
PLUME_URL: http://host.docker.internal:7878
PLUME_TOKEN: <one of PLUME_TOKENS>
QUESTARR_URL: http://host.docker.internal:5000
QUESTARR_USERNAME: <you>
QUESTARR_PASSWORD: <your password>
BRIDGE_PUBLIC_URL: http://host.docker.internal:7879
QUESTARR_LIBRARY_ROOT: /games
```

- It creates its own Questarr API key (`Plume bridge`, `library:write`) and registers its webhook
  in Questarr (events `download.completed`, `download.failed`, `import.failed`) and in Plume
  (`wishlist.added`, `wishlist.removed`, `library.game_removed` and `library.unpack_failed`, through `PUT /api/v1/webhooks/plume-questarr`), with secrets it generated.
  No `plume.toml` entry, `PLUME_CONFIG` or copied secret is needed any more. A Questarr webhook
  you made by hand and named `plume` is taken over.
- **Networking**: when Plume, Questarr and the bridge run as separate compose projects, they are
  not on one Docker network. With Docker Desktop use `http://host.docker.internal:<port>` for all
  three URLs, or put the containers on a shared network and use their names.
- **Check**: `GET http://<bridge>:7879/healthz` lists the setup steps (`ok`, `changed`,
  `failed` with the reason), both services' reachability and the last reconcile. Wishlisting a
  game should show `wishlist item sent to questarr ... outcome=Added` in the bridge's log within
  seconds, and the item soon shows **Searching** in Plume.
- **Without the login** (API key only) the old manual setup still works: `QUESTARR_API_KEY`, a
  Questarr webhook whose generated secret goes in `QUESTARR_WEBHOOK_SECRET`, and a `[[webhooks]]`
  entry in `plume.toml` (Plume reads that file in Docker only when `PLUME_CONFIG` points to it).
  Automatic setup and progress need the login.

## 7. Indexers (Prowlarr)

Questarr's **Sync from Prowlarr** imports Prowlarr's indexers. From another container, Prowlarr
is at `http://host.docker.internal:9696`; tick **Allow insecure LAN connection** for plain HTTP.

- Indexers behind Cloudflare (1337x and others) need **FlareSolverr**: add it in Prowlarr under
  Settings -> Indexers as an indexer proxy with a tag, and give those indexers the same tag.
- Prowlarr's note that LimeTorrents "only returns category Other in its keywordless search" only
  affects keywordless searches (indexer tests, RSS). Questarr's searches always carry a title.
  Add category 8000 to that indexer only if its test fails.
- HTTP 429 from an indexer is the site's rate limit; Questarr backs off and tries the others.

## 8. Progress and updates

With the login the bridge reports progress to Plume every 20 seconds: a wishlist item shows
**Searching**, **Needs you** (several releases, none picked: choose in Questarr, or turn on the
best-scored auto-download of step 5), **Downloading 43 %** with the time left, **Importing**, or
**Failed** with Questarr's reason. Library games show an update being downloaded, or **Update
available** when Questarr only notifies.

With a debrid service Questarr draws one bar for two steps: the service fetching the torrent fills
the first half, the copy to this server the second, so a torrent the service has cached shows 50 %
before anything was copied. Plume shows the step with its own percentage instead: **On TorBox 12 %**
while TorBox fetches it, **Copying from TorBox 0 %** for a cached one. TorBox in link-only mode copies
nothing and keeps TorBox's own percentage.

Questarr also looks for newer versions of games you have on every auto-search. With
`UPDATES=auto` on the bridge (the stack's default) it downloads them:

- the bridge sets Questarr's upgrade policy to `auto`, turns on **add-on subfolders** (patches go
  to `<game>/update/`, DLC to `<game>/dlc/`) and sets the replace mode to `archive` (a newer full
  release replaces the old folder, which is moved to `/games/.questarr-replaced`; empty it from
  time to time),
- Plume applies `update/` and `dlc/` over the game ([LIBRARY.md](LIBRARY.md#updates-and-dlc)),
  waits until Questarr has finished copying (`settle_secs`), and serves the new build,
- the desktop app installs it on every device that has the game, only the changed files, unless
  **Settings -> Updates -> Update installed games automatically** is off (off by default on
  Android).

Questarr only knows a game's version when its release name or files carry one; for a game it
cannot place it keeps notifying instead of guessing.

## Troubleshooting

| Symptom | Cause |
| --- | --- |
| Bridge: `POST /wishlist/import returned HTTP 404` | Questarr too old (step 1) |
| Bridge: `questarr API key lacks the library:write scope` with scope `all` | false alarm in older bridge versions; `all` works |
| Bridge never logs `plume wishlist.added` | `/healthz` setup step `plume webhook` failed, or `BRIDGE_PUBLIC_URL` is not reachable from Plume's container |
| Bridge: `rejected questarr webhook: bad signature` | a `QUESTARR_WEBHOOK_SECRET` in the environment that is not Questarr's; remove it and let the bridge set its own |
| `/healthz` setup: `questarr: logging in to Questarr` | wrong `QUESTARR_USERNAME` / `QUESTARR_PASSWORD` (it retries) |
| Wishlist item stuck on **Needs you** | Questarr found several releases and auto-download may not choose (step 5) |
| Update downloaded in Questarr, not in Plume | `addonSubfolders` off, or the update is a plain folder of files over a plain game folder (served as is; see [LIBRARY.md](LIBRARY.md#updates-and-dlc)) |
| Game in Questarr but never downloaded; "Multiple Results Found" | auto-download switches (step 5) |
| Debrid download stuck at 0 (50% in Questarr) | staging path not writable (step 4) |
| Download completed, nothing in Plume's library folder | Post-Processing off or Library Root wrong (step 3) |
| A game called "PC" in Plume | `{Platform}/` in the naming pattern (step 3) |
| Plume: `.rar` game `failed`, `7z ... Unsupported Method` | server image without `unrar` ([SELF_HOSTING.md](SELF_HOSTING.md#archives-and-installers)) |
| Plume: game `ready` but only a `setup_*.exe` inside, no launch target | server version that does not unpack installers wrapped in an archive |
| Wishlist item marked `Questarr: no IGDB match` | Questarr matches by title through IGDB; rename the item to the IGDB title and wishlist it again |
| Removing a wishlist item in Plume leaves the game in Questarr | the bridge removes it only while Questarr has not downloaded it yet (`REMOVE_UNWISHED`); a game you have, or one Questarr is importing, stays |
| A game deleted on Plume's dashboard is still in Questarr | the bridge needs the Questarr login and its `library.game_removed` webhook (restart the bridge once to register it) |
| A new game takes a couple of minutes to appear in Plume | Plume waits until Questarr has finished copying it (`settle_secs`) |
| Deleting a game leaves an empty folder or `codex.nfo` behind | turn on `manage_library` and mount the library writable ([SELF_HOSTING.md](SELF_HOSTING.md#deleting-games)) |
