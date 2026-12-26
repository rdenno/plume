//! Picking a game's art: offered images, an image URL, an uploaded file, or back to the
//! default. Picks are kept on the server ([`crate::art_choice`]), so all devices show them.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::Json;
use plume_core::api::{ArtChoice, ArtOption, GameInfo};

use crate::error::{AppError, AppResult};
use crate::{art_choice, gameinfo, AppState};

async fn info(state: &AppState, id: &str) -> AppResult<GameInfo> {
    gameinfo::get(state, id)
        .await?
        .ok_or_else(|| AppError::not_found(format!("game {id} not found")))
}

/// `GET /games/{id}/art/{kind}/options`.
pub async fn options(
    State(state): State<AppState>,
    Path((id, kind)): Path<(String, String)>,
) -> AppResult<Json<Vec<ArtOption>>> {
    let g = info(&state, &id).await?;
    art_choice::options(&state, &g, &kind)
        .await
        .map(Json)
        .map_err(|e| AppError::bad_request(format!("{e:#}")))
}

/// `PUT /games/{id}/art/{kind}` with `{"url": ...}`: use that image.
pub async fn choose(
    State(state): State<AppState>,
    Path((id, kind)): Path<(String, String)>,
    Json(body): Json<ArtChoice>,
) -> AppResult<Json<GameInfo>> {
    info(&state, &id).await?;
    art_choice::set_url(&state, &id, &kind, &body.url)
        .await
        .map_err(|e| AppError::bad_request(format!("{e:#}")))?;
    info(&state, &id).await.map(Json)
}

/// `POST /games/{id}/art/{kind}` with the image file as the body.
pub async fn upload(
    State(state): State<AppState>,
    Path((id, kind)): Path<(String, String)>,
    body: Bytes,
) -> AppResult<Json<GameInfo>> {
    info(&state, &id).await?;
    art_choice::set(&state, &id, &kind, &body, None)
        .map_err(|e| AppError::bad_request(format!("{e:#}")))?;
    info(&state, &id).await.map(Json)
}

/// `DELETE /games/{id}/art/{kind}`: back to the art Plume picks itself.
pub async fn reset(
    State(state): State<AppState>,
    Path((id, kind)): Path<(String, String)>,
) -> AppResult<Json<GameInfo>> {
    info(&state, &id).await?;
    art_choice::reset(&state, &id, &kind).map_err(|e| AppError::bad_request(format!("{e:#}")))?;
    info(&state, &id).await.map(Json)
}
