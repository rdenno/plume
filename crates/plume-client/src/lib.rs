//! `plume-client` — the Plume launcher core: install games from a Plume server, launch them
//! (natively or through umu-launcher/Proton) and keep their saves in sync.
//!
//! The entry point is the [`Plume`] facade. Interactive decisions (offline launch, save
//! conflicts) go through the [`SyncUi`] trait; install progress through [`ProgressSink`].
//!
//! Modules: [`config`], [`launch`] (command construction), [`saves`] (save roots), [`fmt`];
//! the rest is internal (HTTP client, state file, install engine, sync state machine).

mod api;
pub mod config;
pub mod error;
pub mod fmt;
mod install;
pub mod launch;
pub mod saves;
mod savesync;
mod state;
mod types;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

pub use plume_core;
pub use plume_core::api::{
    GameInfo, NewWishlistItem, SaveRevision, ScanReport, ServerInfo, WishlistItem,
};
pub use plume_core::sync::ConflictChoice;

pub use crate::config::Config;
pub use crate::error::{Error, Result};
pub use crate::types::*;

use crate::api::ApiClient;
use crate::savesync::GameCtx;
use crate::state::{State, StateStore};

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
    ludusavi: Mutex<Option<(PathBuf, Arc<saves::LudusaviIndex>)>>,
}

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

    /// Mutate state and persist it atomically.
    pub(crate) fn with_state<R>(&self, f: impl FnOnce(&mut State) -> R) -> Result<R> {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let r = f(&mut g.state);
        g.save()?;
        Ok(r)
    }

    fn record(&self, id: &str) -> Result<InstallRecord> {
        self.read_state(|s| s.games.get(id).cloned())
            .ok_or_else(|| Error::NotInstalled(id.to_string()))
    }

    /// Latest `plume.toml` from the server (cached), or the cached copy when offline.
    async fn game_meta(&self, id: &str) -> Result<plume_core::meta::GameMeta> {
        match self.api().game(id).await {
            Ok(info) => {
                let meta = info.meta.clone();
                self.with_state(|s| {
                    s.meta.insert(id.to_string(), info.meta);
                })?;
                Ok(meta)
            }
            Err(Error::Unreachable(msg)) => self
                .read_state(|s| s.meta.get(id).cloned())
                .ok_or(Error::Unreachable(msg)),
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

    async fn game_ctx(
        &self,
        rec: &InstallRecord,
        meta: &plume_core::meta::GameMeta,
        mode: launch::RunMode,
    ) -> GameCtx {
        let cfg = self.cfg();
        let index = if saves::needs_ludusavi(meta, mode) {
            self.ludusavi_index().await
        } else {
            None
        };
        let lud = index
            .as_ref()
            .and_then(|i| saves::find_ludusavi(i, meta, &rec.title));
        let roots =
            saves::resolve_save_roots(&cfg, &rec.game_id, meta, &rec.install_dir, mode, lud);
        GameCtx {
            id: rec.game_id.clone(),
            title: rec.title.clone(),
            roots,
        }
    }

    fn mode_for(meta: &plume_core::meta::GameMeta) -> launch::RunMode {
        let platform = plume_core::meta::Platform::current();
        launch::select_target(meta, platform)
            .map(|(m, _)| m)
            .unwrap_or(launch::RunMode::Native(platform))
    }
}

/// Marks a game as busy until dropped.
struct BusyGuard {
    inner: Arc<Inner>,
    id: String,
}

impl BusyGuard {
    fn acquire(inner: &Arc<Inner>, id: &str) -> Result<Self> {
        let mut set = inner.busy.lock().unwrap_or_else(|e| e.into_inner());
        if !set.insert(id.to_string()) {
            return Err(Error::Busy(id.to_string()));
        }
        Ok(BusyGuard {
            inner: inner.clone(),
            id: id.to_string(),
        })
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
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

    /// Like [`Plume::load`] with an explicit config file.
    pub fn open(path: impl Into<PathBuf>) -> Result<Plume> {
        let path = path.into();
        let config = Config::load_from(&path)?;
        Self::build(config, Some(path))
    }

    fn build(config: Config, config_path: Option<PathBuf>) -> Result<Plume> {
        let api = ApiClient::new(&config)?;
        let state = StateStore::open(&config.data_dir)?;
        Ok(Plume {
            inner: Arc::new(Inner {
                config: RwLock::new(config),
                config_path,
                api: RwLock::new(Arc::new(api)),
                state: Mutex::new(state),
                busy: Mutex::new(HashSet::new()),
                ludusavi: Mutex::new(None),
            }),
        })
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

    /// All library games, merged with local install state.
    pub async fn list_games(&self) -> Result<Vec<GameView>> {
        let infos = self.inner.api().games().await?;
        Ok(infos.into_iter().map(|i| self.view(i)).collect())
    }

    /// One library game.
    pub async fn game(&self, id: &str) -> Result<GameView> {
        let info = self.inner.api().game(id).await?;
        Ok(self.view(info))
    }

    fn view(&self, info: GameInfo) -> GameView {
        let install = self.inner.read_state(|s| s.games.get(&info.id).cloned());
        let update_available = install
            .as_ref()
            .is_some_and(|r| r.manifest_hash != info.manifest_hash);
        let pending_upload = install.as_ref().is_some_and(|r| r.pending_upload);
        GameView {
            info,
            install,
            update_available,
            pending_upload,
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
        if self.inner.read_state(|s| !s.games.contains_key(id)) {
            return Err(Error::NotInstalled(id.to_string()));
        }
        self.install_impl(id, progress, true).await
    }

    async fn install_impl(
        &self,
        id: &str,
        progress: Arc<dyn ProgressSink>,
        force_rehash: bool,
    ) -> Result<InstallReport> {
        let _guard = BusyGuard::acquire(&self.inner, id)?;
        let cfg = self.inner.cfg();
        let api = self.inner.api();
        let info = api.game(id).await?;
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
                    last_synced_rev: old.as_ref().and_then(|o| o.last_synced_rev.clone()),
                    last_synced_at: old.as_ref().and_then(|o| o.last_synced_at),
                    pending_upload: old.as_ref().is_some_and(|o| o.pending_upload),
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
    pub async fn uninstall(&self, id: &str, remove_prefix: bool) -> Result<()> {
        let _guard = BusyGuard::acquire(&self.inner, id)?;
        let rec = self.inner.record(id)?;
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
        })
    }

    /// Run the save sync state machine on demand (the same one `play` runs before launch).
    pub async fn sync_saves(&self, id: &str, ui: Arc<dyn SyncUi>) -> Result<SyncOutcome> {
        let _guard = BusyGuard::acquire(&self.inner, id)?;
        let rec = self.inner.record(id)?;
        let meta = self.inner.game_meta(id).await?;
        let mode = Inner::mode_for(&meta);
        let ctx = self.inner.game_ctx(&rec, &meta, mode).await;
        self.inner.pre_sync(&ctx, ui.as_ref()).await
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
        let rec = self.inner.record(id)?;
        let cfg = self.inner.cfg();
        let meta = self.inner.game_meta(id).await?;
        let platform = plume_core::meta::Platform::current();
        let cmd = launch::build_launch_command(&cfg, id, &meta, &rec.install_dir, platform)?;
        let ctx = self.inner.game_ctx(&rec, &meta, cmd.mode).await;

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
        };
        if report.pre_sync == SyncOutcome::Cancelled {
            return Ok(report);
        }
        report.command = cmd.argv();
        if opts.dry_run {
            return Ok(report);
        }
        if cmd.mode == launch::RunMode::Proton {
            if !launch::program_exists(&cmd.program) {
                return Err(Error::UmuMissing(cmd.program.clone()));
            }
            let prefix = cfg.prefixes_dir.join(id);
            std::fs::create_dir_all(&prefix).map_err(|e| Error::io(&prefix, e))?;
        }
        ui.on_status(id, "Launching game...");
        let (exit_code, played_secs) = launch::run(&cmd).await?;
        report.exit_code = exit_code;
        report.played_secs = played_secs;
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

    /// Cover image as `(content-type, bytes)`, or `None` when the game has none.
    pub async fn cover(&self, id: &str) -> Result<Option<(String, Vec<u8>)>> {
        self.inner.api().cover(id).await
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
