mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use common::{spawn_router, write_game, TestServer};
use plume_core::api::*;
use serde_json::{json, Value};
use std::collections::HashMap;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nCANNED-PNG";
const JPG: &[u8] = b"\xFF\xD8\xFF\xE0CANNED-JPG";

#[derive(Default)]
struct Mock {
    token_calls: AtomicUsize,
    igdb_bodies: Mutex<Vec<String>>,
    igdb_auth: Mutex<Vec<(Option<String>, Option<String>)>>,
    steam_search_terms: Mutex<Vec<String>>,
    appdetails_ids: Mutex<Vec<String>>,
    /// title -> igdb game list returned for `search "<title>"`
    igdb_search_override: Mutex<Option<Value>>,
    steam_search_items: Mutex<Value>,
    hooks: Mutex<Vec<(String, Value)>>,
}

fn celeste() -> Value {
    json!({
        "id": 26226, "name": "Celeste",
        "summary": "Help Madeline survive her inner demons.",
        "genres": [{"id": 8, "name": "Platform"}, {"id": 31, "name": "Adventure"}],
        "involved_companies": [
            {"company": {"id": 1, "name": "Maddy Makes Games"}, "developer": true, "publisher": false},
            {"company": {"id": 2, "name": "Extremely OK Games"}, "developer": true, "publisher": true}
        ],
        "first_release_date": 1516924800,
        "aggregated_rating": 92.4,
        "cover": {"id": 1, "image_id": "co3byy"},
        "artworks": [{"id": 5, "image_id": "ar1"}],
        "screenshots": [{"id": 6, "image_id": "sc1"}, {"id": 7, "image_id": "sc2"}],
        "external_games": [{"category": 1, "uid": "504230"}, {"category": 5, "uid": "abc"}],
        "websites": [{"url": "https://www.celestegame.com"}]
    })
}

async fn token(
    State(m): State<Arc<Mock>>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    m.token_calls.fetch_add(1, Ordering::SeqCst);
    assert_eq!(q["client_id"], "cid");
    assert_eq!(q["client_secret"], "secret");
    assert_eq!(q["grant_type"], "client_credentials");
    Json(json!({"access_token": "tok123", "expires_in": 3600, "token_type": "bearer"}))
}

async fn igdb_games(State(m): State<Arc<Mock>>, h: HeaderMap, body: String) -> impl IntoResponse {
    let hv = |n: &str| h.get(n).map(|v| v.to_str().unwrap().to_string());
    m.igdb_auth
        .lock()
        .unwrap()
        .push((hv("client-id"), hv("authorization")));
    if hv("client-id").as_deref() != Some("cid")
        || hv("authorization").as_deref() != Some("Bearer tok123")
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    m.igdb_bodies.lock().unwrap().push(body.clone());
    assert!(body.contains("fields name,summary,genres.name,involved_companies.company.name"));
    assert!(body.contains("external_games.category"));
    let out =
        if body.contains("where id = 26226") || body.contains("external_games.uid = \"504230\"") {
            json!([celeste()])
        } else if body.contains("search \"") {
            m.igdb_search_override
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| {
                    if body.contains("search \"Celeste\"") {
                        json!([
                            {"id": 9, "name": "Celeste 64: Fragments of the Mountain"},
                            celeste()
                        ])
                    } else {
                        json!([])
                    }
                })
        } else {
            json!([])
        };
    Json(out).into_response()
}

async fn storesearch(
    State(m): State<Arc<Mock>>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    m.steam_search_terms.lock().unwrap().push(q["term"].clone());
    assert_eq!(q["cc"], "us");
    let items = m.steam_search_items.lock().unwrap().clone();
    let items = if items.is_null() { json!([]) } else { items };
    let items: Vec<Value> = items
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| {
            // pretend the store searches by name containment
            let n = i["name"].as_str().unwrap().to_lowercase();
            n.contains(&q["term"].to_lowercase())
                || q["term"].to_lowercase().contains(&n)
                || i["always"].as_bool() == Some(true)
        })
        .cloned()
        .collect();
    Json(json!({"total": items.len(), "items": items}))
}

async fn appdetails(
    State(m): State<Arc<Mock>>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let id = q["appids"].clone();
    m.appdetails_ids.lock().unwrap().push(id.clone());
    let data = match id.as_str() {
        "367520" => json!({
            "name": "Hollow Knight", "short_description": "A challenging 2D action-adventure.",
            "genres": [{"id": "1", "description": "Action"}, {"id": "25", "description": "Adventure"}],
            "developers": ["Team Cherry"], "publishers": ["Team Cherry"],
            "release_date": {"coming_soon": false, "date": "24 Feb, 2017"},
            "metacritic": {"score": 87}, "website": "http://hollowknight.com",
            "screenshots": [{"id": 0, "path_full": "https://cdn.example/ss1.jpg"}]
        }),
        "504230" => json!({
            "name": "Celeste", "short_description": "Steam blurb.",
            "genres": [{"description": "Indie"}], "developers": ["Maddy Makes Games"],
            "publishers": ["Maddy Makes Games"], "release_date": {"date": "Jan 25, 2018"},
            "screenshots": [{"path_full": "https://cdn.example/celeste1.jpg"}]
        }),
        "424242" => json!({
            "name": "Odd Title", "short_description": "Odd.", "genres": [{"description": "Puzzle"}],
            "developers": ["Odd Dev"], "publishers": [], "release_date": {"date": "2020"}
        }),
        _ => return Json(json!({ id: {"success": false} })),
    };
    Json(json!({ id: {"success": true, "data": data} }))
}

async fn igdb_image(
    axum::extract::Path((_size, file)): axum::extract::Path<(String, String)>,
) -> impl IntoResponse {
    let _ = file;
    ([(header::CONTENT_TYPE, "image/jpeg")], JPG.to_vec())
}

async fn cdn(
    axum::extract::Path((id, file)): axum::extract::Path<(String, String)>,
) -> impl IntoResponse {
    let _ = id;
    match file.as_str() {
        "library_600x900_2x.jpg" => {
            ([(header::CONTENT_TYPE, "image/jpeg")], JPG.to_vec()).into_response()
        }
        "header.jpg" => ([(header::CONTENT_TYPE, "image/jpeg")], JPG.to_vec()).into_response(),
        "logo.png" => ([(header::CONTENT_TYPE, "image/png")], PNG.to_vec()).into_response(),
        _ => StatusCode::NOT_FOUND.into_response(), // library_hero.jpg missing, like many titles
    }
}

async fn hook(State(m): State<Arc<Mock>>, h: HeaderMap, Json(v): Json<Value>) -> StatusCode {
    m.hooks
        .lock()
        .unwrap()
        .push((h["x-plume-event"].to_str().unwrap().to_string(), v));
    StatusCode::OK
}

struct Env {
    mock: Arc<Mock>,
    base: String,
}

async fn mock_env() -> Env {
    let mock = Arc::new(Mock::default());
    let router = Router::new()
        .route("/oauth2/token", post(token))
        .route("/v4/games", post(igdb_games))
        .route("/igdb-img/{size}/{file}", get(igdb_image))
        .route("/store/api/storesearch/", get(storesearch))
        .route("/store/api/appdetails", get(appdetails))
        .route("/cdn/store_item_assets/steam/apps/{id}/{file}", get(cdn))
        .route("/hook", post(hook))
        .with_state(mock.clone());
    let base = spawn_router(router).await;
    Env { mock, base }
}

fn configure(c: &mut plume_server::Config, base: &str, igdb: bool) {
    c.metadata.enabled = true;
    if igdb {
        c.metadata.igdb_client_id = Some("cid".into());
        c.metadata.igdb_client_secret = Some("secret".into());
    }
    c.metadata.igdb_base_url = Some(format!("{base}/v4"));
    c.metadata.twitch_token_url = Some(format!("{base}/oauth2/token"));
    c.metadata.igdb_image_base_url = Some(format!("{base}/igdb-img"));
    c.metadata.steam_store_base_url = Some(format!("{base}/store"));
    c.metadata.steam_cdn_base_url = Some(format!("{base}/cdn"));
}

async fn game(s: &TestServer, id: &str) -> GameInfo {
    s.get(&format!("/games/{id}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn art_bytes(s: &TestServer, id: &str, kind: &str) -> (StatusCode, Vec<u8>, HeaderMap) {
    let r = s
        .get(&format!("/games/{id}/art/{kind}"))
        .send()
        .await
        .unwrap();
    let (st, h) = (r.status(), r.headers().clone());
    (st, r.bytes().await.unwrap().to_vec(), h)
}

async fn eventually<F: std::future::Future<Output = bool>>(mut f: impl FnMut() -> F) {
    for _ in 0..100 {
        if f().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("condition not reached");
}

#[tokio::test]
async fn igdb_provider_enriches_and_steam_fills_gaps() {
    let env = mock_env().await;
    let base = env.base.clone();
    let s = TestServer::start_full(
        |lib| {
            write_game(
                lib,
                "celeste",
                &[("celeste.exe", b"MZ")],
                Some("[launch.windows]\nexe = \"celeste.exe\""),
            )
        },
        |_| {},
        |c| {
            configure(c, &base, true);
            c.webhooks.push(plume_server::WebhookConfig {
                url: format!("{base}/hook"),
                events: vec!["metadata.updated".into()],
                secret: None,
            });
        },
    )
    .await;
    s.state.wait_for_enrichment_idle().await;

    let g = game(&s, "celeste").await;
    let md = g.metadata.expect("metadata");
    assert_eq!(md.source, MetadataSource::Igdb);
    assert_eq!(md.title, "Celeste");
    assert_eq!(md.igdb_id, Some(26226));
    assert_eq!(md.steam_appid, Some(504230));
    assert_eq!(md.genres, vec!["Platform", "Adventure"]);
    assert_eq!(
        md.developers,
        vec!["Maddy Makes Games", "Extremely OK Games"]
    );
    assert_eq!(md.publishers, vec!["Extremely OK Games"]);
    assert_eq!(md.release_year, Some(2018));
    assert_eq!(md.rating, Some(92.0));
    assert_eq!(md.website.as_deref(), Some("https://www.celestegame.com"));
    assert!(md.summary.unwrap().starts_with("Help Madeline"));

    // plume.toml was empty: meta is filled, title from metadata
    assert_eq!(g.title, "Celeste");
    assert_eq!(
        g.meta.developer.as_deref(),
        Some("Maddy Makes Games, Extremely OK Games")
    );
    assert_eq!(g.meta.publisher.as_deref(), Some("Extremely OK Games"));
    assert_eq!(g.meta.release_year, Some(2018));
    assert_eq!(g.meta.igdb_id, Some(26226));
    assert_eq!(g.meta.steam_appid, Some(504230));
    assert!(g
        .meta
        .description
        .as_deref()
        .unwrap()
        .starts_with("Help Madeline"));
    assert_eq!(g.meta.launch.windows.as_ref().unwrap().exe, "celeste.exe");

    // art: IGDB cover+hero, Steam logo+header; Steam hero 404 is not needed
    assert!(g.art.cover && g.art.hero && g.art.logo && g.art.header);
    assert!(g.has_cover);
    assert_eq!(g.art.screenshots.len(), 2);
    assert!(g.art.screenshots[0].ends_with("/t_screenshot_big/sc1.jpg"));
    let (st, bytes, h) = art_bytes(&s, "celeste", "cover").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(bytes, JPG);
    assert_eq!(h["cache-control"], "public, max-age=86400");
    assert_eq!(h["content-type"], "image/jpeg");
    assert_eq!(art_bytes(&s, "celeste", "logo").await.1, PNG);
    assert!(s.data.join("art/celeste/logo.png").is_file());
    // /cover keeps working and unknown kinds 404
    let r = s.get("/games/celeste/cover").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(
        art_bytes(&s, "celeste", "poster").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        art_bytes(&s, "nope", "cover").await.0,
        StatusCode::NOT_FOUND
    );

    // token fetched once and reused; Steam only asked by id (IGDB gave 504230)
    assert_eq!(env.mock.token_calls.load(Ordering::SeqCst), 1);
    assert_eq!(*env.mock.appdetails_ids.lock().unwrap(), vec!["504230"]);
    assert!(env.mock.steam_search_terms.lock().unwrap().is_empty());
    // the weak sibling in the IGDB search results was not chosen
    assert!(env.mock.igdb_bodies.lock().unwrap()[0].contains("search \"Celeste\""));

    // webhook
    let mock = env.mock.clone();
    eventually(|| {
        let mock = mock.clone();
        async move { !mock.hooks.lock().unwrap().is_empty() }
    })
    .await;
    let (ev, data) = env.mock.hooks.lock().unwrap()[0].clone();
    assert_eq!(ev, "metadata.updated");
    assert_eq!(data["data"]["game_id"], "celeste");
    assert_eq!(data["data"]["source"], "igdb");
    assert_eq!(data["data"]["title"], "Celeste");
}

#[tokio::test]
async fn steam_only_fallback_without_igdb_credentials() {
    let env = mock_env().await;
    *env.mock.steam_search_items.lock().unwrap() = json!([
        {"id": 999, "name": "Hollow Knight Plush", "type": "app"},
        {"id": 367520, "name": "Hollow Knight", "type": "app"}
    ]);
    let base = env.base.clone();
    let s = TestServer::start_full(
        |lib| write_game(lib, "hollow-knight", &[("hk.exe", b"MZ")], None),
        |_| {},
        |c| configure(c, &base, false),
    )
    .await;
    s.state.wait_for_enrichment_idle().await;
    let g = game(&s, "hollow-knight").await;
    let md = g.metadata.unwrap();
    assert_eq!(md.source, MetadataSource::Steam);
    assert_eq!(md.steam_appid, Some(367520));
    assert_eq!(md.igdb_id, None);
    assert_eq!(md.genres, vec!["Action", "Adventure"]);
    assert_eq!(md.developers, vec!["Team Cherry"]);
    assert_eq!(md.release_year, Some(2017));
    assert_eq!(md.rating, Some(87.0));
    assert_eq!(g.art.screenshots, vec!["https://cdn.example/ss1.jpg"]);
    assert!(g.art.cover && g.art.header && g.art.logo);
    assert!(!g.art.hero, "library_hero.jpg is a 404 in the mock");
    assert_eq!(
        art_bytes(&s, "hollow-knight", "hero").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(env.mock.token_calls.load(Ordering::SeqCst), 0);
    assert_eq!(g.title, "Hollow Knight");
    assert_eq!(
        *env.mock.steam_search_terms.lock().unwrap(),
        vec!["Hollow Knight"]
    );
}

#[tokio::test]
async fn weak_title_matches_are_rejected_and_not_retried_immediately() {
    let env = mock_env().await;
    *env.mock.steam_search_items.lock().unwrap() = json!([
        {"id": 1, "name": "Cloudy Frontier", "always": true},
        {"id": 2, "name": "Castle Story", "always": true}
    ]);
    let base = env.base.clone();
    let s = TestServer::start_full(
        |lib| write_game(lib, "celeste", &[("a", b"x")], None),
        |_| {},
        |c| configure(c, &base, false),
    )
    .await;
    s.state.wait_for_enrichment_idle().await;
    let g = game(&s, "celeste").await;
    assert!(g.metadata.is_none());
    assert_eq!(g.title, "Celeste");
    assert!(!g.art.cover);
    assert!(env.mock.appdetails_ids.lock().unwrap().is_empty());
    // a rescan does not hammer providers again (failed attempts retry after a day)
    s.client.post(s.url("/library/scan")).send().await.unwrap();
    s.state.wait_for_enrichment_idle().await;
    assert_eq!(env.mock.steam_search_terms.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn local_art_overrides_downloaded_art() {
    let env = mock_env().await;
    let base = env.base.clone();
    let s = TestServer::start_full(
        |lib| {
            write_game(lib, "celeste", &[("a", b"x")], None);
            let d = lib.join("celeste/.plume");
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("hero.webp"), b"RIFFxxxxWEBPLOCAL-HERO").unwrap();
            std::fs::write(d.join("cover.png"), b"\x89PNGlocal-cover").unwrap();
        },
        |_| {},
        |c| configure(c, &base, true),
    )
    .await;
    s.state.wait_for_enrichment_idle().await;
    let g = game(&s, "celeste").await;
    assert!(g.art.cover && g.art.hero && g.art.logo);
    assert_eq!(
        art_bytes(&s, "celeste", "hero").await.1,
        b"RIFFxxxxWEBPLOCAL-HERO"
    );
    assert_eq!(
        art_bytes(&s, "celeste", "cover").await.1,
        b"\x89PNGlocal-cover"
    );
    let r = s.get("/games/celeste/cover").send().await.unwrap();
    assert_eq!(r.bytes().await.unwrap().as_ref(), b"\x89PNGlocal-cover");
    // downloaded art is still used where nothing local exists
    assert_eq!(art_bytes(&s, "celeste", "logo").await.1, PNG);
}

#[tokio::test]
async fn plume_toml_wins_in_merge() {
    let env = mock_env().await;
    let base = env.base.clone();
    let s = TestServer::start_full(
        |lib| {
            write_game(
                lib,
                "celeste-hd",
                &[("a", b"x")],
                Some("title = \"My Celeste\"\ndeveloper = \"Me\"\nigdb_id = 26226\ngenres = [\"Mine\"]"),
            )
        },
        |_| {},
        |c| configure(c, &base, true),
    )
    .await;
    s.state.wait_for_enrichment_idle().await;
    let g = game(&s, "celeste-hd").await;
    assert_eq!(g.title, "My Celeste");
    assert_eq!(g.meta.developer.as_deref(), Some("Me"));
    assert_eq!(g.meta.genres, vec!["Mine"]);
    assert_eq!(g.meta.publisher.as_deref(), Some("Extremely OK Games"));
    assert_eq!(g.metadata.unwrap().title, "Celeste");
    // pinned id from plume.toml: looked up by id, not searched
    let bodies = env.mock.igdb_bodies.lock().unwrap().clone();
    assert!(bodies[0].contains("where id = 26226"), "{bodies:?}");
}

#[tokio::test]
async fn match_refresh_and_search_routes() {
    let env = mock_env().await;
    *env.mock.igdb_search_override.lock().unwrap() = Some(json!([
        {"id": 77, "name": "Wrong Game", "external_games": []},
        celeste()
    ]));
    *env.mock.steam_search_items.lock().unwrap() = json!([
        {"id": 367520, "name": "Wrong Game Steam", "always": true}
    ]);
    let base = env.base.clone();
    let s = TestServer::start_full(
        |lib| {
            write_game(
                lib,
                "some-game",
                &[("a", b"x")],
                Some("title = \"Wrong Game\""),
            )
        },
        |_| {},
        |c| configure(c, &base, true),
    )
    .await;
    s.state.wait_for_enrichment_idle().await;
    let md = game(&s, "some-game").await.metadata.unwrap();
    assert_eq!((md.igdb_id, md.title.as_str()), (Some(77), "Wrong Game"));

    // search merges IGDB then Steam candidates
    let cands: Vec<MetadataCandidate> = s
        .get("/metadata/search?q=Celeste")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cands[0].source, MetadataSource::Igdb);
    assert!(cands.iter().any(|c| c.igdb_id == Some(26226)
        && c.steam_appid == Some(504230)
        && c.release_year == Some(2018)
        && c.cover_url
            .as_deref()
            .unwrap()
            .ends_with("/t_cover_big_2x/co3byy.jpg")));
    assert!(cands
        .iter()
        .any(|c| c.source == MetadataSource::Steam && c.steam_appid == Some(367520)));
    let r = s.get("/metadata/search?q=").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);

    // pin the right IGDB game
    let post = |id: &str, path: &str, body: Value| {
        s.client
            .post(s.url(&format!("/games/{id}/metadata/{path}")))
            .json(&body)
            .send()
    };
    let r = post("some-game", "match", json!({"igdb_id": 26226}))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let g: GameInfo = r.json().await.unwrap();
    assert_eq!(g.metadata.as_ref().unwrap().igdb_id, Some(26226));
    // plume.toml title stays
    assert_eq!(g.title, "Wrong Game");
    assert!(g.art.cover);

    // pin survives refresh (a title search would pick Wrong Game again)
    let r = post("some-game", "refresh", json!({})).await.unwrap();
    let g: GameInfo = r.json().await.unwrap();
    assert_eq!(g.metadata.unwrap().igdb_id, Some(26226));

    // pin by steam appid: IGDB looked up through external_games, Steam fills gaps
    let g: GameInfo = post("some-game", "match", json!({"steam_appid": 504230}))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(g.metadata.unwrap().steam_appid, Some(504230));
    assert!(env
        .mock
        .igdb_bodies
        .lock()
        .unwrap()
        .iter()
        .any(|b| b.contains("external_games.category = 1")
            && b.contains("external_games.uid = \"504230\"")));

    // re-run matching with a different search text (first hit, no similarity gate)
    let g: GameInfo = post("some-game", "match", json!({"search": "Celeste"}))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(g.metadata.unwrap().igdb_id, Some(77));

    // validation
    assert_eq!(
        post("some-game", "match", json!({}))
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        post(
            "some-game",
            "match",
            json!({"igdb_id": 1, "steam_appid": 2})
        )
        .await
        .unwrap()
        .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        post("nope", "match", json!({"igdb_id": 1}))
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        post("nope", "refresh", json!({})).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    // a pin that resolves to nothing is a 404 (and does not blow away the old metadata)
    let r = post("some-game", "match", json!({"igdb_id": 31337}))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn metadata_disabled_by_default_in_for_dirs() {
    let s = TestServer::start_prepared(
        |lib| write_game(lib, "celeste", &[("a", b"x")], None),
        |_| {},
    )
    .await;
    s.state.wait_for_enrichment_idle().await;
    let g = game(&s, "celeste").await;
    assert!(g.metadata.is_none() && !g.art.cover && g.art.screenshots.is_empty());
    let r = s.get("/metadata/search?q=x").send().await.unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = s
        .client
        .post(s.url("/games/celeste/metadata/refresh"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn ludusavi_and_metadata_feed_each_other() {
    let env = mock_env().await;
    let base = env.base.clone();
    // "oddinstall" has no usable title: Ludusavi matches its installDir and teaches us the
    // Steam id (424242), which then drives the metadata lookup.
    let manifest = "Odd Title:\n  files:\n    \"<base>/odd-saves\":\n      tags: [save]\n  installDir:\n    OddInstall: {}\n  steam:\n    id: 424242\n";
    let s = TestServer::start_full(
        |lib| {
            write_game(lib, "oddinstall", &[("a", b"x")], None);
            // metadata -> ludusavi direction: Steam id from metadata matches "Celeste" entry
            write_game(lib, "totally-different", &[("a", b"x")], Some("igdb_id = 26226"));
        },
        |data| {
            let dir = data.join("ludusavi");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("manifest.yaml"),
                format!("{manifest}Celeste:\n  files:\n    \"<winAppData>/Celeste\":\n      tags: [save]\n  steam:\n    id: 504230\n"),
            )
            .unwrap();
        },
        |c| configure(c, &base, true),
    )
    .await;
    s.state.wait_for_ludusavi().await;
    s.state.wait_for_enrichment_idle().await;
    // enrichment may have been requeued by the rematch
    s.state.wait_for_enrichment_idle().await;

    let g = game(&s, "oddinstall").await;
    assert_eq!(g.save_paths.ludusavi_name.as_deref(), Some("Odd Title"));
    let md = g.metadata.expect("metadata via ludusavi steam id");
    assert_eq!(md.steam_appid, Some(424242));
    assert_eq!(md.title, "Odd Title");

    let g = game(&s, "totally-different").await;
    assert_eq!(g.metadata.unwrap().steam_appid, Some(504230));
    assert_eq!(g.save_paths.ludusavi_name.as_deref(), Some("Celeste"));
    assert_eq!(g.save_paths.windows, vec!["<winAppData>/Celeste"]);
}

#[tokio::test]
async fn config_parses_new_sections() {
    let c = plume_server::Config::parse(
        r#"
        [metadata]
        igdb_client_id = "a"
        igdb_client_secret = "b"
        refresh_days = 7
        [ludusavi]
        enabled = false
        refresh_hours = 24
        "#,
    )
    .unwrap();
    assert!(c.metadata.enabled && c.metadata.steam && c.metadata.igdb_configured());
    assert_eq!(c.metadata.refresh_days, 7);
    assert!(!c.ludusavi.enabled);
    assert_eq!(c.ludusavi.refresh_hours, 24);
    assert!(c.ludusavi.url.contains("ludusavi-manifest"));
    let d = plume_server::Config::default();
    assert!(d.metadata.enabled && d.ludusavi.enabled && d.ludusavi.refresh_hours == 168);
    let t = plume_server::Config::for_dirs("a", "b");
    assert!(!t.metadata.enabled && !t.ludusavi.enabled);
}

#[tokio::test]
async fn picked_art_is_served_everywhere_and_survives_a_refetch() {
    let env = mock_env().await;
    let base = env.base.clone();
    let s = TestServer::start_full(
        |lib| write_game(lib, "celeste", &[("celeste.exe", b"MZ")], None),
        |_| {},
        |c| configure(c, &base, true),
    )
    .await;
    s.state.wait_for_enrichment_idle().await;
    let before = game(&s, "celeste").await.art;
    assert!(before.cover && before.rev > 0);

    // Offered covers: IGDB's and the Steam assets the CDN has (not the missing 1x cover).
    let opts: Vec<ArtOption> = s
        .get("/games/celeste/art/cover/options")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let urls: Vec<&str> = opts.iter().map(|o| o.url.as_str()).collect();
    assert!(
        urls.iter()
            .any(|u| u.ends_with("/t_cover_big_2x/co3byy.jpg")),
        "{urls:?}"
    );
    assert!(
        urls.iter()
            .any(|u| u.ends_with("/504230/library_600x900_2x.jpg")),
        "{urls:?}"
    );
    assert!(
        !urls.iter().any(|u| u.ends_with("/library_600x900.jpg")),
        "{urls:?}"
    );
    assert!(opts.iter().all(|o| !o.chosen));

    // Pick an offered image (the Steam logo stands in for any image URL).
    let pick = format!("{base}/cdn/store_item_assets/steam/apps/504230/logo.png");
    let r = s
        .client
        .put(s.url("/games/celeste/art/cover"))
        .json(&json!({ "url": pick }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let after: GameInfo = r.json().await.unwrap();
    assert!(after.art.rev > before.rev);
    assert_eq!(art_bytes(&s, "celeste", "cover").await.1, PNG);

    // It is still the cover after the metadata is fetched again.
    s.client
        .post(s.url("/games/celeste/metadata/refresh"))
        .send()
        .await
        .unwrap();
    assert_eq!(art_bytes(&s, "celeste", "cover").await.1, PNG);

    // An uploaded file.
    let up = b"\xFF\xD8\xFF\xE0UPLOADED".to_vec();
    let r = s
        .client
        .post(s.url("/games/celeste/art/hero"))
        .body(up.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(art_bytes(&s, "celeste", "hero").await.1, up);
    let not_image = s
        .client
        .post(s.url("/games/celeste/art/hero"))
        .body("hello")
        .send()
        .await
        .unwrap();
    assert_eq!(not_image.status(), 400);
    let bad_url = s
        .client
        .put(s.url("/games/celeste/art/cover"))
        .json(&json!({ "url": "file:///etc/passwd" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_url.status(), 400);

    // Back to the default.
    let rev = game(&s, "celeste").await.art.rev;
    let r = s
        .client
        .delete(s.url("/games/celeste/art/cover"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(art_bytes(&s, "celeste", "cover").await.1, JPG);
    assert!(game(&s, "celeste").await.art.rev > rev);
}
