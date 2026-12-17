//! Metadata routes: search, pin a match, refresh.

use axum::extract::{Path, Query, State};
use axum::Json;
use plume_core::api::{GameInfo, MetadataCandidate, MetadataMatchRequest};
use serde::Deserialize;

use crate::error::{AppError, AppResult};
use crate::{db, gameinfo, AppState};

#[derive(Deserialize)]
pub struct SearchParams {
    #[serde(default)]
    q: String,
}

fn require_enabled(state: &AppState) -> AppResult<()> {
    let m = &state.config().metadata;
    if !m.enabled || !(m.steam || m.igdb_configured()) {
        return Err(AppError::bad_request(
            "online metadata is disabled on this server",
        ));
    }
    Ok(())
}

async fn info(state: &AppState, id: &str) -> AppResult<Json<GameInfo>> {
    gameinfo::get(state, id)
        .await?
        .map(Json)
        .ok_or_else(|| AppError::not_found(format!("game {id} not found")))
}

pub async fn search(
    State(state): State<AppState>,
    Query(p): Query<SearchParams>,
) -> AppResult<Json<Vec<MetadataCandidate>>> {
    require_enabled(&state)?;
    let q = p.q.trim();
    if q.is_empty() {
        return Err(AppError::bad_request("missing search query ?q="));
    }
    Ok(Json(state.providers().search(q, 8).await?))
}

pub async fn match_game(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<MetadataMatchRequest>,
) -> AppResult<Json<GameInfo>> {
    require_enabled(&state)?;
    if !db::game_exists(state.db(), &id).await? {
        return Err(AppError::not_found(format!("game {id} not found")));
    }
    let search = req
        .search
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let given = [
        req.igdb_id.is_some(),
        req.steam_appid.is_some(),
        search.is_some(),
    ];
    if given.iter().filter(|g| **g).count() != 1 {
        return Err(AppError::bad_request(
            "give exactly one of igdb_id, steam_appid or search",
        ));
    }
    match state
        .pin_metadata(&id, req.igdb_id, req.steam_appid, search)
        .await?
    {
        Some(_) => info(&state, &id).await,
        None => Err(AppError::not_found("no metadata found for that match")),
    }
}

pub async fn refresh(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<GameInfo>> {
    require_enabled(&state)?;
    if !db::game_exists(state.db(), &id).await? {
        return Err(AppError::not_found(format!("game {id} not found")));
    }
    state.enrich_now(&id).await?;
    info(&state, &id).await
}
