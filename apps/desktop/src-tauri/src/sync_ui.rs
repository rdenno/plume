//! Bridges `plume_client::SyncUi` to the frontend via events + oneshot channels.

use std::sync::atomic::Ordering;

use plume_client::{AchievementNotice, ConflictInfo, SyncUi};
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
