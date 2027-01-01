//! Incremental library scanner.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context;
use plume_core::api::{events, ScanReport, WishlistItem, WishlistStatus};
use plume_core::manifest::{build_manifest, GameManifest, ScannedFile};
use plume_core::meta::{title_from_slug, GameMeta, META_DIR, META_FILE};
use serde_json::json;
use sqlx::{FromRow, SqlitePool};

use crate::{db, AppState};

const COVER_EXTS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];

/// Scan bookkeeping kept between scans (see [`crate::config::Config::settle_secs`]).
#[derive(Default)]
pub(crate) struct Settle {
    /// Listed games whose folder is missing, and since when.
    missing_since: std::sync::Mutex<HashMap<String, Instant>>,
    /// Games deleted on purpose (the dashboard), with their title and the library entries
    /// (top-level folder or file names) that were deleted: removed by the next scan without
    /// waiting, and announced as deleted.
    deleted: std::sync::Mutex<HashMap<String, Deleted>>,
    /// A rescan for settling folders is already queued.
    rescan_queued: std::sync::atomic::AtomicBool,
    /// Games whose folder Plume itself just finished changing (an update from the dashboard):
    /// listed at once, without waiting for it to settle.
    fresh: std::sync::Mutex<HashSet<String>>,
    /// Games whose files Plume itself moved into another game (an update from the
    /// dashboard): removed by the next scan without waiting. Not deleted on purpose, so no
    /// acquisition tool is told to forget them.
    used_up: std::sync::Mutex<HashSet<String>>,
}

impl Settle {
    pub(crate) fn mark_fresh(&self, id: &str) {
        self.fresh
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_string());
    }

    pub(crate) fn mark_used_up(&self, id: &str) {
        self.used_up
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_string());
    }

    fn take_fresh(&self, id: &str) -> bool {
        self.fresh
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id)
    }

    pub(crate) fn mark_deleted(&self, id: &str, title: String, library_paths: Vec<String>) {
        self.deleted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                id.to_string(),
                Deleted {
                    title,
                    library_paths,
                    at: Instant::now(),
                },
            );
    }
}

/// A dashboard delete waiting for the scan that removes the game.
pub(crate) struct Deleted {
    title: String,
    library_paths: Vec<String>,
    at: Instant,
}

/// A delete not picked up by a scan within this long (the game came back, say) is forgotten,
/// so a later re-import is not treated as deleted.
const DELETED_KEEP: Duration = Duration::from_secs(600);

impl Settle {
    /// The pending deletes for `gone` games, taken out; the others stay for a later scan
    /// (one that was already running when the delete happened still listed the game).
    fn take_deleted(&self, gone: &[&String]) -> HashMap<String, Deleted> {
        let mut all = self.deleted.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|_, d| d.at.elapsed() < DELETED_KEEP);
        gone.iter()
            .filter_map(|id| all.remove_entry(id.as_str()))
            .collect()
    }
}

/// Everything learned about one game directory (computed off the async runtime).
struct Inspected {
    meta: GameMeta,
    meta_error: Option<String>,
    cover: Option<String>,
    manifest: GameManifest,
    scanned: Vec<ScannedFile>,
}

#[derive(FromRow)]
struct ExistingGame {
    id: String,
    manifest_hash: String,
    meta_json: String,
    cover_file: Option<String>,
    save_only: bool,
}

#[derive(FromRow)]
struct CachedFile {
    path: String,
    size: i64,
    mtime_ns: i64,
    sha256: String,
}

fn find_cover(dir: &Path) -> Option<String> {
    COVER_EXTS
        .iter()
        .map(|ext| format!("cover.{ext}"))
        .find(|name| dir.join(META_DIR).join(name).is_file())
}

/// Where a game's files and its `plume.toml` / `.plume/` live. They differ for games that
/// came from an archive or installer: files are in the unpacked tree, while metadata stays
/// next to the source in the library.
struct GameDirs {
    /// `None` while the game is still being unpacked (placeholder with an empty manifest).
    root: Option<PathBuf>,
    meta_dir: PathBuf,
}

fn read_meta(dir: &Path) -> Result<Option<GameMeta>, String> {
    match std::fs::read_to_string(dir.join(META_FILE)) {
        Ok(text) => GameMeta::parse(&text).map(Some).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("reading {META_FILE}: {e}")),
    }
}

/// Files a release ships besides the game itself: release info, checksums, links, art.
const NOT_GAME_EXTS: &[&str] = &[
    "nfo", "sfv", "md5", "sha1", "sha256", "txt", "diz", "url", "log", "nzb", "torrent", "jpg",
    "jpeg", "png", "webp", "gif", "bmp", "ico",
];

/// Whether a folder holds a game: at least one file that is not release info, art or Plume's
/// own metadata. A folder a failed or deleted import left behind (empty, or only `codex.nfo`)
/// does not, and is not listed: it would also mark a wishlist item as available.
pub(crate) fn has_game_files(manifest: &GameManifest) -> bool {
    manifest.files.iter().any(|f| {
        let path = f.path.to_ascii_lowercase();
        if path == META_FILE || path.starts_with(&format!("{META_DIR}/")) {
            return false;
        }
        let name = path.rsplit('/').next().unwrap_or(&path);
        // No extension: a Linux binary, say.
        name.rsplit_once('.')
            .is_none_or(|(_, ext)| !NOT_GAME_EXTS.contains(&ext))
    })
}

fn inspect_dir(
    slug: &str,
    dirs: &GameDirs,
    cache: &HashMap<String, (u64, i64, String)>,
) -> anyhow::Result<Inspected> {
    let mut found = read_meta(&dirs.meta_dir);
    if matches!(found, Ok(None)) {
        if let Some(root) = dirs.root.as_ref().filter(|r| **r != dirs.meta_dir) {
            found = read_meta(root);
        }
    }
    let (meta, meta_error) = match found {
        Ok(m) => (m.unwrap_or_default(), None),
        Err(e) => (GameMeta::default(), Some(e)),
    };
    let (manifest, scanned) = match &dirs.root {
        Some(root) => build_manifest(slug, meta.version.clone(), root, cache)?,
        None => (
            GameManifest::new(slug, meta.version.clone(), Vec::new()),
            Vec::new(),
        ),
    };
    let cover = find_cover(&dirs.meta_dir).or_else(|| dirs.root.as_deref().and_then(find_cover));
    Ok(Inspected {
        meta,
        meta_error,
        cover,
        manifest,
        scanned,
    })
}

/// Game directories directly under the library root, as `slug -> directory name`, plus a
/// warning per directory that got no slug. Names that are not slugs are slugified
/// (`Kaizen - A Factory Story` -> `kaizen-a-factory-story`).
pub(crate) fn library_dirs(
    library: &Path,
) -> anyhow::Result<(BTreeMap<String, String>, Vec<String>)> {
    let rd = match std::fs::read_dir(library) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            tracing::warn!(dir = %library.display(), "library directory does not exist");
            return Ok(Default::default());
        }
        Err(e) => return Err(e).with_context(|| format!("reading {}", library.display())),
    };
    let mut names = Vec::new();
    for entry in rd {
        let entry = entry?;
        if entry.path().is_dir() {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    Ok(crate::unpack::slug::assign_dir_slugs(
        names.iter().map(String::as_str),
    ))
}

/// Game directories under the library root, as `(slug, path)`; refreshes the server's
/// slug -> directory map.
fn discover(
    state: &AppState,
    library: &Path,
    errors: &mut Vec<String>,
) -> anyhow::Result<Vec<(String, PathBuf)>> {
    let (dirs, warnings) = library_dirs(library)?;
    for w in warnings {
        tracing::warn!("{w}");
        errors.push(w);
    }
    let out = dirs
        .iter()
        .map(|(slug, name)| (slug.clone(), library.join(name)))
        .collect();
    state.set_game_dirs(dirs);
    Ok(out)
}

/// Run a scan. Concurrent callers serialize on the scan lock.
pub async fn run_scan(state: &AppState) -> anyhow::Result<ScanReport> {
    let _guard = state.scan_lock().lock().await;
    let started = Instant::now();
    let pool = state.db();
    let mut report = ScanReport::default();

    let library = state.config().library_dir.clone();
    let (mut found, mut discover_errors) = {
        let state = state.clone();
        tokio::task::spawn_blocking(move || {
            let mut errs = Vec::new();
            discover(&state, &library, &mut errs).map(|f| (f, errs))
        })
        .await??
    };
    report.errors.append(&mut discover_errors);

    // Archives / installers become games too: unpack sources decide which directories are
    // plain games and which are inputs for the unpack worker.
    let mut items: Vec<(String, GameDirs)> = Vec::new();
    if state.config().unpack.enabled {
        let library = state.config().library_dir.clone();
        let plan = tokio::task::spawn_blocking(move || crate::unpack::plan(&library)).await??;
        for w in &plan.warnings {
            tracing::warn!("{w}");
            report.errors.push(w.clone());
        }
        found.retain(|(slug, _)| !plan.skip_dirs.contains(slug));
        let unpack_dir = state.config().unpack_dir();
        for src in state.sync_unpack_sources(&plan).await? {
            let ready = src.status == plume_core::api::UnpackStatus::Ready;
            items.push((
                src.slug.clone(),
                GameDirs {
                    root: ready.then(|| unpack_dir.join(&src.slug)),
                    meta_dir: state.library_game_dir(&src.slug),
                },
            ));
        }
    }
    items.extend(found.into_iter().map(|(slug, dir)| {
        (
            slug,
            GameDirs {
                root: Some(dir.clone()),
                meta_dir: dir,
            },
        )
    }));
    items.sort_by(|a, b| a.0.cmp(&b.0));

    let existing: HashMap<String, ExistingGame> = sqlx::query_as::<_, ExistingGame>(
        "SELECT id, manifest_hash, meta_json, cover_file, save_only FROM games",
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|g| (g.id.clone(), g))
    .collect();

    let mut present = HashSet::new();
    let mut events_out: Vec<(&'static str, serde_json::Value)> = Vec::new();

    let mut changed_ids: Vec<String> = Vec::new();
    let settle = Duration::from_secs(state.config().settle_secs);
    // Earliest time a settling folder should be looked at again.
    let mut look_again = Duration::MAX;
    let listed_dirs = items.len();
    for (slug, dirs) in items {
        present.insert(slug.clone());
        if dirs.root.is_none() && existing.contains_key(&slug) {
            // Still (re)unpacking: keep what we have until the new tree is ready.
            report.unchanged += 1;
            continue;
        }
        // A plain folder (not the output of an unpacked archive or installer).
        let from_dir = dirs.root.as_ref() == Some(&dirs.meta_dir);
        if from_dir && settle > Duration::ZERO && !state.settle().take_fresh(&slug) {
            let dir = dirs.meta_dir.clone();
            let changed =
                tokio::task::spawn_blocking(move || crate::library_admin::newest_change(&dir))
                    .await?;
            // A time in the future (a clock or time-zone mix-up) counts as old, not as changing.
            let age = changed.map(|t| SystemTime::now().duration_since(t).unwrap_or(settle));
            if let Some(age) = age.filter(|a| *a < settle) {
                // An import may still be copying into it: keep what is listed (or list nothing)
                // until it is quiet, so devices never get half a game.
                tracing::info!(game = %slug, "folder still changing; looking again once it settles");
                report.settling.push(slug.clone());
                look_again = look_again.min(settle - age);
                continue;
            }
        }
        let cache: HashMap<String, (u64, i64, String)> = sqlx::query_as::<_, CachedFile>(
            "SELECT path, size, mtime_ns, sha256 FROM game_files WHERE game_id = ?",
        )
        .bind(&slug)
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(|f| (f.path, (f.size.max(0) as u64, f.mtime_ns, f.sha256)))
        .collect();

        let plain_dir = dirs.meta_dir.clone();
        let meta_dir_name = dirs
            .meta_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned());
        let inspected = {
            let slug = slug.clone();
            tokio::task::spawn_blocking(move || inspect_dir(&slug, &dirs, &cache)).await?
        };
        let inspected = match inspected {
            Ok(i) => i,
            Err(e) => {
                tracing::error!(game = %slug, error = %format!("{e:#}"), "scanning game failed");
                report.errors.push(format!("{slug}: {e:#}"));
                continue;
            }
        };
        if from_dir && !has_game_files(&inspected.manifest) {
            // Not a game (any more): listed games that became one are removed below.
            present.remove(&slug);
            if state.config().manage_library {
                let library = state.config().library_dir.clone();
                let dir = plain_dir.clone();
                let gone = tokio::task::spawn_blocking(move || {
                    crate::library_admin::remove_leftover(
                        &library,
                        &dir,
                        std::time::SystemTime::now(),
                    )
                })
                .await?;
                match gone {
                    Ok(true) => {
                        tracing::info!(game = %slug, dir = %plain_dir.display(), "removed a leftover folder with no game files");
                        continue;
                    }
                    Ok(false) => {}
                    Err(e) => {
                        tracing::warn!(game = %slug, error = %e, "could not remove a leftover folder")
                    }
                }
            }
            tracing::info!(game = %slug, "no game files in the folder; not listed");
            report.errors.push(format!(
                "{slug}: no game files (only release info or images); not listed"
            ));
            continue;
        }
        if let Some(msg) = &inspected.meta_error {
            tracing::warn!(game = %slug, error = %msg, "invalid plume.toml, using defaults");
            report
                .errors
                .push(format!("{slug}: invalid plume.toml: {msg}"));
        }

        let meta_json = serde_json::to_string(&inspected.meta)?;
        let unchanged = existing.get(&slug).is_some_and(|old| {
            !old.save_only
                && old.manifest_hash == inspected.manifest.manifest_hash
                && old.meta_json == meta_json
                && old.cover_file == inspected.cover
        });
        if unchanged {
            report.unchanged += 1;
            continue;
        }
        // A folder with the id of a save-only game takes it over: the game now has files (and
        // keeps its save history, metadata and match, which are stored by id).
        let took_over = existing.get(&slug).is_some_and(|old| old.save_only);
        if took_over {
            tracing::info!(game = %slug, "a library folder took over the save-only game");
        }
        let is_new = !existing.contains_key(&slug) || took_over;
        // A directory renamed to a slug keeps its own name as the default title.
        let title = inspected
            .meta
            .title
            .clone()
            .filter(|t| !t.trim().is_empty())
            .or_else(|| {
                let name = meta_dir_name.as_deref()?;
                (name != slug)
                    .then(|| crate::unpack::slug::title_from_dir_name(name))
                    .flatten()
            })
            .unwrap_or_else(|| title_from_slug(&slug));
        store_game(pool, &slug, &title, &meta_json, &inspected).await?;
        changed_ids.push(slug.clone());
        let data = json!({
            "game_id": slug,
            "title": title,
            "version": inspected.manifest.version,
            "manifest_hash": inspected.manifest.manifest_hash,
        });
        if is_new {
            tracing::info!(game = %slug, files = inspected.scanned.len(), "game added");
            report.added.push(slug);
            events_out.push((events::LIBRARY_GAME_ADDED, data));
        } else {
            tracing::info!(game = %slug, "game updated");
            report.updated.push(slug);
            events_out.push((events::LIBRARY_GAME_UPDATED, data));
        }
    }

    // Save-only games have no folder: never gone.
    let mut gone: Vec<&String> = existing
        .values()
        .filter(|g| !g.save_only && !present.contains(&g.id))
        .map(|g| &g.id)
        .collect();
    let deleted = state.settle().take_deleted(&gone);
    gone.sort();
    if listed_dirs == 0 && gone.len() > 1 && gone.iter().any(|id| !deleted.contains_key(*id)) {
        // Every game vanished at once: the library is more likely unmounted or unreachable
        // than emptied. Keep everything (launch choices, matches, save paths) until it is back.
        let msg = format!(
            "the library folder {} is missing or empty; keeping the {} listed games until it is \
             back (delete games from the dashboard to remove them)",
            state.config().library_dir.display(),
            existing.len()
        );
        tracing::warn!("{msg}");
        report.errors.push(msg);
        gone.retain(|id| deleted.contains_key(*id));
    }
    {
        let now = Instant::now();
        let mut missing = state
            .settle()
            .missing_since
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        missing.retain(|id, _| !present.contains(id) && existing.contains_key(id));
        let mut used_up = state
            .settle()
            .used_up
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        gone.retain(|id| {
            if deleted.contains_key(*id) || settle == Duration::ZERO || used_up.remove(*id) {
                return true;
            }
            // Briefly missing (Questarr moves the old copy aside before copying a new one in):
            // removed only if it stays away.
            let since = *missing.entry((*id).clone()).or_insert(now);
            let away = now.duration_since(since);
            if away >= settle {
                return true;
            }
            report.settling.push((*id).clone());
            look_again = look_again.min(settle - away);
            false
        });
        for id in &gone {
            missing.remove(*id);
        }
    }
    for id in gone {
        db::delete_game_records(pool, id).await?;
        let _ = tokio::fs::remove_dir_all(state.config().art_dir().join(id)).await;
        tracing::info!(game = %id, "game removed");
        report.removed.push(id.clone());
        // `deleted`: removed on purpose from the dashboard, not just gone from the folder; then
        // also its title and the library entries deleted, so an acquisition tool can forget it.
        let data = match deleted.get(id) {
            Some(d) => json!({
                "game_id": id,
                "deleted": true,
                "title": d.title,
                "library_paths": d.library_paths,
            }),
            None => json!({ "game_id": id, "deleted": false }),
        };
        events_out.push((events::LIBRARY_GAME_REMOVED, data));
    }
    report.removed.sort();
    report.settling.sort();
    if look_again < Duration::MAX {
        queue_rescan(state, look_again);
    }

    // Launch detection reads a few small files per changed game (and every game never
    // analysed before); it runs before wishlist fulfilment and save-path matching so learned ids can feed them.
    if let Err(e) = state.detect_launch_for(Some(&changed_ids)).await {
        tracing::warn!(error = %format!("{e:#}"), "launch detection failed");
    }
    if let Err(e) = state.refresh_override_schemas().await {
        tracing::warn!(error = %format!("{e:#}"), "achievement overrides failed");
    }

    // Items marked available before fulfilled items were removed (or whose game is gone).
    for item in prune_wishlist(pool).await? {
        tracing::info!(item = item.id, title = %item.title, "fulfilled wishlist item removed");
        events_out.push((events::WISHLIST_REMOVED, json!(item)));
    }

    // A save-only game that a library game now stands for under another id moves into it.
    for [from, to] in adopt_save_only(pool, state.enrichment_active()).await? {
        let _ = tokio::fs::remove_dir_all(state.config().art_dir().join(&from)).await;
        events_out.push((
            events::LIBRARY_GAME_REMOVED,
            json!({ "game_id": from, "deleted": false, "adopted_by": to }),
        ));
        report.adopted.push([from, to]);
    }

    // A wished-for game that is now in the library leaves the wishlist, like a bought game on Steam.
    let fulfilled = fulfil_wishlist(pool, state.enrichment_active()).await?;
    for item in &fulfilled {
        report.wishlist_fulfilled.push(item.id);
        events_out.push((events::WISHLIST_REMOVED, json!(item)));
    }

    // Save-path matching is in-memory and quick; enrichment is queued for the background.
    if let Err(e) = state.rematch_save_paths().await {
        tracing::warn!(error = %format!("{e:#}"), "matching save paths failed");
    }
    state.enqueue_stale_metadata().await;

    report.duration_ms = started.elapsed().as_millis() as u64;
    for (event, data) in events_out {
        state.webhooks().fire(event, data);
    }
    tracing::info!(
        added = report.added.len(),
        updated = report.updated.len(),
        removed = report.removed.len(),
        unchanged = report.unchanged,
        fulfilled = report.wishlist_fulfilled.len(),
        ms = report.duration_ms,
        "library scan finished"
    );
    Ok(report)
}

/// Wishlist fulfilment on its own, after a game's metadata lookup: a wish whose title matches
/// waits for that lookup (see [`crate::library_match`]), and should not wait for the next scan.
pub(crate) async fn fulfil_now(state: &AppState) -> anyhow::Result<()> {
    let _guard = state.scan_lock().lock().await;
    // A save-only game's Steam id may just have been found: its expected size is looked up.
    state.sizes().wake();
    // Ids that metadata just found may also tie a save-only game to a library game.
    for [from, to] in adopt_save_only(state.db(), state.enrichment_active()).await? {
        let _ = tokio::fs::remove_dir_all(state.config().art_dir().join(&from)).await;
        state.webhooks().fire(
            events::LIBRARY_GAME_REMOVED,
            json!({ "game_id": from, "deleted": false, "adopted_by": to }),
        );
    }
    for item in fulfil_wishlist(state.db(), state.enrichment_active()).await? {
        state.webhooks().fire(events::WISHLIST_REMOVED, json!(item));
    }
    Ok(())
}

/// One more scan once the soonest settling folder is quiet (at most one queued at a time).
fn queue_rescan(state: &AppState, after: Duration) {
    use std::sync::atomic::Ordering;
    if state.settle().rescan_queued.swap(true, Ordering::SeqCst) {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        tokio::time::sleep(after + Duration::from_secs(1)).await;
        state.settle().rescan_queued.store(false, Ordering::SeqCst);
        if let Err(e) = state.scan().await {
            tracing::error!(error = %format!("{e:#}"), "rescan of settling folders failed");
        }
    });
}

async fn store_game(
    pool: &SqlitePool,
    slug: &str,
    title: &str,
    meta_json: &str,
    i: &Inspected,
) -> anyhow::Result<()> {
    let now = chrono::Utc::now().timestamp();
    let manifest_json = serde_json::to_string(&i.manifest)?;
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO games (id, title, version, meta_json, manifest_json, manifest_hash, total_size, \
         file_count, cover_file, igdb_id, steam_appid, added_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(id) DO UPDATE SET title = excluded.title, version = excluded.version, \
         meta_json = excluded.meta_json, manifest_json = excluded.manifest_json, \
         manifest_hash = excluded.manifest_hash, total_size = excluded.total_size, \
         file_count = excluded.file_count, cover_file = excluded.cover_file, \
         igdb_id = excluded.igdb_id, steam_appid = excluded.steam_appid, \
         updated_at = excluded.updated_at, save_only = 0",
    )
    .bind(slug)
    .bind(title)
    .bind(&i.manifest.version)
    .bind(meta_json)
    .bind(manifest_json)
    .bind(&i.manifest.manifest_hash)
    .bind(i.manifest.total_size as i64)
    .bind(i.manifest.files.len() as i64)
    .bind(&i.cover)
    .bind(i.meta.igdb_id.map(|v| v as i64))
    .bind(i.meta.steam_appid.map(|v| v as i64))
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM game_files WHERE game_id = ?")
        .bind(slug)
        .execute(&mut *tx)
        .await?;
    let mtimes: HashMap<&str, i64> = i
        .scanned
        .iter()
        .map(|f| (f.path.as_str(), f.mtime_ns))
        .collect();
    for f in &i.manifest.files {
        sqlx::query(
            "INSERT INTO game_files (game_id, path, size, mtime_ns, sha256, executable) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(slug)
        .bind(&f.path)
        .bind(f.size as i64)
        .bind(mtimes.get(f.path.as_str()).copied().unwrap_or(0))
        .bind(&f.sha256)
        .bind(f.executable)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Save-only games that a playable library game with another id stands for (the same Steam,
/// IGDB or GOG id, or title, matched as wishlist fulfilment matches: see
/// [`crate::library_match`]): the library game takes each over, saves and all (see
/// [`db::adopt_save_only`]). A folder with the same id took it over already while scanning.
/// Returns `[old id, game id]` pairs.
async fn adopt_save_only(
    pool: &SqlitePool,
    metadata_enabled: bool,
) -> anyhow::Result<Vec<[String; 2]>> {
    let save_only: Vec<db::GameRow> = db::list_games(pool)
        .await?
        .into_iter()
        .filter(|g| g.save_only)
        .collect();
    if save_only.is_empty() {
        return Ok(Vec::new());
    }
    let library = crate::library_match::LibraryIndex::load(pool, metadata_enabled).await?;
    let mut out = Vec::new();
    for g in save_only {
        let md: Option<plume_core::api::GameMetadata> = db::get_metadata(pool, &g.id)
            .await?
            .and_then(|m| m.metadata_json)
            .and_then(|j| serde_json::from_str(&j).ok());
        let want = crate::library_match::Want {
            gog: None,
            steam: g
                .steam_appid
                .map(|v| v as u64)
                .or(md.as_ref().and_then(|m| m.steam_appid)),
            igdb: g
                .igdb_id
                .map(|v| v as u64)
                .or(md.as_ref().and_then(|m| m.igdb_id)),
            title: &g.title,
        };
        let Some(to) = library.find(&want, true).map(str::to_string) else {
            continue;
        };
        if to == g.id {
            continue;
        }
        db::adopt_save_only(pool, &g.id, &to, chrono::Utc::now().timestamp()).await?;
        tracing::info!(from = %g.id, game = %to, "save-only game taken over by a library game; its saves moved");
        out.push([g.id, to]);
    }
    Ok(out)
}

/// Removes wishlist items still marked `available`: from before fulfilled items left the
/// wishlist, set by hand, or whose game is gone. Returns them.
async fn prune_wishlist(pool: &SqlitePool) -> anyhow::Result<Vec<WishlistItem>> {
    let mut out = Vec::new();
    for row in db::list_wishlist(pool).await? {
        if row.status == WishlistStatus::Available.as_str() {
            db::delete_wishlist(pool, row.id).await?;
            out.push(row.into());
        }
    }
    Ok(out)
}

/// Removes `wanted`/`downloading` wishlist items that a playable library game stands for (see
/// [`crate::library_match`], which Discover's "In library" uses too). Returns them, as
/// `available` with the game's id. An archive or installer still waiting to be unpacked does
/// not count yet: if unpacking fails, the wish stays.
async fn fulfil_wishlist(
    pool: &SqlitePool,
    metadata_enabled: bool,
) -> anyhow::Result<Vec<WishlistItem>> {
    let pending: Vec<_> = db::list_wishlist(pool)
        .await?
        .into_iter()
        .filter(|r| r.status != WishlistStatus::Available.as_str())
        .collect();
    if pending.is_empty() {
        return Ok(Vec::new());
    }
    let library = crate::library_match::LibraryIndex::load(pool, metadata_enabled).await?;
    let mut out = Vec::new();
    for mut row in pending {
        let want = crate::library_match::Want {
            gog: row.gog_id.map(|v| v as u64),
            steam: row.steam_appid.map(|v| v as u64),
            igdb: row.igdb_id.map(|v| v as u64),
            title: &row.title,
        };
        if let Some(game) = library.find(&want, true) {
            let game = game.to_string();
            row.status = WishlistStatus::Available.as_str().to_string();
            row.game_id = Some(game.clone());
            row.updated_at = chrono::Utc::now().timestamp();
            db::delete_wishlist(pool, row.id).await?;
            tracing::info!(item = row.id, game = %game, "wishlist item fulfilled; removed from the wishlist");
            out.push(row.into());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delete_waits_for_the_scan_that_removes_its_game() {
        let s = Settle::default();
        s.mark_deleted("a", "A".into(), vec!["A".into()]);
        s.mark_deleted("b", "B".into(), vec!["B".into()]);
        // A scan that was already running still saw `a`: it takes only what it removes.
        let (a, b) = ("a".to_string(), "b".to_string());
        let taken = s.take_deleted(&[&b]);
        assert_eq!(taken.keys().collect::<Vec<_>>(), vec!["b"]);
        let taken = s.take_deleted(&[&a]);
        assert_eq!(taken["a"].library_paths, vec!["A"]);
        assert!(s.take_deleted(&[&a, &b]).is_empty());
    }
}
