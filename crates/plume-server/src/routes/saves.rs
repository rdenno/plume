//! Save-sync routes.

use std::path::Path as FsPath;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use plume_core::api::{
    events, SaveRevision, SaveUploadResponse, HDR_DEVICE_ID, HDR_DEVICE_NAME, HDR_FORCE,
    HDR_PARENT_REV, HDR_REVISION,
};
use plume_core::bundle::inspect_bundle;
use serde_json::json;

use crate::db::{self, SaveRow};
use crate::error::{AppError, AppResult};
use crate::AppState;

async fn require_game(state: &AppState, id: &str) -> AppResult<()> {
    if db::game_exists(state.db(), id).await? {
        Ok(())
    } else {
        Err(AppError::not_found(format!("game {id} not found")))
    }
}

pub async fn history(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<Vec<SaveRevision>>> {
    require_game(&state, &id).await?;
    let rows = db::save_history(state.db(), &id).await?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

pub async fn latest(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<SaveRevision>> {
    require_game(&state, &id).await?;
    let head = db::save_head(state.db(), &id)
        .await?
        .ok_or(AppError::NoSaves)?;
    Ok(Json(head.into()))
}

/// `POST /games/{id}/saves/{rev}/restore`: make an earlier save the current one. Nothing is
/// deleted: the save it replaces stays in the history. Devices get it on their next sync.
pub async fn restore(
    State(state): State<AppState>,
    Path((id, rev)): Path<(String, String)>,
) -> AppResult<Json<SaveRevision>> {
    require_game(&state, &id).await?;
    let _guard = state.save_lock().lock().await;
    let row = db::save_revision(state.db(), &id, &rev)
        .await?
        .ok_or_else(|| AppError::not_found(format!("revision {rev} of {id} not found")))?;
    if !state.blob_path(&row.blob_path).is_file() {
        return Err(AppError::not_found(format!(
            "the files of revision {rev} are missing on the server"
        )));
    }
    db::set_save_head(state.db(), &id, &rev).await?;
    tracing::info!(game = %id, revision = %rev, "save restored");
    let rev: SaveRevision = row.into();
    state.webhooks().fire(
        events::SAVE_UPLOADED,
        json!({ "game_id": id, "revision": rev, "status": "restored" }),
    );
    Ok(Json(rev))
}

pub async fn download(
    State(state): State<AppState>,
    Path((id, rev)): Path<(String, String)>,
) -> AppResult<Response> {
    let row = db::save_revision(state.db(), &id, &rev)
        .await?
        .ok_or_else(|| AppError::not_found(format!("revision {rev} of {id} not found")))?;
    let bytes = tokio::fs::read(state.blob_path(&row.blob_path))
        .await
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                AppError::not_found(format!("blob for revision {rev} is missing"))
            }
            _ => e.into(),
        })?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/zstd".to_string()),
            (header::CONTENT_LENGTH, bytes.len().to_string()),
        ],
        bytes,
    )
        .into_response())
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> AppResult<Option<&'a str>> {
    match headers.get(name) {
        None => Ok(None),
        Some(v) => v
            .to_str()
            .map(|s| Some(s.trim()))
            .map_err(|_| AppError::bad_request(format!("header {name} is not valid text"))),
    }
}

/// Write `bytes` to `dest` atomically (temp file in the same directory + rename).
async fn write_atomic(dest: &FsPath, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let tmp = dest.with_extension(format!("tmp-{}", std::process::id()));
    let res = async {
        tokio::fs::write(&tmp, bytes).await?;
        tokio::fs::rename(&tmp, dest).await
    }
    .await;
    if res.is_err() {
        let _ = tokio::fs::remove_file(&tmp).await;
    }
    res
}

pub async fn upload(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> AppResult<Response> {
    require_game(&state, &id).await?;
    let max = state.config().max_save_bytes;

    let device_id = header_str(&headers, HDR_DEVICE_ID)?
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::bad_request(format!("missing {HDR_DEVICE_ID} header")))?
        .to_string();
    let device_name = header_str(&headers, HDR_DEVICE_NAME)?
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let parent = header_str(&headers, HDR_PARENT_REV)?
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let claimed = header_str(&headers, HDR_REVISION)?
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let force = header_str(&headers, HDR_FORCE)?.is_some_and(|v| v.eq_ignore_ascii_case("true"));

    let limit = usize::try_from(max).unwrap_or(usize::MAX);
    let bytes = axum::body::to_bytes(body, limit)
        .await
        .map_err(|_| AppError::PayloadTooLarge(format!("save bundle exceeds {max} bytes")))?;

    // 1. validate the bundle (CPU heavy: decompress + hash).
    let data = bytes.clone();
    let info = tokio::task::spawn_blocking(move || inspect_bundle(&data, max))
        .await
        .map_err(|e| AppError::Internal(e.into()))??;
    if let Some(claimed) = claimed {
        if claimed != info.revision {
            return Err(AppError::RevisionMismatch {
                claimed,
                actual: info.revision,
            });
        }
    }
    let revision = info.revision.clone();

    // Uploads for the same game must not interleave between the head check and the write.
    let _guard = state.save_lock().lock().await;
    let head = db::save_head(state.db(), &id).await?;

    // 2. unchanged
    if let Some(head) = &head {
        if head.revision_id == revision {
            return Ok(Json(SaveUploadResponse {
                status: "unchanged".into(),
                revision: head.clone().into(),
            })
            .into_response());
        }
    }

    // 3. conflict check
    if !force {
        let head_rev = head.as_ref().map(|h| h.revision_id.as_str());
        if parent.as_deref() != head_rev {
            return Err(AppError::Conflict(head.map(|h| Box::new(h.into()))));
        }
    }

    // 4. restore or create
    if let Some(existing) = db::save_revision(state.db(), &id, &revision).await? {
        db::set_save_head(state.db(), &id, &revision).await?;
        prune(&state, &id, &revision).await;
        let rev: SaveRevision = existing.into();
        state.webhooks().fire(
            events::SAVE_UPLOADED,
            json!({ "game_id": id, "revision": rev, "status": "restored" }),
        );
        return Ok(Json(SaveUploadResponse {
            status: "restored".into(),
            revision: rev,
        })
        .into_response());
    }

    let rel = format!("saves/{id}/{revision}.tar.zst");
    write_atomic(&state.blob_path(&rel), &bytes).await?;
    let row = SaveRow {
        game_id: id.clone(),
        revision_id: revision.clone(),
        parent_rev: parent,
        device_id,
        device_name,
        created_at: chrono::Utc::now().timestamp(),
        blob_path: rel,
        size_bytes: bytes.len() as i64,
        content_size: info.content_size as i64,
        file_count: info.files.len() as i64,
    };
    db::insert_save(state.db(), &row).await?;
    db::set_save_head(state.db(), &id, &revision).await?;
    prune(&state, &id, &revision).await;
    tracing::info!(game = %id, %revision, device = %row.device_id, "save uploaded");
    let rev: SaveRevision = row.into();
    state.webhooks().fire(
        events::SAVE_UPLOADED,
        json!({ "game_id": id, "revision": rev, "status": "created" }),
    );
    Ok((
        StatusCode::CREATED,
        Json(SaveUploadResponse {
            status: "created".into(),
            revision: rev,
        }),
    )
        .into_response())
}

/// Drop revisions beyond the retention limit (never the head). Failures only log.
async fn prune(state: &AppState, game_id: &str, head: &str) {
    let keep = state.config().save_retention.max(1);
    let history = match db::save_history(state.db(), game_id).await {
        Ok(h) => h,
        Err(e) => {
            tracing::warn!(error = %e, "listing saves for pruning failed");
            return;
        }
    };
    let mut kept = 0usize;
    for row in history {
        if row.revision_id == head {
            kept += 1;
            continue;
        }
        if kept < keep {
            kept += 1;
            continue;
        }
        if let Err(e) = db::delete_save(state.db(), game_id, &row.revision_id).await {
            tracing::warn!(error = %e, "pruning save row failed");
            continue;
        }
        if let Err(e) = tokio::fs::remove_file(state.blob_path(&row.blob_path)).await {
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(error = %e, "removing pruned save blob failed");
            }
        }
        tracing::debug!(game = %game_id, revision = %row.revision_id, "pruned save revision");
    }
}
