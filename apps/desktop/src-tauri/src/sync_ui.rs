//! Bridges `plume_client::SyncUi` to the frontend via events + oneshot channels.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use async_trait::async_trait;

use plume_client::{AchievementNotice, ConflictInfo, Plume, SyncOutcome, SyncUi};
use plume_core::sync::ConflictChoice;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::oneshot;

use crate::state::{AppState, PromptAnswer};

#[derive(Serialize, Clone)]
struct ConflictEvent<'a> {
    request_id: &'a str,
    conflict: &'a ConflictInfo,
}

#[derive(Serialize, Clone)]
struct OfflineEvent<'a> {
    request_id: &'a str,
    game_id: &'a str,
    title: &'a str,
}

#[derive(Serialize, Clone)]
struct StatusEvent<'a> {
    game_id: &'a str,
    message: &'a str,
}

pub struct TauriSyncUi {
    app: AppHandle,
}

impl TauriSyncUi {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }

    /// Registers a pending prompt and returns its id plus the receiver.
    fn register(&self) -> (String, oneshot::Receiver<PromptAnswer>) {
        let state = self.app.state::<AppState>();
        let id = format!("req-{}", state.request_seq.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = oneshot::channel();
        state
            .pending
            .lock()
            .expect("pending lock")
            .insert(id.clone(), tx);
        (id, rx)
    }

    fn forget(&self, id: &str) {
        self.app
            .state::<AppState>()
            .pending
            .lock()
            .expect("pending lock")
            .remove(id);
    }
}

#[async_trait::async_trait]
impl SyncUi for TauriSyncUi {
    async fn confirm_offline(&self, game_id: &str, title: &str) -> bool {
        let (id, rx) = self.register();
        let payload = OfflineEvent {
            request_id: &id,
            game_id,
            title,
        };
        if self.app.emit("sync-offline", payload).is_err() {
            self.forget(&id);
            return false;
        }
        matches!(rx.await, Ok(PromptAnswer::Offline(true)))
    }

    async fn resolve_conflict(&self, conflict: &ConflictInfo) -> ConflictChoice {
        let (id, rx) = self.register();
        let payload = ConflictEvent {
            request_id: &id,
            conflict,
        };
        if self.app.emit("sync-conflict", payload).is_err() {
            self.forget(&id);
            return ConflictChoice::Cancel;
        }
        match rx.await {
            Ok(PromptAnswer::Conflict(c)) => c,
            _ => ConflictChoice::Cancel,
        }
    }

    fn on_status(&self, game_id: &str, message: &str) {
        let _ = self
            .app
            .emit("sync-status", StatusEvent { game_id, message });
    }

    fn on_achievement(&self, notice: &AchievementNotice) {
        let _ = self.app.emit("achievement-unlocked", notice);
    }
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

/// Saves changed since the last sync (offline play, a failed upload, or on Android a game run
/// in another app) must be in the cloud before an update, verify or uninstall touches the game
/// folder. Conflicts are asked about here; anything else that stops the upload is an error.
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
