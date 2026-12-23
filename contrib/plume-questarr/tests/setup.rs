//! Automatic setup and progress reporting against a mock of a brand-new Questarr and a mock
//! Plume: from a username and password to working webhooks and progress bars.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use plume_questarr::config::{Config, Updates};
use plume_questarr::state::Outcome;
use plume_questarr::{progress, provision, sync, App};
use serde_json::{json, Value};

#[derive(Default)]
struct Q {
    users: Vec<(String, String)>,
    igdb: Option<Value>,
    keys: Vec<String>,
    webhooks: Vec<Value>,
    import_config: Value,
    settings: Value,
    games: Vec<Value>,
    downloads: Vec<Value>,
    live: Vec<Value>,
    deleted: Vec<String>,
    /// `(game id, release title)`.
    blacklist: Vec<(String, String)>,
    /// `(game id, new status)`.
    statuses: Vec<(String, String)>,
}

#[derive(Default)]
struct P {
    webhooks: Vec<(String, Value)>,
    progress: Vec<(String, Option<Value>)>,
    wishlist: Vec<Value>,
    games: Vec<Value>,
    deleted: Vec<String>,
}

type QS = Arc<Mutex<Q>>;
type PS = Arc<Mutex<P>>;

async fn serve(router: Router) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
    format!("http://{addr}")
}

fn authed(h: &HeaderMap) -> bool {
    h.get("authorization").and_then(|v| v.to_str().ok()) == Some("Bearer jwt")
}

async fn questarr(q: QS) -> String {
    let r = Router::new()
        .route(
            "/api/auth/status",
            get(|State(s): State<QS>| async move {
                Json(json!({ "hasUsers": !s.lock().unwrap().users.is_empty() }))
            }),
        )
        .route(
            "/api/auth/setup",
            post(|State(s): State<QS>, Json(b): Json<Value>| async move {
                let mut g = s.lock().unwrap();
                if !g.users.is_empty() {
                    return StatusCode::FORBIDDEN;
                }
                g.users.push((
                    b["username"].as_str().unwrap().into(),
                    b["password"].as_str().unwrap().into(),
                ));
                g.igdb = Some(json!([b["igdbClientId"], b["igdbClientSecret"]]));
                StatusCode::OK
            }),
        )
        .route(
            "/api/auth/login",
            post(|State(s): State<QS>, Json(b): Json<Value>| async move {
                let g = s.lock().unwrap();
                let ok = g
                    .users
                    .iter()
                    .any(|(u, p)| b["username"] == *u && b["password"] == *p);
                if ok {
                    (StatusCode::OK, Json(json!({ "token": "jwt" })))
                } else {
                    (StatusCode::UNAUTHORIZED, Json(json!({ "error": "no" })))
                }
            }),
        )
        .route(
            "/api/api-keys",
            post(
                |State(s): State<QS>, h: HeaderMap, Json(b): Json<Value>| async move {
                    assert!(authed(&h));
                    assert_eq!(b["scope"], "library:write");
                    let mut g = s.lock().unwrap();
                    let key = format!("qk-{}", g.keys.len() + 1);
                    g.keys.push(key.clone());
                    (StatusCode::CREATED, Json(json!({ "id": "k", "key": key })))
                },
            ),
        )
        .route(
            "/api/integration/ping",
            get(|State(s): State<QS>, h: HeaderMap| async move {
                let key = h
                    .get("x-api-key")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if s.lock().unwrap().keys.iter().any(|k| k == key) {
                    (
                        StatusCode::OK,
                        Json(json!({ "service": "questarr", "scope": "library:write" })),
                    )
                } else {
                    (StatusCode::UNAUTHORIZED, Json(json!({})))
                }
            }),
        )
        .route(
            "/api/webhooks",
            get(|State(s): State<QS>| async move {
                Json(json!({ "subscriptions": s.lock().unwrap().webhooks }))
            })
            .post(|State(s): State<QS>, Json(mut b): Json<Value>| async move {
                let mut g = s.lock().unwrap();
                b["id"] = json!(format!("w{}", g.webhooks.len() + 1));
                g.webhooks.push(b.clone());
                (StatusCode::CREATED, Json(b))
            }),
        )
        .route(
            "/api/webhooks/{id}",
            axum::routing::patch(
                |State(s): State<QS>, Path(id): Path<String>, Json(b): Json<Value>| async move {
                    let mut g = s.lock().unwrap();
                    let w = g.webhooks.iter_mut().find(|w| w["id"] == id).unwrap();
                    for (k, v) in b.as_object().unwrap() {
                        w[k] = v.clone();
                    }
                    Json(w.clone())
                },
            ),
        )
        .route(
            "/api/imports/config",
            get(|State(s): State<QS>| async move { Json(s.lock().unwrap().import_config.clone()) })
                .patch(|State(s): State<QS>, Json(b): Json<Value>| async move {
                    let mut g = s.lock().unwrap();
                    for (k, v) in b.as_object().unwrap() {
                        g.import_config[k] = v.clone();
                    }
                    Json(g.import_config.clone())
                }),
        )
        .route(
            "/api/settings",
            get(|State(s): State<QS>| async move { Json(s.lock().unwrap().settings.clone()) })
                .patch(|State(s): State<QS>, Json(b): Json<Value>| async move {
                    let mut g = s.lock().unwrap();
                    for (k, v) in b.as_object().unwrap() {
                        g.settings[k] = v.clone();
                    }
                    Json(g.settings.clone())
                }),
        )
        .route(
            "/api/games",
            get(|State(s): State<QS>| async move { Json(s.lock().unwrap().games.clone()) }),
        )
        .route(
            "/api/games/{id}",
            axum::routing::delete(|State(s): State<QS>, Path(id): Path<String>| async move {
                let mut g = s.lock().unwrap();
                g.games.retain(|x| x["id"] != id);
                g.deleted.push(format!("game:{id}"));
                Json(json!({ "success": true }))
            }),
        )
        .route(
            "/api/games/{id}/blacklist",
            get(|State(s): State<QS>, Path(id): Path<String>| async move {
                let g = s.lock().unwrap();
                Json(
                    g.blacklist
                        .iter()
                        .filter(|(gid, _)| *gid == id)
                        .map(|(_, t)| json!({ "releaseTitle": t }))
                        .collect::<Vec<_>>(),
                )
            })
            .post(
                |State(s): State<QS>, Path(id): Path<String>, Json(b): Json<Value>| async move {
                    let t = b["releaseTitle"].as_str().unwrap().to_string();
                    s.lock().unwrap().blacklist.push((id, t.clone()));
                    (StatusCode::CREATED, Json(json!({ "releaseTitle": t })))
                },
            ),
        )
        .route(
            "/api/games/{id}/status",
            axum::routing::patch(
                |State(s): State<QS>, Path(id): Path<String>, Json(b): Json<Value>| async move {
                    let st = b["status"].as_str().unwrap().to_string();
                    s.lock().unwrap().statuses.push((id, st));
                    Json(json!({}))
                },
            ),
        )
        .route(
            "/api/system/tasks/{name}/run",
            post(|| async { StatusCode::ACCEPTED }),
        )
        .route(
            "/api/downloaders/{d}/downloads/{h}",
            axum::routing::delete(
                |State(s): State<QS>, Path((_d, h)): Path<(String, String)>| async move {
                    s.lock().unwrap().deleted.push(format!("download:{h}"));
                    Json(json!({ "success": true }))
                },
            ),
        )
        .route(
            "/api/games/{id}/downloads",
            get(|State(s): State<QS>, Path(id): Path<String>| async move {
                let g = s.lock().unwrap();
                Json(
                    g.downloads
                        .iter()
                        .filter(|d| d["gameId"] == id)
                        .cloned()
                        .collect::<Vec<_>>(),
                )
            }),
        )
        .route(
            "/api/downloads",
            get(|State(s): State<QS>| async move {
                Json(json!({ "downloads": s.lock().unwrap().live }))
            }),
        )
        .route(
            "/api/downloads/summary",
            get(|| async { Json(json!({ "g-hades": { "topStatus": "downloading" } })) }),
        )
        .with_state(q);
    serve(r).await
}

async fn plume(p: PS) -> String {
    let r = Router::new()
        .route(
            "/api/v1/webhooks/{name}",
            put(
                |State(s): State<PS>, Path(name): Path<String>, Json(b): Json<Value>| async move {
                    s.lock().unwrap().webhooks.push((name, b.clone()));
                    Json(b)
                },
            ),
        )
        .route(
            "/api/v1/wishlist",
            get(|State(s): State<PS>| async move { Json(s.lock().unwrap().wishlist.clone()) }),
        )
        .route(
            "/api/v1/games",
            get(|State(s): State<PS>| async move { Json(s.lock().unwrap().games.clone()) }),
        )
        .route(
            "/api/v1/games/{id}",
            axum::routing::delete(|State(s): State<PS>, Path(id): Path<String>| async move {
                s.lock().unwrap().deleted.push(id);
                Json(json!({}))
            }),
        )
        .route(
            "/api/v1/{kind}/{id}/progress",
            put(
                |State(s): State<PS>,
                 Path((k, id)): Path<(String, String)>,
                 Json(b): Json<Value>| async move {
                    s.lock()
                        .unwrap()
                        .progress
                        .push((format!("{k}/{id}"), Some(b.clone())));
                    Json(b)
                },
            )
            .delete(
                |State(s): State<PS>, Path((k, id)): Path<(String, String)>| async move {
                    s.lock().unwrap().progress.push((format!("{k}/{id}"), None));
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .with_state(p);
    serve(r).await
}

fn config(purl: String, qurl: String, dir: &std::path::Path) -> Config {
    Config {
        plume_url: purl,
        plume_token: None,
        plume_webhook_secret: None,
        questarr_url: qurl,
        questarr_api_key: None,
        questarr_webhook_secret: None,
        bind: "127.0.0.1:0".into(),
        state_path: dir.join("state.json"),
        reconcile_interval: None,
        scan_delays: vec![],
        annotate_notes: false,
        questarr_login: Some(("me".into(), "pw".into())),
        search_delay: Duration::from_millis(50),
        public_url: Some("http://bridge:7879".into()),
        bootstrap: true,
        questarr_igdb: Some(("cid".into(), "csecret".into())),
        configure: true,
        remove_unwished: true,
        replace_unplayable: true,
        library_root: Some("/games".into()),
        updates: Some(Updates::Auto),
        progress_interval: Some(Duration::from_millis(50)),
        prowlarr: None,
        flaresolverr_url: None,
        debrid_pick: false,
        torbox_api_key: None,
        stall: Duration::from_secs(1200),
        pick_interval: Duration::from_secs(300),
        allow_repacks: false,
    }
}

#[tokio::test]
async fn fresh_questarr_is_set_up_from_a_login_and_the_setup_is_idempotent() {
    let q: QS = Arc::new(Mutex::new(Q {
        import_config: json!({
            "enablePostProcessing": false, "libraryRoot": "/data",
            "addonSubfolders": false, "upgradeReplaceMode": "off",
        }),
        settings: json!({ "upgradePolicy": "notify" }),
        ..Default::default()
    }));
    let p: PS = Arc::default();
    let (qurl, purl) = (questarr(q.clone()).await, plume(p.clone()).await);
    let dir = tempfile::tempdir().unwrap();
    let app = App::new(config(purl.clone(), qurl.clone(), dir.path())).unwrap();

    let steps = provision::run(&app).await.unwrap();
    let results: Vec<(&str, &str)> = steps.iter().map(|s| (s.name, s.result)).collect();
    assert_eq!(
        results,
        vec![
            ("plume webhook", "ok"),
            ("questarr account", "changed"),
            ("questarr api key", "changed"),
            ("questarr webhook", "changed"),
            ("questarr settings", "changed"),
        ],
        "{steps:#?}"
    );
    {
        let g = q.lock().unwrap();
        assert_eq!(g.users, vec![("me".to_string(), "pw".to_string())]);
        assert_eq!(g.igdb, Some(json!(["cid", "csecret"])));
        assert_eq!(g.keys, vec!["qk-1"]);
        assert_eq!(g.webhooks.len(), 1);
        assert_eq!(g.webhooks[0]["url"], "http://bridge:7879/questarr");
        assert_eq!(g.webhooks[0]["secret"], app.questarr_secret().as_str());
        assert_eq!(g.import_config["enablePostProcessing"], true);
        assert_eq!(g.import_config["libraryRoot"], "/games");
        assert_eq!(g.import_config["addonSubfolders"], true);
        assert_eq!(g.import_config["upgradeReplaceMode"], "archive");
        assert_eq!(g.settings["upgradePolicy"], "auto");
    }
    {
        let g = p.lock().unwrap();
        assert_eq!(g.webhooks.len(), 1);
        let (name, body) = &g.webhooks[0];
        assert_eq!(name, "plume-questarr");
        assert_eq!(body["url"], "http://bridge:7879/plume");
        assert_eq!(
            body["events"],
            json!([
                "wishlist.added",
                "wishlist.removed",
                "library.game_removed",
                "library.unpack_failed"
            ])
        );
        assert_eq!(body["secret"], app.plume_secret().as_str());
    }

    // A restart: same secrets, same key, nothing new created.
    let (pw, qw) = (app.plume_secret(), app.questarr_secret());
    drop(app);
    let app = App::new(config(purl, qurl, dir.path())).unwrap();
    assert_eq!((app.plume_secret(), app.questarr_secret()), (pw, qw));
    let steps = provision::run(&app).await.unwrap();
    assert!(
        steps
            .iter()
            .all(|s| s.result == "ok" || s.name == "plume webhook"),
        "{steps:#?}"
    );
    let g = q.lock().unwrap();
    assert_eq!(g.keys.len(), 1);
    assert_eq!(g.webhooks.len(), 1);
}

#[tokio::test]
async fn wrong_password_stops_setup_with_an_error() {
    let q: QS = Arc::new(Mutex::new(Q {
        users: vec![("me".into(), "other".into())],
        ..Default::default()
    }));
    let p: PS = Arc::default();
    let (qurl, purl) = (questarr(q).await, plume(p).await);
    let dir = tempfile::tempdir().unwrap();
    let app = App::new(config(purl, qurl, dir.path())).unwrap();
    let e = provision::run(&app).await.unwrap_err();
    assert!(format!("{e:#}").contains("logging in"), "{e:#}");
}

fn wish(id: i64, title: &str) -> Value {
    json!({"id": id, "title": title, "igdb_id": null, "steam_appid": null, "platform": null,
           "status": "wanted", "game_id": null, "notes": null, "gog_id": null, "cover_url": null,
           "store_url": null, "created_at": 0, "updated_at": 0})
}

fn library_game(id: &str, title: &str) -> Value {
    json!({"id": id, "title": title, "version": null, "total_size": 0, "file_count": 0,
           "manifest_hash": "", "has_cover": false, "platforms": [], "meta": {},
           "latest_save": null, "updated_at": 0})
}

#[tokio::test]
async fn progress_reaches_plume_for_wishlist_items_and_library_updates() {
    let q: QS = Arc::new(Mutex::new(Q {
        users: vec![("me".into(), "pw".into())],
        games: vec![
            json!({"id": "g-celeste", "title": "Celeste", "status": "downloading"}),
            json!({"id": "g-tunic", "title": "TUNIC", "status": "wanted",
                   "searchResultsAvailable": true}),
            json!({"id": "g-hades", "title": "Hades", "status": "owned",
                   "libraryPath": "/games/hades"}),
            json!({"id": "g-kaizen", "title": "Kaizen", "status": "owned",
                   "libraryPath": "/games/kaizen", "updateSearchResultsAvailable": true}),
        ],
        downloads: vec![
            json!({"gameId": "g-celeste", "downloaderId": "tb", "downloadHash": "ABC",
                   "downloadTitle": "Celeste-RUNE", "status": "downloading", "addedAt": 5}),
            json!({"gameId": "g-hades", "downloaderId": "tb", "downloadHash": "UPD",
                   "downloadTitle": "Hades.Update.v1.2", "status": "downloading", "addedAt": 9}),
        ],
        live: vec![
            json!({"id": "abc", "downloaderId": "tb", "status": "downloading", "progress": 43.0,
                   "eta": 90}),
            json!({"id": "upd", "downloaderId": "tb", "status": "downloading", "progress": 10.0}),
        ],
        ..Default::default()
    }));
    let p: PS = Arc::new(Mutex::new(P {
        wishlist: vec![
            wish(1, "Celeste"),
            wish(2, "Tunic"),
            wish(3, "Unknown Game"),
        ],
        games: vec![
            library_game("hades", "Hades"),
            library_game("kaizen", "Kaizen"),
            library_game("undertale", "Undertale"),
        ],
        ..Default::default()
    }));
    let (qurl, purl) = (questarr(q.clone()).await, plume(p.clone()).await);
    let dir = tempfile::tempdir().unwrap();
    let app = App::new(config(purl, qurl, dir.path())).unwrap();
    let task = tokio::spawn(progress::run(app.clone()));

    let latest = |target: &str| {
        p.lock()
            .unwrap()
            .progress
            .iter()
            .rev()
            .find(|(t, _)| t == target)
            .map(|(_, b)| b.clone())
    };
    for _ in 0..100 {
        if latest("games/kaizen").is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let celeste = latest("wishlist/1").flatten().expect("celeste");
    assert_eq!(celeste["stage"], "downloading");
    assert_eq!(celeste["percent"], 43.0);
    assert_eq!(celeste["eta_secs"], 90);
    assert_eq!(celeste["detail"], "Celeste-RUNE");
    assert_eq!(
        latest("wishlist/2").flatten().unwrap()["stage"],
        "needs_attention"
    );
    assert!(
        latest("wishlist/3").is_none(),
        "not in Questarr: nothing to say"
    );
    let hades = latest("games/hades").flatten().unwrap();
    assert_eq!(
        (hades["stage"].as_str(), hades["percent"].as_f64()),
        (Some("downloading"), Some(10.0))
    );
    assert_eq!(
        latest("games/kaizen").flatten().unwrap()["stage"],
        "update_available"
    );
    assert!(latest("games/undertale").is_none());

    // The download finishes and Questarr imports it: the report changes, then is cleared.
    {
        let mut g = q.lock().unwrap();
        g.live.clear();
        g.downloads.retain(|d| d["gameId"] != "g-hades");
        g.games[2]["status"] = json!("owned");
    }
    for _ in 0..100 {
        if latest("games/hades") == Some(None) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(latest("games/hades"), Some(None));
    assert_eq!(latest("wishlist/1").flatten().unwrap()["stage"], "queued");
    task.abort();
    let _ = app;
}

#[tokio::test]
async fn a_game_removed_from_the_wishlist_leaves_questarr_with_its_download() {
    let q: QS = Arc::new(Mutex::new(Q {
        users: vec![("me".into(), "pw".into())],
        games: vec![
            json!({ "id": "g-stardew", "title": "Stardew Valley", "status": "downloading" }),
            json!({ "id": "g-hades", "title": "Hades", "status": "owned" }),
            json!({ "id": "g-tunic", "title": "Tunic", "status": "wanted" }),
            // Done downloading, being imported: Questarr says downloading, no library path yet.
            json!({ "id": "g-celeste", "title": "Celeste", "status": "downloading" }),
        ],
        downloads: vec![
            json!({ "gameId": "g-stardew", "downloaderId": "tb", "downloadHash": "h1",
                    "downloadTitle": "Stardew Valley v1 5", "status": "downloading" }),
            json!({ "gameId": "g-stardew", "downloaderId": "tb", "downloadHash": "h0",
                    "downloadTitle": "Stardew Valley old", "status": "failed" }),
            json!({ "gameId": "g-celeste", "downloaderId": "tb", "downloadHash": "h2",
                    "downloadTitle": "Celeste", "status": "completed_pending_import" }),
        ],
        ..Default::default()
    }));
    let p: PS = Arc::new(Mutex::new(P {
        wishlist: vec![json!({ "id": 3, "title": "Tunic", "status": "wanted",
                               "created_at": 0, "updated_at": 0 })],
        ..Default::default()
    }));
    let (qurl, purl) = (questarr(q.clone()).await, plume(p.clone()).await);
    let dir = tempfile::tempdir().unwrap();
    let app = App::new(config(purl, qurl, dir.path())).unwrap();
    {
        let mut st = app.state.lock().await;
        st.record(5, "Stardew Valley", Outcome::Added, 0);
        st.set_questarr_id(5, "g-stardew".into());
        st.record(1, "Hades", Outcome::Added, 0);
        st.record(8, "Celeste", Outcome::Added, 0);
        st.set_questarr_id(8, "g-celeste".into());
        st.record(3, "Tunic", Outcome::Added, 0);
        st.set_questarr_id(3, "g-tunic".into());
    }
    sync::reconcile(&app).await.unwrap();
    // The client's copy first, then the game; the owned game and the wanted one stay.
    assert_eq!(
        q.lock().unwrap().deleted,
        vec!["download:h1", "game:g-stardew"]
    );
    let st = app.state.lock().await;
    assert!(st.get(5).is_none() && st.get(1).is_none() && st.get(8).is_none());
    assert!(st.get(3).is_some());
}

#[tokio::test]
async fn a_game_deleted_on_the_plume_dashboard_leaves_questarr() {
    let q: QS = Arc::new(Mutex::new(Q {
        users: vec![("me".into(), "pw".into())],
        games: vec![
            json!({ "id": "g-kaizen", "title": "Kaizen: A Factory Story", "status": "owned",
                    "libraryPath": "/games/Kaizen - A Factory Story" }),
            json!({ "id": "g-hades", "title": "Hades", "status": "owned",
                    "libraryPath": "/games/hades" }),
        ],
        ..Default::default()
    }));
    let p: PS = Arc::new(Mutex::new(P::default()));
    let (qurl, purl) = (questarr(q.clone()).await, plume(p.clone()).await);
    let dir = tempfile::tempdir().unwrap();
    let app = App::new(config(purl, qurl, dir.path())).unwrap();
    let n = plume_questarr::unwish::forget_deleted(
        &app,
        "kaizen-a-factory-story",
        "Kaizen",
        &["Kaizen - A Factory Story".to_string()],
    )
    .await
    .unwrap();
    assert_eq!(n, 1);
    assert_eq!(q.lock().unwrap().deleted, vec!["game:g-kaizen"]);
}

#[tokio::test]
async fn a_download_plume_cannot_unpack_is_blacklisted_deleted_and_searched_again() {
    let q: QS = Arc::new(Mutex::new(Q {
        users: vec![("me".into(), "pw".into())],
        games: vec![
            json!({ "id": "g-snufkin", "title": "Snufkin: Melody of Moominvalley", "status": "owned",
                    "libraryPath": "/games/Snufkin_ Melody of Moominvalley" }),
            json!({ "id": "g-hades", "title": "Hades", "status": "owned",
                    "libraryPath": "/games/hades" }),
            json!({ "id": "g-other", "title": "Someone's own game", "status": "owned",
                    "libraryPath": "/games/Mine" }),
        ],
        downloads: vec![
            json!({ "gameId": "g-snufkin", "downloadTitle": "Snufkin Melody of Moominvalley-TENOKE",
                    "status": "imported", "downloaderId": "d", "downloadHash": "h1" }),
            json!({ "gameId": "g-snufkin", "downloadTitle": "Snufkin.Old.Attempt",
                    "status": "failed", "downloaderId": "d", "downloadHash": "h0" }),
        ],
        settings: json!({}),
        ..Default::default()
    }));
    let p: PS = Arc::new(Mutex::new(P::default()));
    let (qurl, purl) = (questarr(q.clone()).await, plume(p.clone()).await);
    let dir = tempfile::tempdir().unwrap();
    let app = App::new(config(purl, qurl, dir.path())).unwrap();
    let paths = ["Snufkin_ Melody of Moominvalley".to_string()];
    let n = plume_questarr::replace::replace_unplayable(
        &app,
        "snufkin-melody-of-moominvalley",
        "Snufkin_ Melody of Moominvalley",
        &paths,
        "SETUP.exe is an installer Plume cannot unpack",
    )
    .await
    .unwrap();
    assert_eq!(n, 1);
    {
        let g = q.lock().unwrap();
        assert_eq!(
            g.blacklist,
            [(
                "g-snufkin".to_string(),
                "Snufkin Melody of Moominvalley-TENOKE".to_string()
            )]
        );
        assert_eq!(
            g.statuses,
            [("g-snufkin".to_string(), "wanted".to_string())]
        );
        assert!(g.deleted.is_empty(), "stays in Questarr: {:?}", g.deleted);
    }
    assert_eq!(
        p.lock().unwrap().deleted,
        ["snufkin-melody-of-moominvalley"]
    );
    // The removal it causes is the bridge's own: Questarr keeps the game.
    assert!(app
        .replacing
        .lock()
        .unwrap()
        .contains("snufkin-melody-of-moominvalley"));
    // Again (a second event): the release is not blacklisted twice.
    plume_questarr::replace::replace_unplayable(
        &app,
        "snufkin-melody-of-moominvalley",
        "x",
        &paths,
        "again",
    )
    .await
    .unwrap();
    assert_eq!(q.lock().unwrap().blacklist.len(), 1);

    // Not from Questarr: left alone.
    let n = plume_questarr::replace::replace_unplayable(
        &app,
        "artbook",
        "Artbook",
        &["Artbook".to_string()],
        "no installer",
    )
    .await
    .unwrap();
    assert_eq!(n, 0);
    // From Questarr, but no release on record: nothing to blacklist, so nothing deleted.
    let n = plume_questarr::replace::replace_unplayable(
        &app,
        "mine",
        "Mine",
        &["Mine".to_string()],
        "x",
    )
    .await
    .unwrap();
    assert_eq!(n, 0);
    assert_eq!(p.lock().unwrap().deleted.len(), 2);
}
