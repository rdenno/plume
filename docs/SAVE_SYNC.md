# Save sync

Plume syncs saves the way Steam Cloud does: invisibly until something needs your attention.

## What users see

1. You press Play. Plume checks the server for a newer save.
2. If another device saved more recently, it is downloaded and applied. Then the game starts.
3. If you played offline last time, your new save is uploaded first. Then the game starts.
4. When the game exits, the new save is uploaded.

You only see a dialog in two cases:

- **Server unreachable.** "Couldn't reach Plume server to verify latest save. Launch anyway?
  (Risk of offline divergence.)" with `Cancel` / `Launch Offline`. Cancelling does not start the
  game.
- **Conflict.** Both this device and the cloud changed since they last agreed. You see both saves
  (device name, time, size, file count) and choose **Keep Local** or **Use Cloud**. Cancel aborts
  the launch.

With `--yes` on the CLI, dialogs are skipped: offline means launch, a conflict aborts.

You never have to tell Plume where a game keeps its saves; see
[Finding save locations](#finding-save-locations-automatic).

## Decision table

Inputs: `local_rev` (revision of the save files on disk), `last_synced_rev` (the revision this
device last pulled or pushed), `remote` (server head, none, or unreachable).

| # | Condition | Action |
| --- | --- | --- |
| 1 | Server unreachable | Offline warning |
| 2 | `local == remote` | Up to date; record as synced |
| 3 | `local == last_synced` and `remote != last_synced` | Fast-forward **pull** |
| 4 | `local != last_synced` and `remote == last_synced` | Fast-forward **push** (parent = last_synced) |
| 5 | `local != last_synced` and `remote != last_synced` and `local != remote` | **Conflict** dialog |

Rows are evaluated top to bottom with the extra rules below taking precedence over 3 to 5.

### First sync and special cases

| Situation | Action |
| --- | --- |
| Server has no saves, local is empty | Up to date (nothing to do) |
| Server has no saves, local has files | Push (parent none) |
| Never synced, local empty, server has saves | **Pull** (fresh install) |
| Never synced, local has files different from server | **Conflict** (cannot know which is newer) |
| Local is empty, server has saves (any `last_synced`) | **Pull**; an empty local save never overwrites the cloud |
| New revision after exit is empty | Not uploaded |
| New revision after exit equals `last_synced` | Not uploaded |

The "empty never clobbers" rule means a deleted or wiped Wine prefix, a reinstalled OS or a new
device restores your progress instead of replacing it with nothing. If you really want to delete
cloud saves, set `[saves] disabled = true` or remove revisions on the server's disk; Plume has no
"upload empty" path.

### Resolving a conflict

- **Keep Local:** the cloud save is downloaded and backed up locally first, then the local save is
  uploaded with `x-plume-force: true`. The server makes it the head (`restored` if that revision
  existed before).
- **Use Cloud:** the local save is backed up first, then the cloud bundle replaces the save files.
- A push that the server answers with `409 conflict` (another device uploaded in between) opens the
  same dialog.

### Local backups

Whenever Plume is about to replace non-empty local saves (any pull, or Use Cloud) or discard the
cloud head (Keep Local), it writes a `tar.zst` bundle to
`<data_dir>/save-backups/<game_id>/<UTC timestamp>-<rev8>.tar.zst` (default data dir
`~/.local/share/plume` on Linux). Backups older than 30 days are deleted the next time a backup is
written for that game. To restore one, extract it and copy the files back by hand; entries are
`<alias>/<relative path>`.

## Offline play and pending upload

If the post-exit upload fails (laptop offline, server down, or the server reports a conflict), the game is marked **pending upload**
in `state.json` and shown as such in the UI. At the next launch the normal table applies: with
the server back, `local != last_synced` and `remote == last_synced` is a push (row 4), so the
offline progress is uploaded. If another device pushed in the meantime, it is a conflict (row 5).
`plume sync <id>` runs the same logic without launching.

## Save-only games

A game installed some other way (a Steam copy, say) can keep its saves in Plume too: add it as a
**save-only game** (`plume save-only add "Hades II" [--steam-appid 1145350]`, the "Saves only" box
in the app's settings, or `POST /api/v1/save-only-games`). It is a game record with no library
folder and no files: it is listed with `save_only: true` and a "No game files" label, cannot be
installed, verified or launched, and syncs with `plume sync <id>` (or the app's Sync saves) like
any game. Its save locations come from the server as below (matched by title and Steam app id).
On the device, `<base>` is the folder Steam installed it to (found through Steam's
`appmanifest_<appid>.acf`; without one, templates under `<base>` are skipped), and on Linux a
game Steam runs through Proton resolves Windows paths in Steam's prefix for it
(`steamapps/compatdata/<appid>/pfx`). This device's sync state is kept in `state.json`
(`save_only`).

- Its id comes from the title like a library folder's (`Hades II` -> `hades-ii`). Adding one for
  a game that is in the library already (same id, or a library game matching its title or ids)
  is refused: that game's saves sync already.
- Scans never remove it. A library folder that later gets the same id takes the record over: the
  game becomes a normal library game and keeps its save history, metadata and match. A device
  that synced it as save-only carries its sync state over when it installs it.
- `plume save-only remove <id>` (or `DELETE /api/v1/save-only-games/{id}`) forgets it. Its save
  history stays on the server (adding the same title again brings it back), and nothing on the
  device is touched.

## Background sync (desktop app)

While the desktop app runs (also hidden in the system tray, where closing its window leaves it
when `run_in_tray` is on), it syncs saves in the background every minute when `auto_sync_saves`
is on (default). It covers games installed here and save-only games this device has synced
before, runs the same [decision](#decision-table) as the pre-launch sync, and does less of it,
because no one is there to answer a question:

| Decision | In the background |
| --- | --- |
| Upload | Once this device's save files are the same two passes in a row (the game stopped writing), and the game is not running from its install folder (when that folder is known). |
| Download | Only for save-only games, only when this device's saves are unchanged since the last sync (or empty), and only when the game is known not to run: its Steam install folder is known and no process runs from it. Local saves are backed up first, as always. |
| Conflict | Never resolved: a notification asks to press Sync saves. Said once per pair of revisions. |

A game that a launch, install or sync is using, in this app or another Plume process (a
`--play` session Steam started), is skipped until it is free. "Sync saves now" in the tray menu
or Settings does a pass at once, without waiting for files to settle; everything else stays as
careful. `Plume::auto_sync_pass` in `plume-client` is the same pass for other front ends.

A game launched from Plume is synced by the process that launched it, as soon as it exits. When
that process is gone (Plume quit or updated mid-game) or the game was started elsewhere, each
pass notes which games are running, and while any are, the app looks at the process list every
10 seconds (no save files read, no server request). A game seen to stop has its saves synced at
once, without the second look, since its files are final once it has exited
(`Plume::auto_sync_exited`).

## Finding save locations (automatic)

Saves are described as portable templates (`<winAppData>/Celeste/Saves`, `<xdgConfig>/StardewValley/Saves`).
The **server** resolves the effective templates per platform (`windows`, `linux`, `macos`) and
sends them in `GameInfo.save_paths` together with a `source`. Clients only expand the templates for
their own OS (inside the Wine prefix for Windows builds on Linux). Priority, per platform:

| # | Source (`save_paths.source`) | Where it comes from |
| --- | --- | --- |
| 1 | `manifest` | Explicit `windows` / `linux` / `macos` lists in the game's `plume.toml` `[saves]` (an override; never required) |
| 2 | `ludusavi` | The server's copy of the community [Ludusavi manifest](https://github.com/mtkennerly/ludusavi-manifest) |
| 3 | `detected` | Paths a client learned by watching the first play session (below) |
| 4 | `none` | Nothing known yet; detection runs on the next play |

`[saves] disabled = true` turns everything off for that game. `save_paths.source` is the source of
the first platform that has templates (Windows, then Linux, then macOS).

### Ludusavi on the server

- The server downloads the manifest (about 18 MB, tens of thousands of games) to
  `<data_dir>/ludusavi/manifest.yaml` at startup and refreshes it every `refresh_hours` (default
  168) with a conditional request (`If-None-Match` / ETag), so unchanged manifests cost nothing.
  A failed download keeps the cached copy; the cached copy is loaded immediately at startup.
  Configure with `[ludusavi]` (`enabled`, `url`, `refresh_hours`), `--ludusavi` or
  `PLUME_LUDUSAVI`; see [SELF_HOSTING.md](SELF_HOSTING.md#metadata-and-save-paths).
- It is parsed on a background thread into a compact index (measured on the real manifest: about
  0.55 s, about 50 MiB peak, 13,404 entries that have save files). Startup and scans never wait
  for it; matches appear as soon as the index is ready and are recomputed after every refresh and
  after a game's metadata changes. Entries without `save`-tagged files are not matches.
- Each game is matched in this order, first hit wins:
  1. `plume.toml` `[saves] ludusavi = "<entry name>"`
  2. Steam app id (from `plume.toml`, fetched metadata or an earlier match), including Ludusavi's
     `steamExtra` ids
  3. normalized title (the `plume.toml` title, then the metadata title)
  4. normalized directory name (slug) against Ludusavi `installDir` names and entry titles

  Normalization lowercases and keeps letters and digits only. Live check: with no `plume.toml` and
  only the folder names `celeste`, `hollow-knight`, `stardew-valley` and `hades`, the server
  matched all four with Windows and Linux paths (for example `stardew-valley` ->
  `<winAppData>/StardewValley/Saves` and `<xdgConfig>/StardewValley/Saves`).
- `include_config = true` in `[saves]` also adds paths Ludusavi tags as config.

The client option `ludusavi_manifest` (a local `manifest.yaml`) is only an optional offline
fallback, consulted when neither `plume.toml`, the server nor an earlier detection knows the
paths. Normally leave it unset.

### Client detection (games Ludusavi does not know)

When no templates are known for the run mode, `plume play` (and the desktop app) snapshot
candidate folders before launch, snapshot them again after the game exits and diff them
(`path -> size, mtime`).

- **Candidates.** Proton: the prefix's `AppData/Roaming`, `AppData/Local`, `AppData/LocalLow`,
  `Documents`, `Saved Games` (depth 6) and `ProgramData` (depth 4). Native Linux/macOS:
  `$XDG_DATA_HOME`, `$XDG_CONFIG_HOME`, `~/Library/Application Support` (macOS) and the home
  directory (depth 4). Native Windows: `%APPDATA%`, `%LOCALAPPDATA%`, `AppData/LocalLow`,
  `Documents`, `Saved Games`. Always also the install directory, where files that belong to the
  game's own manifest are ignored. Plume's own data, other launchers (`.steam`, `.var`, ...)
  and caches under the home directory are skipped, symlinks are not followed, and a snapshot is
  capped at 300,000 entries.
- **Ignored.** Directories named like caches, shader caches, logs, crash dumps, temp, `Microsoft`,
  `wine`, `proton`, `umu`, `nvidia`, `amd`, and so on; files such as `*.log`, `*.reg`, `*.tmp`,
  `*.lock`, `*.dmp`, `user.reg`, `thumbs.db`; files larger than 256 MiB.
- **Grouping.** Each changed file is grouped by its directory at most 2 levels below the known
  folder (`<winAppData>/Publisher/Game`), or the file itself if it sits directly in the known
  folder (one extra level under `~/Documents`). Nested groups collapse into their ancestor, the
  busiest groups come first and at most 8 templates are kept. Groups become portable templates.
- **Reporting.** The client uses the templates immediately for the post-exit upload, caches them
  in `state.json` and sends them with `POST /games/{id}/save-paths/detected`. The server stores
  them per game and platform (a new report replaces the previous one for that platform) and every
  other device receives them in `save_paths` (`source: detected`). Later devices therefore skip
  detection. If the server was unreachable the client re-reports at the next play. A cached local
  detection is dropped once the server has its own templates for that platform.
- If nothing plausible changed (for example the game saved nothing), nothing is reported and
  detection runs again next time.

Inspect the result with `plume paths <id>` (alias of `plume saves-paths`): source, templates and
the folders they resolve to on this device.

## Technical details

- **Save set.** The effective templates from `GameInfo.save_paths` (see above) resolve to
  directories on this machine (inside the Wine prefix for Windows builds on Linux). Each directory
  is a root with an alias like `winAppData_Celeste_Saves`.
- **Revision id.** SHA-256 over the sorted lines `entry\0size\0sha256\n`, where `entry` is
  `<alias>/<relative path>`. It does not depend on timestamps, compression or archive format, so
  the same files give the same id on every device and platform. The empty set is
  `e3b0c442...b855` (SHA-256 of the empty string).
- **Bundle.** Deterministic `tar.zst`: sorted entries, normalised ownership and mtimes, zstd
  level 9. The server recomputes the revision and rejects mismatches.
- **Apply.** Files in the bundle are written atomically (temp file + rename); files in the local
  save set that are not in the bundle are deleted, so the result matches the revision exactly.
  Entries for aliases with no local root are skipped.
- **Server side.** Immutable revisions plus a per-game head pointer; retention keeps the newest
  `save_retention` revisions and the head. Upload semantics are in
  [API.md](API.md#save-upload-algorithm).
- **Code.** `plume_core::sync::decide` is a pure function over `SyncInput` and has unit tests for
  every row above; `plume_core::bundle` implements bundling.

## Cross-platform saves

Aliases are derived from the template, not the resolved path, so
`<winAppData>/Celeste/Saves` produces the same entries whether played natively on Windows or under
Proton on a Steam Deck. A native Linux build and a Windows build of the same game generally use
different save formats and different templates; they are different save sets, so do not mix them
unless the game documents compatibility.
