//! Achievement routes (`docs/CONTRACTS.md` §6.3).

use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Redirect, Response};
use axum::Json;
use plume_core::achievements::{AchievementSync, GameAchievements};
use plume_core::api::{events, HDR_DEVICE_ID};
use serde::Deserialize;
use serde_json::json;

use crate::error::{AppError, AppResult};
use crate::{achievements, db, AppState};

const MAX_ENTRIES: usize = 10_000;

async fn require_game(state: &AppState, id: &str) -> AppResult<()> {
    if db::game_exists(state.db(), id).await? {
        Ok(())
    } else {
        Err(AppError::not_found(format!("game {id} not found")))
    }
}

/// `GET /games/{id}/achievements`.
pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<GameAchievements>> {
    require_game(&state, &id).await?;
    let game = achievements::game_achievements(state.db(), &id).await?;
    Ok(Json(state.without_missing_icons(&id, game).await?))
}

/// `POST /games/{id}/achievements`: merge a client's progress, return the merged state.
pub async fn sync(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<AchievementSync>,
) -> AppResult<Json<GameAchievements>> {
    require_game(&state, &id).await?;
    let schema_len = body
        .schema
        .as_ref()
        .map_or(0, |s| s.achievements.len() + s.stats.len());
    if body.state.unlocks.len() + body.state.stats.len() > MAX_ENTRIES || schema_len > MAX_ENTRIES {
        return Err(AppError::bad_request("too many achievements or stats"));
    }
    if body
        .state
        .unlocks
        .iter()
        .map(|u| &u.key)
        .chain(body.state.stats.iter().map(|s| &s.key))
        .any(|k| k.is_empty() || k.len() > 256)
        || body.state.stats.iter().any(|s| !s.value.is_finite())
    {
        return Err(AppError::bad_request("invalid achievement or stat entry"));
    }
    let device = headers
        .get(HDR_DEVICE_ID)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let merged =
        achievements::merge_sync(state.db(), &id, &body.state, body.schema, device).await?;
    if !merged.newly_unlocked.is_empty() {
        let names: Vec<String> = merged
            .newly_unlocked
            .iter()
            .map(|k| {
                merged
                    .game
                    .schema
                    .as_ref()
                    .and_then(|s| s.achievement(k))
                    .map_or_else(|| k.clone(), |d| d.name.clone())
            })
            .collect();
        state.webhooks().fire(
            events::ACHIEVEMENT_UNLOCKED,
            json!({ "game_id": id, "keys": merged.newly_unlocked, "names": names }),
        );
    }
    Ok(Json(state.without_missing_icons(&id, merged.game).await?))
}

#[derive(Deserialize)]
pub struct IconQuery {
    #[serde(default)]
    locked: bool,
}

/// `GET /games/{id}/achievements/{key}/icon[?locked=true]`.
pub async fn icon(
    State(state): State<AppState>,
    Path((id, key)): Path<(String, String)>,
    Query(q): Query<IconQuery>,
    req: Request,
) -> AppResult<Response> {
    match state.achievement_icon(&id, &key, q.locked).await? {
        Some(Ok(path)) => {
            let mut resp = super::games::serve_file(path, req).await?;
            resp.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=86400"),
            );
            Ok(resp)
        }
        Some(Err(url)) => Ok(Redirect::temporary(&url).into_response()),
        None => Err(AppError::not_found(format!(
            "no icon for achievement {key}"
        ))),
    }
}
