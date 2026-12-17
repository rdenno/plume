//! Launch target routes: candidates, pin, unpin (`docs/CONTRACTS.md` §5.2).

use axum::extract::{Path, State};
use axum::Json;
use plume_core::api::{GameInfo, LaunchCandidate, LaunchPin};
use plume_core::manifest::normalize_rel_path;
use plume_core::meta::Platform;

use crate::error::{AppError, AppResult};
use crate::launch::{self, PinRow};
use crate::{db, gameinfo, AppState};

async fn require_game(state: &AppState, id: &str) -> AppResult<()> {
    if db::game_exists(state.db(), id).await? {
        Ok(())
    } else {
        Err(AppError::not_found(format!("game {id} not found")))
    }
}

async fn info(state: &AppState, id: &str) -> AppResult<Json<GameInfo>> {
    let info = gameinfo::get(state, id)
        .await?
        .ok_or_else(|| AppError::not_found(format!("game {id} not found")))?;
    Ok(Json(info))
}

fn parse_platform(s: &str) -> AppResult<Platform> {
    match s {
        "windows" => Ok(Platform::Windows),
        "linux" => Ok(Platform::Linux),
        "macos" => Ok(Platform::Macos),
        other => Err(AppError::bad_request(format!(
            "unknown platform {other:?} (windows, linux or macos)"
        ))),
    }
}

/// `GET /games/{id}/launch/candidates`, best first.
pub async fn candidates(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<Vec<LaunchCandidate>>> {
    require_game(&state, &id).await?;
    let row = launch::get_launch_row(state.db(), &id).await?;
    let mut c = row.map(|r| r.candidates()).unwrap_or_default();
    c.sort_by(|a, b| b.score.total_cmp(&a.score));
    Ok(Json(c))
}

/// `POST /games/{id}/launch`: the executable must be part of the game's manifest.
pub async fn pin(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<LaunchPin>,
) -> AppResult<Json<GameInfo>> {
    require_game(&state, &id).await?;
    let exe = normalize_rel_path(&body.exe)
        .map_err(|_| AppError::bad_request(format!("invalid executable path {:?}", body.exe)))?;
    if !db::manifest_has_path(state.db(), &id, &exe).await? {
        return Err(AppError::bad_request(format!(
            "{exe} is not a file of game {id}"
        )));
    }
    let working_dir = match body.working_dir.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(w) => Some(
            normalize_rel_path(w.trim_end_matches('/'))
                .map_err(|_| AppError::bad_request(format!("invalid working directory {w:?}")))?,
        ),
    };
    if body.args.len() > 64 || body.args.iter().any(|a| a.len() > 4096) {
        return Err(AppError::bad_request("too many or too long arguments"));
    }
    launch::put_pin(
        state.db(),
        &PinRow {
            game_id: id.clone(),
            platform: body.platform.as_str().to_string(),
            exe,
            args_json: serde_json::to_string(&body.args).map_err(anyhow::Error::from)?,
            working_dir,
        },
    )
    .await?;
    info(&state, &id).await
}

/// `DELETE /games/{id}/launch/{platform}`.
pub async fn unpin(
    State(state): State<AppState>,
    Path((id, platform)): Path<(String, String)>,
) -> AppResult<Json<GameInfo>> {
    require_game(&state, &id).await?;
    let platform = parse_platform(&platform)?;
    launch::delete_pin(state.db(), &id, platform.as_str()).await?;
    info(&state, &id).await
}
