//! `/api/v1/discover…`: store browsing.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use plume_core::api::{
    events, BrowsePage, BrowseQuery, DiscoverCategory, DiscoverDetail, DiscoverHome,
    NewWishlistItem, WishlistItem,
};
use serde_json::json;

use crate::discover::annotate::Annotator;
use crate::discover::cache::NotFound;
use crate::discover::{self, BadRequest, Discover};
use crate::error::{AppError, AppResult};
use crate::{db, sizes, AppState};

fn service(state: &AppState) -> AppResult<&Arc<Discover>> {
    state
        .discover()
        .ok_or_else(|| AppError::bad_request("discover is disabled"))
}

fn map_err(e: anyhow::Error) -> AppError {
    if let Some(n) = e.downcast_ref::<NotFound>() {
        return AppError::NotFound(n.0.clone());
    }
    if let Some(b) = e.downcast_ref::<BadRequest>() {
        return AppError::BadRequest(b.0.clone());
    }
    AppError::Internal(e.context("Discover providers unavailable"))
}

pub async fn home(State(state): State<AppState>) -> AppResult<Json<DiscoverHome>> {
    let ann = Annotator::load(state.db(), state.enrichment_active()).await?;
    let mut home = service(&state)?.home(&ann).await.map_err(map_err)?;
    let sizes = sizes::all(state.db()).await?;
    for s in &mut home.sections {
        sizes.apply(&mut s.items);
    }
    Ok(Json(home))
}

pub async fn browse(
    State(state): State<AppState>,
    Query(q): Query<BrowseQuery>,
) -> AppResult<Json<BrowsePage>> {
    let mut page = service(&state)?.browse(&q).await.map_err(map_err)?;
    let ann = Annotator::load(state.db(), state.enrichment_active()).await?;
    let searching = q.q.as_deref().is_some_and(|s| !s.trim().is_empty());
    discover::annotate_page(&ann, &mut page, searching);
    sizes::all(state.db()).await?.apply(&mut page.items);
    Ok(Json(page))
}

pub async fn categories(State(state): State<AppState>) -> AppResult<Json<Vec<DiscoverCategory>>> {
    Ok(Json(service(&state)?.categories().await.map_err(map_err)?))
}

pub async fn item(
    State(state): State<AppState>,
    Path(key): Path<String>,
) -> AppResult<Json<DiscoverDetail>> {
    let mut d = service(&state)?.detail(&key).await.map_err(map_err)?;
    let ann = Annotator::load(state.db(), state.enrichment_active()).await?;
    discover::annotate_detail(&ann, &mut d);
    let compat = async {
        match d.item.steam_appid {
            Some(appid) => state.compat_for(appid).await,
            None => None,
        }
    };
    let (compat, size) = tokio::join!(compat, state.size_for(d.item.steam_appid, d.item.gog_id));
    d.linux_compat = compat;
    d.item.size = size;
    sizes::all(state.db()).await?.apply(&mut d.similar);
    Ok(Json(d))
}

/// Serialises the check-then-insert below so concurrent requests stay idempotent.
static WISHLIST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Add a Discover item to the wishlist. Idempotent: an existing matching row (by GOG id,
/// Steam appid, IGDB id or title) is returned with 200; a new one with 201.
pub async fn wishlist(
    State(state): State<AppState>,
    Path(key): Path<String>,
) -> AppResult<(StatusCode, Json<WishlistItem>)> {
    let detail = service(&state)?.detail(&key).await.map_err(map_err)?;
    let item = detail.item;
    let _guard = WISHLIST_LOCK.lock().await;
    let ann = Annotator::load(state.db(), state.enrichment_active()).await?;
    if let Some(id) = ann.wishlisted(&item) {
        if let Some(row) = db::get_wishlist(state.db(), id).await? {
            return Ok((StatusCode::OK, Json(row.into())));
        }
    }
    if ann.owned(&item).is_some() {
        // A game you have is not wished for: it would leave the wishlist on the next scan.
        return Err(AppError::InvalidState(format!(
            "{} is already in your library",
            item.title
        )));
    }
    let provider = key.split(':').next().unwrap_or_default();
    let store_url = item
        .stores
        .iter()
        .find(|s| s.store == provider)
        .or_else(|| item.stores.first())
        .map(|s| s.url.clone());
    let new = NewWishlistItem {
        title: item.title.clone(),
        igdb_id: item.igdb_id,
        steam_appid: item.steam_appid,
        platform: None,
        notes: None,
        gog_id: item.gog_id,
        cover_url: item.cover_url.clone(),
        store_url,
    };
    let now = chrono::Utc::now().timestamp();
    let id = db::insert_wishlist(state.db(), &new, now).await?;
    let row = db::get_wishlist(state.db(), id)
        .await?
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("inserted wishlist row vanished")))?;
    let mut out: WishlistItem = row.into();
    out.size = sizes::all(state.db())
        .await?
        .get(out.steam_appid, out.gog_id);
    state.webhooks().fire(events::WISHLIST_ADDED, json!(out));
    Ok((StatusCode::CREATED, Json(out)))
}

// ---- feedback ("Not interested" / "More like this") ----------------------------------------

pub async fn feedback_list(
    State(state): State<AppState>,
) -> AppResult<Json<Vec<plume_core::api::DiscoverFeedback>>> {
    Ok(Json(db::list_discover_feedback(state.db()).await?))
}

pub async fn feedback_put(
    State(state): State<AppState>,
    Path(key): Path<String>,
    Json(req): Json<plume_core::api::DiscoverFeedbackRequest>,
) -> AppResult<Json<plume_core::api::DiscoverFeedback>> {
    if !(key.starts_with("gog:") || key.starts_with("steam:") || key.starts_with("igdb:")) {
        return Err(AppError::bad_request(format!(
            "not a Discover item key: {key}"
        )));
    }
    let now = chrono::Utc::now().timestamp();
    Ok(Json(
        db::put_discover_feedback(state.db(), &key, &req, now).await?,
    ))
}

pub async fn feedback_delete(
    State(state): State<AppState>,
    Path(key): Path<String>,
) -> AppResult<StatusCode> {
    db::delete_discover_feedback(state.db(), &key).await?;
    Ok(StatusCode::NO_CONTENT)
}
