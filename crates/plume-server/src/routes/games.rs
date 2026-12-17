//! Library routes: listing, manifests, file and cover downloads, rescans.

use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use plume_core::api::{GameInfo, SaveRevision, ScanReport};
use plume_core::manifest::{normalize_rel_path, safe_join, GameManifest};
use plume_core::meta::META_DIR;
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::error::{AppError, AppResult};
use crate::{db, AppState};

pub async fn list(State(state): State<AppState>) -> AppResult<Json<Vec<GameInfo>>> {
    let rows = db::list_games(state.db()).await?;
    let mut heads: HashMap<String, SaveRevision> = db::all_save_heads(state.db())
        .await?
        .into_iter()
        .map(|r| (r.game_id.clone(), r.into()))
        .collect();
    let games = rows
        .into_iter()
        .map(|row| {
            let head = heads.remove(&row.id);
            row.into_info(head)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(games))
}

pub async fn get_one(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<GameInfo>> {
    let row = db::get_game(state.db(), &id)
        .await?
        .ok_or_else(|| AppError::not_found(format!("game {id} not found")))?;
    let head = db::save_head(state.db(), &id).await?.map(Into::into);
    Ok(Json(row.into_info(head)?))
}

pub async fn manifest(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<GameManifest>> {
    let json = db::get_manifest_json(state.db(), &id)
        .await?
        .ok_or_else(|| AppError::not_found(format!("game {id} not found")))?;
    let manifest = serde_json::from_str(&json).map_err(|e| {
        AppError::Internal(anyhow::Error::new(e).context("decoding stored manifest"))
    })?;
    Ok(Json(manifest))
}

/// Serve a game file. Only paths present in the stored manifest are served, so nothing outside
/// the game directory (or reserved metadata) can be reached.
pub async fn file(
    State(state): State<AppState>,
    Path((id, path)): Path<(String, String)>,
    req: Request,
) -> AppResult<Response> {
    let rel = normalize_rel_path(&path)
        .map_err(|_| AppError::bad_request(format!("invalid file path {path:?}")))?;
    if !db::manifest_has_path(state.db(), &id, &rel).await? {
        return Err(AppError::not_found(format!("{rel} not found in game {id}")));
    }
    let root = state.config().library_dir.join(&id);
    let abs = safe_join(&root, &rel)?;
    serve_file(abs, req).await
}

pub async fn cover(
    State(state): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> AppResult<Response> {
    let name = db::cover_file(state.db(), &id)
        .await?
        .ok_or_else(|| AppError::not_found(format!("game {id} has no cover")))?;
    let abs = state
        .config()
        .library_dir
        .join(&id)
        .join(META_DIR)
        .join(name);
    serve_file(abs, req).await
}

async fn serve_file(abs: std::path::PathBuf, req: Request) -> AppResult<Response> {
    let resp = ServeFile::new(abs)
        .oneshot(req)
        .await
        .map_err(|e| -> AppError { match e {} })?;
    Ok(resp.into_response())
}

pub async fn scan(State(state): State<AppState>) -> AppResult<Json<ScanReport>> {
    Ok(Json(state.scan().await?))
}
