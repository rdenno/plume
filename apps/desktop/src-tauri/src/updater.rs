//! Self-update of the desktop app from GitHub releases, through Tauri's updater plugin.
//!
//! The release workflow signs the bundles and publishes `latest.json` with every release
//! when the repository has the `TAURI_SIGNING_PRIVATE_KEY` secret; the matching public key is
//! `plugins.updater.pubkey` in `tauri.conf.json`. Until that key is filled in (or in a
//! development build) the updater does nothing but say so.
//!
//! The `app_updates` setting chooses what happens when a release is newer than this build:
//! - `auto`: download it in the background (verified against the signature), then install it
//!   when Plume quits, or right away on [`install_and_restart`] ("Restart to update").
//! - `ask`: report it; download and install only on [`install_and_restart`].
//! - `off`: never check on its own ([`check`] still works when asked).
//!
//! Debian and RPM installs need the administrator password (the plugin runs `pkexec`), so they
//! are never installed on quit, only when asked. A build that is not an installed bundle (a
//! bare executable) gets a link to the release instead.
//!
//! API for the Settings page and the tray: [`state`], [`check`], [`download`],
//! [`install_and_restart`] and [`set_mode`]; every change is emitted as [`EVENT`] with the
//! new [`UpdateState`] (`app.listen(EVENT, ..)` in Rust).

// Android builds compile this module (the commands are registered on every platform) but never
// start it: the app there updates through its APK, so most of it is unused.
#![cfg_attr(mobile, allow(dead_code, unused_imports))]

use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use plume_client::AppUpdates;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tokio::sync::Notify;

use crate::state::AppState;

/// Emitted with the [`UpdateState`] whenever it changes.
pub const EVENT: &str = "app-update";
/// Where a release can be downloaded by hand.
const RELEASES: &str = "https://github.com/rdenno/plume/releases";
/// After start-up, so the first check does not compete with loading the library.
#[cfg(desktop)]
const FIRST_CHECK_AFTER: Duration = Duration::from_secs(20);
/// `latest.json` is a few hundred bytes behind a GitHub redirect; this is plenty.
#[cfg(desktop)]
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
#[cfg(desktop)]
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// Waits before each further try of an update check whose request got no answer (three tries).
const RETRY_WAITS: &[Duration] = &[
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::ZERO,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Nothing known yet, or up to date.
    Idle,
    Checking,
    /// A newer version exists and has not been downloaded.
    Available,
    Downloading,
    /// Downloaded and verified: installs on quit (automatic mode) or on request.
    Ready,
    Installing,
    /// The last check, download or install failed (`last_result` says why).
    Error,
}

/// How this copy of Plume can be replaced by a newer one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallKind {
    /// Windows installer, AppImage or macOS app: replaced without asking anything.
    Silent,
    /// Debian or RPM package: the system asks for the administrator password.
    Elevated,
    /// Not an installed bundle: the release has to be downloaded by hand.
    Manual,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateState {
    /// False in development builds, on Android and until the signing key is set up.
    pub enabled: bool,
    /// Why `enabled` is false.
    pub disabled_reason: Option<String>,
    pub mode: AppUpdates,
    pub current_version: String,
    pub phase: Phase,
    pub install_kind: InstallKind,
    /// The newer version, once one was found.
    pub version: Option<String>,
    pub notes: Option<String>,
    /// Release page of `version`.
    pub release_url: Option<String>,
    /// Download progress in bytes.
    pub downloaded: u64,
    pub total: Option<u64>,
    /// When the last check finished (Unix seconds).
    pub last_check: Option<u64>,
    /// What the last check, download or install ended with, for people.
    pub last_result: Option<String>,
}

struct Inner {
    state: UpdateState,
    #[cfg(desktop)]
    update: Option<tauri_plugin_updater::Update>,
    /// The downloaded update, already verified against its signature.
    #[cfg(desktop)]
    bytes: Option<std::sync::Arc<Vec<u8>>>,
}

/// Managed state; see the module docs for the API around it.
pub struct Updater {
    inner: Mutex<Inner>,
    /// Wakes the background loop (the setting changed).
    wake: Notify,
    /// One check, download or install at a time.
    busy: tokio::sync::Mutex<()>,
}

impl Updater {
    pub fn new<R: Runtime>(app: &tauri::App<R>) -> Self {
        let disabled_reason = disabled_reason(cfg!(debug_assertions), cfg!(mobile), &pubkey(app));
        if let Some(why) = &disabled_reason {
            eprintln!("plume: self-update off: {why}");
        }
        Self {
            inner: Mutex::new(Inner {
                state: UpdateState {
                    enabled: disabled_reason.is_none(),
                    disabled_reason,
                    mode: AppUpdates::default(),
                    current_version: app.package_info().version.to_string(),
                    phase: Phase::Idle,
                    install_kind: install_kind_now(),
                    version: None,
                    notes: None,
                    release_url: None,
                    downloaded: 0,
                    total: None,
                    last_check: None,
                    last_result: None,
                },
                #[cfg(desktop)]
                update: None,
                #[cfg(desktop)]
                bytes: None,
            }),
            wake: Notify::new(),
            busy: tokio::sync::Mutex::new(()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The `plugins.updater.pubkey` of `tauri.conf.json`.
fn pubkey<R: Runtime>(app: &tauri::App<R>) -> String {
    app.config()
        .plugins
        .0
        .get("updater")
        .and_then(|u| u.get("pubkey"))
        .and_then(|k| k.as_str())
        .unwrap_or_default()
        .to_string()
}

/// A Tauri updater public key: a base64-encoded minisign public key file. The placeholder
/// committed before the key pair exists is not one.
fn is_public_key(pubkey: &str) -> bool {
    use base64::Engine;
    let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(pubkey.trim()) else {
        return false;
    };
    let Ok(text) = String::from_utf8(raw) else {
        return false;
    };
    let mut lines = text.lines();
    lines
        .next()
        .is_some_and(|l| l.starts_with("untrusted comment:"))
        && lines.next().is_some_and(|l| !l.trim().is_empty())
}

/// Why this build cannot update itself, if it cannot.
fn disabled_reason(debug: bool, mobile: bool, pubkey: &str) -> Option<String> {
    if mobile {
        Some("The Android app updates with each new APK.".into())
    } else if debug {
        Some("Development builds don't update themselves.".into())
    } else if !is_public_key(pubkey) {
        // No public key in tauri.conf.json (`tauri signer generate`): see the release workflow.
        Some("Automatic updates aren't set up for this build.".into())
    } else {
        None
    }
}

#[cfg(desktop)]
fn install_kind(bundle: Option<tauri::utils::config::BundleType>) -> InstallKind {
    use tauri::utils::config::BundleType;
    match bundle {
        Some(BundleType::Nsis | BundleType::Msi | BundleType::AppImage | BundleType::App) => {
            InstallKind::Silent
        }
        Some(BundleType::Deb | BundleType::Rpm) => InstallKind::Elevated,
        _ => InstallKind::Manual,
    }
}

fn install_kind_now() -> InstallKind {
    #[cfg(desktop)]
    {
        install_kind(tauri::utils::platform::bundle_type())
    }
    #[cfg(mobile)]
    {
        InstallKind::Manual
    }
}

/// Whether a check should run now, and if not, what to report instead.
fn check_blocked(disabled_reason: Option<&str>, mode: AppUpdates, asked: bool) -> Option<String> {
    if let Some(why) = disabled_reason {
        return Some(format!("Self-update is off: {why}"));
    }
    (mode == AppUpdates::Off && !asked).then(|| "Update checks are off".to_string())
}

fn release_url(version: &str) -> String {
    format!("{RELEASES}/tag/v{}", version.trim_start_matches('v'))
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn mode<R: Runtime>(app: &AppHandle<R>) -> AppUpdates {
    app.try_state::<AppState>()
        .and_then(|s| s.plume().ok())
        .map(|p| p.config().app_updates)
        .unwrap_or_default()
}

/// The current state, with the setting as it is now.
pub fn state<R: Runtime>(app: &AppHandle<R>) -> UpdateState {
    let mode = mode(app);
    let updater = app.state::<Updater>();
    let mut inner = updater.lock();
    inner.state.mode = mode;
    inner.state.clone()
}

/// Change `inner.state`, then tell every page and the tray.
fn update<R: Runtime>(app: &AppHandle<R>, f: impl FnOnce(&mut Inner)) -> UpdateState {
    let mode = mode(app);
    let state = {
        let updater = app.state::<Updater>();
        let mut inner = updater.lock();
        f(&mut inner);
        inner.state.mode = mode;
        inner.state.clone()
    };
    let _ = app.emit(EVENT, &state);
    state
}

/// Save the setting and let the background loop act on it.
pub fn set_mode<R: Runtime>(app: &AppHandle<R>, new: AppUpdates) -> Result<UpdateState, String> {
    let plume = app.state::<AppState>().plume()?;
    let mut config = plume.config();
    if config.app_updates != new {
        config.app_updates = new;
        plume.set_config(config).map_err(|e| e.to_string())?;
    }
    app.state::<Updater>().wake.notify_one();
    Ok(update(app, |_| {}))
}

/// Run the update loop: a check shortly after start-up, then every few hours, and when the
/// setting changes. Not for the short-lived `--play` process.
pub fn spawn(app: AppHandle) {
    #[cfg(desktop)]
    tauri::async_runtime::spawn(async move {
        if !app.state::<Updater>().lock().state.enabled {
            return;
        }
        tokio::time::sleep(FIRST_CHECK_AFTER).await;
        loop {
            if mode(&app) != AppUpdates::Off {
                let _ = check(&app, false).await;
            }
            let updater = app.state::<Updater>();
            tokio::select! {
                () = tokio::time::sleep(CHECK_EVERY) => {}
                () = updater.wake.notified() => {}
            }
        }
    });
    #[cfg(mobile)]
    let _ = app;
}

/// Look for a newer release. `asked` is true when a person asked (it runs even with the
/// setting off). In automatic mode a newer release is downloaded right away.
pub async fn check(app: &AppHandle, asked: bool) -> Result<UpdateState, String> {
    let blocked = {
        let current = state(app);
        check_blocked(current.disabled_reason.as_deref(), current.mode, asked)
    };
    if let Some(why) = blocked {
        if asked {
            return Err(why);
        }
        return Ok(state(app));
    }
    #[cfg(desktop)]
    {
        let checked = desktop::check(app).await;
        if checked.is_ok() && mode(app) == AppUpdates::Auto {
            let s = state(app);
            // No version: a release to download by hand (see `desktop::check`).
            if s.phase == Phase::Available
                && s.version.is_some()
                && s.install_kind != InstallKind::Manual
            {
                return download(app).await;
            }
        }
        checked
    }
    #[cfg(mobile)]
    {
        Ok(state(app))
    }
}

/// Download (and verify) the update found by the last check.
pub async fn download(app: &AppHandle) -> Result<UpdateState, String> {
    #[cfg(desktop)]
    {
        desktop::download(app).await
    }
    #[cfg(mobile)]
    {
        Err(state(app).disabled_reason.unwrap_or_default())
    }
}

/// Install the update now and start the new version: downloads it first when needed. On
/// Windows the installer takes over and Plume exits; this only returns on failure there.
pub async fn install_and_restart(app: &AppHandle) -> Result<UpdateState, String> {
    #[cfg(desktop)]
    {
        desktop::install_and_restart(app).await
    }
    #[cfg(mobile)]
    {
        Err(state(app).disabled_reason.unwrap_or_default())
    }
}

/// Plume is quitting: in automatic mode, install a downloaded update so the next start runs
/// it. Call from `RunEvent::Exit`.
pub fn on_exit<R: Runtime>(app: &AppHandle<R>) {
    #[cfg(desktop)]
    desktop::on_exit(app);
    #[cfg(mobile)]
    let _ = app;
}

/// `--play` processes: hold the lock that keeps the main window from replacing Plume while a
/// game launched through it (from Steam) is still running.
pub fn hold_play_lock<R: Runtime>(app: &AppHandle<R>) {
    #[cfg(desktop)]
    desktop::hold_play_lock(app);
    #[cfg(mobile)]
    let _ = app;
}

#[cfg(desktop)]
mod desktop {
    use std::fs::{File, OpenOptions};
    use std::path::PathBuf;
    use std::sync::{Arc, OnceLock};
    use std::time::Instant;

    use tauri_plugin_updater::UpdaterExt;

    use super::*;

    fn play_lock_path<R: Runtime>(app: &AppHandle<R>) -> Option<PathBuf> {
        let dir = app.path().app_local_data_dir().ok()?.join("updates");
        std::fs::create_dir_all(&dir).ok()?;
        Some(dir.join("play.lock"))
    }

    fn open_lock(path: &PathBuf) -> std::io::Result<File> {
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)
    }

    pub fn hold_play_lock<R: Runtime>(app: &AppHandle<R>) {
        static HELD: OnceLock<File> = OnceLock::new();
        let Some(path) = play_lock_path(app) else {
            return;
        };
        match open_lock(&path).and_then(|f| f.lock_shared().map(|()| f)) {
            Ok(file) => {
                let _ = HELD.set(file);
            }
            Err(e) => eprintln!("plume: could not take the play lock: {e}"),
        }
    }

    /// A `--play` process is running: replacing Plume now would end it with the game.
    fn game_running<R: Runtime>(app: &AppHandle<R>) -> bool {
        let Some(file) = play_lock_path(app).and_then(|p| open_lock(&p).ok()) else {
            return false;
        };
        match file.try_lock() {
            Ok(()) => {
                let _ = file.unlock();
                false
            }
            Err(std::fs::TryLockError::WouldBlock) => true,
            Err(std::fs::TryLockError::Error(_)) => false,
        }
    }

    fn fail(app: &AppHandle, what: &str, e: impl std::fmt::Display) -> String {
        let msg = format!("{what}: {e}");
        eprintln!("plume: {msg}");
        update(app, |i| {
            i.state.phase = if i.bytes.is_some() {
                Phase::Ready
            } else if i.update.is_some() {
                Phase::Available
            } else {
                Phase::Error
            };
            i.state.last_result = Some(msg.clone());
        });
        msg
    }

    pub async fn check(app: &AppHandle) -> Result<UpdateState, String> {
        let updater = app.state::<Updater>();
        let _busy = updater.busy.lock().await;
        let ready = updater.lock().bytes.is_some();
        update(app, |i| {
            if !ready {
                i.state.phase = Phase::Checking;
            }
        });
        // A request that never got an answer (a dropped connection, a timeout) is tried again
        // a little later before the check counts as failed: one such blip used to fail it.
        let mut found = Err(tauri_plugin_updater::Error::EmptyEndpoints);
        for (attempt, wait) in RETRY_WAITS.iter().enumerate() {
            found = match app.updater_builder().timeout(REQUEST_TIMEOUT).build() {
                Ok(u) => u.check().await,
                Err(e) => Err(e),
            };
            match &found {
                Err(tauri_plugin_updater::Error::Reqwest(_)) if attempt + 1 < RETRY_WAITS.len() => {
                    tokio::time::sleep(*wait).await;
                }
                _ => break,
            }
        }
        let found = match found {
            Ok(found) => found,
            // A newer release without a signed bundle of this kind (say, a .deb release built
            // before package signing): point to the release instead of failing every check.
            Err(
                tauri_plugin_updater::Error::TargetNotFound(_)
                | tauri_plugin_updater::Error::TargetsNotFound(_),
            ) => {
                return Ok(update(app, |i| {
                    i.state.last_check = Some(now_secs());
                    if i.bytes.is_none() {
                        i.update = None;
                        i.state.phase = Phase::Available;
                        i.state.version = None;
                        i.state.notes = None;
                        i.state.release_url = Some(format!("{RELEASES}/latest"));
                        i.state.last_result = Some(
                            "A newer Plume is out, but not as an automatic update for this \
                             kind of install: download it from the release page"
                                .into(),
                        );
                    }
                }));
            }
            Err(e) => {
                update(app, |i| i.state.last_check = Some(now_secs()));
                return Err(fail(app, "Update check failed", e));
            }
        };
        Ok(update(app, |i| {
            i.state.last_check = Some(now_secs());
            let Some(found) = found else {
                i.update = None;
                i.bytes = None;
                i.state.phase = Phase::Idle;
                i.state.version = None;
                i.state.notes = None;
                i.state.release_url = None;
                i.state.last_result = Some("Plume is up to date".into());
                return;
            };
            // Already downloaded: keep it. Otherwise the newer release replaces it.
            if i.state.version.as_deref() == Some(found.version.as_str()) && i.bytes.is_some() {
                return;
            }
            i.bytes = None;
            i.state.phase = Phase::Available;
            i.state.downloaded = 0;
            i.state.total = None;
            i.state.last_result = Some(format!("Plume {} is available", found.version));
            i.state.release_url = Some(release_url(&found.version));
            i.state.version = Some(found.version.clone());
            i.state.notes = found.body.clone();
            i.update = Some(found);
        }))
    }

    pub async fn download(app: &AppHandle) -> Result<UpdateState, String> {
        let updater = app.state::<Updater>();
        let _busy = updater.busy.lock().await;
        download_locked(app).await
    }

    async fn download_locked(app: &AppHandle) -> Result<UpdateState, String> {
        let (found, have) = {
            let updater = app.state::<Updater>();
            let inner = updater.lock();
            (inner.update.clone(), inner.bytes.is_some())
        };
        let Some(found) = found else {
            return Err("No update to download; check first".into());
        };
        if have {
            return Ok(state(app));
        }
        update(app, |i| {
            i.state.phase = Phase::Downloading;
            i.state.downloaded = 0;
            i.state.total = None;
        });
        let mut done = 0u64;
        let mut last_emit = Instant::now();
        let progress = app.clone();
        let result = found
            .download(
                |chunk, total| {
                    done += chunk as u64;
                    if last_emit.elapsed() >= Duration::from_millis(250) {
                        last_emit = Instant::now();
                        update(&progress, |i| {
                            i.state.downloaded = done;
                            i.state.total = total;
                        });
                    }
                },
                || {},
            )
            .await;
        match result {
            Ok(bytes) => Ok(update(app, |i| {
                i.state.downloaded = bytes.len() as u64;
                i.state.total = Some(bytes.len() as u64);
                i.bytes = Some(Arc::new(bytes));
                i.state.phase = Phase::Ready;
                i.state.last_result = Some(format!("Plume {} is ready to install", found.version));
            })),
            Err(e) => Err(fail(app, "Update download failed", e)),
        }
    }

    pub async fn install_and_restart(app: &AppHandle) -> Result<UpdateState, String> {
        let updater = app.state::<Updater>();
        let _busy = updater.busy.lock().await;
        if state(app).install_kind == InstallKind::Manual {
            return Err(
                "This copy of Plume is not an installed bundle: download the new \
                        version from the release page"
                    .into(),
            );
        }
        if game_running(app) {
            return Err(
                "A game started through Plume (from Steam) is still running. \
                        Update after it closes."
                    .into(),
            );
        }
        download_locked(app).await?;
        let (found, bytes) = {
            let inner = updater.lock();
            (inner.update.clone(), inner.bytes.clone())
        };
        let (Some(found), Some(bytes)) = (found, bytes) else {
            return Err("No update to install; check first".into());
        };
        update(app, |i| i.state.phase = Phase::Installing);
        // Windows: starts the installer (which starts the new version) and exits.
        let installed =
            tauri::async_runtime::spawn_blocking(move || found.install(bytes.as_slice()))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
        match installed {
            Ok(()) => app.restart(),
            Err(e) => Err(fail(app, "Update install failed", e)),
        }
    }

    pub fn on_exit<R: Runtime>(app: &AppHandle<R>) {
        let Some(updater) = app.try_state::<Updater>() else {
            return;
        };
        let (found, bytes, kind) = {
            let inner = updater.lock();
            (
                inner.update.clone(),
                inner.bytes.clone(),
                inner.state.install_kind,
            )
        };
        let (Some(found), Some(bytes)) = (found, bytes) else {
            return;
        };
        // The password prompt of a package install has no place in quitting.
        if kind != InstallKind::Silent || mode(app) != AppUpdates::Auto {
            return;
        }
        if game_running(app) {
            eprintln!(
                "plume: update {} left for later: a game started through Plume is running",
                found.version
            );
            return;
        }
        eprintln!("plume: installing update {} on exit", found.version);
        // Windows: the installer must not start Plume again; it was just closed.
        if let Err(e) = found.restart_after_install(false).install(bytes.as_slice()) {
            eprintln!("plume: installing update on exit failed: {e}");
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use tauri::utils::config::BundleType;

        #[test]
        fn install_kind_per_bundle() {
            assert_eq!(install_kind(Some(BundleType::Nsis)), InstallKind::Silent);
            assert_eq!(install_kind(Some(BundleType::Msi)), InstallKind::Silent);
            assert_eq!(
                install_kind(Some(BundleType::AppImage)),
                InstallKind::Silent
            );
            assert_eq!(install_kind(Some(BundleType::Deb)), InstallKind::Elevated);
            assert_eq!(install_kind(Some(BundleType::Rpm)), InstallKind::Elevated);
            assert_eq!(install_kind(None), InstallKind::Manual);
        }

        /// The plugin reads `plugins.updater` when the app starts: it must parse, and the
        /// committed placeholder key must leave the updater off rather than half on.
        #[test]
        fn shipped_config_parses_and_carries_the_public_key() {
            let conf: serde_json::Value =
                serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
            let updater = conf["plugins"]["updater"].clone();
            let parsed: tauri_plugin_updater::Config =
                serde_json::from_value(updater.clone()).unwrap();
            assert!(parsed.endpoints.iter().all(|u| u.scheme() == "https"));
            assert!(parsed.endpoints[0]
                .as_str()
                .ends_with("/releases/latest/download/latest.json"));
            // Release builds update themselves only with the real key (key id 60C716C98FD4C523,
            // whose private half signs releases through the TAURI_SIGNING_* secrets).
            let key = updater["pubkey"].as_str().unwrap();
            assert!(
                is_public_key(key),
                "tauri.conf.json lost the updater public key"
            );
            assert_eq!(disabled_reason(false, false, key), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    fn key(text: &str) -> String {
        base64::engine::general_purpose::STANDARD.encode(text)
    }

    #[test]
    fn placeholder_key_disables_updates() {
        let placeholder = "UNCONFIGURED: replace with the updater public key (see updater.rs)";
        assert!(!is_public_key(placeholder));
        assert!(!is_public_key(""));
        assert!(!is_public_key(&key("not a key")));
        // The shape `tauri signer generate` writes (a made-up key, not a real one).
        let made_up = key("untrusted comment: minisign public key: 0123456789ABCDEF\nRWQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n");
        assert!(is_public_key(&made_up));

        assert!(disabled_reason(false, false, placeholder)
            .unwrap()
            .contains("aren't set up"));
        assert_eq!(
            disabled_reason(true, false, &made_up).as_deref(),
            Some("Development builds don't update themselves.")
        );
        assert!(disabled_reason(false, true, &made_up).is_some());
        assert_eq!(disabled_reason(false, false, &made_up), None);
    }

    #[test]
    fn checks_follow_the_setting() {
        assert_eq!(check_blocked(None, AppUpdates::Auto, false), None);
        assert_eq!(check_blocked(None, AppUpdates::Ask, false), None);
        assert!(check_blocked(None, AppUpdates::Off, false).is_some());
        // "Check now" works with the setting off, but never without a key.
        assert_eq!(check_blocked(None, AppUpdates::Off, true), None);
        assert!(check_blocked(Some("development build"), AppUpdates::Auto, true).is_some());
    }

    #[test]
    fn release_links() {
        assert_eq!(
            release_url("0.1.9"),
            "https://github.com/rdenno/plume/releases/tag/v0.1.9"
        );
        assert_eq!(
            release_url("v0.2.0"),
            "https://github.com/rdenno/plume/releases/tag/v0.2.0"
        );
    }
}

#[tauri::command]
pub fn app_update_state(app: AppHandle) -> UpdateState {
    state(&app)
}

/// "Check now": runs whatever the setting (except in builds that cannot update).
#[tauri::command]
pub async fn app_update_check(app: AppHandle) -> Result<UpdateState, String> {
    check(&app, true).await
}

#[tauri::command]
pub async fn app_update_install(app: AppHandle) -> Result<UpdateState, String> {
    install_and_restart(&app).await
}

#[tauri::command]
pub fn app_update_set_mode(app: AppHandle, mode: AppUpdates) -> Result<UpdateState, String> {
    set_mode(&app, mode)
}
