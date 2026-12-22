//! Play time routes (`docs/CONTRACTS.md` §6.1).

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use plume_core::api::{events, HDR_DEVICE_ID};
use plume_core::playtime::{NowPlaying, PlaySession, Playtime, PlaytimeSummary};
use serde_json::json;

use crate::error::{AppError, AppResult};
use crate::{db, playtime, AppState};

/// Sessions accepted per request.
const MAX_SESSIONS: usize = 500;

async fn require_game(state: &AppState, id: &str) -> AppResult<()> {
    if db::game_exists(state.db(), id).await? {
        Ok(())
    } else {
        Err(AppError::not_found(format!("game {id} not found")))
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// `GET /games/{id}/playtime`.
pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<Playtime>> {
    require_game(&state, &id).await?;
    Ok(Json(playtime::playtime(state.db(), &id, now()).await?))
}

/// `POST /games/{id}/playtime/sessions`: idempotent upload of finished sessions.
pub async fn sessions(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<Vec<PlaySession>>,
) -> AppResult<Json<PlaytimeSummary>> {
    require_game(&state, &id).await?;
    if body.len() > MAX_SESSIONS {
        return Err(AppError::bad_request(format!(
            "too many sessions (max {MAX_SESSIONS})"
        )));
    }
    if body
        .iter()
        .any(|s| s.id.trim().is_empty() || s.id.len() > 64 || s.device_id.trim().is_empty())
    {
        return Err(AppError::bad_request("sessions need an id and a device_id"));
    }
    let t = now();
    let added = playtime::insert_sessions(state.db(), &id, body, t).await?;
    let summary = playtime::summary(state.db(), &id, t).await?;
    for s in &added {
        state.webhooks().fire(
            events::PLAYTIME_SESSION,
            json!({
                "game_id": id,
                "device_id": s.device_id,
                "device_name": s.device_name,
                "platform": s.platform,
                "secs": s.secs,
                "ended_at": s.ended_at,
                "total_secs": summary.total_secs,
            }),
        );
    }
    Ok(Json(summary))
}

/// `PUT /games/{id}/playtime/now`: heartbeat of a running session.
pub async fn put_now(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<NowPlaying>,
) -> AppResult<StatusCode> {
    require_game(&state, &id).await?;
    if body.device_id.trim().is_empty() || body.session_id.trim().is_empty() {
        return Err(AppError::bad_request(
            "device_id and session_id are required",
        ));
    }
    playtime::put_now_playing(state.db(), &id, &body, now()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /games/{id}/playtime/now` (device from the `x-plume-device-id` header).
pub async fn delete_now(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> AppResult<StatusCode> {
    let device = headers
        .get(HDR_DEVICE_ID)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::bad_request(format!("missing {HDR_DEVICE_ID} header")))?;
    playtime::clear_now_playing(state.db(), &id, device).await?;
    Ok(StatusCode::NO_CONTENT)
}
