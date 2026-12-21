//! Background remote management: keeps this device listed on the server and, with
//! `remote_manage` on, runs the installs and uninstalls queued from other devices.

use std::sync::Arc;
use std::time::Duration;

use plume_client::{Config, DeviceCommand, InstallProgress, ProgressSink};
use tauri::{AppHandle, Emitter, Manager};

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

/// Run `device_sync` periodically while the app is open. A user-started operation on the
/// same game wins: the command stays queued until the game is free.
pub fn spawn(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(STARTUP_DELAY).await;
        loop {
            let state = app.state::<AppState>();
            if let Ok(plume) = state.plume() {
                // A phone is never its own server: the untouched default means "not set up".
                let unset = cfg!(target_os = "android")
                    && plume.config().server_url == Config::default().server_url;
                if !unset {
                    // Offline or an older server: try again next time.
                    let _ = plume.device_sync(Arc::new(Events(app.clone()))).await;
                }
            }
            tokio::select! {
                () = tokio::time::sleep(EVERY) => {}
                () = state.sync_now.notified() => {}
            }
        }
    });
}
