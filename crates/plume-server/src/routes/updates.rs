//! Updating a game's files from the dashboard (see [`crate::updates`]).

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{AppError, AppResult};
use crate::updates::{self, Listing, StartRequest};
use crate::AppState;

#[derive(Deserialize)]
pub struct BrowseQuery {
    #[serde(default = "library")]
    root: String,
    #[serde(default)]
    path: String,
}

fn library() -> String {
    "library".into()
}

/// `GET /updates/browse?root=library|imports&path=…`.
pub async fn browse(
    State(state): State<AppState>,
    Query(q): Query<BrowseQuery>,
) -> AppResult<Json<Listing>> {
    Ok(Json(updates::browse(&state, &q.root, &q.path).await?))
}

/// `GET /updates`: what the dashboard needs for every game at once: updates running or just
/// finished, and whether updating is on.
pub async fn overview(State(state): State<AppState>) -> AppResult<Json<Value>> {
    Ok(Json(json!({
        "enabled": state.config().manage_library,
        "roots": updates::roots(&state).into_iter().map(|(n, _)| n).collect::<Vec<_>>(),
        "backup_days": state.config().updates.backup_days,
        "running": state.updates().all(),
    })))
}

/// `GET /games/{id}/update`.
pub async fn get(State(state): State<AppState>, Path(id): Path<String>) -> AppResult<Json<Value>> {
    let history = updates::history(state.db(), &id)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    Ok(Json(json!({
        "running": state.updates().progress(&id),
        "history": history,
    })))
}

/// `POST /games/{id}/update`: starts; poll `GET` for progress.
pub async fn start(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<StartRequest>,
) -> AppResult<StatusCode> {
    updates::start(&state, &id, req).await?;
    Ok(StatusCode::ACCEPTED)
}

/// `DELETE /games/{id}/update`: forget the result of a finished update.
pub async fn dismiss(State(state): State<AppState>, Path(id): Path<String>) -> StatusCode {
    state.updates().dismiss(&id);
    StatusCode::NO_CONTENT
}

pub async fn restore(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<StatusCode> {
    updates::restore(&state, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn tested(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<StatusCode> {
    updates::mark_tested(&state, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn keep(State(state): State<AppState>, Path(id): Path<String>) -> AppResult<StatusCode> {
    updates::keep_longer(&state, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn drop_backup(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<StatusCode> {
    updates::drop_backup(&state, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /updates/uploads`.
pub async fn new_upload(State(state): State<AppState>) -> AppResult<Json<Value>> {
    Ok(Json(json!({ "id": updates::new_upload(&state).await? })))
}

/// `PUT /updates/uploads/{id}/{*path}`: raw file body, any size.
pub async fn upload_file(
    State(state): State<AppState>,
    Path((id, path)): Path<(String, String)>,
    body: Body,
) -> AppResult<Json<Value>> {
    let bytes = updates::upload_file(&state, &id, &path, body).await?;
    Ok(Json(json!({ "bytes": bytes })))
}

pub async fn delete_upload(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<StatusCode> {
    updates::delete_upload(&state, &id).await?;
    Ok(StatusCode::NO_CONTENT)
}
