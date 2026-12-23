//! ProtonDB tiers and Steam Deck reviews for library games, against a fake ProtonDB and store.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use common::{spawn_router, write_game, TestServer};
use plume_core::api::*;
use serde_json::{json, Value};

#[derive(Default)]
struct Fake {
    proton_calls: usize,
    /// ProtonDB answers 500 while set.
    proton_down: bool,
}
type F = Arc<Mutex<Fake>>;

async fn fake() -> (String, F) {
    let st: F = Arc::default();
    let r = Router::new()
        .route(
            "/api/v1/reports/summaries/{file}",
            get(|State(s): State<F>, Path(file): Path<String>| async move {
                let mut g = s.lock().unwrap();
                g.proton_calls += 1;
                if g.proton_down {
                    return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({})));
                }
                match file.as_str() {
                    "391540.json" => (
                        StatusCode::OK,
                        Json(json!({"tier": "platinum", "trendingTier": "gold",
                                    "confidence": "strong", "total": 126, "score": 0.85})),
                    ),
                    _ => (StatusCode::NOT_FOUND, Json(json!({}))),
                }
            }),
        )
        .route(
            "/saleaction/ajaxgetdeckappcompatibilityreport",
            get(|Query(q): Query<std::collections::HashMap<String, String>>| async move {
                let v: Value = match q.get("nAppID").map(String::as_str) {
                    Some("391540") => json!({"success": 1, "results": {
                        "appid": 391540, "resolved_category": 2,
                        "resolved_items": [
                            {"display_type": 3, "loc_token": "#SteamDeckVerified_TestResult_ControllerGlyphsDoNotMatchDeckDevice"},
                            {"display_type": 4, "loc_token": "#SteamDeckVerified_TestResult_InterfaceTextIsLegible"},
                            {"display_type": 1, "loc_token": "#SteamDeckVerified_TestResult_CrossPlatformCloudSavesNotSupported"}
                        ]}}),
                    _ => json!({"success": 1, "results": []}),
                };
                Json(v)
            }),
        )
        .with_state(st.clone());
    (spawn_router(r).await, st)
}

async fn server(base: &str) -> TestServer {
    let base = base.to_string();
    TestServer::start_prepared(
        |lib| {
            write_game(
                lib,
                "undertale",
                &[("UNDERTALE.exe", b"MZ")],
                Some("steam_appid = 391540"),
            );
            write_game(
                lib,
                "new-game",
                &[("game.exe", b"MZ")],
                Some("steam_appid = 999"),
            );
            write_game(lib, "no-steam", &[("game.exe", b"MZ")], None);
        },
        move |c| {
            c.compat.enabled = true;
            c.compat.protondb_base_url = Some(base.clone());
            c.compat.steam_store_base_url = Some(base);
        },
    )
    .await
}

async fn info(s: &TestServer, id: &str) -> GameInfo {
    s.get(&format!("/games/{id}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn ratings_are_looked_up_kept_and_shown() {
    let (base, f) = fake().await;
    let s = server(&base).await;
    assert!(info(&s, "undertale").await.linux_compat.is_none());

    let r = s
        .client
        .post(s.url("/games/undertale/compat/refresh"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let c: LinuxCompat = r.json().await.unwrap();
    assert_eq!(c.proton_tier.as_deref(), Some("platinum"));
    assert_eq!(c.proton_trending.as_deref(), Some("gold"));
    assert_eq!(c.proton_reports, Some(126));
    assert_eq!(c.deck_status.as_deref(), Some("playable"));
    // Only what needs attention, in words.
    assert_eq!(
        c.deck_notes,
        vec!["Controller glyphs do not match deck device"]
    );

    // Kept and part of the game, in the list too.
    let g = info(&s, "undertale").await;
    assert_eq!(g.linux_compat, Some(c.clone()));
    let all: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    assert!(all
        .iter()
        .find(|g| g.id == "undertale")
        .unwrap()
        .linux_compat
        .is_some());

    // No reports yet and never reviewed for the Deck: still answers.
    let c: LinuxCompat = s
        .client
        .post(s.url("/games/new-game/compat/refresh"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(c.proton_tier.as_deref(), Some("pending"));
    assert_eq!(c.deck_status.as_deref(), Some("unknown"));

    // No Steam id: nothing to look up.
    let r = s
        .client
        .post(s.url("/games/no-steam/compat/refresh"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);

    // A failing ProtonDB does not wipe what was learned: the Deck part still updates.
    f.lock().unwrap().proton_down = true;
    let c: LinuxCompat = s
        .client
        .post(s.url("/games/undertale/compat/refresh"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(c.deck_status.as_deref(), Some("playable"));
    assert_eq!(c.proton_tier.as_deref(), Some("platinum"), "kept");
    assert!(f.lock().unwrap().proton_calls >= 3);
}

#[tokio::test]
async fn the_background_pass_looks_up_library_games() {
    let (base, f) = fake().await;
    let s = server(&base).await;
    // The worker waits 30 s after start; tests call the lookup directly instead.
    let c = s.state.compat_for(391540).await.unwrap();
    assert_eq!(c.proton_tier.as_deref(), Some("platinum"));
    let calls = f.lock().unwrap().proton_calls;
    // Fresh: served from the database, no new request.
    let again = s.state.compat_for(391540).await.unwrap();
    assert_eq!(again, c);
    assert_eq!(f.lock().unwrap().proton_calls, calls);
    tokio::time::sleep(Duration::from_millis(10)).await;
}
