//! `plume-client` — the Plume launcher core: install games from a Plume server, launch them
//! (natively or through umu-launcher/Proton) and keep their saves in sync.
//!
//! The entry point is the [`Plume`] facade. Interactive decisions (offline launch, save
//! conflicts) go through the [`SyncUi`] trait; install progress through [`ProgressSink`].
//!
//! Modules: [`config`], [`launch`] (command construction), [`saves`] (save roots), [`fmt`];
//! the rest is internal (HTTP client, state file, install engine, sync state machine, save
//! detection in `detect`, Steam shortcuts in `steam`).
//!
//! Save locations need no user work: the server resolves them (plume.toml, its Ludusavi
//! manifest, paths other devices detected) and the client falls back to detecting them by
//! diffing the filesystem around a play session. `Config::ludusavi_manifest` is only an
//! optional offline fallback.
//!
//! Play time is tracked for every launch (`playtime`); achievements are captured from
//! Goldberg-style Steam API setups the user configured and, through a local stand-in for the
//! GOG Galaxy service, from GOG builds (`achievements`, `galaxy`).

mod achievements;
pub mod android;
mod api;
mod autosync;
pub mod config;
mod detect;
mod devices;
pub mod error;
pub mod fmt;
mod galaxy;
mod install;
pub mod launch;
mod playtime;
mod recover;
pub mod saves;
mod savesync;
mod state;
mod steam;
mod types;
mod umu;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

pub use plume_core;
pub use plume_core::api::{
    ArtChoice, ArtOption, BrowsePage, BrowseQuery, CommandAction, CommandStatus, DetectedSavePaths,
    Device, DeviceCommand, DevicePlatform, DeviceReport, DiscoverCategory, DiscoverDetail,
    DiscoverFeedback, DiscoverFeedbackKind, DiscoverFeedbackRequest, DiscoverHome, DiscoverItem,
    DiscoverSection, FileUpdate, GameArt, GameInfo, GameMetadata, GameSource, InstalledGame,
    LaunchCandidate, LaunchPin, LaunchSource, LaunchSources, MetadataCandidate,
    MetadataMatchRequest, MetadataSource, NewSaveOnlyGame, NewWishlistItem, SavePathSet,
    SavePathSource, SaveRevision, ScanReport, SectionLayout, ServerInfo, SourceKind, StoreLink,
    UnpackStatus, VideoLink, WishlistItem, ART_KINDS,
};
pub use plume_core::meta::Platform;
pub use plume_core::sync::ConflictChoice;

pub use crate::autosync::AutoSyncEvent;
pub use crate::config::{AppUpdates, Config};
pub use crate::error::{Error, Result};
pub use crate::steam::default_launcher;
pub use crate::types::*;

use sha2::{Digest, Sha256};

use crate::api::ApiClient;
use crate::savesync::GameCtx;
use crate::state::{State, StateStore};
use plume_core::meta::GameMeta;
use plume_core::savepath::{effective_templates, resolve_roots, PathContext};

fn icon_type(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".gif") {
        "image/gif"
    } else {
        "application/octet-stream"
    }
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Shared state behind [`Plume`].
pub(crate) struct Inner {
    config: RwLock<Config>,
    config_path: Option<PathBuf>,
    api: RwLock<Arc<ApiClient>>,
    state: Mutex<StateStore>,
    busy: Mutex<HashSet<String>>,
    /// One `device_sync` pass at a time.
    device_sync: tokio::sync::Mutex<()>,
    /// Library folders [`Plume::recover_installs`] found not to be complete games.
    not_games: Mutex<HashSet<String>>,
    ludusavi: Mutex<Option<(PathBuf, Arc<saves::LudusaviIndex>)>>,
    /// Running-session checkpoints (`playtime-active.json`).
    active: playtime::ActiveFile,
    /// Ids of sessions this process is running right now.
    live_sessions: Mutex<HashSet<String>>,
    /// Achievement cache and upload queue (`achievements/`).
    ach: achievements::Store,
    /// Games run inside other apps (Android): only saves in the game folder are readable.
    sandboxed_saves: AtomicBool,
    /// When each game's pending save upload was last retried automatically.
    upload_retries: Mutex<HashMap<String, std::time::Instant>>,
    /// What background save-sync passes remember between runs.
    auto: Mutex<autosync::AutoSyncMemo>,
    /// Android: the readable Wine prefix Windows games run in (built-in runtime), and its user.
    windows_prefix: RwLock<Option<(PathBuf, String)>>,
}

/// Minimum time between two automatic retries of one game's pending save upload.
const UPLOAD_RETRY_EVERY: std::time::Duration = std::time::Duration::from_secs(5 * 60);

impl Inner {
    pub(crate) fn cfg(&self) -> Config {
        self.config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(crate) fn api(&self) -> Arc<ApiClient> {
        self.api.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Read state. The lock is never held across an `.await`.
    pub(crate) fn read_state<R>(&self, f: impl FnOnce(&State) -> R) -> R {
        let g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        f(&g.state)
    }

    pub(crate) fn reload_state(&self) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reload();
    }

    /// Mutate state and persist it atomically. The file is re-read first, so changes made
    /// by another process meanwhile are not overwritten.
    pub(crate) fn with_state<R>(&self, f: impl FnOnce(&mut State) -> R) -> Result<R> {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        g.reload();
        let r = f(&mut g.state);
        g.save()?;
        Ok(r)
    }

    fn record(&self, id: &str) -> Result<InstallRecord> {
        self.read_state(|s| s.games.get(id).cloned())
            .ok_or_else(|| Error::NotInstalled(id.to_string()))
    }

    /// [`Inner::record`] for an action that needs the files: a save-only game has none.
    async fn installed(&self, id: &str) -> Result<InstallRecord> {
        if let Ok(rec) = self.record(id) {
            return Ok(rec);
        }
        let save_only = self.read_state(|s| s.save_only.contains_key(id))
            || matches!(self.api().game(id).await, Ok(info) if info.save_only);
        Err(if save_only {
            Error::SaveOnly(id.to_string())
        } else {
            Error::NotInstalled(id.to_string())
        })
    }

    /// Sync bookkeeping of a save-only game, created when it first syncs here. Known ones work
    /// offline; anything else must be a save-only game on the server.
    async fn save_only_record(&self, id: &str) -> Result<SaveSyncRecord> {
        if let Some(r) = self.read_state(|s| s.save_only.get(id).cloned()) {
            return Ok(r);
        }
        let info = self.api().game(id).await?;
        if !info.save_only {
            return Err(Error::NotInstalled(id.to_string()));
        }
        let rec = SaveSyncRecord {
            game_id: id.to_string(),
            title: info.title,
            last_synced_rev: None,
            last_synced_at: None,
            pending_upload: false,
        };
        self.with_state(|s| {
            s.save_only
                .entry(id.to_string())
                .or_insert_with(|| rec.clone())
                .clone()
        })
    }

    /// A library game may take over a save-only game under another id (the server lists the
    /// old ids in `adopted_from`): this device's sync record of the old id moves to the game,
    /// so its saves carry on syncing from where they were. Dropped instead if the game is
    /// installed here (its install syncs the saves) or already has a record.
    fn follow_adopted(&self, infos: &[GameInfo]) -> Result<()> {
        if !infos.iter().any(|i| !i.adopted_from.is_empty()) {
            return Ok(());
        }
        self.with_state(|s| {
            for info in infos {
                for old in &info.adopted_from {
                    let Some(mut rec) = s.save_only.remove(old) else {
                        continue;
                    };
                    if s.games.contains_key(&info.id) || s.save_only.contains_key(&info.id) {
                        continue;
                    }
                    rec.game_id = info.id.clone();
                    rec.title = info.title.clone();
                    s.save_only.insert(info.id.clone(), rec);
                }
            }
        })
    }

    /// Save context for syncing a game on this device: an installed game's, else a save-only
    /// game's ([`Error::NotInstalled`] for neither).
    async fn sync_ctx(&self, id: &str, meta: &GameMeta, set: &SavePathSet) -> Result<GameCtx> {
        if let Some(rec) = self.read_state(|s| s.games.get(id).cloned()) {
            let mode = self.mode_for(meta);
            return Ok(self
                .game_ctx(id, &rec.title, &rec.install_dir, meta, set, mode)
                .await);
        }
        let rec = self.save_only_record(id).await?;
        Ok(self.save_only_ctx(id, &rec.title, meta, set).await)
    }

    /// Save context of a save-only game, installed some other way: `<base>` is the folder Steam
    /// installed it to (its Steam app id known), else templates that need it are left out; and
    /// where Steam runs it through Proton, Windows paths resolve in Steam's prefix for it.
    async fn save_only_ctx(
        &self,
        id: &str,
        title: &str,
        meta: &GameMeta,
        set: &SavePathSet,
    ) -> GameCtx {
        let cfg = self.cfg();
        let home = cfg.home_dir();
        let app = meta
            .steam_appid
            .and_then(|appid| steam::steam_app(&home, appid))
            .unwrap_or_default();
        // Not Plume's own Proton prefix: the game never runs in it. Without Steam's, the game
        // runs natively here (Android's sandbox decides for itself).
        let mode = if app.proton_prefix.is_some() {
            launch::RunMode::Proton
        } else if self.sandboxed() {
            self.mode_for(meta)
        } else {
            launch::RunMode::Native(Platform::current())
        };
        let base = app.install_dir.clone().unwrap_or_default();
        let mut ctx = self.game_ctx(id, title, &base, meta, set, mode).await;
        if let Some(prefix) = app.proton_prefix {
            ctx.pctx = plume_core::savepath::PathContext::wine(base, home, prefix);
        }
        if app.install_dir.is_none() {
            // Relative to an install folder this device does not know.
            ctx.templates
                .retain(|t| !["<base>", "<root>", "<game>"].iter().any(|p| t.contains(p)));
        }
        ctx.roots = resolve_roots(&ctx.pctx, &ctx.templates);
        ctx
    }

    /// Latest `plume.toml` and save path set from the server (cached in `state.json`), or
    /// the cached copies when offline. The set is completed with templates this device
    /// detected for platforms the server does not know yet; those are (re)reported.
    async fn game_data(&self, id: &str) -> Result<(GameMeta, SavePathSet)> {
        let api = self.api();
        match api.game(id).await {
            Ok(info) => {
                let meta = info.meta.clone();
                let server_set = info.save_paths.clone();
                let pending = self.with_state(|s| {
                    s.meta.insert(id.to_string(), info.meta);
                    s.save_paths.insert(id.to_string(), info.save_paths);
                    // The server's value wins as soon as it has one for a platform.
                    let det = s.detected.entry(id.to_string()).or_default();
                    det.retain(|d| server_set.for_platform(d.platform).is_empty());
                    det.clone()
                })?;
                for d in &pending {
                    if let Err(e) = api.post_detected(id, d).await {
                        tracing::debug!("re-reporting detected save paths of {id}: {e}");
                        break;
                    }
                }
                Ok((meta, saves::merged_server_set(Some(&server_set), &pending)))
            }
            Err(Error::Unreachable(msg)) => {
                let meta = self
                    .read_state(|s| s.meta.get(id).cloned())
                    .ok_or(Error::Unreachable(msg))?;
                let (set, det) = self.read_state(|s| {
                    (
                        s.save_paths.get(id).cloned(),
                        s.detected.get(id).cloned().unwrap_or_default(),
                    )
                });
                Ok((meta, saves::merged_server_set(set.as_ref(), &det)))
            }
            Err(e) => Err(e),
        }
    }

    async fn ludusavi_index(&self) -> Option<Arc<saves::LudusaviIndex>> {
        let path = self.cfg().ludusavi_manifest?;
        {
            let g = self.ludusavi.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((p, idx)) = g.as_ref() {
                if *p == path {
                    return Some(idx.clone());
                }
            }
        }
        let p2 = path.clone();
        let loaded = tokio::task::spawn_blocking(move || saves::load_ludusavi(&p2))
            .await
            .ok()?;
        match loaded {
            Ok(idx) => {
                let idx = Arc::new(idx);
                *self.ludusavi.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some((path, idx.clone()));
                Some(idx)
            }
            Err(e) => {
                tracing::warn!("cannot load Ludusavi manifest: {e}");
                None
            }
        }
    }

    /// Resolve effective save templates (`plume.toml`, then the server's set, then the
    /// optional local Ludusavi manifest) into roots for this machine.
    async fn game_ctx(
        &self,
        id: &str,
        title: &str,
        install_dir: &Path,
        meta: &GameMeta,
        set: &SavePathSet,
        mode: launch::RunMode,
    ) -> GameCtx {
        let cfg = self.cfg();
        let platform = saves::mode_platform(mode);
        let known = !meta.saves.disabled
            && (!plume_core::savepath::templates_for(meta, platform, None).is_empty()
                || !set.for_platform(platform).is_empty());
        let index = if !known && !meta.saves.disabled && cfg.ludusavi_manifest.is_some() {
            self.ludusavi_index().await
        } else {
            None
        };
        let lud = index
            .as_ref()
            .and_then(|i| saves::find_ludusavi(i, meta, title));
        let mut templates = effective_templates(meta, Some(set), platform, lud);
        let prefix = self.readable_prefix(platform);
        let mut hidden = false;
        if self.sandboxed() && prefix.is_none() {
            hidden = !templates.is_empty();
            templates = android::templates_in_install_dir(templates);
            hidden &= templates.is_empty();
        }
        let source = saves::template_source(meta, set, platform, lud.is_some());
        let pctx = match prefix {
            Some((prefix, user)) => {
                let mut ctx = PathContext::wine(install_dir.to_path_buf(), cfg.home_dir(), prefix);
                ctx.wine_user = user;
                ctx
            }
            None => saves::path_context(&cfg, id, install_dir, mode),
        };
        let roots = resolve_roots(&pctx, &templates);
        GameCtx {
            id: id.to_string(),
            title: title.to_string(),
            roots,
            templates,
            source,
            platform,
            pctx,
            hidden,
        }
    }

    /// What to watch around a session of `rec` (§4.2), or `None` when it need not be watched.
    /// Watched when there are no known save locations, or when the known (non-`plume.toml`)
    /// ones hold nothing yet: if they are still empty after the game exits, the
    /// Ludusavi/detected guess was wrong. Not watched in a sandbox without a readable prefix,
    /// where the game writes somewhere this process cannot see.
    async fn detect_plan(
        &self,
        rec: &InstallRecord,
        meta: &GameMeta,
        ctx: &GameCtx,
    ) -> Option<DetectPlan> {
        if meta.saves.disabled || (self.sandboxed() && self.readable_prefix(ctx.platform).is_none())
        {
            return None;
        }
        let known_empty = !ctx.templates.is_empty()
            && ctx.source != SavePathSource::Manifest
            && roots_empty(&ctx.roots).await;
        if !ctx.templates.is_empty() && !known_empty {
            return None;
        }
        let id = rec.game_id.as_str();
        Some(DetectPlan {
            roots: detect::candidate_roots(&ctx.pctx, &rec.install_dir),
            skip: detect::skip_paths(&self.cfg(), &ctx.pctx),
            manifest: self
                .read_state(|s| s.files.get(id).map(|f| f.keys().cloned().collect()))
                .unwrap_or_default(),
            names: detect::GameNames::new(&rec.title, id, &rec.install_dir),
        })
    }

    /// After the session watched by `plan`: when `ctx` still has no saves, diff against
    /// `before`, cache and report what was found, and switch `ctx` to the detected locations
    /// (plus the known ones) so the post-exit upload uses them. `on_detect` runs when the diff
    /// starts. Returns the templates detected (empty when none).
    async fn detect_finish(
        &self,
        ctx: &mut GameCtx,
        plan: &DetectPlan,
        before: detect::Snapshot,
        on_detect: impl FnOnce(),
    ) -> Vec<String> {
        if !ctx.templates.is_empty() && !roots_empty(&ctx.roots).await {
            return Vec::new(); // the known locations filled up: they were right
        }
        on_detect();
        let known = std::mem::take(&mut ctx.templates);
        let detected = self.detect_after(ctx, plan, before).await;
        if ctx.templates.is_empty() {
            ctx.templates = known; // nothing detected: keep what we had
        } else {
            // Keep the known paths too (the server merges them the same way).
            for t in known.into_iter().rev() {
                if !ctx.templates.contains(&t) {
                    ctx.templates.insert(0, t);
                }
            }
            ctx.roots = resolve_roots(&ctx.pctx, &ctx.templates);
        }
        detected
    }

    /// Snapshot-diff after a play session: derive templates, cache and report them, and
    /// switch `ctx` to the detected roots. Returns the templates.
    async fn detect_after(
        &self,
        ctx: &mut GameCtx,
        plan: &DetectPlan,
        before: detect::Snapshot,
    ) -> Vec<String> {
        let after = match plan.snapshot().await {
            Ok(a) => a,
            Err(e) => {
                tracing::warn!("save detection for {} failed: {e}", ctx.id);
                return Vec::new();
            }
        };
        let pctx = ctx.pctx.clone();
        let roots = plan.roots.clone();
        let manifest = plan.manifest.clone();
        let names = plan.names.clone();
        let templates = tokio::task::spawn_blocking(move || {
            detect::derive_templates(&pctx, &roots, &manifest, &names, &before, &after)
        })
        .await
        .unwrap_or_default();
        if templates.is_empty() {
            tracing::debug!("save detection for {}: nothing plausible changed", ctx.id);
            return templates;
        }
        tracing::info!("detected save locations for {}: {templates:?}", ctx.id);
        let report = DetectedSavePaths {
            platform: ctx.platform,
            templates: templates.clone(),
        };
        let stored = report.clone();
        let _ = self.with_state(|s| {
            let list = s.detected.entry(ctx.id.clone()).or_default();
            list.retain(|d| d.platform != stored.platform);
            list.push(stored);
        });
        match self.api().post_detected(&ctx.id, &report).await {
            Ok(true) => {}
            Ok(false) => tracing::debug!("server does not support detected save paths"),
            Err(e) => tracing::warn!("reporting detected save paths of {}: {e}", ctx.id),
        }
        ctx.roots = resolve_roots(&ctx.pctx, &templates);
        ctx.templates = templates.clone();
        ctx.source = SavePathSource::Detected;
        templates
    }

    fn sandboxed(&self) -> bool {
        self.sandboxed_saves.load(Ordering::Relaxed)
    }

    /// In a sandbox, the Wine prefix Windows saves of `platform` resolve in, when readable.
    fn readable_prefix(&self, platform: Platform) -> Option<(PathBuf, String)> {
        if !self.sandboxed() || platform != Platform::Windows {
            return None;
        }
        self.windows_prefix
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn mode_for(&self, meta: &plume_core::meta::GameMeta) -> launch::RunMode {
        // Android runs Windows builds in another app's Wine, so Windows save paths apply.
        if self.sandboxed() {
            return launch::RunMode::Proton;
        }
        let platform = plume_core::meta::Platform::current();
        launch::select_target(meta, platform)
            .map(|(m, _)| m)
            .unwrap_or(launch::RunMode::Native(platform))
    }
}

/// What to watch while a game without known save locations runs.
struct DetectPlan {
    roots: Vec<detect::Root>,
    skip: Vec<PathBuf>,
    /// Install-relative paths of the game's own files.
    manifest: HashSet<String>,
    /// What a folder in a shared user folder must be called to count as this game's.
    names: detect::GameNames,
}

impl DetectPlan {
    async fn snapshot(&self) -> Result<detect::Snapshot> {
        detect::snapshot_async(self.roots.clone(), self.skip.clone()).await
    }
}

/// Save detection around a session run outside [`Plume::play`]; see
/// [`Plume::begin_save_detection`].
pub struct SaveDetection {
    inner: Arc<Inner>,
    ctx: GameCtx,
    plan: DetectPlan,
    before: detect::Snapshot,
}

impl SaveDetection {
    /// The game has gone: find where it saved, remember and report those locations, so the
    /// next save sync (for example [`Plume::sync_saves`] right after this) uploads them.
    /// Returns the detected templates, empty when nothing plausible changed or the known save
    /// locations turned out to be right. Call it after [`ExternalSession::finish`]: the game
    /// must not be busy.
    pub async fn finish(self) -> Result<Vec<String>> {
        let Self {
            inner,
            mut ctx,
            plan,
            before,
        } = self;
        let _guard = BusyGuard::acquire(&inner, &ctx.id)?;
        Ok(inner.detect_finish(&mut ctx, &plan, before, || {}).await)
    }
}

/// Marks a game as busy until dropped, in this process and (through a file lock) in every
/// other Plume process that shares the data directory.
struct BusyGuard {
    inner: Arc<Inner>,
    id: String,
    lock: Option<std::fs::File>,
}

/// A game session counted by Plume but run elsewhere; see [`Plume::start_external_session`].
pub struct ExternalSession {
    inner: Arc<Inner>,
    tracker: playtime::Tracker,
    started: std::time::Instant,
    game_id: String,
    _guard: BusyGuard,
}

impl ExternalSession {
    /// The game has gone: record the session (and upload it when possible). Returns the
    /// seconds played.
    pub async fn finish(self) -> Result<u64> {
        let secs = self.started.elapsed().as_secs();
        self.tracker.finish(secs).await;
        let finished = now_secs();
        self.inner.with_state(|s| {
            if let Some(r) = s.games.get_mut(&self.game_id) {
                r.last_played_at = Some(finished);
                r.playtime_secs += secs;
            }
        })?;
        Ok(secs)
    }
}

impl BusyGuard {
    fn acquire(inner: &Arc<Inner>, id: &str) -> Result<Self> {
        let mut set = inner.busy.lock().unwrap_or_else(|e| e.into_inner());
        if !set.insert(id.to_string()) {
            return Err(Error::Busy(id.to_string()));
        }
        match lock_game(&inner.cfg().data_dir, id) {
            Ok(lock) => Ok(BusyGuard {
                inner: inner.clone(),
                id: id.to_string(),
                lock,
            }),
            Err(GameLocked) => {
                set.remove(id);
                Err(Error::Busy(id.to_string()))
            }
        }
    }
}

struct GameLocked;

/// Take the OS lock of a game. It is released when the file is closed, also when the process
/// dies. `Ok(None)` where the filesystem cannot lock: only the in-process guard applies.
fn lock_game(data_dir: &Path, id: &str) -> Result<Option<std::fs::File>, GameLocked> {
    let dir = data_dir.join("locks");
    let name = format!("{}.lock", hex::encode(Sha256::digest(id.as_bytes())));
    let file = std::fs::create_dir_all(&dir).and_then(|()| {
        std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(name))
    });
    let Ok(file) = file else {
        return Ok(None);
    };
    match fs4::fs_std::FileExt::try_lock_exclusive(&file) {
        Ok(true) => Ok(Some(file)),
        Ok(false) => Err(GameLocked),
        Err(_) => Ok(None),
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        // Unlock explicitly: closing is not enough while a child process being spawned on
        // another thread still holds a duplicate of the descriptor.
        if let Some(file) = &self.lock {
            let _ = fs4::fs_std::FileExt::unlock(file);
        }
        self.inner
            .busy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

/// The Plume client facade. Cheap to clone (shared inner state); safe to use from many tasks.
#[derive(Clone)]
pub struct Plume {
    inner: Arc<Inner>,
}

impl Plume {
    /// Create a client from an in-memory configuration (not persisted by
    /// [`Plume::set_config`]). State lives in `<config.data_dir>/state.json`.
    pub fn new(config: Config) -> Result<Plume> {
        Self::build(config, None)
    }

    /// Load the config from [`Config::default_path`] (creating defaults) and keep it in
    /// sync: [`Plume::set_config`] writes back to that file.
    pub fn load() -> Result<Plume> {
        Self::open(Config::default_path())
    }

    /// Like [`Plume::open`], creating the config file from `default()` when it is absent.
    pub fn open_or_create(
        path: impl Into<PathBuf>,
        default: impl FnOnce() -> Config,
    ) -> Result<Plume> {
        let path = path.into();
        let config = Config::load_or_create(&path, default)?;
        Self::build(config, Some(path))
    }

    /// Like [`Plume::load`] with an explicit config file.
    pub fn open(path: impl Into<PathBuf>) -> Result<Plume> {
        let path = path.into();
        let config = Config::load_from(&path)?;
        Self::build(config, Some(path))
    }

    fn build(config: Config, config_path: Option<PathBuf>) -> Result<Plume> {
        let api = ApiClient::new(&config)?;
        let state = StateStore::open(&config.data_dir)?;
        let active = playtime::ActiveFile::new(&config.data_dir);
        let ach = achievements::Store::new(&config.data_dir);
        Ok(Plume {
            inner: Arc::new(Inner {
                config: RwLock::new(config),
                config_path,
                api: RwLock::new(Arc::new(api)),
                state: Mutex::new(state),
                busy: Mutex::new(HashSet::new()),
                device_sync: tokio::sync::Mutex::new(()),
                not_games: Mutex::new(HashSet::new()),
                ludusavi: Mutex::new(None),
                active,
                live_sessions: Mutex::new(HashSet::new()),
                ach,
                sandboxed_saves: AtomicBool::new(cfg!(target_os = "android")),
                upload_retries: Mutex::new(HashMap::new()),
                auto: Mutex::new(autosync::AutoSyncMemo::default()),
                windows_prefix: RwLock::new(None),
            }),
        })
    }

    /// Treat games as running inside other apps, where only saves in the game folder can be
    /// read; games that save elsewhere are not synced at all. Always on for Android builds.
    pub fn set_sandboxed_saves(&self, on: bool) {
        self.inner.sandboxed_saves.store(on, Ordering::Relaxed);
    }

    /// The Wine prefix (the folder holding `drive_c`) and Windows user that Windows games run
    /// with when this app runs them itself (Android's built-in runtime). Their saves then sync
    /// wherever they are, not only inside the game folder. `None` when another app runs them.
    pub fn set_windows_prefix(&self, prefix: Option<(PathBuf, String)>) {
        *self
            .inner
            .windows_prefix
            .write()
            .unwrap_or_else(|e| e.into_inner()) = prefix;
    }

    /// Install record and launch metadata of an installed game (cached when offline).
    pub async fn local_game(&self, id: &str) -> Result<LocalGame> {
        let record = self.inner.record(id)?;
        let (meta, _) = self.inner.game_data(id).await?;
        Ok(LocalGame { record, meta })
    }

    /// Whether this device can read a game's saves.
    pub async fn save_reach(&self, id: &str) -> Result<SaveReach> {
        let (meta, set) = self.inner.game_data(id).await?;
        let platform = saves::mode_platform(self.inner.mode_for(&meta));
        let known = effective_templates(&meta, Some(&set), platform, None);
        Ok(if known.is_empty() {
            SaveReach::None
        } else if self.inner.sandboxed()
            && self.inner.readable_prefix(platform).is_none()
            && android::templates_in_install_dir(known).is_empty()
        {
            SaveReach::Sandboxed
        } else {
            SaveReach::Reachable
        })
    }

    /// Are there local saves that differ from what this device last synced?
    pub async fn has_unsynced_saves(&self, id: &str) -> Result<bool> {
        let rec = self.inner.record(id)?;
        let (meta, set) = self.inner.game_data(id).await?;
        let mode = self.inner.mode_for(&meta);
        let ctx = self
            .inner
            .game_ctx(id, &rec.title, &rec.install_dir, &meta, &set, mode)
            .await;
        if ctx.roots.is_empty() {
            return Ok(false);
        }
        let local = self.inner.local_saves(&ctx).await?.revision;
        Ok(local != plume_core::bundle::EMPTY_REV && rec.last_synced_rev != Some(local))
    }

    /// Note that a game was started by something other than [`Plume::play`].
    pub fn mark_played(&self, id: &str) -> Result<()> {
        self.inner.with_state(|s| {
            if let Some(r) = s.games.get_mut(id) {
                r.last_played_at = Some(now_secs());
            }
        })
    }

    /// Send a diagnostic log of this device to the server (kept there for whoever runs it), for
    /// example the record of a game that would not run. Returns the name it was stored as.
    pub async fn upload_log(&self, name: &str, text: String) -> Result<String> {
        let device_id = self.inner.cfg().device_id;
        self.inner
            .api()
            .upload_device_log(&device_id, name, text)
            .await
    }

    /// Start counting play time for a game that runs outside Plume's own launcher (Android's
    /// built-in runtime runs it in another process): call this once the game has started and
    /// [`ExternalSession::finish`] once it has gone. The game counts as busy meanwhile. If
    /// Plume is killed first, the session is recovered from its checkpoint like a desktop one.
    pub fn start_external_session(&self, id: &str) -> Result<ExternalSession> {
        let guard = BusyGuard::acquire(&self.inner, id)?;
        // Windows games under Wine: the closest platform the server knows.
        let mut tracker = playtime::Tracker::new(self.inner.clone(), id, launch::RunMode::Proton);
        tracker.started();
        Ok(ExternalSession {
            inner: self.inner.clone(),
            tracker,
            started: std::time::Instant::now(),
            game_id: id.to_string(),
            _guard: guard,
        })
    }

    /// Watch for save locations around a session that this client does not start itself
    /// (Android's built-in runtime), as [`Plume::play`] does around its own: call this right
    /// before the game starts and [`SaveDetection::finish`] once it has gone, before the
    /// upload. `None` when the session need not be watched: the save locations are known and
    /// hold files, saves are disabled, or (in a sandbox) the Wine prefix the game runs in is
    /// not readable (see [`Plume::set_windows_prefix`]).
    pub async fn begin_save_detection(&self, id: &str) -> Result<Option<SaveDetection>> {
        let _guard = BusyGuard::acquire(&self.inner, id)?;
        let rec = self.inner.record(id)?;
        let (meta, set) = self.inner.game_data(id).await?;
        let mode = self.inner.mode_for(&meta);
        let ctx = self
            .inner
            .game_ctx(id, &rec.title, &rec.install_dir, &meta, &set, mode)
            .await;
        let Some(plan) = self.inner.detect_plan(&rec, &meta, &ctx).await else {
            return Ok(None);
        };
        let before = plan.snapshot().await?;
        Ok(Some(SaveDetection {
            inner: self.inner.clone(),
            ctx,
            plan,
            before,
        }))
    }

    /// Current configuration.
    pub fn config(&self) -> Config {
        self.inner.cfg()
    }

    /// Replace the configuration (server URL/token take effect immediately; `data_dir`
    /// changes need a restart). Persisted when this client was created with
    /// [`Plume::load`] / [`Plume::open`].
    pub fn set_config(&self, config: Config) -> Result<()> {
        let api = ApiClient::new(&config)?;
        if let Some(path) = &self.inner.config_path {
            config.save_to(path)?;
        }
        *self.inner.api.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(api);
        *self.inner.config.write().unwrap_or_else(|e| e.into_inner()) = config;
        Ok(())
    }

    /// `GET /api/v1/info` (works without a token).
    pub async fn server_info(&self) -> Result<ServerInfo> {
        self.inner.api().info().await
    }

    /// Something (a launch, install, uninstall or sync) is using a game in this process right
    /// now: not the moment to restart the app.
    pub fn busy(&self) -> bool {
        !self
            .inner
            .busy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }

    /// All library games, merged with local install state. Games installed here that the
    /// server no longer has come last, marked [`GameView::removed_from_server`].
    pub async fn list_games(&self) -> Result<Vec<GameView>> {
        self.flush_pending().await;
        let infos = self.inner.api().games().await?;
        self.inner.follow_adopted(&infos)?;
        let on_server: HashSet<String> = infos.iter().map(|i| i.id.clone()).collect();
        let mut views: Vec<GameView> = infos.into_iter().map(|i| self.view(i)).collect();
        let mut gone: Vec<InstallRecord> = self.inner.read_state(|s| {
            s.games
                .values()
                .filter(|r| !on_server.contains(&r.game_id))
                .cloned()
                .collect()
        });
        gone.sort_by(|a, b| a.title.cmp(&b.title));
        views.extend(gone.into_iter().map(|r| self.removed_view(r)));
        Ok(views)
    }

    /// One library game, or one installed here that the server no longer has.
    pub async fn game(&self, id: &str) -> Result<GameView> {
        match self.inner.api().game(id).await {
            Ok(info) => Ok(self.view(info)),
            Err(Error::NotFound(msg)) => {
                match self.inner.read_state(|s| s.games.get(id).cloned()) {
                    Some(rec) => Ok(self.removed_view(rec)),
                    None => Err(Error::NotFound(msg)),
                }
            }
            Err(e) => Err(e),
        }
    }

    /// Recover play sessions interrupted by a crash and upload queued ones, and retry save
    /// uploads that failed after a play session. Never fails: whatever cannot be uploaded stays
    /// queued.
    pub async fn flush_pending(&self) {
        self.inner.recover_stale_sessions();
        self.inner.flush_sessions(None).await;
        self.inner.flush_achievements(None).await;
        self.retry_pending_uploads().await;
    }

    /// Retry the post-exit save upload of every game marked "pending upload", at most once per
    /// [`UPLOAD_RETRY_EVERY`] per game. Games that are running or syncing are skipped. A
    /// conflict is never resolved here: it stays pending for the pre-launch dialog. Returns the
    /// ids that are no longer pending.
    pub async fn retry_pending_uploads(&self) -> Vec<String> {
        let pending: Vec<String> = self.inner.read_state(|s| {
            s.games
                .values()
                .filter(|r| r.pending_upload)
                .map(|r| r.game_id.clone())
                .collect()
        });
        let mut cleared = Vec::new();
        for id in pending {
            {
                let mut last = self
                    .inner
                    .upload_retries
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let now = std::time::Instant::now();
                if last
                    .get(&id)
                    .is_some_and(|t| now.duration_since(*t) < UPLOAD_RETRY_EVERY)
                {
                    continue;
                }
                last.insert(id.clone(), now);
            }
            // Busy: the game is running or another sync holds it; try again later.
            let Ok(_guard) = BusyGuard::acquire(&self.inner, &id) else {
                continue;
            };
            let outcome = async {
                let rec = self.inner.record(&id)?;
                let (meta, set) = self.inner.game_data(&id).await?;
                let mode = self.inner.mode_for(&meta);
                let ctx = self
                    .inner
                    .game_ctx(&id, &rec.title, &rec.install_dir, &meta, &set, mode)
                    .await;
                self.inner.post_sync(&ctx).await
            }
            .await;
            match outcome {
                Ok(SyncOutcome::PendingUpload) => {
                    tracing::debug!("save upload of {id} still pending");
                }
                Ok(o) => {
                    tracing::info!("pending save upload of {id} resolved: {o:?}");
                    cleared.push(id);
                }
                Err(e) => tracing::warn!("retrying the save upload of {id} failed: {e}"),
            }
        }
        cleared
    }

    /// Play time across all devices with per-device and per-platform totals.
    pub async fn playtime(&self, id: &str) -> Result<plume_core::playtime::Playtime> {
        self.inner.flush_sessions(Some(id)).await;
        self.inner.api().playtime(id).await
    }

    /// Achievement definitions and progress (the server's, with anything not uploaded yet).
    /// Works offline from the last server answer.
    pub async fn achievements(
        &self,
        id: &str,
    ) -> Result<plume_core::achievements::GameAchievements> {
        self.inner.flush_achievements(Some(id)).await;
        let g = self.inner.achievements_known(id).await;
        if g.schema.is_none() && g.state.is_empty() && self.inner.ach.cached(id).is_none() {
            // Nothing known at all: surface the server error instead of an empty answer.
            self.inner.api().achievements(id).await?;
        }
        Ok(g)
    }

    /// Icon of an achievement as `(content-type, bytes)`: from the server (or the CDN it
    /// redirects to), else from this device's install when the definitions were found here.
    pub async fn achievement_icon(
        &self,
        id: &str,
        key: &str,
        locked: bool,
    ) -> Result<Option<(String, Vec<u8>)>> {
        match self.inner.api().achievement_icon(id, key, locked).await {
            Ok(Some(icon)) => return Ok(Some(icon)),
            Ok(None) => {}
            Err(e) if !e.is_unreachable() => return Err(e),
            Err(_) => {}
        }
        let schema = self
            .inner
            .ach
            .pending(id)
            .and_then(|p| p.schema)
            .or_else(|| self.inner.ach.cached(id).and_then(|c| c.schema));
        let Some(def) = schema.as_ref().and_then(|s| s.achievement(key)) else {
            return Ok(None);
        };
        let rel = if locked {
            def.icon_locked.as_ref().or(def.icon.as_ref())
        } else {
            def.icon.as_ref()
        };
        let Some(rel) = rel.filter(|r| !r.contains("://") && !r.split('/').any(|s| s == ".."))
        else {
            return Ok(None);
        };
        let Some(rec) = self.inner.read_state(|s| s.games.get(id).cloned()) else {
            return Ok(None);
        };
        let path = rec.install_dir.join(rel);
        match tokio::fs::read(&path).await {
            Ok(bytes) => Ok(Some((icon_type(rel).to_string(), bytes))),
            Err(_) => Ok(None),
        }
    }

    fn view(&self, mut info: GameInfo) -> GameView {
        // Sessions still waiting for upload count already (Steam shows offline play too).
        self.inner.read_state(|s| {
            for p in s.pending_sessions.get(&info.id).into_iter().flatten() {
                let pt = &mut info.playtime;
                pt.total_secs += p.secs;
                pt.sessions += 1;
                pt.last_two_weeks_secs +=
                    p.secs_since(now_secs() - plume_core::playtime::TWO_WEEKS_SECS);
                pt.last_played_at = pt.last_played_at.max(Some(p.ended_at));
            }
        });
        let (install, save_sync) = self.inner.read_state(|s| {
            let install = s.games.get(&info.id).cloned();
            let save_sync = match install {
                Some(_) => None,
                None => s.save_only.get(&info.id).cloned(),
            };
            (install, save_sync)
        });
        let update_available = install
            .as_ref()
            .is_some_and(|r| r.manifest_hash != info.manifest_hash);
        let pending_upload = install.as_ref().is_some_and(|r| r.pending_upload)
            || save_sync.as_ref().is_some_and(|r| r.pending_upload);
        GameView {
            info,
            install,
            update_available,
            pending_upload,
            removed_from_server: false,
            save_sync,
        }
    }

    /// A game installed here that the server deleted: what this device still knows of it.
    fn removed_view(&self, rec: InstallRecord) -> GameView {
        let (meta, save_paths) = self.inner.read_state(|s| {
            (
                s.meta.get(&rec.game_id).cloned().unwrap_or_default(),
                s.save_paths.get(&rec.game_id).cloned().unwrap_or_default(),
            )
        });
        let info = GameInfo {
            id: rec.game_id.clone(),
            title: rec.title.clone(),
            version: rec.version.clone(),
            total_size: rec.size_bytes,
            file_count: 0,
            manifest_hash: rec.manifest_hash.clone(),
            has_cover: false,
            platforms: Vec::new(),
            meta,
            latest_save: None,
            art: Default::default(),
            metadata: None,
            save_paths,
            launch_sources: Default::default(),
            source: Default::default(),
            playtime: plume_core::playtime::PlaytimeSummary {
                total_secs: rec.playtime_secs,
                last_played_at: rec.last_played_at,
                ..Default::default()
            },
            achievements: Default::default(),
            acquisition: None,
            linux_compat: None,
            save_only: false,
            adopted_from: Vec::new(),
            expected_size: None,
            file_update: None,
            updated_at: rec.installed_at,
        };
        GameView {
            info,
            pending_upload: rec.pending_upload,
            install: Some(rec),
            update_available: false,
            removed_from_server: true,
            save_sync: None,
        }
    }

    /// Install (or update to the server's current build). Resumes interrupted downloads.
    pub async fn install(
        &self,
        id: &str,
        progress: Arc<dyn ProgressSink>,
    ) -> Result<InstallReport> {
        self.install_impl(id, progress, false).await
    }

    /// Re-hash every installed file and re-download anything missing or corrupt.
    pub async fn verify(&self, id: &str, progress: Arc<dyn ProgressSink>) -> Result<InstallReport> {
        self.inner.installed(id).await?;
        self.install_impl(id, progress, true).await
    }

    async fn install_impl(
        &self,
        id: &str,
        progress: Arc<dyn ProgressSink>,
        force_rehash: bool,
    ) -> Result<InstallReport> {
        let _guard = BusyGuard::acquire(&self.inner, id)?;
        // Remembered until it ends, so an install cut short by closing the app (or the phone
        // stopping it) is picked up again next time, with the files already downloaded.
        self.inner.with_state(|s| {
            s.installing.insert(
                id.to_string(),
                state::PendingInstall {
                    verify: force_rehash,
                    started_at: now_secs(),
                },
            );
        })?;
        let result = self.install_locked(id, progress, force_rehash).await;
        // A lost connection is an interruption like any other; anything else (the game is
        // gone, the disk is full) would only fail again.
        let interrupted = matches!(&result, Err(Error::Unreachable(_) | Error::Http(_)));
        if !interrupted {
            self.inner.with_state(|s| {
                s.installing.remove(id);
            })?;
        }
        result
    }

    /// Installs that were started and did not finish, with whether each was a verify, oldest
    /// first. Ones running now are left out.
    pub fn interrupted_installs(&self) -> Vec<(String, bool)> {
        let busy = self
            .inner
            .busy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut v: Vec<(String, bool, i64)> = self.inner.read_state(|s| {
            s.installing
                .iter()
                .filter(|(id, _)| !busy.contains(*id))
                .map(|(id, p)| (id.clone(), p.verify, p.started_at))
                .collect()
        });
        v.sort_by_key(|(_, _, t)| *t);
        v.into_iter().map(|(id, verify, _)| (id, verify)).collect()
    }

    /// Stop resuming an interrupted install (the user gave up on it).
    pub fn forget_interrupted_install(&self, id: &str) -> Result<()> {
        self.inner.with_state(|s| {
            s.installing.remove(id);
        })
    }

    /// [`Plume::install_impl`] for a caller that already holds the game's [`BusyGuard`].
    async fn install_locked(
        &self,
        id: &str,
        progress: Arc<dyn ProgressSink>,
        force_rehash: bool,
    ) -> Result<InstallReport> {
        let cfg = self.inner.cfg();
        let api = self.inner.api();
        let info = api.game(id).await?;
        if info.save_only {
            return Err(Error::SaveOnly(id.to_string()));
        }
        if info.source.status != UnpackStatus::Ready {
            let status = serde_json::to_value(info.source.status)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_else(|| "not_ready".into());
            return Err(Error::NotReady(
                status,
                info.source.message.clone().unwrap_or_default(),
            ));
        }
        let manifest = api.manifest(id).await?;
        let install_dir = self
            .inner
            .read_state(|s| s.games.get(id).map(|r| r.install_dir.clone()))
            .unwrap_or_else(|| cfg.library_dir.join(id));
        let previous = self
            .inner
            .read_state(|s| s.files.get(id).cloned().unwrap_or_default());
        let outcome = install::run(install::InstallJob {
            api,
            concurrency: cfg.download_concurrency,
            install_dir: install_dir.clone(),
            manifest: manifest.clone(),
            previous,
            force_rehash,
            progress,
        })
        .await;
        let outcome = match outcome {
            Ok(o) => o,
            Err(e) => return Err(e),
        };
        let now = now_secs();
        self.inner.with_state(|s| {
            let old = s.games.get(id).cloned();
            // Synced as a save-only game before: the same saves, now in an install.
            let synced = s.save_only.remove(id);
            let synced = synced.as_ref();
            s.games.insert(
                id.to_string(),
                InstallRecord {
                    game_id: id.to_string(),
                    title: info.title.clone(),
                    install_dir,
                    version: manifest.version.clone(),
                    manifest_hash: manifest.manifest_hash.clone(),
                    installed_at: old.as_ref().map_or(now, |o| o.installed_at),
                    size_bytes: manifest.total_size,
                    last_synced_rev: match &old {
                        Some(o) => o.last_synced_rev.clone(),
                        None => synced.and_then(|r| r.last_synced_rev.clone()),
                    },
                    last_synced_at: match &old {
                        Some(o) => o.last_synced_at,
                        None => synced.and_then(|r| r.last_synced_at),
                    },
                    pending_upload: old.as_ref().is_some_and(|o| o.pending_upload)
                        || synced.is_some_and(|r| r.pending_upload),
                    last_played_at: old.as_ref().and_then(|o| o.last_played_at),
                    playtime_secs: old.as_ref().map_or(0, |o| o.playtime_secs),
                },
            );
            s.files.insert(id.to_string(), outcome.files);
            s.meta.insert(id.to_string(), info.meta);
        })?;
        Ok(outcome.report)
    }

    /// Remove the game files (and optionally its Wine prefix). Save backups are kept.
    ///
    /// Saves changed since the last sync are uploaded first; if that fails (offline,
    /// conflict, server error) nothing is removed. A game the server no longer has cannot
    /// take uploads, so it is removed as it is.
    pub async fn uninstall(&self, id: &str, remove_prefix: bool) -> Result<()> {
        let _guard = BusyGuard::acquire(&self.inner, id)?;
        let rec = self.inner.record(id)?;
        match self.has_unsynced_saves(id).await {
            Ok(false) | Err(Error::NotFound(_)) => {}
            Ok(true) => {
                let outcome = self.upload_saves(id, &rec.title, &rec.install_dir).await;
                let failed = match outcome {
                    Err(e) => Some(e.to_string()),
                    Ok(Some(SyncOutcome::PendingUpload | SyncOutcome::Offline)) => {
                        Some("conflict, or the server could not be reached".into())
                    }
                    Ok(_) => None,
                };
                if let Some(why) = failed {
                    return Err(Error::Other(format!(
                        "not uninstalled: {} has saves that are not in the cloud yet ({why}); \
                         use Sync saves (or `plume sync {id}`) and try again",
                        rec.title
                    )));
                }
            }
            Err(e) => return Err(e),
        }
        let cfg = self.inner.cfg();
        let dir = rec.install_dir.clone();
        let prefix = cfg.prefixes_dir.join(id);
        tokio::task::spawn_blocking(move || -> Result<()> {
            if dir.exists() {
                std::fs::remove_dir_all(&dir).map_err(|e| Error::io(&dir, e))?;
            }
            if remove_prefix && prefix.exists() {
                std::fs::remove_dir_all(&prefix).map_err(|e| Error::io(&prefix, e))?;
            }
            Ok(())
        })
        .await
        .map_err(|e| Error::Other(format!("uninstall task failed: {e}")))??;
        self.inner.with_state(|s| {
            s.games.remove(id);
            s.files.remove(id);
            s.installing.remove(id);
        })
    }

    /// Run the save sync state machine on demand (the same one `play` runs before launch).
    /// Works for an installed game and for a save-only game (installed some other way).
    pub async fn sync_saves(&self, id: &str, ui: Arc<dyn SyncUi>) -> Result<SyncOutcome> {
        let id = &self.current_id(id).await?;
        let _guard = BusyGuard::acquire(&self.inner, id)?;
        let (meta, set) = self.inner.game_data(id).await?;
        let ctx = self.inner.sync_ctx(id, &meta, &set).await?;
        self.inner.pre_sync(&ctx, ui.as_ref()).await
    }

    /// The id a save-only game this device synced has now: a library game may have taken it
    /// over under another id (see `follow_adopted`).
    async fn current_id(&self, id: &str) -> Result<String> {
        if !self.inner.read_state(|s| s.save_only.contains_key(id)) {
            return Ok(id.to_string());
        }
        match self.inner.api().game(id).await {
            Err(Error::NotFound(msg)) => {
                let infos = self.inner.api().games().await?;
                self.inner.follow_adopted(&infos)?;
                infos
                    .iter()
                    .find(|i| i.adopted_from.iter().any(|o| o == id))
                    .map(|i| i.id.clone())
                    .ok_or(Error::NotFound(msg))
            }
            _ => Ok(id.to_string()),
        }
    }

    /// Ensure `umu-run` is available on Linux (downloads the official zipapp into
    /// `<data_dir>/bin/umu-run` when absent and not overridden in config).
    #[cfg(target_os = "linux")]
    pub async fn ensure_umu(&self) -> Result<String> {
        let cfg = self.inner.cfg();
        umu::ensure(self.inner.api().http(), &cfg, |_| {}).await
    }

    /// Sync saves, launch the game, wait for it to exit, sync again.
    ///
    /// Returns with `pre_sync == Cancelled` (and does not launch) if the user cancels the
    /// offline or conflict dialog. With `dry_run` the saves are still synced but the game
    /// is not started.
    pub async fn play(
        &self,
        id: &str,
        ui: Arc<dyn SyncUi>,
        opts: PlayOptions,
    ) -> Result<PlayReport> {
        let _guard = BusyGuard::acquire(&self.inner, id)?;
        let rec = self.inner.installed(id).await?;
        let cfg = self.inner.cfg();
        let (meta, set) = self.inner.game_data(id).await?;
        let platform = Platform::current();
        let mut cmd = launch::build_launch_command(&cfg, id, &meta, &rec.install_dir, platform)?;
        let mut ctx = self
            .inner
            .game_ctx(id, &rec.title, &rec.install_dir, &meta, &set, cmd.mode)
            .await;

        let pre_sync = if opts.skip_sync {
            SyncOutcome::NoSavePaths
        } else {
            self.inner.pre_sync(&ctx, ui.as_ref()).await?
        };
        let mut report = PlayReport {
            game_id: id.to_string(),
            pre_sync,
            command: Vec::new(),
            exit_code: None,
            played_secs: 0,
            post_sync: None,
            achievements_unlocked: Vec::new(),
        };
        if report.pre_sync == SyncOutcome::Cancelled {
            return Ok(report);
        }
        if opts.dry_run {
            report.command = cmd.argv();
            return Ok(report);
        }
        let mut first_run_msg = None;
        if cmd.mode == launch::RunMode::Proton {
            cmd.program = umu::ensure(self.inner.api().http(), &cfg, |msg| {
                ui.on_status(id, msg);
            })
            .await?;
            let prefix = cfg.prefixes_dir.join(id);
            first_run_msg = umu::first_run_message(&prefix);
            std::fs::create_dir_all(&prefix).map_err(|e| Error::io(&prefix, e))?;
        }
        report.command = cmd.argv();
        // Watch the filesystem around this session when save locations are unknown or wrong.
        let plan = self.inner.detect_plan(&rec, &meta, &ctx).await;
        let before = match &plan {
            Some(p) => {
                ui.on_status(id, "Preparing save detection...");
                match p.snapshot().await {
                    Ok(b) => Some(b),
                    Err(e) => {
                        tracing::warn!("save detection snapshot failed: {e}");
                        None
                    }
                }
            }
            None => None,
        };
        let files: Vec<String> = self
            .inner
            .read_state(|s| s.files.get(id).map(|f| f.keys().cloned().collect()))
            .unwrap_or_default();
        let time_played_secs = self.inner.read_state(|s| {
            let pending: u64 = s
                .pending_sessions
                .get(id)
                .map_or(0, |v| v.iter().map(|p| p.secs).sum());
            s.games.get(id).map_or(0, |r| r.playtime_secs).max(pending)
        });
        let capture = self
            .inner
            .achievements_prepare(
                id,
                achievements::LaunchInfo {
                    install_dir: &rec.install_dir,
                    pctx: &ctx.pctx,
                    mode: cmd.mode,
                    files,
                    time_played_secs,
                },
                ui.clone(),
            )
            .await;
        ui.on_status(id, first_run_msg.unwrap_or("Launching game..."));
        let mut tracker = playtime::Tracker::new(self.inner.clone(), id, cmd.mode);
        // First launch: the setup message stays up until the runtime and prefix exist, then
        // "Running" as usual (never after the game exits: the task ends with it).
        let mut setup_watch = None;
        let ran = launch::run(&cmd, || {
            tracker.started();
            if first_run_msg.is_none() {
                ui.on_status(id, "Running");
            } else {
                let (ui, id) = (ui.clone(), id.to_string());
                let prefix = cfg.prefixes_dir.join(&id);
                setup_watch = Some(tokio::spawn(async move {
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(900);
                    while umu::first_run_message(&prefix).is_some()
                        && std::time::Instant::now() < deadline
                    {
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    }
                    ui.on_status(&id, "Running");
                }));
            }
        })
        .await;
        if let Some(t) = setup_watch.take() {
            t.abort();
        }
        let (exit_code, played_secs) = ran?;
        report.exit_code = exit_code;
        report.played_secs = played_secs;
        tracker.finish(played_secs).await;
        if let Some(c) = capture {
            report.achievements_unlocked = self.inner.achievements_finish(c).await;
        }
        if let (Some(plan), Some(before)) = (&plan, before) {
            self.inner
                .detect_finish(&mut ctx, plan, before, || {
                    ui.on_status(id, "Detecting save locations...")
                })
                .await;
        }
        let finished = now_secs();
        self.inner.with_state(|s| {
            if let Some(r) = s.games.get_mut(id) {
                r.last_played_at = Some(finished);
                r.playtime_secs += played_secs;
            }
        })?;
        if !opts.skip_sync {
            ui.on_status(id, "Syncing saves...");
            report.post_sync = Some(match self.inner.post_sync(&ctx).await {
                Ok(o) => o,
                Err(e) => {
                    tracing::warn!("post-exit sync of {id} failed: {e}");
                    self.inner.set_pending_upload(id, true)?;
                    SyncOutcome::PendingUpload
                }
            });
        }
        Ok(report)
    }

    /// Cloud save history of a game, newest first.
    pub async fn save_history(&self, id: &str) -> Result<Vec<SaveRevision>> {
        self.inner.api().saves(id).await
    }

    /// Make an earlier cloud save the current one. The save it replaces stays in the history;
    /// devices get the restored one on their next sync.
    pub async fn restore_save(&self, id: &str, revision: &str) -> Result<SaveRevision> {
        self.inner.api().restore_save(id, revision).await
    }

    /// Cover image as `(content-type, bytes)`, or `None` when the game has none.
    pub async fn cover(&self, id: &str) -> Result<Option<(String, Vec<u8>)>> {
        match self.art(id, "cover").await {
            Ok(Some(c)) => Ok(Some(c)),
            Ok(None) | Err(Error::NotFound(_)) => self.inner.api().cover(id).await,
            Err(e) => Err(e),
        }
    }

    /// Artwork of `kind` (`cover`, `hero`, `logo` or `header`; see [`ART_KINDS`]) as
    /// `(content-type, bytes)`, or `None` when the game has none.
    pub async fn art(&self, id: &str, kind: &str) -> Result<Option<(String, Vec<u8>)>> {
        if !ART_KINDS.contains(&kind) {
            return Err(Error::Other(format!(
                "unknown art kind '{kind}' (valid: {})",
                ART_KINDS.join(", ")
            )));
        }
        self.inner.api().art(id, kind).await
    }

    /// Images offered for a game's art of `kind`.
    pub async fn art_options(&self, id: &str, kind: &str) -> Result<Vec<ArtOption>> {
        self.inner.api().art_options(id, kind).await
    }

    /// Use the image at `url` as the game's art of `kind`, on every device.
    pub async fn art_choose(&self, id: &str, kind: &str, url: &str) -> Result<GameInfo> {
        self.inner.api().art_choose(id, kind, url).await
    }

    /// Use an image file (PNG, JPEG or WebP, up to 25 MiB) as the game's art of `kind`.
    pub async fn art_upload(&self, id: &str, kind: &str, bytes: Vec<u8>) -> Result<GameInfo> {
        self.inner.api().art_upload(id, kind, bytes).await
    }

    /// Back to the art Plume picks itself for `kind`.
    pub async fn art_reset(&self, id: &str, kind: &str) -> Result<GameInfo> {
        self.inner.api().art_reset(id, kind).await
    }

    /// Search IGDB / Steam for metadata candidates (`GET /api/v1/metadata/search`).
    pub async fn metadata_search(&self, q: &str) -> Result<Vec<MetadataCandidate>> {
        self.inner.api().metadata_search(q).await
    }

    /// Pin the metadata match of a game (fixes a wrong guess) and refetch it.
    pub async fn metadata_match(&self, id: &str, req: MetadataMatchRequest) -> Result<GameInfo> {
        self.inner.api().metadata_match(id, &req).await
    }

    /// Refetch a game's metadata and art from the provider it is matched to.
    pub async fn metadata_refresh(&self, id: &str) -> Result<GameInfo> {
        self.inner.api().metadata_refresh(id).await
    }

    /// Effective save templates for this device's run mode, where they came from and what
    /// they resolve to here. Works offline from the cached server answer.
    pub async fn save_paths(&self, id: &str) -> Result<SavePathReport> {
        let (meta, set) = self.inner.game_data(id).await?;
        let ctx = match self.inner.sync_ctx(id, &meta, &set).await {
            Ok(ctx) => ctx,
            // Not installed yet: where its saves would be once it is.
            Err(Error::NotInstalled(_)) => {
                let install_dir = self.inner.cfg().library_dir.join(id);
                let mode = self.inner.mode_for(&meta);
                self.inner
                    .game_ctx(id, id, &install_dir, &meta, &set, mode)
                    .await
            }
            Err(e) => return Err(e),
        };
        let roots = ctx
            .templates
            .iter()
            .filter_map(|t| ctx.pctx.expand(t))
            .map(PathBuf::from)
            .collect();
        Ok(SavePathReport {
            game_id: id.to_string(),
            source: ctx.source,
            platform: ctx.platform,
            templates: ctx.templates,
            roots,
        })
    }

    /// Add a save-only game: one installed some other way (a Steam copy, say) whose saves
    /// Plume keeps. Its saves sync with [`Plume::sync_saves`]; it cannot be installed.
    pub async fn save_only_add(&self, req: NewSaveOnlyGame) -> Result<GameInfo> {
        self.inner.api().save_only_add(&req).await
    }

    /// Forget a save-only game, on the server and here. Its cloud saves stay on the server
    /// (adding the same title again brings them back), and its save files stay on this device.
    pub async fn save_only_remove(&self, id: &str) -> Result<()> {
        self.inner.api().save_only_remove(id).await?;
        self.inner.with_state(|s| {
            s.save_only.remove(id);
        })
    }

    /// Save-only games this device synced, sorted by game id (works offline).
    pub fn save_only_synced(&self) -> Vec<SaveSyncRecord> {
        self.inner
            .read_state(|s| s.save_only.values().cloned().collect())
    }

    pub async fn wishlist(&self) -> Result<Vec<WishlistItem>> {
        self.inner.api().wishlist().await
    }

    pub async fn wishlist_add(&self, item: NewWishlistItem) -> Result<WishlistItem> {
        self.inner.api().wishlist_add(&item).await
    }

    pub async fn wishlist_remove(&self, id: i64) -> Result<()> {
        self.inner.api().wishlist_remove(id).await
    }

    /// The store front page (sections + categories).
    pub async fn discover_home(&self) -> Result<DiscoverHome> {
        self.inner.api().discover_home().await
    }

    pub async fn discover_browse(&self, q: BrowseQuery) -> Result<BrowsePage> {
        self.inner.api().discover_browse(&q).await
    }

    pub async fn discover_categories(&self) -> Result<Vec<DiscoverCategory>> {
        self.inner.api().discover_categories().await
    }

    /// Store page for a Discover key such as `gog:1207658924`.
    pub async fn discover_item(&self, key: &str) -> Result<DiscoverDetail> {
        self.inner.api().discover_item(key).await
    }

    /// Add a Discover item to the wishlist (idempotent).
    pub async fn discover_wishlist(&self, key: &str) -> Result<WishlistItem> {
        self.inner.api().discover_wishlist(key).await
    }

    /// "Not interested" / "More like this" on a Discover item (replaces earlier feedback).
    pub async fn discover_feedback_set(
        &self,
        key: &str,
        req: &DiscoverFeedbackRequest,
    ) -> Result<DiscoverFeedback> {
        self.inner.api().discover_feedback_set(key, req).await
    }

    /// Undo feedback on a Discover item.
    pub async fn discover_feedback_clear(&self, key: &str) -> Result<()> {
        self.inner.api().discover_feedback_clear(key).await
    }

    /// All launch candidates the server found for a game.
    pub async fn launch_candidates(&self, id: &str) -> Result<Vec<LaunchCandidate>> {
        self.inner.api().launch_candidates(id).await
    }

    pub async fn pin_launch(&self, id: &str, pin: LaunchPin) -> Result<GameInfo> {
        self.inner.api().pin_launch(id, &pin).await
    }

    pub async fn unpin_launch(&self, id: &str, platform: Platform) -> Result<GameInfo> {
        self.inner.api().unpin_launch(id, platform).await
    }

    /// Ask the server to rescan its library now.
    pub async fn scan_library(&self) -> Result<ScanReport> {
        self.inner.api().scan().await
    }

    /// Installed games (works offline), sorted by game id.
    pub fn installed(&self) -> Vec<InstallRecord> {
        self.inner
            .read_state(|s| s.games.values().cloned().collect())
    }

    /// Directory with local save backups of `id` (`save-backups/<id>/`).
    pub fn backup_dir(&self, id: &str) -> PathBuf {
        saves::backup_dir(&self.inner.cfg(), id)
    }
}

/// True when the save roots currently contain no files.
async fn roots_empty(roots: &[plume_core::bundle::SaveRoot]) -> bool {
    let roots = roots.to_vec();
    tokio::task::spawn_blocking(move || {
        plume_core::bundle::collect_save_files(&roots)
            .map(|f| f.is_empty())
            .unwrap_or(false)
    })
    .await
    .unwrap_or(false)
}
