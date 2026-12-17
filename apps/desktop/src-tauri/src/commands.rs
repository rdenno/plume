//! Tauri commands wrapping the `plume-client` facade. Errors are mapped to `String`.

use std::sync::Arc;

use base64::Engine;
use plume_client::{
    Config, GameView, InstallProgress, PlayOptions, PlayReport, Plume, ProgressSink, SyncOutcome,
};
use plume_core::api::{NewWishlistItem, SaveRevision, ScanReport, ServerInfo, WishlistItem};
use plume_core::sync::ConflictChoice;
use tauri::{AppHandle, Emitter, State};

use crate::state::{AppState, PromptAnswer};
use crate::sync_ui::TauriSyncUi;

type CmdResult<T> = Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

struct EmitProgress(AppHandle);

impl ProgressSink for EmitProgress {
    fn on_progress(&self, p: &InstallProgress) {
        let _ = self.0.emit("install-progress", p);
    }
}

#[tauri::command]
pub async fn get_config(state: State<'_, AppState>) -> CmdResult<Config> {
    Ok(state.plume()?.config())
}

/// Persists the config, then verifies the server connection. The config is saved even when
/// the connection test fails (the error is returned so the UI can show it).
#[tauri::command]
pub async fn save_config(state: State<'_, AppState>, config: Config) -> CmdResult<ServerInfo> {
    let plume = state.plume()?;
    plume.set_config(config).map_err(err)?;
    state.covers.lock().map_err(err)?.clear();
    plume
        .server_info()
        .await
        .map_err(|e| format!("Settings saved, but the server connection failed: {e}"))
}

/// Tests a candidate config without saving it.
#[tauri::command]
pub async fn test_connection(config: Config) -> CmdResult<ServerInfo> {
    Plume::new(config)
        .map_err(err)?
        .server_info()
        .await
        .map_err(err)
}

#[tauri::command]
pub async fn server_info(state: State<'_, AppState>) -> CmdResult<ServerInfo> {
    state.plume()?.server_info().await.map_err(err)
}

#[tauri::command]
pub async fn list_games(state: State<'_, AppState>) -> CmdResult<Vec<GameView>> {
    state.plume()?.list_games().await.map_err(err)
}

#[tauri::command]
pub async fn game(state: State<'_, AppState>, id: String) -> CmdResult<GameView> {
    state.plume()?.game(&id).await.map_err(err)
}

#[tauri::command]
pub async fn install(app: AppHandle, state: State<'_, AppState>, id: String) -> CmdResult<()> {
    let sink = Arc::new(EmitProgress(app));
    state.plume()?.install(&id, sink).await.map_err(err)?;
    Ok(())
}

#[tauri::command]
pub async fn verify(app: AppHandle, state: State<'_, AppState>, id: String) -> CmdResult<()> {
    let sink = Arc::new(EmitProgress(app));
    state.plume()?.verify(&id, sink).await.map_err(err)?;
    Ok(())
}

#[tauri::command]
pub async fn uninstall(
    state: State<'_, AppState>,
    id: String,
    remove_prefix: bool,
) -> CmdResult<()> {
    state
        .plume()?
        .uninstall(&id, remove_prefix)
        .await
        .map_err(err)
}

#[tauri::command]
pub async fn play(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    skip_sync: bool,
) -> CmdResult<PlayReport> {
    let ui = Arc::new(TauriSyncUi::new(app));
    let opts = PlayOptions {
        skip_sync,
        dry_run: false,
    };
    state.plume()?.play(&id, ui, opts).await.map_err(err)
}

#[tauri::command]
pub async fn sync_saves(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> CmdResult<SyncOutcome> {
    let ui = Arc::new(TauriSyncUi::new(app));
    state.plume()?.sync_saves(&id, ui).await.map_err(err)
}

#[tauri::command]
pub async fn save_history(state: State<'_, AppState>, id: String) -> CmdResult<Vec<SaveRevision>> {
    state.plume()?.save_history(&id).await.map_err(err)
}

/// Returns the cover as a `data:` URL (cached in memory), or `None` if the game has none.
#[tauri::command]
pub async fn cover(state: State<'_, AppState>, id: String) -> CmdResult<Option<String>> {
    if let Some(hit) = state.covers.lock().map_err(err)?.get(&id) {
        return Ok(Some(hit.clone()));
    }
    let Some((content_type, bytes)) = state.plume()?.cover(&id).await.map_err(err)? else {
        return Ok(None);
    };
    let url = format!(
        "data:{content_type};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    );
    state.covers.lock().map_err(err)?.insert(id, url.clone());
    Ok(Some(url))
}

#[tauri::command]
pub async fn wishlist(state: State<'_, AppState>) -> CmdResult<Vec<WishlistItem>> {
    state.plume()?.wishlist().await.map_err(err)
}

#[tauri::command]
pub async fn wishlist_add(
    state: State<'_, AppState>,
    item: NewWishlistItem,
) -> CmdResult<WishlistItem> {
    state.plume()?.wishlist_add(item).await.map_err(err)
}

#[tauri::command]
pub async fn wishlist_remove(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    state.plume()?.wishlist_remove(id).await.map_err(err)
}

#[tauri::command]
pub async fn scan_library(state: State<'_, AppState>) -> CmdResult<ScanReport> {
    state.plume()?.scan_library().await.map_err(err)
}

/// Answers a pending `sync-conflict` (`keep_local` | `use_cloud` | `cancel`) or
/// `sync-offline` (`launch` | `abort`) prompt.
#[tauri::command]
pub async fn resolve_sync_prompt(
    state: State<'_, AppState>,
    request_id: String,
    choice: String,
) -> CmdResult<()> {
    let answer = match choice.as_str() {
        "keep_local" => PromptAnswer::Conflict(ConflictChoice::KeepLocal),
        "use_cloud" => PromptAnswer::Conflict(ConflictChoice::UseCloud),
        "cancel" => PromptAnswer::Conflict(ConflictChoice::Cancel),
        "launch" => PromptAnswer::Offline(true),
        "abort" => PromptAnswer::Offline(false),
        other => return Err(format!("unknown choice: {other}")),
    };
    let tx = state
        .pending
        .lock()
        .map_err(err)?
        .remove(&request_id)
        .ok_or_else(|| format!("no pending prompt with id {request_id}"))?;
    // The receiver may have been dropped (play aborted); that's fine.
    let _ = tx.send(answer);
    Ok(())
}
