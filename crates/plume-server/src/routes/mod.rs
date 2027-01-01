//! HTTP routing.

mod achievements;
mod art;
mod dashboard;
mod devices;
mod discover;
mod games;
mod integrations;
mod launch;
mod metadata;
mod playtime;
mod save_only;
mod saves;
mod updates;
mod wishlist;

use axum::extract::State;
use axum::http::header;
use axum::middleware;
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use plume_core::api::ServerInfo;
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;

use crate::{auth, AppState};

async fn info(State(state): State<AppState>) -> Json<ServerInfo> {
    Json(ServerInfo {
        name: "Plume".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        api_version: plume_core::API_VERSION.to_string(),
        auth_required: state.config().auth_required(),
    })
}

pub(crate) use integrations::reload_webhooks;

pub fn router(state: AppState) -> Router {
    let protected = Router::new()
        .route("/games", get(games::list))
        .route("/games/{id}", get(games::get_one).delete(games::delete))
        .route("/games/{id}/manifest", get(games::manifest))
        .route("/games/{id}/files/{*path}", get(games::file))
        .route("/games/{id}/cover", get(games::cover))
        .route(
            "/games/{id}/art/{kind}",
            get(games::art)
                .put(art::choose)
                .post(art::upload)
                .delete(art::reset)
                .layer(axum::extract::DefaultBodyLimit::max(
                    crate::art_choice::MAX_UPLOAD + 4096,
                )),
        )
        .route("/games/{id}/art/{kind}/options", get(art::options))
        .route(
            "/games/{id}/save-paths/detected",
            post(games::detected_paths),
        )
        .route("/games/{id}/launch", post(launch::pin))
        .route("/games/{id}/launch/candidates", get(launch::candidates))
        .route("/games/{id}/launch/{platform}", delete(launch::unpin))
        .route("/games/{id}/metadata/match", post(metadata::match_game))
        .route("/games/{id}/metadata/refresh", post(metadata::refresh))
        .route("/games/{id}/compat/refresh", post(games::compat_refresh))
        .route("/metadata/search", get(metadata::search))
        .route("/games/{id}/saves", get(saves::history).put(saves::upload))
        .route("/games/{id}/saves/latest", get(saves::latest))
        .route("/games/{id}/saves/{rev}", get(saves::download))
        .route("/games/{id}/saves/{rev}/restore", post(saves::restore))
        .route("/games/{id}/playtime", get(playtime::get))
        .route("/games/{id}/playtime/sessions", post(playtime::sessions))
        .route(
            "/games/{id}/playtime/now",
            put(playtime::put_now).delete(playtime::delete_now),
        )
        .route(
            "/games/{id}/achievements",
            get(achievements::get).post(achievements::sync),
        )
        .route(
            "/games/{id}/achievements/{key}/icon",
            get(achievements::icon),
        )
        .route("/discover", get(discover::home))
        .route("/discover/browse", get(discover::browse))
        .route("/discover/categories", get(discover::categories))
        .route("/discover/items/{key}", get(discover::item))
        .route("/discover/items/{key}/wishlist", post(discover::wishlist))
        .route(
            "/discover/items/{key}/feedback",
            axum::routing::put(discover::feedback_put).delete(discover::feedback_delete),
        )
        .route("/discover/feedback", get(discover::feedback_list))
        .route("/wishlist", get(wishlist::list).post(wishlist::create))
        .route(
            "/wishlist/{id}",
            patch(wishlist::update).delete(wishlist::remove),
        )
        .route(
            "/wishlist/{id}/progress",
            put(integrations::wishlist_progress_put).delete(integrations::wishlist_progress_delete),
        )
        .route(
            "/games/{id}/progress",
            put(integrations::game_progress_put).delete(integrations::game_progress_delete),
        )
        .route("/webhooks", get(integrations::webhooks_list))
        .route(
            "/webhooks/{name}",
            put(integrations::webhook_put).delete(integrations::webhook_delete),
        )
        .route("/save-only-games", post(save_only::create))
        .route("/save-only-games/{id}", delete(save_only::delete))
        .route("/library/scan", post(games::scan))
        .route("/updates", get(updates::overview))
        .route("/updates/browse", get(updates::browse))
        .route("/updates/uploads", post(updates::new_upload))
        .route("/updates/uploads/{id}", delete(updates::delete_upload))
        .route(
            "/updates/uploads/{id}/{*path}",
            put(updates::upload_file).layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route(
            "/games/{id}/update",
            get(updates::get)
                .post(updates::start)
                .delete(updates::dismiss),
        )
        .route("/games/{id}/update/restore", post(updates::restore))
        .route("/games/{id}/update/tested", post(updates::tested))
        .route("/games/{id}/update/keep", post(updates::keep))
        .route("/games/{id}/update/backup", delete(updates::drop_backup))
        .route("/devices", get(devices::list))
        .route(
            "/devices/{id}",
            put(devices::heartbeat).delete(devices::forget),
        )
        .route("/devices/{id}/commands", post(devices::create_command))
        .route(
            "/devices/{id}/logs",
            post(devices::upload_log).layer(axum::extract::DefaultBodyLimit::max(
                devices::MAX_LOG + 1024,
            )),
        )
        .route(
            "/devices/{id}/commands/{cmd_id}",
            patch(devices::update_command).delete(devices::cancel_command),
        )
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_auth,
        ));

    Router::new()
        .route("/", get(dashboard::index))
        .route("/assets/plume-icon.svg", get(dashboard::icon))
        .route("/api/v1/info", get(info))
        .nest("/api/v1", protected)
        .fallback(|| async { crate::AppError::not_found("no such route") })
        .layer(CorsLayer::permissive().expose_headers([
            header::CONTENT_RANGE,
            header::ACCEPT_RANGES,
            header::CONTENT_LENGTH,
        ]))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
