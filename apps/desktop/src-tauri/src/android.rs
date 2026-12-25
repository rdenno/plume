//! The launcher on Android: the bridge to the Kotlin plugin (`PlumePlugin`) and the flows that
//! differ from desktop. The runner logic itself is in `plume_client::android`.
//!
//! This compiles on every platform, so desktop builds type-check it; the bridge only answers on
//! Android.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use plume_client::android::{
    self, AndroidRunner, ApkInfo, ApkSet, HandOffOptions, IntentSpec, WindowsGame, WindowsRunner,
    COMPAT_APPS,
};
use plume_client::{LocalGame, Plume, SaveReach, SyncOutcome};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::plugin::{Builder, TauriPlugin};
use tauri::{AppHandle, Emitter, Wry};

use crate::sync_ui::TauriSyncUi;

/// Name of the placeholder device before the real model name is known.
pub const DEFAULT_DEVICE_NAME: &str = "Android device";

#[cfg(target_os = "android")]
struct Bridge(tauri::plugin::PluginHandle<Wry>);

/// Registers `PlumePlugin`. A no-op on desktop.
pub fn plugin() -> TauriPlugin<Wry> {
    Builder::new("plume-android")
        .setup(|_app, _api| {
            #[cfg(target_os = "android")]
            {
                use tauri::Manager;
                let handle = _api.register_android_plugin("dev.plume.launcher", "PlumePlugin")?;
                _app.manage(Bridge(handle));
            }
            Ok(())
        })
        .build()
}

async fn call<T: DeserializeOwned>(
    app: &AppHandle,
    command: &str,
    args: impl Serialize,
) -> Result<T, String> {
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let bridge = app.state::<Bridge>();
        bridge
            .0
            .run_mobile_plugin_async(command, args)
            .await
            .map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, command, args);
        Err("this is only available on Android".into())
    }
}

async fn run(app: &AppHandle, command: &str, args: impl Serialize) -> Result<(), String> {
    call::<Value>(app, command, args).await.map(|_| ())
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub storage_access: bool,
    pub can_install_packages: bool,
    pub downloads_dir: PathBuf,
    pub device_name: String,
    #[serde(default)]
    pub android_id: Option<String>,
}

pub async fn device_info(app: &AppHandle) -> Result<DeviceInfo, String> {
    call(app, "deviceInfo", json!({})).await
}

pub async fn request_storage_access(app: &AppHandle) -> Result<(), String> {
    run(app, "requestStorageAccess", json!({})).await
}

pub async fn request_install_permission(app: &AppHandle) -> Result<(), String> {
    run(app, "requestInstallPermission", json!({})).await
}

/// Keep Plume running in the background while games install (a foreground service with a
/// progress notification), or let it go when `what` is `None`. `percent` < 0: not known yet.
pub async fn keep_installing(
    app: &AppHandle,
    what: Option<(&str, &str, i32)>,
) -> Result<(), String> {
    let args = match what {
        Some((title, text, percent)) => json!({
            "active": true, "title": title, "text": text, "percent": percent,
        }),
        None => json!({ "active": false }),
    };
    run(app, "keepInstalling", args).await
}

pub async fn open_url(app: &AppHandle, url: &str) -> Result<(), String> {
    run(app, "openUrl", json!({ "url": url })).await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstalledPackage {
    package_name: String,
    version_code: i64,
    direct: bool,
}

#[derive(Debug, Deserialize)]
struct InstalledPackages {
    apps: Vec<InstalledPackage>,
}

async fn query_packages(
    app: &AppHandle,
    packages: Vec<Value>,
) -> Result<Vec<InstalledPackage>, String> {
    let found: InstalledPackages = call(app, "queryApps", json!({ "packages": packages })).await?;
    Ok(found.apps)
}

/// The compatibility apps on this device as `(id, can be launched directly)`.
async fn installed_compat_apps(app: &AppHandle) -> Result<Vec<(String, bool)>, String> {
    let query = COMPAT_APPS
        .iter()
        .map(|a| json!({ "packageName": a.package, "activity": a.activity }))
        .collect();
    let found = query_packages(app, query).await?;
    Ok(COMPAT_APPS
        .iter()
        .filter_map(|a| {
            found
                .iter()
                .find(|f| f.package_name == a.package)
                .map(|f| (a.id.to_string(), f.direct))
        })
        .collect())
}

async fn installed_version(app: &AppHandle, package: &str) -> Result<Option<i64>, String> {
    let found = query_packages(app, vec![json!({ "packageName": package })]).await?;
    Ok(found.first().map(|f| f.version_code))
}

async fn launch(app: &AppHandle, intent: &IntentSpec) -> Result<(), String> {
    run(app, "launch", intent).await
}

#[derive(Debug, Serialize)]
pub struct CompatAppStatus {
    pub id: &'static str,
    pub name: &'static str,
    pub installed: bool,
    /// Plume can ask it to start a game, not just open it.
    pub direct: bool,
}

#[derive(Debug, Serialize)]
pub struct AndroidStatus {
    pub storage_access: bool,
    pub can_install_packages: bool,
    pub library_dir: PathBuf,
    pub apps: Vec<CompatAppStatus>,
    pub runtime: RuntimeStatus,
}

/// The built-in Windows runtime (Winlator), as `PlumePlugin.runtimeStatus` reports it.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all(deserialize = "camelCase"), default)]
pub struct RuntimeStatus {
    pub supported: bool,
    pub unsupported_reason: Option<String>,
    /// Setting up in the background.
    pub preparing: bool,
    pub ready: bool,
    /// What setup is doing: `download`, `verify`, `unpack`, `system` or `container`.
    pub stage: String,
    pub done: u64,
    pub total: u64,
    /// Why the last setup failed.
    pub error: Option<String>,
    /// A game (or the runtime's own settings) is open.
    pub running: bool,
    /// The container's Wine prefix (holds `drive_c`), once set up.
    pub windows_prefix: Option<String>,
    /// The Windows user games run as in that prefix.
    pub windows_user: Option<String>,
}

impl RuntimeStatus {
    /// One line for the game page while setup runs.
    fn describe(&self) -> String {
        const MB: u64 = 1024 * 1024;
        let pct = (self.total > 0).then(|| self.done.saturating_mul(100) / self.total);
        let pct = pct.map_or(String::new(), |p| format!(" {p}%"));
        match self.stage.as_str() {
            "download" => format!(
                "Setting up Windows games (once): downloading Winlator, {} of {} MB",
                self.done / MB,
                self.total.max(1) / MB
            ),
            "verify" => "Setting up Windows games: checking the download…".into(),
            "unpack" => format!("Setting up Windows games: unpacking{pct}"),
            "system" => format!("Setting up Windows games: installing Wine{pct}"),
            "container" => "Setting up Windows games: creating the Windows environment…".into(),
            _ => "Setting up Windows games…".into(),
        }
    }
}

pub async fn runtime_status(app: &AppHandle) -> Result<RuntimeStatus, String> {
    call(app, "runtimeStatus", json!({})).await
}

/// Tell the client where Windows games keep their files. The built-in runtime runs them in
/// Plume's own storage, so their saves sync wherever they are; another app's are out of
/// reach except inside the game folder.
fn apply_windows_prefix(plume: &Plume, installed: &[(String, bool)], runtime: &RuntimeStatus) {
    let builtin = matches!(
        android::choose_runner(plume.config().android_compat_app.as_deref(), installed),
        WindowsRunner::Builtin
    );
    let prefix = match (&runtime.windows_prefix, &runtime.windows_user) {
        (Some(p), Some(u)) if builtin => Some((PathBuf::from(p), u.clone())),
        _ => None,
    };
    plume.set_windows_prefix(prefix);
}

/// [`apply_windows_prefix`] with fresh answers from the device. Best effort.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub async fn refresh_windows_prefix(app: &AppHandle, plume: &Plume) {
    let (Ok(installed), Ok(runtime)) =
        (installed_compat_apps(app).await, runtime_status(app).await)
    else {
        return;
    };
    apply_windows_prefix(plume, &installed, &runtime);
}

/// Start setting up the runtime in the background (a no-op when it is ready or under way).
pub async fn prepare_runtime(app: &AppHandle) -> Result<RuntimeStatus, String> {
    call(app, "prepareRuntime", json!({})).await
}

pub async fn open_runtime_settings(app: &AppHandle) -> Result<(), String> {
    run(app, "openRuntimeSettings", json!({})).await
}

#[derive(Deserialize)]
struct RuntimeLog {
    text: String,
}

/// Send the record of the last game run by the built-in runtime (and Android's log of Plume)
/// to the Plume server, where it lands in `device-logs/`. Returns the name it got there.
pub async fn send_runtime_log(
    app: &AppHandle,
    plume: &Plume,
    about: &str,
) -> Result<String, String> {
    let log: RuntimeLog = call(app, "runtimeLog", json!({})).await?;
    plume
        .upload_log(about, log.text)
        .await
        .map_err(|e| format!("could not send the log to the server: {e}"))
}

/// After a game that failed: send its log, and say so (or why not) in one sentence.
async fn report_failure(app: &AppHandle, plume: &Plume, about: &str) -> String {
    match send_runtime_log(app, plume, about).await {
        Ok(name) => format!(" A log of it was sent to your Plume server (device-logs/…/{name})."),
        Err(e) => format!(" Its log could not be sent: {e}."),
    }
}

fn show_status(app: &AppHandle, game_id: &str, message: &str) {
    let _ = app.emit(
        "sync-status",
        json!({ "game_id": game_id, "message": message }),
    );
}

/// Get the runtime ready, showing progress on the game page. The first time this downloads
/// Winlator (about 150 MB) and unpacks it, which takes a few minutes.
async fn ensure_runtime(app: &AppHandle, game_id: &str) -> Result<(), String> {
    let mut st = runtime_status(app).await?;
    if !st.supported {
        return Err(st
            .unsupported_reason
            .unwrap_or_else(|| "This device cannot run the built-in Windows runtime.".into()));
    }
    if st.ready {
        return Ok(());
    }
    st = prepare_runtime(app).await?;
    loop {
        if st.ready {
            return Ok(());
        }
        if !st.preparing {
            return Err(match st.error {
                Some(e) => format!("Setting up Windows games failed: {e}"),
                None => "Setting up Windows games did not finish; try again.".into(),
            });
        }
        show_status(app, game_id, &st.describe());
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        st = runtime_status(app).await?;
    }
}

pub async fn status(app: &AppHandle, plume: &Plume) -> Result<AndroidStatus, String> {
    let info = device_info(app).await?;
    let installed = installed_compat_apps(app).await?;
    let apps = COMPAT_APPS
        .iter()
        .map(|a| {
            let hit = installed.iter().find(|(id, _)| id == a.id);
            CompatAppStatus {
                id: a.id,
                name: a.name,
                installed: hit.is_some(),
                direct: hit.is_some_and(|(_, direct)| *direct),
            }
        })
        .collect();
    let runtime = runtime_status(app).await?;
    apply_windows_prefix(plume, &installed, &runtime);
    Ok(AndroidStatus {
        storage_access: info.storage_access,
        can_install_packages: info.can_install_packages,
        library_dir: plume.config().library_dir,
        apps,
        runtime,
    })
}

/// Games live in shared storage, so installing needs file access. Opens the settings screen
/// when it is missing.
pub async fn require_storage(app: &AppHandle) -> Result<DeviceInfo, String> {
    let info = device_info(app).await?;
    if info.storage_access {
        return Ok(info);
    }
    request_storage_access(app).await?;
    Err(
        "Plume needs access to files to keep games where other apps can run them. Allow it, \
         then try again."
            .into(),
    )
}

/// The APK set of a game folder, as Android's package parser sees it.
async fn apk_set(app: &AppHandle, apks: &[PathBuf]) -> Result<ApkSet, String> {
    #[derive(Deserialize)]
    struct Inspected {
        apks: Vec<ApkInfo>,
    }
    let found: Inspected = call(app, "inspectApks", json!({ "paths": apks })).await?;
    android::select_apk_set(&found.apks).map_err(|e| e.to_string())
}

async fn install_apk_set(app: &AppHandle, set: &ApkSet) -> Result<(), String> {
    if !device_info(app).await?.can_install_packages {
        request_install_permission(app).await?;
        return Err("Allow Plume to install apps, then try again.".into());
    }
    run(
        app,
        "installApks",
        json!({ "packageName": set.package, "paths": set.paths }),
    )
    .await
}

/// After a download: offer to install a native Android game right away.
pub async fn after_install(app: &AppHandle, plume: &Plume, id: &str) -> Result<(), String> {
    let game = plume.local_game(id).await.map_err(|e| e.to_string())?;
    let apks = android::find_files(&game.record.install_dir, "apk");
    if android::runner_for(&game.meta, &apks) == AndroidRunner::Apk {
        let set = apk_set(app, &apks).await?;
        install_apk_set(app, &set).await?;
    }
    Ok(())
}

/// The package of an installed native game, read before its files are deleted.
pub async fn apk_package(app: &AppHandle, dir: &Path) -> Option<String> {
    let apks = android::find_files(dir, "apk");
    if apks.is_empty() {
        return None;
    }
    apk_set(app, &apks).await.ok().map(|s| s.package)
}

/// Asks Android to remove `package` (the user confirms), if it is installed.
pub async fn uninstall_package(app: &AppHandle, package: &str) -> Result<(), String> {
    if installed_version(app, package).await?.is_some() {
        run(app, "uninstallPackage", json!({ "packageName": package })).await?;
    }
    Ok(())
}

/// What pressing Play did.
pub struct Played {
    pub pre_sync: SyncOutcome,
    pub command: Vec<String>,
    /// Shown to the user: what happened when the game was handed to another app, which Plume
    /// cannot watch, or a problem with a game Plume ran itself (empty when there was none).
    pub message: String,
    /// The game ran in the built-in runtime and has ended: seconds played and the upload of
    /// its saves afterwards.
    pub session: Option<(u64, Option<SyncOutcome>)>,
}

fn done(pre_sync: SyncOutcome, message: impl Into<String>) -> Played {
    Played {
        pre_sync,
        command: Vec::new(),
        message: message.into(),
        session: None,
    }
}

pub async fn play(
    app: &AppHandle,
    plume: &Plume,
    id: &str,
    skip_sync: bool,
) -> Result<Played, String> {
    let game = plume.local_game(id).await.map_err(|e| e.to_string())?;
    let apks = android::find_files(&game.record.install_dir, "apk");
    match android::runner_for(&game.meta, &apks) {
        AndroidRunner::Apk => play_apk(app, plume, &game, &apks).await,
        AndroidRunner::Windows => play_windows(app, plume, &game, skip_sync).await,
        AndroidRunner::Unsupported => Err(
            "This game has no Android (.apk) or Windows build, so it cannot run on Android.".into(),
        ),
    }
}

async fn play_apk(
    app: &AppHandle,
    plume: &Plume,
    game: &LocalGame,
    apks: &[PathBuf],
) -> Result<Played, String> {
    let set = apk_set(app, apks).await?;
    let installed = installed_version(app, &set.package).await?;
    if installed.is_none_or(|v| v < set.version_code) {
        install_apk_set(app, &set).await?;
        return Ok(done(
            SyncOutcome::NoSavePaths,
            format!(
                "Confirm the {} in Android's dialog, then press Play again.",
                if installed.is_some() {
                    "update"
                } else {
                    "install"
                }
            ),
        ));
    }
    let intent = IntentSpec {
        package: set.package.clone(),
        ..IntentSpec::default()
    };
    launch(app, &intent).await?;
    plume
        .mark_played(&game.record.game_id)
        .map_err(|e| e.to_string())?;
    Ok(Played {
        pre_sync: SyncOutcome::NoSavePaths,
        command: vec![set.package],
        message: format!(
            "Started {}. Android games keep their saves private, so they are not synced.",
            game.record.title
        ),
        session: None,
    })
}

async fn play_windows(
    app: &AppHandle,
    plume: &Plume,
    game: &LocalGame,
    skip_sync: bool,
) -> Result<Played, String> {
    let id = game.record.game_id.as_str();
    let info = require_storage(app).await?;
    let target = game
        .meta
        .launch
        .windows
        .as_ref()
        .ok_or("this game has no Windows launch target")?;
    let installed = installed_compat_apps(app).await?;
    let cfg = plume.config();
    let runner = android::choose_runner(cfg.android_compat_app.as_deref(), &installed);
    let windows_game = WindowsGame {
        id,
        title: &game.record.title,
        install_dir: &game.record.install_dir,
        target,
    };

    // Everything that can fail cheaply first: before saves are synced or anything downloaded.
    let builtin = match runner {
        WindowsRunner::Builtin => Some(
            android::builtin_launch(&windows_game, &info.downloads_dir)
                .map_err(|e| e.to_string())?,
        ),
        WindowsRunner::App(..) => None,
    };
    if builtin.is_some() {
        ensure_runtime(app, id).await?;
    }
    apply_windows_prefix(plume, &installed, &runtime_status(app).await?);

    let reach = plume.save_reach(id).await.map_err(|e| e.to_string())?;
    let sync = reach == SaveReach::Reachable && !skip_sync;
    let pre_sync = if sync {
        let ui = Arc::new(TauriSyncUi::new(app.clone()));
        plume.sync_saves(id, ui).await.map_err(|e| e.to_string())?
    } else {
        SyncOutcome::NoSavePaths
    };
    if pre_sync == SyncOutcome::Cancelled {
        return Ok(done(pre_sync, ""));
    }

    let (compat, direct) = match (runner, builtin) {
        (_, Some(launch)) => {
            return play_builtin(app, plume, game, launch, pre_sync, sync, skip_sync).await
        }
        (WindowsRunner::App(compat, direct), None) => (compat, direct),
        (WindowsRunner::Builtin, None) => unreachable!("the built-in runner always has a launch"),
    };
    let handoff = android::prepare_handoff(
        compat,
        direct,
        &windows_game,
        &HandOffOptions {
            downloads_dir: &info.downloads_dir,
            winlator_container: cfg.winlator_container,
        },
    )
    .map_err(|e| e.to_string())?;
    launch(app, &handoff.intent).await?;
    plume.mark_played(id).map_err(|e| e.to_string())?;

    let saves = match reach {
        SaveReach::Reachable => " Saves upload the next time you press Play or Sync saves here.",
        SaveReach::Sandboxed => {
            " Cloud saves are off for this game: it saves inside the other app, where Plume \
             cannot read them."
        }
        SaveReach::None => "",
    };
    Ok(Played {
        pre_sync,
        command: vec![handoff.intent.package.clone()],
        message: format!("{}{saves}", handoff.message),
        session: None,
    })
}

/// Run the game in the built-in runtime and wait for it to end, counting play time, finding
/// its save locations when they are unknown, and uploading its saves afterwards, as on desktop.
async fn play_builtin(
    app: &AppHandle,
    plume: &Plume,
    game: &LocalGame,
    launch: android::BuiltinLaunch,
    pre_sync: SyncOutcome,
    sync: bool,
    skip_sync: bool,
) -> Result<Played, String> {
    let id = game.record.game_id.as_str();
    // Save locations nobody knows yet (or known ones still empty): watch the runtime's Wine
    // prefix during the session. A failure here never stops the game.
    show_status(app, id, "Preparing save detection...");
    let detection = match plume.begin_save_detection(id).await {
        Ok(d) => d,
        Err(e) => {
            eprintln!("save detection for {id} could not start: {e}");
            None
        }
    };
    show_status(app, id, "Launching game...");
    run(
        app,
        "launchRuntime",
        json!({
            "exePath": launch.exe_path,
            "args": launch.args,
            "gameId": id,
            "box64Preset": launch.box64_preset,
            "unity6PointerFix": launch.unity6_pointer_fix,
        }),
    )
    .await?;

    // The game's process takes a moment to appear.
    let poll = |ms| tokio::time::sleep(std::time::Duration::from_millis(ms));
    let mut started = false;
    for _ in 0..60 {
        if runtime_status(app).await?.running {
            started = true;
            break;
        }
        poll(500).await;
    }
    if !started {
        plume.mark_played(id).map_err(|e| e.to_string())?;
        let sent = report_failure(app, plume, &format!("{id}-did-not-start")).await;
        return Err(format!("The game did not start.{sent}"));
    }

    let session = plume
        .start_external_session(id)
        .map_err(|e| e.to_string())?;
    show_status(app, id, "Running");
    // A failed check is not the end of the game: give up only after several in a row.
    let mut failures = 0;
    loop {
        poll(2000).await;
        match runtime_status(app).await {
            Ok(st) if st.running => failures = 0,
            Ok(_) => break,
            Err(e) => {
                failures += 1;
                if failures >= 5 {
                    eprintln!("lost track of the running game: {e}");
                    break;
                }
            }
        }
    }
    let secs = session.finish().await.map_err(|e| e.to_string())?;
    // Gone within a minute: most likely it failed to start properly.
    let message = if secs < 60 {
        let sent = report_failure(app, plume, &format!("{id}-ended-early")).await;
        format!("The game closed after {secs} seconds.{sent}")
    } else {
        String::new()
    };

    // Before the upload, so saves found in new places go up in this session.
    let mut detected = false;
    if let Some(detection) = detection {
        show_status(app, id, "Detecting save locations...");
        match detection.finish().await {
            Ok(templates) => detected = !templates.is_empty(),
            Err(e) => eprintln!("save detection for {id} failed: {e}"),
        }
    }

    let post_sync = if sync || (detected && !skip_sync) {
        show_status(app, id, "Syncing saves...");
        let ui = Arc::new(TauriSyncUi::new(app.clone()));
        Some(match plume.sync_saves(id, ui).await {
            Ok(o) => o,
            Err(e) => {
                eprintln!("syncing saves after playing {id} failed: {e}");
                SyncOutcome::PendingUpload
            }
        })
    } else {
        None
    };
    Ok(Played {
        pre_sync,
        command: vec![launch.exe_path],
        message,
        session: Some((secs, post_sync)),
    })
}
