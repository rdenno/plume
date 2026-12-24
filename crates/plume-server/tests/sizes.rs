//! Expected game sizes on Discover pages and the wishlist, against fake size sources.

mod common;

use std::sync::{Arc, Mutex};

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use common::{spawn_router, TestServer};
use plume_core::api::*;
use serde_json::{json, Value};

const GB: u64 = 1 << 30;

#[derive(Default)]
struct Fake {
    steamcmd_calls: usize,
    store_calls: usize,
    /// steamcmd.net answers 502 while set.
    steamcmd_down: bool,
}
type F = Arc<Mutex<Fake>>;
type Params = Query<std::collections::HashMap<String, String>>;

async fn fake() -> (String, F) {
    let st: F = Arc::default();
    let r = Router::new()
        .route(
            "/v1/info/{appid}",
            get(|State(s): State<F>, Path(id): Path<String>| async move {
                let mut g = s.lock().unwrap();
                g.steamcmd_calls += 1;
                if g.steamcmd_down {
                    return (StatusCode::BAD_GATEWAY, Json(json!({})));
                }
                let depots = match id.as_str() {
                    "100" => json!({
                        "101": {"manifests": {"public": {
                            "size": (50 * GB).to_string(), "download": (40 * GB).to_string()}}},
                        "102": {"dlcappid": "200", "manifests": {"public": {
                            "size": (15 * GB).to_string(), "download": "1"}}}
                    }),
                    _ => json!({}),
                };
                (
                    StatusCode::OK,
                    Json(json!({"status": "success", "data": {id: {"depots": depots}}})),
                )
            }),
        )
        .route(
            "/api/appdetails",
            get(|State(s): State<F>, Query(q): Params| async move {
                s.lock().unwrap().store_calls += 1;
                let id = q["appids"].clone();
                let req: Value = match id.as_str() {
                    "100" | "300" => json!({"minimum":
                        "<ul><li><strong>Storage:</strong> 60 GB available space</li></ul>"}),
                    _ => json!([]),
                };
                Json(json!({id: {"success": true, "data": {
                    "name": "A Game", "pc_requirements": req}}}))
            }),
        )
        .route(
            "/products/{id}",
            get(|Path(id): Path<String>| async move {
                Json(json!({"id": id, "downloads": {"installers": [
                    {"os": "windows", "language": "en", "total_size": 7 * GB}]}}))
            }),
        )
        .with_state(st.clone());
    (spawn_router(r).await, st)
}

async fn server(base: &str) -> TestServer {
    let base = base.to_string();
    TestServer::start_prepared(
        |_| {},
        move |c| {
            c.sizes.enabled = true;
            c.sizes.steamcmd_base_url = Some(base.clone());
            c.sizes.gog_api_base_url = Some(base.clone());
            c.metadata.steam_store_base_url = Some(base.clone());
            c.discover.enabled = true;
            c.discover.gog = false;
        },
    )
    .await
}

async fn wishlist(s: &TestServer) -> Vec<WishlistItem> {
    s.get("/wishlist")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn wish(s: &TestServer, body: Value) {
    let r = s
        .client
        .post(s.url("/wishlist"))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
}

#[tokio::test]
async fn the_best_source_that_knows_answers() {
    let (base, f) = fake().await;
    let s = server(&base).await;

    let size = s.state.size_for(Some(100), Some(5)).await.unwrap();
    assert_eq!(size.kind, SizeKind::Installed);
    assert_eq!(size.bytes, 50 * GB);
    assert_eq!(size.download_bytes, Some(40 * GB));
    assert_eq!(size.dlc_bytes, Some(15 * GB));
    assert_eq!(f.lock().unwrap().store_calls, 0);

    // Kept: no second request.
    assert_eq!(s.state.size_for(Some(100), None).await, Some(size));
    assert_eq!(f.lock().unwrap().steamcmd_calls, 1);

    // No depots: the store page; not there either: GOG; nowhere: nothing.
    let size = s.state.size_for(Some(300), None).await.unwrap();
    assert_eq!((size.kind, size.bytes), (SizeKind::Stated, 60 * GB));
    let size = s.state.size_for(Some(400), Some(5)).await.unwrap();
    assert_eq!((size.kind, size.bytes), (SizeKind::Download, 7 * GB));
    assert_eq!(s.state.size_for(Some(400), None).await, None);
    assert_eq!(s.state.size_for(None, None).await, None);
}

#[tokio::test]
async fn steamcmd_being_down_falls_back_and_is_left_alone() {
    let (base, f) = fake().await;
    f.lock().unwrap().steamcmd_down = true;
    let s = server(&base).await;
    let size = s.state.size_for(Some(100), None).await.unwrap();
    assert_eq!((size.kind, size.bytes), (SizeKind::Stated, 60 * GB));
    s.state.size_for(Some(300), None).await.unwrap();
    assert_eq!(
        f.lock().unwrap().steamcmd_calls,
        1,
        "not asked again at once"
    );
}

#[tokio::test]
async fn store_pages_and_the_wishlist_show_it() {
    let (base, f) = fake().await;
    let s = server(&base).await;
    wish(&s, json!({"title": "A Game", "steam_appid": 100})).await;
    wish(&s, json!({"title": "Gog Game", "gog_id": 5})).await;
    wish(&s, json!({"title": "No Ids"})).await;

    // Listing asks no store.
    assert!(wishlist(&s).await.iter().all(|w| w.size.is_none()));
    assert_eq!(f.lock().unwrap().steamcmd_calls, 0);

    let d: DiscoverDetail = s
        .get("/discover/items/steam:100")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(d.item.size.unwrap().bytes, 50 * GB);
    assert_eq!(wishlist(&s).await[0].size.as_ref().unwrap().bytes, 50 * GB);

    // The background pass only looks up what is missing.
    assert_eq!(s.state.size_pass().await.unwrap(), 1);
    let w = wishlist(&s).await;
    assert_eq!(w[1].size.as_ref().unwrap().kind, SizeKind::Download);
    assert!(w[2].size.is_none());
    assert_eq!(s.state.size_pass().await.unwrap(), 0);
}

#[tokio::test]
async fn switched_off_nothing_is_looked_up() {
    let (base, f) = fake().await;
    let s = TestServer::start_prepared(
        |_| {},
        move |c| c.sizes.steamcmd_base_url = Some(base.clone()),
    )
    .await;
    assert_eq!(s.state.size_for(Some(100), Some(5)).await, None);
    assert_eq!(f.lock().unwrap().steamcmd_calls, 0);
}
