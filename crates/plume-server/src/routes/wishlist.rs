//! Wishlist CRUD.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use plume_core::api::{events, NewWishlistItem, WishlistItem, WishlistPatch};
use serde_json::json;

use crate::error::{AppError, AppResult};
use crate::{db, sizes, AppState};

pub async fn list(State(state): State<AppState>) -> AppResult<Json<Vec<WishlistItem>>> {
    let rows = db::list_wishlist(state.db()).await?;
    let mut progress = db::list_progress(state.db(), chrono::Utc::now().timestamp()).await?;
    let sizes = sizes::all(state.db()).await?;
    Ok(Json(
        rows.into_iter()
            .map(|r| {
                let mut item: WishlistItem = r.into();
                item.progress = with_progress(&item, &mut progress);
                item.size = sizes.get(item.steam_appid, item.gog_id);
                item
            })
            .collect(),
    ))
}

/// The item's progress report, unless the game is already in the library.
fn with_progress(
    item: &WishlistItem,
    all: &mut std::collections::HashMap<String, plume_core::api::AcquisitionProgress>,
) -> Option<plume_core::api::AcquisitionProgress> {
    if item.status == plume_core::api::WishlistStatus::Available {
        return None;
    }
    all.remove(&db::progress_target_wishlist(item.id))
}

pub async fn create(
    State(state): State<AppState>,
    Json(new): Json<NewWishlistItem>,
) -> AppResult<(StatusCode, Json<WishlistItem>)> {
    if new.title.trim().is_empty() {
        return Err(AppError::bad_request("title must not be empty"));
    }
    let now = chrono::Utc::now().timestamp();
    let id = db::insert_wishlist(state.db(), &new, now).await?;
    let item: WishlistItem = db::get_wishlist(state.db(), id)
        .await?
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("inserted wishlist row vanished")))?
        .into();
    state.webhooks().fire(events::WISHLIST_ADDED, json!(item));
    state.sizes().wake();
    Ok((StatusCode::CREATED, Json(item)))
}

pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(patch): Json<WishlistPatch>,
) -> AppResult<Json<WishlistItem>> {
    let mut row = db::get_wishlist(state.db(), id)
        .await?
        .ok_or_else(|| AppError::not_found(format!("wishlist item {id} not found")))?;
    if let Some(title) = patch.title {
        if title.trim().is_empty() {
            return Err(AppError::bad_request("title must not be empty"));
        }
        row.title = title.trim().to_string();
    }
    if let Some(status) = patch.status {
        row.status = status.as_str().to_string();
    }
    if let Some(game_id) = patch.game_id {
        row.game_id = Some(game_id).filter(|g| !g.is_empty());
    }
    if let Some(notes) = patch.notes {
        row.notes = Some(notes).filter(|n| !n.is_empty());
    }
    row.updated_at = chrono::Utc::now().timestamp();
    db::update_wishlist(state.db(), &row).await?;
    let item: WishlistItem = row.into();
    state.webhooks().fire(events::WISHLIST_UPDATED, json!(item));
    Ok(Json(item))
}

pub async fn remove(State(state): State<AppState>, Path(id): Path<i64>) -> AppResult<StatusCode> {
    let row = db::get_wishlist(state.db(), id)
        .await?
        .ok_or_else(|| AppError::not_found(format!("wishlist item {id} not found")))?;
    db::delete_wishlist(state.db(), id).await?;
    let item: WishlistItem = row.into();
    state.webhooks().fire(events::WISHLIST_REMOVED, json!(item));
    Ok(StatusCode::NO_CONTENT)
}
