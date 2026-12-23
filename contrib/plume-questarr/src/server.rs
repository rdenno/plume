//! HTTP listener: `POST /plume`, `POST /questarr`, `GET /healthz`.

use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use plume_core::api::{events, WebhookPayload, WishlistItem, HDR_EVENT, HDR_SIGNATURE};
use serde::Serialize;
use serde_json::{json, Value};

use crate::sync::{self, SyncReport};
use crate::{sig, App};

#[derive(Debug, Clone, Serialize)]
pub struct ReconcileResult {
    pub at: i64,
    pub ok: bool,
    pub error: Option<String>,
    pub report: Option<SyncReport>,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct Health {
    pub plume_ok: Option<bool>,
    pub questarr_ok: Option<bool>,
    pub last_reconcile: Option<ReconcileResult>,
    /// What automatic setup did, step by step.
    pub setup: Vec<crate::provision::Step>,
    pub progress: Option<crate::progress::Pass>,
}

pub fn router(app: App) -> Router {
    Router::new()
        .route("/plume", post(plume_hook))
        .route("/questarr", post(questarr_hook))
        .route("/healthz", get(healthz))
        .with_state(app)
}

async fn healthz(State(app): State<App>) -> Json<Value> {
    let counts = app.state.lock().await.counts();
    let h = app.health.lock().await.clone();
    let search_last = match &app.search {
        Some(s) => s.last().await,
        None => None,
    };
    let picker = match &app.picker {
        Some(p) => Some(p.report().await),
        None => None,
    };
    Json(json!({
        "status": "ok",
        "plume_reachable": h.plume_ok,
        "questarr_reachable": h.questarr_ok,
        "last_reconcile": h.last_reconcile,
        "synced": counts,
        "pending_scan_schedules": app.scans.pending(),
        "search_after_import": {
            "enabled": app.search.is_some(),
            "last": search_last,
        },
        "setup": h.setup,
        "progress": h.progress,
        "release_picker": {
            "enabled": app.picker.is_some(),
            "report": picker,
        },
    }))
}

fn header<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    h.get(name).and_then(|v| v.to_str().ok())
}

async fn plume_hook(State(app): State<App>, headers: HeaderMap, body: Bytes) -> StatusCode {
    // Always signed: the secret comes from the environment or the bridge made it.
    {
        let secret = app.plume_secret();
        let ok =
            header(&headers, HDR_SIGNATURE).is_some_and(|s| sig::plume_verify(&secret, &body, s));
        if !ok {
            tracing::warn!("rejected plume webhook: bad or missing signature");
            return StatusCode::UNAUTHORIZED;
        }
    }
    let Ok(payload) = serde_json::from_slice::<WebhookPayload>(&body) else {
        return StatusCode::BAD_REQUEST;
    };
    let event = header(&headers, HDR_EVENT)
        .unwrap_or(&payload.event)
        .to_string();
    if event == events::WISHLIST_REMOVED {
        // Fulfilled (the game is in Plume's library): nothing to undo in Questarr, only forget it.
        if let Ok(item) = serde_json::from_value::<WishlistItem>(payload.data.clone()) {
            if item.status == plume_core::api::WishlistStatus::Available {
                tracing::info!(item = item.id, title = %item.title, "plume wishlist item fulfilled");
                let mut st = app.state.lock().await;
                st.forget(item.id);
                if let Err(e) = st.save() {
                    tracing::warn!(error = %e, "saving state");
                }
                return StatusCode::ACCEPTED;
            }
        }
        tracing::info!("plume wishlist.removed");
        tokio::spawn(async move {
            if let Err(e) = sync::reconcile(&app).await {
                tracing::warn!(error = %e, "reconcile after a wishlist removal failed");
            }
        });
        return StatusCode::ACCEPTED;
    }
    let s = |k: &str| payload.data[k].as_str().unwrap_or_default().to_string();
    let paths: Vec<String> = payload.data["library_paths"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if event == events::LIBRARY_UNPACK_FAILED {
        // Only what no retry can fix; a failure may be the disk or a transient error.
        if s("status") != "unsupported" {
            return StatusCode::ACCEPTED;
        }
        let (game_id, title, why) = (s("game_id"), s("title"), s("message"));
        tracing::info!(game_id, title, why, "plume library.unpack_failed");
        tokio::spawn(async move {
            match crate::replace::replace_unplayable(&app, &game_id, &title, &paths, &why).await {
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!(error = %format!("{e:#}"), game_id, "could not replace a download Plume cannot unpack")
                }
            }
        });
        return StatusCode::ACCEPTED;
    }
    if event == events::LIBRARY_GAME_REMOVED {
        // Only a game deleted on purpose; one that merely left the folder (Questarr replacing
        // it, say) is none of the bridge's business.
        if payload.data["deleted"].as_bool() != Some(true) {
            return StatusCode::ACCEPTED;
        }
        let (game_id, title) = (s("game_id"), s("title"));
        // Deleted by the bridge itself, to be downloaded again: it stays in Questarr.
        let replacing = app
            .replacing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&game_id);
        if replacing {
            return StatusCode::ACCEPTED;
        }
        tracing::info!(game_id, title, "plume library.game_removed (deleted)");
        tokio::spawn(async move {
            if let Err(e) = crate::unwish::forget_deleted(&app, &game_id, &title, &paths).await {
                tracing::warn!(error = %e, game_id, "could not remove a deleted game from Questarr");
            }
        });
        return StatusCode::ACCEPTED;
    }
    if event != events::WISHLIST_ADDED {
        tracing::debug!(event, "ignoring plume event");
        return StatusCode::ACCEPTED;
    }
    let Ok(item) = serde_json::from_value::<WishlistItem>(payload.data) else {
        return StatusCode::BAD_REQUEST;
    };
    tracing::info!(item = item.id, title = %item.title, "plume wishlist.added");
    tokio::spawn(async move {
        sync::sync_items(&app, vec![item]).await;
    });
    StatusCode::ACCEPTED
}

async fn questarr_hook(State(app): State<App>, headers: HeaderMap, body: Bytes) -> StatusCode {
    {
        let secret = app.questarr_secret();
        let now = chrono::Utc::now().timestamp();
        let ok = match (
            header(&headers, "x-questarr-timestamp"),
            header(&headers, "x-questarr-signature"),
        ) {
            (Some(ts), Some(s)) => sig::questarr_verify(&secret, ts, &body, s, now),
            _ => false,
        };
        if !ok {
            tracing::warn!("rejected questarr webhook: bad signature or stale timestamp");
            return StatusCode::UNAUTHORIZED;
        }
    }
    let Ok(v) = serde_json::from_slice::<Value>(&body) else {
        return StatusCode::BAD_REQUEST;
    };
    let event = header(&headers, "x-questarr-event")
        .map(str::to_string)
        .or_else(|| v["type"].as_str().map(str::to_string))
        .unwrap_or_default();
    let title = v["data"]["gameTitle"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let reason = v["data"]["reason"]
        .as_str()
        .unwrap_or("unknown reason")
        .to_string();
    tracing::info!(event, title, "questarr webhook");
    match event.as_str() {
        "webhook.test" => {}
        "download.completed" if !title.is_empty() => {
            tokio::spawn(async move { sync::on_download_completed(&app, &title).await });
        }
        "download.failed" | "import.failed" if !title.is_empty() => {
            tokio::spawn(async move { sync::on_failed(&app, &title, &reason).await });
        }
        _ => tracing::debug!(event, "ignoring questarr event"),
    }
    StatusCode::ACCEPTED
}

/// Check both services once, logging clearly. Returns true when both are healthy.
pub async fn preflight(app: &App) -> bool {
    let q = match app.questarr.ping().await {
        Ok(p) => {
            tracing::info!(service = %p.service, version = %p.version, scope = ?p.scope, "questarr reachable");
            if let Some(s) = &p.scope {
                if !crate::questarr::scope_can_import(s) {
                    tracing::error!(scope = %s, "questarr API key needs the library:write or all scope; wishlist import will fail");
                }
            }
            if let Some(search) = &app.search {
                search.check_login().await;
            }
            true
        }
        Err(e) => {
            tracing::error!(error = %e, "questarr not usable (check QUESTARR_URL / QUESTARR_API_KEY)");
            false
        }
    };
    let p = match app.plume.info().await {
        Ok(i) => {
            tracing::info!(name = %i.name, version = %i.version, auth_required = i.auth_required, "plume reachable");
            if i.auth_required && app.cfg.plume_token.is_none() {
                tracing::error!("plume requires a token but PLUME_TOKEN is not set");
            }
            true
        }
        Err(e) => {
            tracing::error!(error = %e, "plume not usable (check PLUME_URL)");
            false
        }
    };
    let mut h = app.health.lock().await;
    h.questarr_ok = Some(q);
    h.plume_ok = Some(p);
    p && q
}

/// Background loop: preflight (retrying), then reconcile now and periodically.
pub async fn background(app: App) {
    let mut wait = Duration::from_secs(5);
    // Automatic setup first (needs the Questarr login); it retries until Questarr answers.
    crate::provision::run_until_done(&app).await;
    if app.cfg.progress_interval.is_some() && app.session.is_some() {
        tokio::spawn(crate::progress::run(app.clone()));
    }
    if let Some(picker) = app.picker.clone() {
        tokio::spawn(picker.run(app.clone()));
    }
    while !preflight(&app).await {
        tracing::warn!(retry_in = ?wait, "misconfigured or unreachable; still running");
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(Duration::from_secs(120));
    }
    let mut tick = app.cfg.reconcile_interval.map(tokio::time::interval);
    loop {
        match sync::reconcile(&app).await {
            Ok(r) => tracing::info!(?r, "reconcile finished"),
            Err(e) => tracing::warn!(error = %e, "reconcile failed"),
        }
        match tick.as_mut() {
            Some(t) => {
                t.tick().await; // first tick is immediate
                t.tick().await;
            }
            None => return,
        }
    }
}
