//! Background remote management: keeps this device listed on the server and, with
//! `remote_manage` on, runs the installs and uninstalls queued from other devices. On Android
//! it also restores what a reinstall of the app loses: the device's identity and the record of
//! the games in shared storage.

use std::sync::Arc;
use std::time::Duration;

use plume_client::android::device_id;
use plume_client::{Config, DeviceCommand, InstallProgress, Plume, ProgressSink};
use tauri::{AppHandle, Emitter, Manager};

use crate::android;
use crate::state::AppState;

const EVERY: Duration = Duration::from_secs(30);
/// Lets the window subscribe to events before the first command starts.
const STARTUP_DELAY: Duration = Duration::from_secs(5);

/// Same events as a user-started install, plus `remote-command` when one starts or stops.
struct Events(AppHandle);

impl ProgressSink for Events {
    fn on_progress(&self, p: &InstallProgress) {
        let _ = self.0.emit("install-progress", p);
    }
    fn on_command(&self, c: &DeviceCommand) {
        let _ = self.0.emit("remote-command", c);
    }
}

/// Give this phone the id it had before a reinstall. `server` is false while none is set up.
async fn restore_identity(app: &AppHandle, plume: &Plume, server: bool) {
    let Ok(info) = android::device_info(app).await else {
        return;
    };
    let Some(id) = info.android_id.as_deref().and_then(device_id) else {
        return;
    };
    let mut config = plume.config();
    if config.device_id == id {
        return;
    }
    let changed = if server {
        plume.change_device_id(&id).await
    } else {
        config.device_id = id.clone();
        plume.set_config(config).map(|()| true)
    };
    // Offline, or commands are still open: tried again on the next pass.
    if matches!(changed, Ok(true)) {
        let _ = app.emit("device-id", id);
    }
}

/// Run `device_sync` periodically while the app is open. A user-started operation on the
/// same game wins: the command stays queued until the game is free.
pub fn spawn(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(STARTUP_DELAY).await;
        let on_android = cfg!(target_os = "android");
        loop {
            let state = app.state::<AppState>();
            if let Ok(plume) = state.plume() {
                // A phone is never its own server: the untouched default means "not set up".
                let unset =
                    on_android && plume.config().server_url == Config::default().server_url;
                if on_android {
                    restore_identity(&app, &plume, !unset).await;
                }
                if !unset {
                    let mut found = Vec::new();
                    if on_android {
                        found = plume.recover_installs().await.unwrap_or_default();
                    }
                    // Offline or an older server: try again next time.
                    let _ = plume.device_sync(Arc::new(Events(app.clone()))).await;
                    if !found.is_empty() {
                        let _ = app.emit("games-found", found);
                    }
                }
            }
            tokio::select! {
                () = tokio::time::sleep(EVERY) => {}
                () = state.sync_now.notified() => {}
            }
        }
    });
}
