//! Discover against local mock GOG / Steam servers serving real-shape fixtures.

mod common;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use common::{spawn_router, write_game, TestServer};
use plume_core::api::*;
use serde_json::{json, Value};

fn fixture(name: &str) -> Value {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/discover")
        .join(name);
    serde_json::from_str(&std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p:?}: {e}")))
        .unwrap()
}

#[derive(Default)]
struct Mock {
    catalog_calls: Mutex<Vec<HashMap<String, String>>>,
    v2_calls: AtomicUsize,
    v1_calls: AtomicUsize,
    featured_calls: AtomicUsize,
    search_calls: AtomicUsize,
    search_terms: Mutex<Vec<String>>,
    fail_gog: AtomicBool,
    fail_steam: AtomicBool,
    v2_broken: AtomicBool,
    delay_ms: AtomicU64,
    /// Appended to the first catalog product title of the trending fixture.
    title_suffix: Mutex<String>,
    /// Also turns that first trending product into a `pack`.
    first_is_pack: AtomicBool,
    /// Replaces the Steam storesearch response when set.
    steam_search_override: Mutex<Option<Value>>,
    /// Steam appids without hash-less library art on the CDN.
    no_library_art: Mutex<Vec<u64>>,
    /// Apps that GetItems answers for with hashed art paths.
    hashed_art: Mutex<Vec<u64>>,
    /// Query strings of Steam store-search (top sellers) calls.
    steam_search_queries: Mutex<Vec<HashMap<String, String>>>,
    /// Catalog product ids tagged `nsfw` in every response.
    adult_ids: Mutex<Vec<String>>,
}

impl Mock {
    fn catalog_count(&self) -> usize {
        self.catalog_calls.lock().unwrap().len()
    }
    fn last_catalog(&self) -> HashMap<String, String> {
        self.catalog_calls.lock().unwrap().last().cloned().unwrap()
    }
}

type M = State<Arc<Mock>>;

async fn catalog(State(m): M, Query(q): Query<HashMap<String, String>>) -> Response {
    m.catalog_calls.lock().unwrap().push(q.clone());
    let delay = m.delay_ms.load(Ordering::SeqCst);
    if delay > 0 {
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
    if m.fail_gog.load(Ordering::SeqCst) {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let has = |k: &str, v: &str| q.get(k).is_some_and(|x| x == v);
    let name = if let Some(query) = q.get("query") {
        if query.to_lowercase().contains("baldur") {
            "gog_catalog_trending.json"
        } else {
            "gog_catalog_witcher.json"
        }
    } else if has("releaseStatuses", "in:upcoming") {
        "gog_catalog_upcoming.json"
    } else if has("releaseStatuses", "in:new-arrival") {
        "gog_catalog_new.json"
    } else if has("genres", "in:rpg") {
        "gog_catalog_rpg.json"
    } else {
        "gog_catalog_trending.json"
    };
    let mut v = fixture(name);
    let adult = m.adult_ids.lock().unwrap().clone();
    for p in v["products"].as_array_mut().unwrap() {
        if adult.iter().any(|id| p["id"].as_str() == Some(id)) {
            p["tags"]
                .as_array_mut()
                .unwrap()
                .push(json!({"name": "NSFW", "slug": "nsfw"}));
        }
    }
    if !q.contains_key("query") {
        let limit: usize = q.get("limit").and_then(|l| l.parse().ok()).unwrap_or(0);
        let label = ["genres", "tags", "releaseStatuses", "order"]
            .iter()
            .find_map(|k| q.get(*k))
            .cloned()
            .unwrap_or_default();
        pad_catalog(&mut v, limit, &label);
    }
    if name == "gog_catalog_trending.json" {
        let suffix = m.title_suffix.lock().unwrap().clone();
        if !suffix.is_empty() {
            let t = v["products"][0]["title"].as_str().unwrap().to_string();
            v["products"][0]["title"] = json!(format!("{t}{suffix}"));
        }
        if m.first_is_pack.load(Ordering::SeqCst) {
            v["products"][0]["productType"] = json!("pack");
        }
    }
    Json(v).into_response()
}

/// Fill a catalog page up to `limit` with distinct filler games, like a real catalog page
/// (the fixtures hold three products each).
fn pad_catalog(v: &mut Value, limit: usize, label: &str) {
    let products = v["products"].as_array_mut().unwrap();
    let template = products[0].clone();
    let label = label
        .trim_start_matches("in:")
        .replace([':', '-', '_'], " ");
    // distinct ids per list
    let base = label
        .bytes()
        .fold(17u64, |h, b| h.wrapping_mul(31).wrapping_add(b as u64))
        % 10_000
        * 1000;
    let mut n = 0u64;
    while products.len() < limit {
        n += 1;
        let mut p = template.clone();
        let id = 100_000_000 + base + n;
        p["id"] = json!(id.to_string());
        p["slug"] = json!(format!("filler_{id}"));
        p["title"] = json!(format!("Filler {label} {n}"));
        products.push(p);
    }
}

/// Same for Steam's featured lists.
fn pad_featured(v: &mut Value) {
    for (list, base) in [
        ("top_sellers", 7_100_000u64),
        ("new_releases", 7_200_000),
        ("coming_soon", 7_300_000),
    ] {
        let items = v[list]["items"].as_array_mut().unwrap();
        let template = items.last().unwrap().clone();
        let mut n = 0;
        while items.len() < 12 {
            n += 1;
            let mut it = template.clone();
            it["id"] = json!(base + n);
            it["name"] = json!(format!("Steam {list} filler {n}"));
            items.push(it);
        }
    }
}

async fn v2_game(State(m): M, Path(id): Path<String>) -> Response {
    m.v2_calls.fetch_add(1, Ordering::SeqCst);
    if m.v2_broken.load(Ordering::SeqCst) {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    if id == "1456460669" {
        Json(fixture("gog_v2_game.json")).into_response()
    } else {
        (StatusCode::NOT_FOUND, Json(json!({"message": "not found"}))).into_response()
    }
}

async fn v1_product(State(m): M, Path(id): Path<String>) -> Response {
    m.v1_calls.fetch_add(1, Ordering::SeqCst);
    if id == "1456460669" {
        Json(fixture("gog_v1_product.json")).into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

async fn featured(State(m): M) -> Response {
    m.featured_calls.fetch_add(1, Ordering::SeqCst);
    if m.fail_steam.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let mut v = fixture("steam_featuredcategories.json");
    pad_featured(&mut v);
    Json(v).into_response()
}

async fn storesearch(State(m): M, Query(q): Query<HashMap<String, String>>) -> Response {
    m.search_calls.fetch_add(1, Ordering::SeqCst);
    m.search_terms.lock().unwrap().push(q["term"].clone());
    if m.fail_steam.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if let Some(v) = m.steam_search_override.lock().unwrap().clone() {
        return Json(v).into_response();
    }
    Json(fixture("steam_storesearch.json")).into_response()
}

async fn steam_search(State(m): M, Query(q): Query<HashMap<String, String>>) -> Response {
    m.steam_search_queries.lock().unwrap().push(q);
    if m.fail_steam.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    Json(json!({ "success": 1, "results_html": topsellers_html() })).into_response()
}

/// Steam's top sellers as the store search's HTML rows. The games out lately get a release
/// date a month back (New arrivals takes Steam best sellers released lately), the rest an old one.
fn topsellers_html() -> String {
    const RECENT: &[&str] = &[
        "Defilade",
        "Call of Duty\u{ae}: Modern Warfare\u{ae} 4",
        "Warhammer 40,000: Dawn of War IV",
        "ACE COMBAT 8: WINGS OF THEVE",
        "Dirt Town",
        "STAR WARS: Galactic Racer\u{2122}",
        "Queen's Domain",
    ];
    let recent = (chrono::Utc::now() - chrono::Duration::days(30))
        .format("%b %d, %Y")
        .to_string();
    let v = fixture("steam_search_topsellers.json");
    let mut html = String::from("<!-- List Items -->");
    for i in v["items"].as_array().unwrap() {
        let name = i["name"].as_str().unwrap();
        let logo = i["logo"].as_str().unwrap();
        let id = logo
            .split("/apps/")
            .nth(1)
            .unwrap()
            .split('/')
            .next()
            .unwrap();
        let date = if RECENT.contains(&name) {
            recent.clone()
        } else {
            "Feb 24, 2022".to_string()
        };
        let name = name.replace('&', "&amp;").replace('\'', "&#39;");
        html.push_str(&format!(
            r#"<a href="https://store.steampowered.com/app/{id}/x/" data-ds-appid="{id}" class="search_result_row">
                <div class="search_name ellipsis"><span class="title">{name}</span></div>
                <div class="search_released responsive_secondrow">{date}</div></a>"#
        ));
    }
    html
}

async fn appdetails(State(m): M, Query(q): Query<HashMap<String, String>>) -> Response {
    if m.fail_steam.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let id = &q["appids"];
    if id == "504230" {
        Json(fixture("steam_appdetails_504230.json")).into_response()
    } else {
        Json(json!({ id: {"success": false} })).into_response()
    }
}

async fn cdn(State(m): M, Path((id, file)): Path<(u64, String)>) -> Response {
    if file.starts_with("library_") && m.no_library_art.lock().unwrap().contains(&id) {
        return StatusCode::NOT_FOUND.into_response();
    }
    StatusCode::OK.into_response()
}

async fn get_items(State(m): M, Query(q): Query<HashMap<String, String>>) -> Response {
    let input: Value = serde_json::from_str(&q["input_json"]).unwrap();
    let hashed = m.hashed_art.lock().unwrap().clone();
    let items: Vec<Value> = input["ids"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["appid"].as_u64())
        .filter(|id| hashed.contains(id))
        .map(|id| {
            json!({"appid": id, "success": 1, "assets": {
                "asset_url_format": format!("steam/apps/{id}/abc123/${{FILENAME}}?t=1"),
                "library_capsule_2x": "library_capsule_2x.jpg",
                "library_hero": "library_hero.jpg",
                "header": "header.jpg",
            }})
        })
        .collect();
    Json(json!({"response": {"store_items": items}})).into_response()
}

async fn mock() -> (Arc<Mock>, String) {
    let m = Arc::new(Mock::default());
    let app = Router::new()
        .route("/v1/catalog", get(catalog))
        .route("/v2/games/{id}", get(v2_game))
        .route("/products/{id}", get(v1_product))
        .route("/api/featuredcategories", get(featured))
        .route("/api/storesearch/", get(storesearch))
        .route("/api/appdetails", get(appdetails))
        .route("/search/results/", get(steam_search))
        .route("/store_item_assets/steam/apps/{id}/{file}", get(cdn))
        .route("/IStoreBrowseService/GetItems/v1", get(get_items))
        .with_state(m.clone());
    (m, spawn_router(app).await)
}

async fn start(prepare: impl FnOnce(&std::path::Path)) -> (TestServer, Arc<Mock>, String) {
    let (m, base) = mock().await;
    let b = base.clone();
    let server = TestServer::start_prepared(prepare, move |c| {
        c.discover.enabled = true;
        c.discover.gog_catalog_base_url = Some(b.clone());
        c.discover.gog_api_base_url = Some(b.clone());
        c.metadata.steam_store_base_url = Some(b.clone());
        c.metadata.steam_cdn_base_url = Some(b.clone());
    })
    .await;
    (server, m, base)
}

async fn get_json<T: serde::de::DeserializeOwned>(s: &TestServer, path: &str) -> T {
    let r = s.get(path).send().await.unwrap();
    assert_eq!(r.status(), 200, "GET {path}: {}", r.text().await.unwrap());
    r.json().await.unwrap()
}

fn section<'a>(h: &'a DiscoverHome, id: &str) -> &'a DiscoverSection {
    h.sections
        .iter()
        .find(|s| s.id == id)
        .unwrap_or_else(|| panic!("no section {id}"))
}

/// The one item titled `title` anywhere on the home page (panics if absent or repeated).
fn find_home<'a>(h: &'a DiscoverHome, title: &str) -> (&'a str, &'a DiscoverItem) {
    let hits: Vec<(&str, &DiscoverItem)> = h
        .sections
        .iter()
        .flat_map(|s| s.items.iter().map(move |i| (s.id.as_str(), i)))
        .filter(|(_, i)| i.title == title)
        .collect();
    assert_eq!(hits.len(), 1, "{title} shown {} times", hits.len());
    hits[0]
}

fn on_home(h: &DiscoverHome, title: &str) -> bool {
    h.sections
        .iter()
        .flat_map(|s| &s.items)
        .any(|i| i.title == title)
}

fn find<'a>(items: &'a [DiscoverItem], title: &str) -> &'a DiscoverItem {
    items
        .iter()
        .find(|i| i.title == title)
        .unwrap_or_else(|| panic!("no item {title}"))
}

// ------------------------------------------------------------------------------------

#[tokio::test]
async fn disabled_by_default_returns_bad_request() {
    let s = TestServer::start().await;
    for path in [
        "/discover",
        "/discover/browse",
        "/discover/categories",
        "/discover/items/gog:1",
    ] {
        let r = s.get(path).send().await.unwrap();
        assert_eq!(r.status(), 400, "{path}");
        let e: ApiError = r.json().await.unwrap();
        assert_eq!(e.code, "bad_request");
        assert_eq!(e.message, "discover is disabled");
    }
    let r = s
        .client
        .post(s.url("/discover/items/gog:1/wishlist"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
}

#[tokio::test]
async fn home_sections_order_and_dedup() {
    let (s, _m, base) = start(|_| {}).await;
    let h: DiscoverHome = get_json(&s, "/discover").await;
    let ids: Vec<&str> = h.sections.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(
        ids[..6],
        [
            "spotlight",
            "trending",
            "new",
            "top_rated",
            "upcoming",
            "top_sellers"
        ]
    );
    // then four genre / tag shelves out of the known set
    let shelves = &ids[6..];
    assert_eq!(shelves.len(), 4, "{ids:?}");
    for id in shelves {
        assert!(id.starts_with("genre_") || id.starts_with("tag_"), "{id}");
        let sec = section(&h, id);
        let cat = sec.browse.as_ref().unwrap().category.as_deref().unwrap();
        assert_eq!(cat.replacen(':', "_", 1), *id);
    }
    assert_eq!(h.providers, ["gog", "steam"]);
    assert_eq!(section(&h, "spotlight").layout, SectionLayout::Hero);
    assert_eq!(section(&h, "trending").layout, SectionLayout::Shelf);
    assert_eq!(section(&h, "new").layout, SectionLayout::Capsules);
    assert_eq!(section(&h, "top_rated").layout, SectionLayout::Capsules);
    assert_eq!(
        section(&h, "top_rated")
            .browse
            .as_ref()
            .unwrap()
            .sort
            .as_deref(),
        Some("rating")
    );
    assert!(section(&h, "top_sellers").browse.is_none());
    assert!(section(&h, "spotlight").items.len() <= 6);
    for sec in &h.sections[1..] {
        assert!(sec.items.len() >= 4 && sec.items.len() <= 16, "{}", sec.id);
    }

    // categories come from the catalog's `filters`
    let cats: Vec<&str> = h.categories.iter().map(|c| c.id.as_str()).collect();
    assert!(cats.contains(&"genre:rpg"));
    assert!(cats.contains(&"feature:coop"));
    assert!(h
        .categories
        .iter()
        .any(|c| c.kind == "tag" && c.id.starts_with("tag:")));
    assert!(
        !cats.contains(&"tag:adventure"),
        "tags duplicating a genre are dropped"
    );

    // no game twice anywhere on the page; no noise (hardware, soundtracks)
    let mut seen = std::collections::HashSet::new();
    for sec in &h.sections {
        for i in &sec.items {
            assert!(
                seen.insert(plume_core::meta::normalize_title(&i.title)),
                "{} shown twice (again in {})",
                i.title,
                sec.id
            );
            assert_ne!(i.title, "Steam Deck");
            assert!(!i.title.contains("Soundtrack"));
        }
    }
    for i in &section(&h, "spotlight").items {
        assert!(i.hero_url.is_some());
    }
    for i in &section(&h, "top_rated").items {
        assert!(i.rating.is_some_and(|r| r > 0.0), "{} unrated", i.title);
    }

    // Baldur's Gate 3 is on both stores: one item, GOG data, both ids
    let (_, bg3) = find_home(&h, "Baldur's Gate 3");
    assert_eq!(bg3.key, "gog:1456460669");
    assert_eq!(bg3.gog_id, Some(1456460669));
    assert_eq!(
        bg3.steam_appid,
        Some(1086940),
        "Steam id merged from the Steam lists"
    );
    assert!(
        bg3.stores.iter().any(|l| l.store == "gog")
            && bg3.stores.iter().any(|l| l.store == "steam")
    );
    assert_eq!(bg3.release_date.as_deref(), Some("2023-08-03"));
    assert_eq!(bg3.release_year, Some(2023));
    assert_eq!(bg3.rating, Some(92.0));
    assert!(bg3.platforms.contains(&"macos".to_string()));
    // GOG art: portrait cover, capsule and hero
    assert!(bg3
        .cover_url
        .as_deref()
        .unwrap()
        .ends_with("_glx_vertical_cover.jpg"));
    assert!(bg3
        .header_url
        .as_deref()
        .unwrap()
        .ends_with("_product_card_v2_mobile_slider_639.jpg"));
    assert!(bg3.hero_url.as_deref().unwrap().contains("gog-statics.com"));

    // Steam-only ELDEN RING, with Steam art from the (mock) CDN
    let (sec, er) = find_home(&h, "ELDEN RING");
    assert!(sec == "spotlight" || sec == "top_sellers", "{sec}");
    assert_eq!(er.key, "steam:1245620");
    assert_eq!(er.gog_id, None);
    assert_eq!(
        er.cover_url.as_deref(),
        Some(
            format!("{base}/store_item_assets/steam/apps/1245620/library_600x900_2x.jpg").as_str()
        )
    );
    assert!(er
        .hero_url
        .as_deref()
        .unwrap()
        .ends_with("library_hero.jpg"));

    // upcoming: GOG coming-soon items plus Steam coming soon
    let up = section(&h, "upcoming");
    let (sec, mr) = find_home(&h, "MR. RECORDS");
    assert_eq!(sec, "upcoming");
    assert!(mr.coming_soon);
    assert!(up.items.iter().all(|i| i.coming_soon));

    // stable within the day
    let again: DiscoverHome = get_json(&s, "/discover").await;
    assert_eq!(again, h);
}

#[tokio::test]
async fn steam_art_missing_on_cdn_is_dropped() {
    let (s, m, _) = start(|_| {}).await;
    *m.no_library_art.lock().unwrap() = vec![5246700]; // Defilade, a Steam top seller
    let h: DiscoverHome = get_json(&s, "/discover").await;
    let (_, it) = find_home(&h, "Defilade");
    assert_eq!(it.key, "steam:5246700");
    assert_eq!(it.cover_url, None);
    assert_eq!(it.hero_url, None);
    assert!(it.header_url.is_some(), "landscape header stays");
}

#[tokio::test]
async fn steam_art_under_a_content_hash_comes_from_get_items() {
    let (s, m, base) = start(|_| {}).await;
    // Defilade has no art at the hash-less paths, only under a content hash.
    *m.no_library_art.lock().unwrap() = vec![5246700];
    *m.hashed_art.lock().unwrap() = vec![5246700];
    let h: DiscoverHome = get_json(&s, "/discover").await;
    let (_, it) = find_home(&h, "Defilade");
    assert_eq!(
        it.cover_url.as_deref(),
        Some(
            format!(
                "{base}/store_item_assets/steam/apps/5246700/abc123/library_capsule_2x.jpg?t=1"
            )
            .as_str()
        )
    );
    assert_eq!(
        it.hero_url.as_deref(),
        Some(
            format!("{base}/store_item_assets/steam/apps/5246700/abc123/library_hero.jpg?t=1")
                .as_str()
        )
    );
    // The banner too: wide rows showed an empty box for the hash-less header.jpg.
    assert_eq!(
        it.header_url.as_deref(),
        Some(
            format!("{base}/store_item_assets/steam/apps/5246700/abc123/header.jpg?t=1")
                .as_str()
        )
    );
}

#[tokio::test]
async fn gog_bundles_are_hidden_but_single_game_packs_stay() {
    let (s, m, _) = start(|_| {}).await;
    // Turns the first trending product (a game) into a multi-game pack.
    *m.title_suffix.lock().unwrap() = " + Sequel Bundle".into();
    m.first_is_pack.store(true, Ordering::SeqCst);
    let h: DiscoverHome = get_json(&s, "/discover").await;
    let titles: Vec<&str> = h
        .sections
        .iter()
        .flat_map(|sec| sec.items.iter().map(|i| i.title.as_str()))
        .collect();
    assert!(
        titles.iter().all(|t| !t.ends_with(" + Sequel Bundle")),
        "{titles:?}"
    );
    // Cyberpunk 2077: Ultimate Edition is a pack too, but one game.
    assert!(
        titles.contains(&"Cyberpunk 2077: Ultimate Edition"),
        "{titles:?}"
    );
}

#[tokio::test]
async fn steam_top_sellers_come_from_store_search() {
    let (s, m, _) = start(|_| {}).await;
    let h: DiscoverHome = get_json(&s, "/discover").await;
    let q = m.steam_search_queries.lock().unwrap()[0].clone();
    assert_eq!(q["filter"], "topsellers");
    assert_eq!(q["hidef2p"], "1", "no free-to-play games");
    assert_eq!(q["category1"], "998", "games only, no hardware");
    let top = section(&h, "top_sellers");
    assert!(top.items.iter().all(|i| i.key.starts_with("steam:")));
    assert!(!on_home(&h, "Steam Deck"));
    // New arrivals: Steam best sellers released lately, never the old ones.
    let new = section(&h, "new");
    assert!(!new.items.is_empty());
    assert!(!new
        .items
        .iter()
        .any(|i| ["ELDEN RING", "Rust", "Cyberpunk 2077"].contains(&i.title.as_str())));
    // Steam's chronological coming-soon list only fills in when GOG has none
    assert!(section(&h, "upcoming")
        .items
        .iter()
        .all(|i| i.key.starts_with("gog:")));
}

#[tokio::test]
async fn adult_only_games_are_hidden() {
    let (s, m, _) = start(|_| {}).await;
    // MR. RECORDS (upcoming fixture) gets GOG's `nsfw` tag
    let (_, mr) = {
        let h: DiscoverHome = get_json(&s, "/discover").await;
        let (sec, i) = find_home(&h, "MR. RECORDS");
        (sec.to_string(), i.key.clone())
    };
    m.adult_ids
        .lock()
        .unwrap()
        .push(mr.trim_start_matches("gog:").to_string());
    s.state.discover().unwrap().expire_cache().await;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let h: DiscoverHome = get_json(&s, "/discover").await;
        if !on_home(&h, "MR. RECORDS") {
            break;
        }
        assert!(Instant::now() < deadline, "adult game still shown");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let page: BrowsePage = get_json(&s, "/discover/browse?sort=upcoming").await;
    assert!(page.items.iter().all(|i| i.title != "MR. RECORDS"));
}

#[tokio::test]
async fn owned_and_wishlist_annotations() {
    let (s, _m, _) = start(|lib| {
        // matches by normalized title (slug -> "Baldurs Gate 3")
        write_game(lib, "baldurs-gate-3", &[("a.bin", b"x")], None);
        // matches ELDEN RING by steam appid only
        write_game(
            lib,
            "er",
            &[("b.bin", b"x")],
            Some("title = \"Some Other Title\"\nsteam_appid = 1245620\n"),
        );
    })
    .await;
    let r = s
        .client
        .post(s.url("/wishlist"))
        .json(&json!({"title": "Cyberpunk", "gog_id": 1274966284u64}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    let w: WishlistItem = r.json().await.unwrap();
    assert_eq!(
        w.gog_id,
        Some(1274966284),
        "gog_id round-trips through the wishlist"
    );

    let h: DiscoverHome = get_json(&s, "/discover").await;
    // owned games are left off the home page (by title and by Steam appid)
    assert!(!on_home(&h, "Baldur's Gate 3"));
    assert!(!on_home(&h, "ELDEN RING"));
    // wishlisted ones stay, marked
    let (_, cp) = find_home(&h, "Cyberpunk 2077: Ultimate Edition");
    assert_eq!(cp.owned_game_id, None);
    assert_eq!(cp.wishlist_id, Some(w.id), "matched by gog_id, not title");
    // browse and detail still list owned games, annotated
    let page: BrowsePage = get_json(&s, "/discover/browse").await;
    assert_eq!(
        find(&page.items, "Baldur's Gate 3")
            .owned_game_id
            .as_deref(),
        Some("baldurs-gate-3")
    );
    assert_eq!(
        find(&page.items, "Cyberpunk 2077: Ultimate Edition").wishlist_id,
        Some(w.id)
    );
    let d: DiscoverDetail = get_json(&s, "/discover/items/gog:1456460669").await;
    assert_eq!(d.item.owned_game_id.as_deref(), Some("baldurs-gate-3"));
}

#[tokio::test]
async fn browse_params_map_to_gog_query() {
    let (s, m, _) = start(|_| {}).await;
    let page: BrowsePage = get_json(
        &s,
        "/discover/browse?category=genre:rpg&sort=new&page=2&drm_free_only=true",
    )
    .await;
    assert_eq!(page.page, 2);
    assert_eq!(page.total_pages, Some(60), "from the catalog `pages` field");
    assert_eq!(page.total_results, Some(180));
    assert!(!page.items.is_empty());
    let q = m.last_catalog();
    let expect = [
        ("order", "desc:releaseDate"),
        ("releaseStatuses", "in:new-arrival"),
        ("genres", "in:rpg"),
        ("page", "2"),
        ("limit", "48"),
        ("productType", "in:game,pack"),
        ("countryCode", "US"),
        ("currencyCode", "USD"),
        ("locale", "en-US"),
    ];
    for (k, v) in expect {
        assert_eq!(q.get(k).map(String::as_str), Some(v), "param {k}: {q:?}");
    }
    assert!(!q.contains_key("query") && !q.contains_key("tags"));

    let cases: [(&str, &[(&str, &str)]); 5] = [
        (
            "sort=upcoming",
            &[
                ("order", "desc:trending"),
                ("releaseStatuses", "in:upcoming"),
            ],
        ),
        ("sort=rating", &[("order", "desc:rating")]),
        (
            "sort=title&category=tag:story-rich",
            &[("order", "asc:title"), ("tags", "in:story-rich")],
        ),
        (
            "category=feature:coop",
            &[("order", "desc:trending"), ("features", "in:coop")],
        ),
        (
            "q=the%20witcher&category=rpg",
            &[("query", "like:the witcher"), ("genres", "in:rpg")],
        ),
    ];
    for (qs, expect) in cases {
        let _: BrowsePage = get_json(&s, &format!("/discover/browse?{qs}")).await;
        let q = m.last_catalog();
        for (k, v) in expect.iter().copied() {
            assert_eq!(q.get(k).map(String::as_str), Some(v), "{qs}: {q:?}");
        }
    }

    for bad in [
        "sort=sideways",
        "sort=discount",
        "sort=price",
        "category=genre:a%20b",
        "category=color:red",
    ] {
        let r = s
            .get(&format!("/discover/browse?{bad}"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 400, "{bad}");
        assert_eq!(r.json::<ApiError>().await.unwrap().code, "bad_request");
    }
}

#[tokio::test]
async fn browse_search_merges_steam() {
    let (s, m, _) = start(|_| {}).await;
    // all Steam hits have a GOG twin (matched by title): merged, not duplicated
    let page: BrowsePage = get_json(&s, "/discover/browse?q=witcher%203").await;
    assert_eq!(m.search_calls.load(Ordering::SeqCst), 1);
    assert_eq!(m.search_terms.lock().unwrap()[0], "witcher 3");
    let titles: Vec<&str> = page.items.iter().map(|i| i.title.as_str()).collect();
    assert_eq!(
        titles,
        [
            "The Witcher 3: Wild Hunt \u{2014} Remastered",
            "The Witcher 3 REDkit",
            "The Witcher 3: Wild Hunt \u{2014} Songs of the Past"
        ]
    );
    let w3 = &page.items[0];
    assert_eq!(w3.key, "gog:1640424747");
    assert_eq!(w3.steam_appid, Some(292030));
    assert!(w3.drm_free);

    // a Steam-only hit is merged in, and the title that answers the search comes first (the
    // mock GOG answers every search with its Witcher titles)
    *m.steam_search_override.lock().unwrap() = Some(json!({"total": 1, "items": [
        {"type": "app", "id": 70, "name": "Half-Life", "price": {"currency": "USD", "initial": 999, "final": 499},
         "platforms": {"windows": true, "mac": false, "linux": true}, "metascore": "96"},
        {"type": "bundle", "id": 71, "name": "Half-Life Bundle"}
    ]}));
    let page: BrowsePage = get_json(&s, "/discover/browse?q=half").await;
    let half = page.items.first().unwrap();
    assert_eq!(
        (half.key.as_str(), half.title.as_str()),
        ("steam:70", "Half-Life")
    );
    assert!(!half.drm_free);
    assert_eq!(half.platforms, ["windows", "linux"]);
    assert_eq!(half.rating, Some(96.0));
    assert_eq!(
        page.items
            .iter()
            .filter(|i| i.key.starts_with("steam:"))
            .count(),
        1,
        "bundles skipped"
    );

    // no Steam search for DRM-free only, categories, page > 1, or without q
    let before = m.search_calls.load(Ordering::SeqCst);
    for qs in [
        "q=a&drm_free_only=true",
        "q=b&category=genre:rpg",
        "q=c&page=2",
        "sort=new",
    ] {
        let _: BrowsePage = get_json(&s, &format!("/discover/browse?{qs}")).await;
    }
    assert_eq!(m.search_calls.load(Ordering::SeqCst), before);
}

#[tokio::test]
async fn categories_endpoint_and_single_flight() {
    let (s, m, _) = start(|_| {}).await;
    m.delay_ms.store(150, Ordering::SeqCst);
    // five concurrent cold requests share one provider call
    let mut handles = vec![];
    for _ in 0..5 {
        let (c, url) = (s.client.clone(), s.url("/discover/categories"));
        handles.push(tokio::spawn(async move {
            c.get(url)
                .send()
                .await
                .unwrap()
                .json::<Vec<DiscoverCategory>>()
                .await
                .unwrap()
        }));
    }
    let mut results = vec![];
    for h in handles {
        results.push(h.await.unwrap());
    }
    assert_eq!(m.catalog_count(), 1, "single flight");
    assert!(results.iter().all(|r| *r == results[0]));
    let cats = &results[0];
    assert!(cats
        .iter()
        .any(|c| c.id == "genre:rpg" && c.kind == "genre" && c.name == "Role-playing"));
    assert!(cats
        .iter()
        .any(|c| c.id == "feature:coop" && c.kind == "feature"));
    assert!(
        cats.iter().any(|c| c.id == "tag:indie" && c.kind == "tag")
            || cats.iter().any(|c| c.kind == "tag")
    );
    assert!(cats
        .iter()
        .all(|c| ["genre", "tag", "feature"].contains(&c.kind.as_str())));
    let _: Vec<DiscoverCategory> = get_json(&s, "/discover/categories").await;
    assert_eq!(m.catalog_count(), 1, "cached");
}

#[tokio::test]
async fn detail_converts_html_and_collects_media() {
    let (s, _m, _) = start(|_| {}).await;
    let d: DiscoverDetail = get_json(&s, "/discover/items/gog:1456460669").await;
    assert_eq!(d.item.title, "Baldur's Gate 3");
    let text = d.description.as_deref().unwrap();
    assert!(
        !text.contains('<') && !text.contains('>'),
        "tags stripped: {text}"
    );
    assert!(!text.contains("webm") && !text.contains("&amp;"));
    assert!(text.starts_with("Cross-platform multiplayer with Steam is supported."));
    assert!(text.contains("\n\n"), "paragraphs are kept");
    assert!(text.contains("Gather your party, and return to the Forgotten Realms"));
    assert_eq!(d.developers, ["Larian Studios"]);
    assert_eq!(d.publishers, ["Larian Studios"]);
    assert!(d.tags.contains(&"Story Rich".to_string()));
    assert!(d.features.contains(&"Single-player".to_string()));
    assert_eq!(d.screenshots.len(), 3);
    assert!(d
        .screenshots
        .iter()
        .all(|u| u.ends_with("_ggvgl_2x.jpg") && u.starts_with("https://images.gog-statics.com/")));
    assert_eq!(d.videos.len(), 2);
    assert_eq!(
        d.videos[0].page_url.as_deref(),
        Some("https://www.youtube.com/watch?v=xg53H-H2gqk")
    );
    assert!(d.videos[0]
        .thumbnail
        .as_deref()
        .unwrap()
        .contains("img.youtube.com"));
    assert!(d.similar.iter().all(|i| i.key != d.item.key) && !d.similar.is_empty());
    assert!(d.item.stores.iter().any(|l| l.store == "gog"));

    // Steam item
    let d: DiscoverDetail = get_json(&s, "/discover/items/steam:504230").await;
    assert_eq!(d.item.title, "Celeste");
    assert_eq!(d.item.release_date.as_deref(), Some("2018-01-25"));
    assert_eq!(d.item.genres, ["Action", "Adventure", "Indie"]);
    assert!(d.developers.contains(&"Maddy Makes Games Inc.".to_string()));
    assert!(d.features.contains(&"Single-player".to_string()));
    assert!(!d.description.as_deref().unwrap().contains('<'));
    assert_eq!(d.screenshots.len(), 3);
    assert_eq!(d.videos.len(), 1);

    // unknown / malformed keys
    for key in ["gog:42", "steam:1", "igdb:5", "gog:abc", "nonsense"] {
        let r = s
            .get(&format!("/discover/items/{key}"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 404, "{key}");
        assert_eq!(r.json::<ApiError>().await.unwrap().code, "not_found");
    }
}

#[tokio::test]
async fn detail_falls_back_to_v1_endpoint() {
    let (s, m, _) = start(|_| {}).await;
    m.v2_broken.store(true, Ordering::SeqCst);
    let d: DiscoverDetail = get_json(&s, "/discover/items/gog:1456460669").await;
    assert_eq!(m.v1_calls.load(Ordering::SeqCst), 1);
    assert_eq!(d.item.title, "Baldur's Gate 3");
    assert!(!d.description.unwrap().contains('<'));
    assert_eq!(d.screenshots.len(), 2);
    assert!(d.screenshots[0].ends_with("_ggvgl_2x.jpg"));
    assert_eq!(d.videos.len(), 2);
}

#[tokio::test]
async fn wishlist_from_item_is_idempotent() {
    let (s, _m, _) = start(|_| {}).await;
    let hooks_before = db_count(&s, "wishlist").await;
    assert_eq!(hooks_before, 0);
    let post = || {
        s.client
            .post(s.url("/discover/items/gog:1456460669/wishlist"))
            .send()
    };
    let r = post().await.unwrap();
    assert_eq!(r.status(), 201);
    let w: WishlistItem = r.json().await.unwrap();
    assert_eq!(w.title, "Baldur's Gate 3");
    assert_eq!(w.gog_id, Some(1456460669));
    assert_eq!(w.status, WishlistStatus::Wanted);
    assert!(w
        .cover_url
        .as_deref()
        .unwrap()
        .ends_with("_glx_vertical_cover.jpg"));
    assert_eq!(
        w.store_url.as_deref(),
        Some("https://www.gog.com/en/game/baldurs_gate_iii")
    );
    let r = post().await.unwrap();
    assert_eq!(r.status(), 200);
    let again: WishlistItem = r.json().await.unwrap();
    assert_eq!(again.id, w.id);
    assert_eq!(db_count(&s, "wishlist").await, 1);
    // visible on the normal wishlist route and on Discover
    let list: Vec<WishlistItem> = get_json(&s, "/wishlist").await;
    assert_eq!(list, vec![w.clone()]);
    let d: DiscoverDetail = get_json(&s, "/discover/items/gog:1456460669").await;
    assert_eq!(d.item.wishlist_id, Some(w.id));
    // PATCH keeps the new fields
    let r = s
        .client
        .patch(s.url(&format!("/wishlist/{}", w.id)))
        .json(&json!({"notes": "soon"}))
        .send()
        .await
        .unwrap();
    let patched: WishlistItem = r.json().await.unwrap();
    assert_eq!(patched.gog_id, Some(1456460669));
    assert_eq!(patched.cover_url, w.cover_url);
    // unknown item
    let r = s
        .client
        .post(s.url("/discover/items/gog:42/wishlist"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
}

#[tokio::test]
async fn an_owned_game_cannot_be_wishlisted() {
    let (s, _m, _) = start(|lib| write_game(lib, "baldurs-gate-3", &[("a.bin", b"x")], None)).await;
    let r = s
        .client
        .post(s.url("/discover/items/gog:1456460669/wishlist"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 409);
    let w: Vec<WishlistItem> = s
        .get("/wishlist")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(w.is_empty());
}

async fn db_count(s: &TestServer, table: &str) -> i64 {
    sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
        .fetch_one(s.state.db())
        .await
        .unwrap()
}

#[tokio::test]
async fn cache_hit_and_stale_while_revalidate() {
    let (s, m, _) = start(|_| {}).await;
    let h1: DiscoverHome = get_json(&s, "/discover").await;
    let (catalog_after_first, featured_after_first) =
        (m.catalog_count(), m.featured_calls.load(Ordering::SeqCst));
    assert!(catalog_after_first >= 8 && featured_after_first == 1);
    let h2: DiscoverHome = get_json(&s, "/discover").await;
    assert_eq!(h2, h1);
    assert_eq!(
        m.catalog_count(),
        catalog_after_first,
        "second request is a cache hit"
    );
    assert_eq!(m.featured_calls.load(Ordering::SeqCst), 1);
    assert!(
        db_count(&s, "discover_cache").await >= 1,
        "persisted in SQLite"
    );

    // expire everything; upstream data changes; the stale page is served at once...
    *m.title_suffix.lock().unwrap() = " (Patched)".to_string();
    s.state.discover().unwrap().expire_cache().await;
    let stale: DiscoverHome = get_json(&s, "/discover").await;
    assert!(on_home(&stale, "Baldur's Gate 3"));
    // ...and refreshed in the background
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let h: DiscoverHome = get_json(&s, "/discover").await;
        if on_home(&h, "Baldur's Gate 3 (Patched)") {
            break;
        }
        assert!(Instant::now() < deadline, "background refresh never landed");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        m.featured_calls.load(Ordering::SeqCst),
        2,
        "exactly one refresh"
    );
}

#[tokio::test]
async fn one_provider_failing_still_yields_a_page() {
    // GOG down
    let (s, m, _) = start(|_| {}).await;
    m.fail_gog.store(true, Ordering::SeqCst);
    let h: DiscoverHome = get_json(&s, "/discover").await;
    assert_eq!(h.providers, ["steam"]);
    let ids: Vec<&str> = h.sections.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["spotlight", "new", "upcoming", "top_sellers"]);
    assert!(h
        .sections
        .iter()
        .flat_map(|s| &s.items)
        .all(|i| i.key.starts_with("steam:")));
    assert!(h.categories.is_empty());

    // Steam down
    let (s, m, _) = start(|_| {}).await;
    m.fail_steam.store(true, Ordering::SeqCst);
    let h: DiscoverHome = get_json(&s, "/discover").await;
    assert_eq!(h.providers, ["gog"]);
    assert!(section(&h, "trending").items.len() >= 4);
    assert!(h.sections.iter().all(|s| s.id != "top_sellers"));
    assert!(!h.categories.is_empty());
    // search without Steam still returns the GOG results
    let page: BrowsePage = get_json(&s, "/discover/browse?q=witcher").await;
    assert_eq!(page.items.len(), 3);

    // everything down: an error, not an empty page
    let (s, m, _) = start(|_| {}).await;
    m.fail_gog.store(true, Ordering::SeqCst);
    m.fail_steam.store(true, Ordering::SeqCst);
    let r = s.get("/discover").send().await.unwrap();
    assert_eq!(r.status(), 500);
    // the failure is remembered briefly instead of hammering the providers
    let calls = m.catalog_count();
    let r = s.get("/discover").send().await.unwrap();
    assert_eq!(r.status(), 500);
    assert_eq!(m.catalog_count(), calls);
}

#[tokio::test]
async fn failed_refresh_keeps_serving_stale_data() {
    let (s, m, _) = start(|_| {}).await;
    let h1: DiscoverHome = get_json(&s, "/discover").await;
    m.fail_gog.store(true, Ordering::SeqCst);
    m.fail_steam.store(true, Ordering::SeqCst);
    s.state.discover().unwrap().expire_cache().await;
    let calls = m.catalog_count();
    let h2: DiscoverHome = get_json(&s, "/discover").await;
    assert_eq!(h2, h1);
    // wait for the (failing) background refresh to have run
    let deadline = Instant::now() + Duration::from_secs(5);
    while m.catalog_count() == calls {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let h3: DiscoverHome = get_json(&s, "/discover").await;
    assert_eq!(h3, h1);
}

#[tokio::test]
async fn cache_entries_are_persisted_with_ttl() {
    let (s, m, _) = start(|_| {}).await;
    let _: Vec<DiscoverCategory> = get_json(&s, "/discover/categories").await;
    let calls = m.catalog_count();
    let row: (String, i64) =
        sqlx::query_as("SELECT value, expires_at FROM discover_cache WHERE key = 'categories'")
            .fetch_one(s.state.db())
            .await
            .unwrap();
    let cats: Vec<DiscoverCategory> = serde_json::from_str(&row.0).unwrap();
    assert!(!cats.is_empty());
    assert!(
        row.1 > chrono::Utc::now().timestamp() + 23 * 3600,
        "categories TTL is 24h"
    );
    assert_eq!(m.catalog_count(), calls);
}

// ---- "Recommended for you" and feedback --------------------------------------------------

#[tokio::test]
async fn recommended_for_you_follows_the_library_and_feedback() {
    let (s, _m, _) = start(|lib| {
        common::write_game(lib, "hollow-knight", &[("hk.exe", b"MZ")], None);
    })
    .await;
    // The genres an online metadata match would have stored for the library game.
    let md = json!({"source": "steam", "title": "Hollow Knight", "genres": ["Role-playing (RPG)"], "fetched_at": 0});
    sqlx::query("INSERT INTO game_metadata (game_id, metadata_json) VALUES (?, ?)")
        .bind("hollow-knight")
        .bind(md.to_string())
        .execute(s.state.db())
        .await
        .unwrap();

    let h: DiscoverHome = get_json(&s, "/discover").await;
    let ids: Vec<&str> = h.sections.iter().map(|x| x.id.as_str()).collect();
    assert_eq!(
        ids.iter().position(|i| *i == "recommended"),
        Some(1),
        "{ids:?}"
    );
    let rec = &h.sections[1];
    assert_eq!(rec.title, "Recommended for you");
    assert!(rec
        .items
        .iter()
        .all(|i| i.reason.as_deref() == Some("Because you play Hollow Knight")));
    // Only this row carries reasons.
    assert!(h
        .sections
        .iter()
        .filter(|x| x.id != "recommended")
        .all(|x| x.items.iter().all(|i| i.reason.is_none())));

    // "Not interested" hides the item from every list and is listed.
    let first = rec.items[0].clone();
    let http = reqwest::Client::new();
    let r = http
        .put(s.url(&format!("/discover/items/{}/feedback", first.key)))
        .json(&json!({"kind": "not_interested", "title": first.title, "genres": first.genres}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{:?}", r.text().await);
    let h: DiscoverHome = get_json(&s, "/discover").await;
    assert!(
        h.sections
            .iter()
            .all(|x| x.items.iter().all(|i| i.key != first.key)),
        "hidden item still shown"
    );
    let list: Vec<DiscoverFeedback> = get_json(&s, "/discover/feedback").await;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].kind, DiscoverFeedbackKind::NotInterested);

    // Undo brings it back; an unknown key format is rejected.
    let r = http
        .delete(s.url(&format!("/discover/items/{}/feedback", first.key)))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    let list: Vec<DiscoverFeedback> = get_json(&s, "/discover/feedback").await;
    assert!(list.is_empty());
    let r = http
        .put(s.url("/discover/items/not-a-key/feedback"))
        .json(&json!({"kind": "more_like_this"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
}

#[tokio::test]
async fn no_recommendations_without_a_taste() {
    let (s, _m, _) = start(|_| {}).await;
    let h: DiscoverHome = get_json(&s, "/discover").await;
    assert!(h.sections.iter().all(|x| x.id != "recommended"));
}

#[tokio::test]
async fn igdb_similar_games_lead_the_recommendations() {
    // Fake Twitch token + IGDB: the library game (IGDB 100) lists two similar games, one sold on
    // GOG and Steam, one on Steam only, and one with no store page (left out).
    async fn token() -> Json<Value> {
        Json(json!({"access_token": "t", "expires_in": 3600}))
    }
    async fn games(body: String) -> Json<Value> {
        if body.contains("similar_games.") {
            return Json(
                json!([{ "id": 100, "themes": [{"name": "Business"}], "similar_games": [
                    {"id": 201, "name": "Shapez 2: Factory", "genres": [{"name": "Puzzle"}, {"name": "Simulator"}],
                     "themes": [{"name": "Business"}], "total_rating": 88.0, "total_rating_count": 9,
                     "cover": {"image_id": "abc"}, "game_type": 0,
                     "external_games": [{"category": 1, "uid": "2162800"}, {"category": 5, "uid": "1200000001"}]},
                    {"id": 202, "name": "Rise of Industry", "genres": [{"name": "Strategy"}],
                     "total_rating": 65.0, "game_type": 0,
                     "external_games": [{"external_game_source": 1, "uid": "671440"}]},
                    {"id": 204, "name": "Molek-Syntez", "genres": [{"name": "Puzzle"}], "game_type": 0,
                     "external_games": [{"category": 1, "uid": "1168880"}]},
                    {"id": 205, "name": "7 Billion Humans", "genres": [{"name": "Puzzle"}], "game_type": 0,
                     "external_games": [{"category": 1, "uid": "792100"}]},
                    {"id": 206, "name": "Some DLC", "genres": [{"name": "Puzzle"}], "game_type": 1,
                     "external_games": [{"category": 1, "uid": "1"}]},
                    {"id": 203, "name": "Dragon City", "genres": [{"name": "Simulator"}], "game_type": 0}
                ]}]),
            );
        }
        Json(json!([]))
    }
    let igdb = spawn_router(
        Router::new()
            .route("/oauth2/token", post(token))
            .route("/v4/games", post(games)),
    )
    .await;
    let (m, base) = mock().await;
    let (b, i) = (base.clone(), igdb.clone());
    let s = TestServer::start_prepared(
        |lib| common::write_game(lib, "kaizen", &[("k.exe", b"MZ")], None),
        move |c| {
            c.discover.enabled = true;
            c.discover.gog_catalog_base_url = Some(b.clone());
            c.discover.gog_api_base_url = Some(b.clone());
            c.metadata.steam_store_base_url = Some(b.clone());
            c.metadata.steam_cdn_base_url = Some(b.clone());
            // No enrichment: it would replace the metadata the test writes below.
            c.metadata.enabled = false;
            c.metadata.igdb_client_id = Some("id".into());
            c.metadata.igdb_client_secret = Some("secret".into());
            c.metadata.twitch_token_url = Some(format!("{i}/oauth2/token"));
            c.metadata.igdb_base_url = Some(format!("{i}/v4"));
            c.metadata.igdb_image_base_url = Some(format!("{i}/img"));
        },
    )
    .await;
    let _ = m;
    let md = json!({"source": "igdb", "title": "Kaizen", "igdb_id": 100,
                    "genres": ["Puzzle", "Simulator", "Strategy"], "fetched_at": 0});
    sqlx::query("INSERT INTO game_metadata (game_id, metadata_json) VALUES (?, ?)")
        .bind("kaizen")
        .bind(md.to_string())
        .execute(s.state.db())
        .await
        .unwrap();

    let h: DiscoverHome = get_json(&s, "/discover").await;
    let rec = h
        .sections
        .iter()
        .find(|x| x.id == "recommended")
        .expect("row");
    // Similar games lead, each with the library game that lists it.
    assert_eq!(rec.items[0].key, "gog:1200000001");
    for key in [
        "gog:1200000001",
        "steam:671440",
        "steam:1168880",
        "steam:792100",
    ] {
        let it = rec
            .items
            .iter()
            .position(|i| i.key == key)
            .unwrap_or_else(|| panic!("{key} missing"));
        assert!(it < 4, "{key} is not among the first four");
        assert_eq!(rec.items[it].reason.as_deref(), Some("Similar to Kaizen"));
    }
    let shapez = &rec.items[0];
    assert_eq!(shapez.title, "Shapez 2: Factory");
    assert_eq!(shapez.steam_appid, Some(2162800));
    assert_eq!(
        shapez.cover_url.as_deref(),
        Some(format!("{igdb}/img/t_cover_big_2x/abc.jpg").as_str())
    );
    assert!(
        rec.items.iter().all(|i| i.title != "Dragon City"),
        "no store page, left out"
    );
}

#[tokio::test]
async fn store_items_point_at_their_library_game_even_with_only_saves() {
    let (s, _m, _) = start(|_| {}).await;
    let r = s
        .client
        .post(s.url("/save-only-games"))
        .json(&json!({"title": "Rust", "steam_appid": 252490u64}))
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    let h: DiscoverHome = get_json(&s, "/discover").await;
    let (_, rust) = find_home(&h, "Rust");
    // Not owned (it can still be wishlisted for its files), but it is that library game.
    assert_eq!(rust.owned_game_id, None);
    assert_eq!(rust.library_game_id.as_deref(), Some("rust"));
}
