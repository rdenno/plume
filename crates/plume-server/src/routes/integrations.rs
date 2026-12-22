//! What acquisition tools use besides the wishlist: registering their webhook receiver at
//! runtime, and reporting progress (searching, downloading 43 %, an update on its way).

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use plume_core::api::{AcquisitionProgress, WebhookInfo, WebhookRegistration};

use crate::error::{AppError, AppResult};
use crate::{db, AppState};

const MAX_DETAIL: usize = 300;

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Reload the registered receivers into the dispatcher.
pub(crate) async fn reload_webhooks(state: &AppState) -> sqlx::Result<()> {
    let rows = db::list_webhooks(state.db()).await?;
    state.webhooks().set_registered(
        rows.into_iter()
            .map(|r| (r.name.clone(), r.to_config()))
            .collect(),
    );
    Ok(())
}

pub async fn webhooks_list(State(state): State<AppState>) -> AppResult<Json<Vec<WebhookInfo>>> {
    let mut out: Vec<WebhookInfo> = state
        .webhooks()
        .configured()
        .iter()
        .map(|h| WebhookInfo {
            name: None,
            url: h.url.clone(),
            events: h.events.clone(),
            has_secret: h.secret.is_some(),
            source: "config".into(),
        })
        .collect();
    for r in db::list_webhooks(state.db()).await? {
        let c = r.to_config();
        out.push(WebhookInfo {
            name: Some(r.name),
            url: c.url,
            events: c.events,
            has_secret: c.secret.is_some(),
            source: "api".into(),
        });
    }
    Ok(Json(out))
}

pub async fn webhook_put(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Json(mut reg): Json<WebhookRegistration>,
) -> AppResult<Json<WebhookInfo>> {
    if !valid_name(&name) {
        return Err(AppError::bad_request(
            "webhook name: 1-64 letters, digits, '-', '_' or '.'",
        ));
    }
    reg.url = reg.url.trim().to_string();
    let parsed = reqwest::Url::parse(&reg.url)
        .map_err(|_| AppError::bad_request("url must be an absolute http(s) URL"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(AppError::bad_request("url must be an absolute http(s) URL"));
    }
    if let Some(bad) = reg
        .events
        .iter()
        .find(|e| !plume_core::api::events::ALL.contains(&e.as_str()))
    {
        return Err(AppError::bad_request(format!("unknown event {bad}")));
    }
    reg.secret = reg.secret.filter(|s| !s.is_empty());
    db::put_webhook(state.db(), &name, &reg, chrono::Utc::now().timestamp()).await?;
    reload_webhooks(&state).await?;
    tracing::info!(name, url = %reg.url, "webhook registered");
    Ok(Json(WebhookInfo {
        name: Some(name),
        url: reg.url,
        events: reg.events,
        has_secret: reg.secret.is_some(),
        source: "api".into(),
    }))
}

pub async fn webhook_delete(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> AppResult<StatusCode> {
    if !db::delete_webhook(state.db(), &name).await? {
        return Err(AppError::not_found(format!("webhook {name} not found")));
    }
    reload_webhooks(&state).await?;
    Ok(StatusCode::NO_CONTENT)
}

fn clean(mut p: AcquisitionProgress) -> AcquisitionProgress {
    p.percent = p
        .percent
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(0.0, 100.0));
    p.detail = p
        .detail
        .map(|d| d.trim().chars().take(MAX_DETAIL).collect::<String>())
        .filter(|d| !d.is_empty());
    p.source = p
        .source
        .map(|s| s.trim().chars().take(40).collect::<String>())
        .filter(|s| !s.is_empty());
    p.updated_at = chrono::Utc::now().timestamp();
    p
}

pub async fn wishlist_progress_put(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(p): Json<AcquisitionProgress>,
) -> AppResult<Json<AcquisitionProgress>> {
    if db::get_wishlist(state.db(), id).await?.is_none() {
        return Err(AppError::not_found(format!("wishlist item {id} not found")));
    }
    let p = clean(p);
    db::put_progress(state.db(), &db::progress_target_wishlist(id), &p).await?;
    Ok(Json(p))
}

pub async fn wishlist_progress_delete(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<StatusCode> {
    db::delete_progress(state.db(), &db::progress_target_wishlist(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn game_progress_put(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(p): Json<AcquisitionProgress>,
) -> AppResult<Json<AcquisitionProgress>> {
    if db::get_game(state.db(), &id).await?.is_none() {
        return Err(AppError::not_found(format!("game {id} not found")));
    }
    let p = clean(p);
    db::put_progress(state.db(), &db::progress_target_game(&id), &p).await?;
    Ok(Json(p))
}

pub async fn game_progress_delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<StatusCode> {
    db::delete_progress(state.db(), &db::progress_target_game(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(valid_name("plume-questarr"));
        assert!(!valid_name(""));
        assert!(!valid_name("a/b"));
        assert!(!valid_name(&"x".repeat(65)));
    }
}
