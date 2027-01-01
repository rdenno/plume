//! `plume-server` — self-hosted, DRM-free game distribution and save-sync server.
//!
//! Embed it with [`build_app`] (returns an `axum::Router` plus [`AppState`]) or run it with
//! [`serve`].

pub mod achievements;
pub mod art_choice;
pub mod auth;
pub mod compat;
pub mod config;
pub mod db;
pub mod discover;
pub mod enrich;
pub mod error;
pub mod gameinfo;
pub mod launch;
pub mod library_admin;
pub mod library_match;
pub mod ludusavi;
pub mod metadata;
pub mod playtime;
pub mod routes;
pub mod savepaths;
pub mod scan;
pub mod sizes;
pub mod unpack;
pub mod updates;
pub mod webhooks;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use plume_core::api::ScanReport;
use sqlx::SqlitePool;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

pub use config::{Config, WebhookConfig};
pub use error::{AppError, AppResult};

struct Inner {
    config: Config,
    db: SqlitePool,
    scan_lock: Mutex<()>,
    save_lock: Mutex<()>,
    device_lock: Mutex<()>,
    webhooks: webhooks::Webhooks,
    http: reqwest::Client,
    providers: metadata::Providers,
    ludusavi: ludusavi::Shared,
    enrich_queue: enrich::Queue,
    discover: Option<Arc<discover::Discover>>,
    unpack: unpack::Shared,
    sizes: sizes::Shared,
    updates: updates::Shared,
    rarity_wake: tokio::sync::Notify,
    /// Library directory name of each game slug (they differ when a directory name had to be
    /// slugified). Refreshed by every scan.
    game_dirs: std::sync::RwLock<std::collections::BTreeMap<String, String>>,
    /// Scan bookkeeping: when each listed game's folder was first seen missing, games deleted on
    /// purpose (removed at once), and whether a rescan for settling folders is already queued.
    pub(crate) settle: scan::Settle,
}

/// Shared, cheaply clonable server state.
#[derive(Clone)]
pub struct AppState {
    inner: Arc<Inner>,
}

impl AppState {
    pub fn config(&self) -> &Config {
        &self.inner.config
    }
    pub fn db(&self) -> &SqlitePool {
        &self.inner.db
    }
    pub fn webhooks(&self) -> &webhooks::Webhooks {
        &self.inner.webhooks
    }
    /// Shared HTTP client (downloads, providers).
    pub fn http(&self) -> &reqwest::Client {
        &self.inner.http
    }
    pub(crate) fn providers(&self) -> &metadata::Providers {
        &self.inner.providers
    }
    pub(crate) fn ludusavi(&self) -> &ludusavi::Shared {
        &self.inner.ludusavi
    }
    /// Store browsing; `None` when `[discover] enabled = false`.
    pub fn discover(&self) -> Option<&Arc<discover::Discover>> {
        self.inner.discover.as_ref()
    }
    pub(crate) fn enrich_queue(&self) -> &enrich::Queue {
        &self.inner.enrich_queue
    }
    pub(crate) fn unpack(&self) -> &unpack::Shared {
        &self.inner.unpack
    }
    pub(crate) fn sizes(&self) -> &sizes::Shared {
        &self.inner.sizes
    }
    /// Game file updates running (or just finished) from the dashboard.
    pub fn updates(&self) -> &updates::Shared {
        &self.inner.updates
    }
    pub(crate) fn rarity_wake(&self) -> &tokio::sync::Notify {
        &self.inner.rarity_wake
    }
    pub(crate) fn scan_lock(&self) -> &Mutex<()> {
        &self.inner.scan_lock
    }
    pub(crate) fn save_lock(&self) -> &Mutex<()> {
        &self.inner.save_lock
    }
    /// Serialises changes to devices and their commands.
    pub(crate) fn device_lock(&self) -> &Mutex<()> {
        &self.inner.device_lock
    }
    /// Absolute path of a stored save blob (`blob_path` is relative to the data dir).
    pub(crate) fn blob_path(&self, rel: &str) -> PathBuf {
        self.inner.config.data_dir.join(rel)
    }

    /// The game's directory in the library: `<library>/<directory name>`, falling back to
    /// `<library>/<id>` for games with no directory (archives, removed games).
    pub fn library_game_dir(&self, id: &str) -> PathBuf {
        let dirs = self
            .inner
            .game_dirs
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let name = dirs.get(id).map(String::as_str).unwrap_or(id);
        self.inner.config.library_dir.join(name)
    }

    pub(crate) fn settle(&self) -> &scan::Settle {
        &self.inner.settle
    }

    /// The game whose library directory is `name`, if any.
    pub(crate) fn game_of_dir(&self, name: &str) -> Option<String> {
        let dirs = self
            .inner
            .game_dirs
            .read()
            .unwrap_or_else(|e| e.into_inner());
        dirs.iter()
            .find(|(_, d)| *d == name)
            .map(|(id, _)| id.clone())
    }

    pub(crate) fn set_game_dirs(&self, dirs: std::collections::BTreeMap<String, String>) {
        *self
            .inner
            .game_dirs
            .write()
            .unwrap_or_else(|e| e.into_inner()) = dirs;
    }

    /// Scan the library now (serialized with other scans).
    pub async fn scan(&self) -> anyhow::Result<ScanReport> {
        scan::run_scan(self).await
    }

    /// Spawn the periodic rescan loop (no-op handle if the interval is 0).
    pub fn spawn_periodic_scan(&self) -> Option<JoinHandle<()>> {
        let secs = self.config().scan_interval_secs;
        if secs == 0 {
            return None;
        }
        let state = self.clone();
        Some(tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(secs));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            tick.tick().await; // first tick fires immediately; the initial scan already ran
            loop {
                tick.tick().await;
                if let Err(e) = state.scan().await {
                    tracing::error!(error = %format!("{e:#}"), "periodic scan failed");
                }
            }
        }))
    }
}

/// Open the database, run migrations, run an initial scan and build the HTTP router.
pub async fn build_app(config: Config) -> anyhow::Result<(axum::Router, AppState)> {
    tokio::fs::create_dir_all(&config.library_dir)
        .await
        .with_context(|| format!("creating library dir {}", config.library_dir.display()))?;
    tokio::fs::create_dir_all(config.saves_dir())
        .await
        .context("creating saves dir")?;
    if config.tokens.is_empty() {
        tracing::warn!("no API tokens configured: authentication is DISABLED");
    }
    let pool = db::open(&config).await?;
    let http = reqwest::Client::builder()
        .user_agent(concat!("plume-server/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .build()
        .context("building HTTP client")?;
    let discover = if config.discover.enabled {
        Some(discover::Discover::new(&config, pool.clone()).await?)
    } else {
        None
    };
    // Known before the background workers start, so they resolve renamed directories too.
    let game_dirs = {
        let library = config.library_dir.clone();
        tokio::task::spawn_blocking(move || scan::library_dirs(&library))
            .await??
            .0
    };
    let state = AppState {
        inner: Arc::new(Inner {
            game_dirs: std::sync::RwLock::new(game_dirs),
            settle: scan::Settle::default(),
            webhooks: webhooks::Webhooks::new(config.webhooks.clone()),
            providers: metadata::Providers::new(http.clone(), config.metadata.clone()),
            http,
            ludusavi: ludusavi::Shared::default(),
            enrich_queue: enrich::Queue::default(),
            discover,
            unpack: unpack::Shared::default(),
            sizes: sizes::Shared::default(),
            updates: updates::Shared::default(),
            rarity_wake: tokio::sync::Notify::new(),
            config,
            db: pool,
            scan_lock: Mutex::new(()),
            save_lock: Mutex::new(()),
            device_lock: Mutex::new(()),
        }),
    };
    routes::reload_webhooks(&state)
        .await
        .context("loading registered webhooks")?;
    // Background work: never delays startup or scans.
    state.spawn_enrichment();
    state.spawn_unpack_worker();
    state.spawn_rarity_worker();
    state.spawn_compat_worker();
    state.spawn_size_worker();
    updates::spawn_sweeper(state.clone());
    tokio::spawn(state.clone().ludusavi_task());
    state.scan().await.context("initial library scan")?;
    let router = routes::router(state.clone());
    Ok((router, state))
}

/// Run the server until ctrl-c / SIGTERM.
pub async fn serve(config: Config) -> anyhow::Result<()> {
    let bind = config.bind;
    let (app, state) = build_app(config).await?;
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .with_context(|| format!("binding {bind}"))?;
    tracing::info!(addr = %listener.local_addr()?, library = %state.config().library_dir.display(), "plume-server listening");
    let background = state.spawn_periodic_scan();
    let result = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await;
    if let Some(h) = background {
        h.abort();
    }
    result.context("server error")
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = term => {},
    }
    tracing::info!("shutting down");
}
