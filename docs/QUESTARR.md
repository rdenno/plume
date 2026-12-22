# Plume with Questarr: setup and troubleshooting

[Questarr](https://github.com/Doezer/Questarr) finds and downloads games; Plume serves them.
The [`plume-questarr`](../contrib/plume-questarr/README.md) bridge connects the two:

```text
Plume wishlist --wishlist.added--> bridge --wishlist import--> Questarr (game is "wanted")
Questarr: auto-search -> download (torrent client or debrid) -> import into Plume's library folder
Questarr --download.completed--> bridge --library scans--> Plume (wishlist item -> available)
```

Plume and Questarr never talk to each other directly, and each works without the other. This page
collects the settings that every piece needs, in the order you set them up, and the problems a
real setup ran into.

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

- **API key**: create one in Questarr with the `library:write` scope (`all` also works). `admin`
  does not include the integration routes.
- **Questarr webhook**: Settings -> Notifications -> Outbound Webhooks, events
  `download.completed`, `download.failed`, `import.failed`, URL `http://<bridge>:7879/questarr`.
  Questarr **generates the secret** when you create the webhook and shows it once: copy it into the
  bridge's `QUESTARR_WEBHOOK_SECRET`. **Send test** must answer 2xx.
- **Plume webhook**: add `[[webhooks]]` with `url = "http://<bridge>:7879/plume"`,
  `events = ["wishlist.added"]` and a secret (also `PLUME_WEBHOOK_SECRET`) to a `plume.toml`. In
  Docker, Plume reads that file only when `PLUME_CONFIG` points to it: the bundled compose file
  does not set it, so add it in `docker-compose.override.yml`:

  ```yaml
  services:
    plume-server:
      environment:
        PLUME_CONFIG: /data/plume.toml   # ./data/plume.toml on the host
  ```

- **Networking**: when Plume, Questarr and the bridge run as separate compose projects, they are
  not on one Docker network. With Docker Desktop use `http://host.docker.internal:<port>` for all
  four URLs (`PLUME_URL`, `QUESTARR_URL`, and both webhook URLs), or put the containers on a shared
  network and use their names.
- **Check**: `GET http://<bridge>:7879/healthz` shows both services reachable and the last
  reconcile. Wishlisting a game should show `wishlist item sent to questarr ... outcome=Added` in
  the bridge's log within seconds, and a `[plume-questarr] Sent to Questarr` note on the item.

## 7. Indexers (Prowlarr)

Questarr's **Sync from Prowlarr** imports Prowlarr's indexers. From another container, Prowlarr
is at `http://host.docker.internal:9696`; tick **Allow insecure LAN connection** for plain HTTP.

- Indexers behind Cloudflare (1337x and others) need **FlareSolverr**: add it in Prowlarr under
  Settings -> Indexers as an indexer proxy with a tag, and give those indexers the same tag.
- Prowlarr's note that LimeTorrents "only returns category Other in its keywordless search" only
  affects keywordless searches (indexer tests, RSS). Questarr's searches always carry a title.
  Add category 8000 to that indexer only if its test fails.
- HTTP 429 from an indexer is the site's rate limit; Questarr backs off and tries the others.

## Troubleshooting

| Symptom | Cause |
| --- | --- |
| Bridge: `POST /wishlist/import returned HTTP 404` | Questarr too old (step 1) |
| Bridge: `questarr API key lacks the library:write scope` with scope `all` | false alarm in older bridge versions; `all` works |
| Bridge never logs `plume wishlist.added` | Plume does not load its `plume.toml` (`PLUME_CONFIG`), or the webhook URL is not reachable from Plume's container |
| Bridge: `rejected questarr webhook: bad signature` | `QUESTARR_WEBHOOK_SECRET` is not the secret Questarr generated |
| Game in Questarr but never downloaded; "Multiple Results Found" | auto-download switches (step 5) |
| Debrid download stuck at 0 (50% in Questarr) | staging path not writable (step 4) |
| Download completed, nothing in Plume's library folder | Post-Processing off or Library Root wrong (step 3) |
| A game called "PC" in Plume | `{Platform}/` in the naming pattern (step 3) |
| Plume: `.rar` game `failed`, `7z ... Unsupported Method` | server image without `unrar` ([SELF_HOSTING.md](SELF_HOSTING.md#archives-and-installers)) |
| Plume: game `ready` but only a `setup_*.exe` inside, no launch target | server version that does not unpack installers wrapped in an archive |
| Wishlist item marked `Questarr: no IGDB match` | Questarr matches by title through IGDB; rename the item to the IGDB title and wishlist it again |
| Removing a wishlist item in Plume leaves the game in Questarr | by design: the bridge never deletes in Questarr |
