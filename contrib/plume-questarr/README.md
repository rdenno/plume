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

**Questarr -> Plume.** Questarr's outbound webhooks drive Plume:

| Questarr event | Action in Plume |
| --- | --- |
| `download.completed` | matching `wanted` wishlist item -> `downloading`; library scans at +30 s, +2 min, +10 min (`SCAN_DELAYS`). A later completion for the same game restarts that game's schedule |
| `download.failed`, `import.failed` | matching `downloading` item -> `wanted`, with a note |
| `webhook.test` | accepted, no action |

Scans are delayed because Questarr moves the files into its library folder *after* the download
completes. Once the game appears in Plume's library, Plume itself flips the item to `available`.
Items are matched to the event by normalised title (lowercase letters and digits only).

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
* Questarr has no "imported" event; the bridge relies on delayed scans after `download.completed`.
  If an import takes longer than 10 minutes, the next periodic scan of Plume (or a manual one)
  picks it up.
* Questarr events carry only the game title (no Plume id), hence the title matching.

## Setup

1. **Questarr API key.** In Questarr create an API key with the `library:write` scope (the
   `admin` scope also works). Put it in `QUESTARR_API_KEY`.
2. **Questarr webhook.** Add an outbound webhook for `download.completed`, `download.failed` and
   `import.failed` (optionally `webhook.test` via *Send test*) pointing at
   `http://bridge:7879/questarr`, with a secret of at least 16 characters. Use the same value as
   `QUESTARR_WEBHOOK_SECRET`.
3. **Plume webhook.** In Plume's config file add:

   ```toml
   [[webhooks]]
   url = "http://bridge:7879/plume"
   events = ["wishlist.added"]
   secret = "<same as PLUME_WEBHOOK_SECRET>"
   ```

   and give the bridge one of Plume's bearer tokens as `PLUME_TOKEN`.
4. **Shared library folder.** Questarr must import finished games into a folder that is (or is
   inside) Plume's library directory, e.g. both containers mount the same `/games` volume and
   Questarr's library root is `/games`. Otherwise Plume's scan never sees the result.
5. Start the bridge (see [`docker-compose.example.yml`](docker-compose.example.yml)) and check
   `GET /healthz`.

Without a webhook secret the matching route accepts unsigned requests (a warning is logged), so
set both secrets unless the bridge is only reachable on a trusted network.

## Configuration

Flags, environment variables, or a TOML file (`--config` / `BRIDGE_CONFIG`, keys are the lower-case
names below). Precedence: flag, environment, file, default.

| Variable | Default | Meaning |
| --- | --- | --- |
| `PLUME_URL` | required | Plume base URL |
| `PLUME_TOKEN` | none | Bearer token for Plume |
| `PLUME_WEBHOOK_SECRET` | none | Verifies `x-plume-signature` (HMAC-SHA256 of the body) |
| `QUESTARR_URL` | required | Questarr base URL |
| `QUESTARR_API_KEY` | required | Sent as `X-Api-Key` |
| `QUESTARR_WEBHOOK_SECRET` | none | Verifies `X-Questarr-Signature` (HMAC-SHA256 of `<ts>.<body>`, 5 minute window) |
| `BRIDGE_BIND` | `0.0.0.0:7879` | Listen address |
| `BRIDGE_STATE` | `./plume-questarr-state.json` | State file |
| `RECONCILE_MINUTES` | `10` | `0` disables the periodic reconcile (startup run still happens) |
| `SCAN_DELAYS` | `30s,2m,10m` | Scan schedule after `download.completed` |
| `ANNOTATE_NOTES` | `true` | Write notes on Plume wishlist items |

Routes: `POST /plume`, `POST /questarr`, `GET /healthz` (last reconcile result, synced counts,
reachability, pending scan schedules). Webhook handlers answer `202` immediately and work in the
background. On startup the bridge pings Questarr and Plume, logs clearly if either is
misconfigured, and keeps retrying while it keeps serving. Secrets are never logged.

## Build

```sh
cargo build -p plume-questarr --release
docker build -f contrib/plume-questarr/Dockerfile -t plume-questarr .   # from the repo root
```
