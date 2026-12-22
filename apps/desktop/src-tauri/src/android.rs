//! The launcher on Android: the bridge to the Kotlin plugin (`PlumePlugin`) and the flows that
//! differ from desktop. The runner logic itself is in `plume_client::android`.
//!
//! This compiles on every platform, so desktop builds type-check it; the bridge only answers on
//! Android.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use plume_client::android::{
    self, AndroidRunner, ApkInfo, ApkSet, HandOffOptions, IntentSpec, WindowsGame, COMPAT_APPS,
};
use plume_client::{ConflictInfo, LocalGame, Plume, SaveReach, SyncOutcome, SyncUi};
use plume_core::sync::ConflictChoice;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::plugin::{Builder, TauriPlugin};
use tauri::{AppHandle, Wry};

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
    /// The API level this build targets (28, so that downloaded programs may run).
    pub target_sdk: u32,
    /// The Vulkan version the device reports.
    pub vulkan: Option<String>,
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

pub async fn keep_screen_on(app: &AppHandle, on: bool) -> Result<(), String> {
    run(app, "keepScreenOn", json!({ "on": on })).await
}

pub async fn share_log(app: &AppHandle, file: &Path) -> Result<(), String> {
    run(app, "shareLog", json!({ "path": file })).await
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
    Ok(AndroidStatus {
        storage_access: info.storage_access,
        can_install_packages: info.can_install_packages,
        library_dir: plume.config().library_dir,
        apps,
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

/// Sync prompts for saves that must reach the cloud before files are changed: conflicts are
/// asked about as usual, but an unreachable server is a "no" (not a "launch offline?").
struct NoOffline(TauriSyncUi);

#[async_trait]
impl SyncUi for NoOffline {
    async fn confirm_offline(&self, _game_id: &str, _title: &str) -> bool {
        false
    }
    async fn resolve_conflict(&self, conflict: &ConflictInfo) -> ConflictChoice {
        self.0.resolve_conflict(conflict).await
    }
    fn on_status(&self, game_id: &str, message: &str) {
        self.0.on_status(game_id, message)
    }
}

/// Saves written while a game ran in another app are only uploaded the next time Plume syncs.
/// Before an update, verify or uninstall touches the game folder, make sure they are uploaded.
pub async fn upload_pending_saves(app: &AppHandle, plume: &Plume, id: &str) -> Result<(), String> {
    if !plume.installed().iter().any(|r| r.game_id == id) {
        return Ok(());
    }
    match plume.has_unsynced_saves(id).await {
        Ok(true) => {}
        // Nothing new, or the server no longer has the game so there is nowhere to upload.
        Ok(false) | Err(plume_client::Error::NotFound(_)) => return Ok(()),
        Err(e) => return Err(e.to_string()),
    }
    let ui = Arc::new(NoOffline(TauriSyncUi::new(app.clone())));
    let keep = "This game has saves that are not in the cloud yet, so its files were left alone.";
    match plume.sync_saves(id, ui).await {
        Ok(SyncOutcome::Cancelled | SyncOutcome::PendingUpload | SyncOutcome::Offline) => Err(
            format!("{keep} Connect to your Plume server and try again."),
        ),
        Ok(_) => Ok(()),
        Err(e) => Err(format!("{keep} {e}")),
    }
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
    /// Shown to the user: Plume cannot watch a game that runs in another app.
    pub message: String,
}

fn done(pre_sync: SyncOutcome, message: impl Into<String>) -> Played {
    Played {
        pre_sync,
        command: Vec::new(),
        message: message.into(),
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
    let Some((compat, direct)) =
        android::pick_compat_app(cfg.android_compat_app.as_deref(), &installed)
    else {
        return Err(
            "No app that runs Windows games was found. Install GameNative or Winlator, then try \
             again."
                .into(),
        );
    };

    let reach = plume.save_reach(id).await.map_err(|e| e.to_string())?;
    let pre_sync = if reach == SaveReach::Reachable && !skip_sync {
        let ui = Arc::new(TauriSyncUi::new(app.clone()));
        plume.sync_saves(id, ui).await.map_err(|e| e.to_string())?
    } else {
        SyncOutcome::NoSavePaths
    };
    if pre_sync == SyncOutcome::Cancelled {
        return Ok(done(pre_sync, ""));
    }

    let handoff = android::prepare_handoff(
        compat,
        direct,
        &WindowsGame {
            id,
            title: &game.record.title,
            install_dir: &game.record.install_dir,
            target,
        },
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
    })
}
