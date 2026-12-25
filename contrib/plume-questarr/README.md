# plume-questarr

An optional companion process that lets [Plume](../../README.md) and
[Questarr](https://github.com/Doezer/Questarr) work together **without either depending on the
other**. It only speaks the public HTTP APIs and webhooks of both, so you can run, upgrade or drop
it independently. Questarr behaviour (searching, indexers, download clients) deliberately stays
out of Plume; this bridge is the glue.

## What it does

**Plume wishlist -> Questarr.** When you wishlist a game in Plume (`wishlist.added` webhook), and
on a periodic reconcile (at startup, then every `RECONCILE_MINUTES`, default 10), every Plume item
with status `wanted` that has not been sent yet goes to Questarr's
`POST /api/integration/wishlist/import` (batches of at most 25). Questarr then treats it as a
`wanted` game and runs its own search and download pipeline.

**Removed from the wishlist -> out of Questarr.** When an item leaves the Plume wishlist
(`wishlist.removed` webhook, and checked again on every reconcile, so a missed webhook does not
matter), the bridge takes the game it sent out of Questarr, so Questarr stops searching for it and
does not download it later: unfinished downloads are removed from the download client, then the
game from Questarr. Only games the bridge added and Questarr still has as `wanted` or
`downloading` are removed; a game you own, one Questarr is importing or has imported, one that was
already in Questarr, or one another wishlist item still wants is left alone, and no library files
are deleted. `REMOVE_UNWISHED=false` turns this off.

**Deleted from Plume -> out of Questarr.** A game deleted on Plume's dashboard (`library.game_removed`
with `deleted`) is removed from Questarr too, found by the library folder Questarr imported it to,
else by title, so Questarr's update searches do not download it again. Its files are already gone;
Questarr is not asked to delete any. Needs the Questarr login.

**Unplayable download -> another release.** When Plume cannot unpack a download at all
(`library.unpack_failed` with `unsupported`, such as a disc image whose installer no tool can open),
the bridge blacklists that release in Questarr, has Plume delete its files, sets the game back to
`wanted` and starts a search. Questarr then picks another release, now and on its hourly searches.
A game Questarr did not download, or one whose release Questarr does not name, is left alone. A
`failed` unpack (a damaged archive, a full disk) is not acted on. `REPLACE_UNPLAYABLE=false` turns
this off. Needs the Questarr login and `manage_library` on the Plume token.

**Questarr -> Plume.** Questarr's outbound webhooks drive Plume:

| Questarr event | Action in Plume |
| --- | --- |
| `download.completed` | matching `wanted` wishlist item -> `downloading`; library scans at +30 s, +2 min, +10 min (`SCAN_DELAYS`). A later completion for the same game restarts that game's schedule |
| `download.failed`, `import.failed` | matching `downloading` item -> `wanted`, with a note |
| `webhook.test` | accepted, no action |

Scans are delayed because Questarr moves the files into its library folder *after* the download
completes. Once the game appears in Plume's library, Plume removes the item from the wishlist (fulfilled).
Items are matched to the event by normalised title (lowercase letters and digits only).

### Search right after an import (optional)

Questarr searches for wanted games only on a timer: an hourly check, held back by your
**Search interval** (6 hours by default). So a freshly wishlisted game can wait hours. Its API keys
cannot start a search, so set `QUESTARR_USERNAME` and `QUESTARR_PASSWORD` and the bridge logs in like
the web UI does. Then, `SEARCH_AFTER_IMPORT_DELAY` (default 60 s) after an import that **added** at
least one game, it:

1. clears your last auto-search time (`PATCH /api/settings`, `lastAutoSearch: null`), so the
   interval does not hold the search back, and
2. starts Questarr's **Auto search** task (`POST /api/system/tasks/auto-search/run`).

* Several imports within the delay cause one search. `existing` and `not_found` results never
  trigger one.
* If the task is already running, which may have started before the new games were added, the
  bridge tries again after the delay, up to 10 times.
* Auto-search covers all your wanted games, not only the new ones.
* Use the account that owns the games: auto-search only searches the wishlist of that user.
* The bridge logs in once at startup and reports bad credentials in the log. An expired session
  is renewed automatically. `/healthz` shows the last result under `search_after_import`.
* These are Questarr's session routes, not its integration API, so a Questarr change can break
  this. A failure is logged and Questarr's own schedule still applies.
* The password is stored in the bridge's environment, so keep that file private.

### Picking releases for debrid downloads

When Questarr downloads through a debrid service (TorBox, Real-Debrid, AllDebrid), the bridge picks
releases for wishlist games itself, so nothing waits on you in Questarr. Questarr ranks releases by
its score and only breaks ties on seeders, and it cannot tell a torrent TorBox already has from one
TorBox must first fetch from peers. A dead torrent then sits at 0 % for good.

Every `PICK_MINUTES` (default 5), and `SEARCH_AFTER_IMPORT_DELAY` after an import (in place of
[search after import](#search-right-after-an-import-optional)), the bridge looks at the wishlist
games Questarr has:

* **A wanted game with nothing downloading:** it searches through Questarr (results scored for the
  game, its blacklist applied) and grabs, in this order:
  1. releases TorBox has cached (best score first): they arrive at once;
  2. uncached releases with at least your **Minimum seeders** (Questarr's Download rules), most
     seeders first;
  3. any other uncached release with seeders.

  Only torrents of the full PC game are considered, named for the game with nothing but details
  after its title:
  - releases Questarr accepted as an exact match;
  - releases Questarr accepted as a partial match, only when the name starts with the title
    (Questarr also matches a title buried in a list, such as a Doom mod pack for "Doom 64");
  - releases Questarr turned down only for their score after calling them spin-offs, when the
    rest of the name is just a version, build, edition, bracket of details or "+ All DLC"
    ("Vampire Survivors (v1.16.105 & All DLCs)", "shapez [P] ... (1.5.6) [Portable]", "Snufkin
    ... Digital Deluxe Edition"). Questarr often calls these spin-offs and lowers their score,
    which hid the best and cached releases. A name that goes on with a word ("Doom 64 EX",
    "Vampire Survivors: Emergency Meeting") or a number ("shapez 2") is still left out.

  Releases for consoles (NSP, NSZ, PS4 PKG, ...), Linux ("GNU/Linux", "[Native]") or macOS, and
  mods, are never taken. Repacks (FitGirl, DODI, ...) are left out unless `ALLOW_REPACKS=true`:
  they only rebuild the game when their installer runs, so turn this on only when Plume can
  install them. A search that finds nothing is retried after 15 minutes, doubling up to 4 hours.
* **TorBox's download slots all in use:** TorBox fetches only so many uncached torrents at once.
  When it refuses a release for that, the bridge stops trying others (they would be refused the
  same way), shows the game in Plume as waiting for a free TorBox slot, and tries again every 5
  minutes.
* **A download the service is still fetching from peers:** after two minutes, if a cached release
  exists it replaces the download; and if it makes no progress for `STALL_MINUTES` (default 20),
  the next release replaces it. A replaced release is blacklisted for the game, so Questarr never
  takes it again.

Checking TorBox's cache needs `TORBOX_API_KEY` (Questarr keeps its own key encrypted). Without it
the bridge still ranks by seeders and replaces stuck downloads. Only downloads Questarr tracks for
wishlist games are touched, never anything else in the download client. It needs the Questarr
login; `DEBRID_PICK=false` turns it off. `/healthz` lists its last actions under `release_picker`.

Questarr's wishlist import takes only IGDB's first hit for a title, and turns it down when its
title differs ("Doki Doki Literature Club Plus!" for "Doki Doki Literature Club!"). With the
Questarr login the bridge then searches IGDB through Questarr itself and adds the first result
with exactly the wishlist title, as Questarr's own Add game dialog does.

### Progress in Plume

With the Questarr login the bridge also reports, every `PROGRESS_SECONDS` (default 20), what
Questarr is doing, and Plume's wishlist and game pages show it:

| Shown in Plume | When |
| --- | --- |
| Searching | the game is wanted and no release was taken yet |
| Needs you | releases were found but none could be picked automatically (choose one in Questarr) |
| Not found | Questarr could not match the title on IGDB, even through its own IGDB search (below) |
| Queued, Downloading 43 % · 2m left, Paused | the newest download of the game, with the download client's live progress |
| Importing | the download finished; Questarr is moving it, or Plume has not scanned it yet |
| Failed | the download or import failed (Questarr's message), or Plume could not unpack or install the finished download |
| Update available / Update: downloading | for games in your library: a newer version Questarr found, or one on its way |

It reads `GET /api/games`, `/api/games/{id}/downloads`, `/api/downloads` and
`/api/downloads/summary` with the session and sends `PUT /api/v1/wishlist/{id}/progress` and
`PUT /api/v1/games/{id}/progress` to Plume. Plume drops a report that was not refreshed for 30
minutes. A library game is matched to Questarr's by its folder (`libraryPath`), Steam app id or
title.

### Updates for games you have

Questarr already searches games you own for newer releases (its **upgrade policy**, `notify` by
default: it only tells you). With `UPDATES=auto` the bridge sets the policy to `auto`, so Questarr
downloads updates by itself, and sets its import options so they reach Plume:

* **Add-on subfolders** on: a patch or DLC for a game goes to `<game>/update/<release>` and
  `<game>/dlc/<release>`, which Plume applies over the game ([LIBRARY.md](../../docs/LIBRARY.md#updates-and-dlc)).
* **Replace mode** `archive` (when it was `off`): a newer full release replaces the old folder;
  the old one is kept in `/games/.questarr-replaced`, which Plume ignores. Empty it now and then.

Plume then serves the new build and clients that have the game update (the desktop app does so by
itself unless **Update installed games automatically** is off). `UPDATES=notify` or `off` sets
that policy instead; unset leaves Questarr's setting alone.

### How items are mapped

Questarr's importer matches **by title only**, through IGDB. `externalId` is echoed back in the
response and never used for matching, and there is no input for a Steam app id or IGDB id.
So the bridge sends:

* `store: "gog"` for items with a `gog_id`, otherwise `store: "other"`. The store only labels the
  game's `source` in Questarr.
* `externalId` = the Plume wishlist item id, so each result maps back to exactly one Plume item.

Results (`added` / `existing` / `not_found`) are kept in a JSON state file (`BRIDGE_STATE`, atomic
writes) so items are not re-sent. `not_found` items are retried at most once per 24 hours.
Optionally (`ANNOTATE_NOTES`, default on) the Plume item's `notes` becomes
`[plume-questarr] Sent to Questarr`, `... Already in Questarr` or `... Questarr: no IGDB match`.
Notes you wrote yourself are never overwritten; only empty notes or notes starting with the
`[plume-questarr] ` prefix are touched.

### Limitations

* **Removals are not mirrored.** Questarr's import never deletes or changes existing games, so
  removing a wishlist item in Plume leaves it in Questarr.
* Matching depends on the title: a title IGDB resolves to a different game is `not_found`.
* Without `QUESTARR_USERNAME` / `QUESTARR_PASSWORD`, a newly sent game waits for Questarr's own
  auto-search schedule, and there is no automatic setup and no progress in Plume.
* Automatic setup and progress use Questarr's session routes (what its web UI uses), which may
  change between Questarr versions.
* Questarr has no "imported" event; the bridge relies on delayed scans after `download.completed`.
  If an import takes longer than 10 minutes, the next periodic scan of Plume (or a manual one)
  picks it up.
* Questarr events carry only the game title (no Plume id), hence the title matching.

## Setup

**With a Questarr login (recommended).** Set `QUESTARR_USERNAME`, `QUESTARR_PASSWORD`,
`PLUME_TOKEN` and `BRIDGE_PUBLIC_URL` (how Plume and Questarr reach the bridge). At every start
the bridge then, without changing what is already right:

1. creates that Questarr account if Questarr has none yet (a fresh install; with
   `QUESTARR_IGDB_CLIENT_ID`/`_SECRET` it also saves IGDB credentials there),
2. creates its own Questarr API key (`Plume bridge`, scope `library:write`) and keeps it next to
   the state file, unless `QUESTARR_API_KEY` is set,
3. registers its Questarr webhook (`download.completed`, `download.failed`, `import.failed`) and
   its Plume webhook (`wishlist.added`, `PUT /api/v1/webhooks/plume-questarr`), signed with secrets
   it generated and keeps in `plume-questarr-secrets.json`. A Questarr webhook named `plume` that
   you made before is updated, not duplicated,
4. turns on Questarr's post-processing and sets its library root to `QUESTARR_LIBRARY_ROOT`
   (`QUESTARR_CONFIGURE=false` skips this), and applies `UPDATES`,
5. with `PROWLARR_URL` and `PROWLARR_API_KEY`, imports Prowlarr's indexers into Questarr; with
   `FLARESOLVERR_URL` too, adds FlareSolverr to Prowlarr as a proxy for indexers tagged
   `flaresolverr`.

`GET /healthz` lists each step under `setup` (`ok`, `changed`, `skipped`, `failed`). While
Questarr is unreachable or refuses the login, setup is retried with backoff. The whole stack in one
file is [`contrib/stack`](../stack/docker-compose.yml).

**By hand (API key only).** Without the login:

1. **Questarr API key.** Create one with the `library:write` scope (`all` also works; `admin` does
   not include the wishlist import) and set `QUESTARR_API_KEY`.
2. **Questarr webhook.** Add an outbound webhook for `download.completed`, `download.failed` and
   `import.failed` pointing at `http://bridge:7879/questarr`. Questarr shows its secret once: set it
   as `QUESTARR_WEBHOOK_SECRET`.
3. **Plume webhook.** Add `[[webhooks]]` with `url = "http://bridge:7879/plume"`,
   `events = ["wishlist.added"]` and `secret = "<PLUME_WEBHOOK_SECRET>"` to Plume's config file,
   or set `BRIDGE_PUBLIC_URL` and the bridge registers it.

Either way, Questarr must import finished games into Plume's library folder (both containers
mount the same `/games`), and the bridge needs one of Plume's tokens as `PLUME_TOKEN`.

Webhooks are always verified: a secret not given in the environment is generated and kept, so an
unsigned request is refused.

## Configuration

Flags, environment variables, or a TOML file (`--config` / `BRIDGE_CONFIG`, keys are the lower-case
names below). Precedence: flag, environment, file, default.

| Variable | Default | Meaning |
| --- | --- | --- |
| `PLUME_URL` | required | Plume base URL |
| `PLUME_TOKEN` | none | Bearer token for Plume |
| `PLUME_WEBHOOK_SECRET` | generated | Verifies `x-plume-signature` (HMAC-SHA256 of the body) |
| `QUESTARR_URL` | required | Questarr base URL |
| `QUESTARR_API_KEY` | made by the bridge | Sent as `X-Api-Key`; required without the Questarr login |
| `QUESTARR_WEBHOOK_SECRET` | generated | Verifies `X-Questarr-Signature` (HMAC-SHA256 of `<ts>.<body>`, 5 minute window) |
| `BRIDGE_BIND` | `0.0.0.0:7879` | Listen address |
| `BRIDGE_STATE` | `./plume-questarr-state.json` | State file |
| `RECONCILE_MINUTES` | `10` | `0` disables the periodic reconcile (startup run still happens) |
| `SCAN_DELAYS` | `30s,2m,10m` | Scan schedule after `download.completed` |
| `ANNOTATE_NOTES` | `true` | Write notes on Plume wishlist items |
| `QUESTARR_USERNAME` | none | Questarr login; with the password, enables [search after import](#search-right-after-an-import-optional) |
| `QUESTARR_PASSWORD` | none | Password for `QUESTARR_USERNAME` (set both or neither) |
| `SEARCH_AFTER_IMPORT_DELAY` | `60s` | Wait after an import before starting the search (units as in `SCAN_DELAYS`) |
| `BRIDGE_PUBLIC_URL` | none | URL at which Plume and Questarr reach the bridge; needed to register the webhooks |
| `QUESTARR_BOOTSTRAP` | `true` | Create the Questarr account on a Questarr that has none |
| `QUESTARR_IGDB_CLIENT_ID`, `QUESTARR_IGDB_CLIENT_SECRET` | none | IGDB credentials given to a fresh Questarr |
| `QUESTARR_CONFIGURE` | `true` | Turn on post-processing, set the library root and `UPDATES` |
| `REMOVE_UNWISHED` | `true` | Take a game the bridge sent out of Questarr when it leaves the Plume wishlist (needs the login) |
| `REPLACE_UNPLAYABLE` | `true` | Blacklist, delete and search again for a download Plume cannot unpack (needs the login) |
| `QUESTARR_LIBRARY_ROOT` | none | Questarr's library root (Plume's library as Questarr mounts it, e.g. `/games`) |
| `UPDATES` | none | `off`, `notify` or `auto`: Questarr's policy for newer versions of games you have |
| `PROGRESS_SECONDS` | `20` | Progress reports to Plume; `0` disables them |
| `DEBRID_PICK` | `true` | With a debrid download client, [pick releases](#picking-releases-for-debrid-downloads) for wishlist games and replace stuck downloads (needs the login) |
| `TORBOX_API_KEY` | none | Lets the picker prefer releases TorBox has cached |
| `STALL_MINUTES` | `20` | Minutes without progress before a download the debrid service is fetching is replaced |
| `PICK_MINUTES` | `5` | Minutes between picker passes |
| `ALLOW_REPACKS` | `false` | Let the picker take repacks (FitGirl, DODI, ...), for a Plume that can install them |
| `PROWLARR_URL`, `PROWLARR_API_KEY` | none | Import Prowlarr's indexers into Questarr |
| `FLARESOLVERR_URL` | none | FlareSolverr as Prowlarr reaches it; added to Prowlarr as a proxy |

Routes: `POST /plume`, `POST /questarr`, `GET /healthz` (last reconcile result, synced counts,
reachability, pending scan schedules, setup steps, last progress pass, release picker actions). Webhook handlers answer `202` immediately and work in the
background. On startup the bridge pings Questarr and Plume, logs clearly if either is
misconfigured, and keeps retrying while it keeps serving. Secrets are never logged.

## Build

```sh
cargo build -p plume-questarr --release
docker build -f contrib/plume-questarr/Dockerfile -t plume-questarr .   # from the repo root
```
