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

## Technical details

- **Save set.** The templates from `plume.toml` (`[saves]`) or the Ludusavi manifest resolve to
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
