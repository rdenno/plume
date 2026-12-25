//! Library routes: listing, manifests, file and cover downloads, rescans.

use axum::extract::{Path, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use plume_core::api::{DetectedSavePaths, GameInfo, ScanReport};
use plume_core::manifest::{normalize_rel_path, safe_join, GameManifest};
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::error::{AppError, AppResult};
use crate::{db, gameinfo, AppState};

pub async fn list(State(state): State<AppState>) -> AppResult<Json<Vec<GameInfo>>> {
    Ok(Json(gameinfo::list(&state).await?))
}

pub async fn get_one(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<GameInfo>> {
    let info = gameinfo::get(&state, &id)
        .await?
        .ok_or_else(|| AppError::not_found(format!("game {id} not found")))?;
    Ok(Json(info))
}

pub async fn manifest(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<GameManifest>> {
    let game = db::get_game(state.db(), &id)
        .await?
        .ok_or_else(|| AppError::not_found(format!("game {id} not found")))?;
    if game.save_only {
        return Err(save_only_refusal(&game.title));
    }
    state.ensure_ready(&id).await?;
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
    if db::game_exists(state.db(), &id).await? {
        state.ensure_ready(&id).await?;
    }
    if !db::manifest_has_path(state.db(), &id, &rel).await? {
        return Err(AppError::not_found(format!("{rel} not found in game {id}")));
    }
    let root = state.game_root(&id).await?;
    let abs = safe_join(&root, &rel)?;
    serve_file(abs, req).await
}

pub async fn cover(
    State(state): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> AppResult<Response> {
    art_of(state, id, "cover", req).await
}

pub async fn art(
    State(state): State<AppState>,
    Path((id, kind)): Path<(String, String)>,
    req: Request,
) -> AppResult<Response> {
    art_of(state, id, &kind, req).await
}

async fn art_of(state: AppState, id: String, kind: &str, req: Request) -> AppResult<Response> {
    let path = gameinfo::art_path(&state, &id, kind)
        .await?
        .ok_or_else(|| AppError::not_found(format!("game {id} has no {kind} art")))?;
    let mut resp = serve_file(path, req).await?;
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=86400"),
    );
    Ok(resp)
}

/// `POST /games/{id}/save-paths/detected`.
pub async fn detected_paths(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<DetectedSavePaths>,
) -> AppResult<StatusCode> {
    if !db::game_exists(state.db(), &id).await? {
        return Err(AppError::not_found(format!("game {id} not found")));
    }
    if body.templates.len() > 64 {
        return Err(AppError::bad_request("too many templates (max 64)"));
    }
    let mut cleaned = Vec::new();
    for t in &body.templates {
        let t = t.trim();
        validate_template(t).map_err(AppError::BadRequest)?;
        if !cleaned.iter().any(|c| c == t) {
            cleaned.push(t.to_string());
        }
    }
    let platform = body.platform.as_str();
    if cleaned.is_empty() {
        db::delete_detected(state.db(), &id, platform).await?;
    } else {
        let json = serde_json::to_string(&cleaned).map_err(anyhow::Error::from)?;
        db::put_detected(
            state.db(),
            &id,
            platform,
            &json,
            chrono::Utc::now().timestamp(),
        )
        .await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Templates must start with a known placeholder and may not climb out with `..`.
pub fn validate_template(t: &str) -> Result<(), String> {
    const OK: [&str; 3] = ["<base>", "<home>", "<win"];
    let known = OK.iter().any(|p| t.starts_with(p)) || t.starts_with("<xdg");
    if t.is_empty() || t.len() > 1024 || !known {
        return Err(format!(
            "invalid save path template {t:?}: must start with <base>, <home>, <win*> or <xdg*>"
        ));
    }
    if t.replace('\\', "/").split('/').any(|c| c == "..") || t.contains("..") {
        return Err(format!("invalid save path template {t:?}: contains .."));
    }
    Ok(())
}

pub(crate) async fn serve_file(abs: std::path::PathBuf, req: Request) -> AppResult<Response> {
    let resp = ServeFile::new(abs)
        .oneshot(req)
        .await
        .map_err(|e| -> AppError { match e {} })?;
    Ok(resp.into_response())
}

pub async fn scan(State(state): State<AppState>) -> AppResult<Json<ScanReport>> {
    Ok(Json(state.scan().await?))
}

/// `DELETE /games/{id}`: delete the game from the library (needs `manage_library`); answers
/// with the rescan that followed. A save-only game is only forgotten (it has no files).
pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<ScanReport>> {
    if db::get_game(state.db(), &id)
        .await?
        .is_some_and(|g| g.save_only)
    {
        super::save_only::remove(&state, &id).await?;
        return Ok(Json(ScanReport {
            removed: vec![id],
            ..Default::default()
        }));
    }
    Ok(Json(crate::library_admin::delete_game(&state, &id).await?))
}

/// `409 invalid_state` for anything that needs the files of a save-only game.
pub(crate) fn save_only_refusal(title: &str) -> AppError {
    AppError::InvalidState(format!(
        "{title} is a save-only game: Plume keeps its saves, but has no files to install"
    ))
}

/// `POST /games/{id}/compat/refresh`: look the game's ProtonDB / Steam Deck rating up now.
pub async fn compat_refresh(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<plume_core::api::LinuxCompat>> {
    let info = crate::gameinfo::get(&state, &id)
        .await?
        .ok_or_else(|| AppError::not_found(format!("game {id} not found")))?;
    let appid = info
        .meta
        .steam_appid
        .ok_or_else(|| AppError::bad_request("this game has no Steam app id"))?;
    let c = state
        .refresh_compat(appid)
        .await
        .map_err(AppError::Internal)?;
    Ok(Json(c))
}
