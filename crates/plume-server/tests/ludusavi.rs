mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use common::{spawn_router, write_game, TestServer};
use plume_core::api::*;
use plume_core::meta::Platform;
use serde_json::json;

const MANIFEST: &str = r#"
Celeste:
  files:
    "<winAppData>/Celeste/Saves":
      tags: [save]
      when: [{os: windows}]
    "<xdgData>/Celeste/Saves":
      tags: [save]
      when: [{os: linux}]
    "<winAppData>/Celeste/settings.celeste":
      tags: [config]
  installDir:
    Celeste: {}
  steam:
    id: 504230
  id:
    steamExtra: [1111]
Hades:
  files:
    "<home>/Saved Games/Hades":
      tags: [save]
  steam:
    id: 1145360
Odd Title:
  files:
    "<base>/odd-saves":
      tags: [save]
  installDir:
    OddInstall: {}
  steam:
    id: 424242
Config Only:
  files:
    "<base>/settings.ini":
      tags: [config]
  steam:
    id: 77
Registry Only:
  registry:
    HKEY_CURRENT_USER/Software/Foo:
      tags: [save]
  steam:
    id: 78
"#;

fn put_manifest(data: &std::path::Path, text: &str) {
    let dir = data.join("ludusavi");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("manifest.yaml"), text).unwrap();
}

async fn start_with_manifest(games: &[(&str, Option<&str>)]) -> TestServer {
    let games: Vec<(String, Option<String>)> = games
        .iter()
        .map(|(s, m)| (s.to_string(), m.map(str::to_string)))
        .collect();
    let s = TestServer::start_full(
        move |lib| {
            for (slug, meta) in &games {
                write_game(lib, slug, &[("a.bin", b"x")], meta.as_deref());
            }
        },
        |data| put_manifest(data, MANIFEST),
        |_| {},
    )
    .await;
    s.state.wait_for_ludusavi().await;
    s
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

#[tokio::test]
async fn matches_by_steam_id_extra_title_and_install_dir() {
    let s = start_with_manifest(&[
        ("by-steam", Some("steam_appid = 504230")),
        ("by-extra", Some("steam_appid = 1111")),
        ("whatever", Some("title = \"HADES\"")),
        ("oddinstall", None),
        ("celeste", None), // slug == installDir == title
        ("config-only", Some("steam_appid = 77")),
        ("registry-only", Some("steam_appid = 78")),
        ("unknown-game", None),
    ])
    .await;

    let g = game(&s, "by-steam").await;
    assert_eq!(g.save_paths.source, SavePathSource::Ludusavi);
    assert_eq!(g.save_paths.ludusavi_name.as_deref(), Some("Celeste"));
    assert_eq!(g.save_paths.windows, vec!["<winAppData>/Celeste/Saves"]);
    assert_eq!(g.save_paths.linux, vec!["<xdgData>/Celeste/Saves"]);
    assert!(g.save_paths.macos.is_empty());

    let g = game(&s, "by-extra").await;
    assert_eq!(g.save_paths.ludusavi_name.as_deref(), Some("Celeste"));

    let g = game(&s, "whatever").await;
    assert_eq!(g.save_paths.ludusavi_name.as_deref(), Some("Hades"));
    assert_eq!(g.save_paths.windows, vec!["<home>/Saved Games/Hades"]);

    let g = game(&s, "oddinstall").await;
    assert_eq!(g.save_paths.ludusavi_name.as_deref(), Some("Odd Title"));
    assert_eq!(
        g.save_paths.for_platform(Platform::Linux),
        ["<base>/odd-saves"]
    );

    assert_eq!(
        game(&s, "celeste")
            .await
            .save_paths
            .ludusavi_name
            .as_deref(),
        Some("Celeste")
    );

    // entries without save-tagged *files* never match
    for id in ["config-only", "registry-only", "unknown-game"] {
        let g = game(&s, id).await;
        assert_eq!(g.save_paths.source, SavePathSource::None, "{id}");
        assert!(g.save_paths.is_empty());
    }

    // listing carries the same data
    let all: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    assert_eq!(all.len(), 8);
    assert!(all
        .iter()
        .any(|g| g.id == "by-steam" && g.save_paths.source == SavePathSource::Ludusavi));
}

#[tokio::test]
async fn save_only_games_get_save_paths_by_title_or_steam_id() {
    let s = start_with_manifest(&[]).await;
    let add = |body: serde_json::Value| s.client.post(s.url("/save-only-games")).json(&body).send();
    let g: GameInfo = add(json!({ "title": "Hades" }))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(g.save_only);
    assert_eq!(g.save_paths.ludusavi_name.as_deref(), Some("Hades"));
    assert_eq!(g.save_paths.windows, vec!["<home>/Saved Games/Hades"]);

    let g: GameInfo = add(json!({ "title": "Some Other Name", "steam_appid": 504230 }))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(g.save_paths.ludusavi_name.as_deref(), Some("Celeste"));
    assert_eq!(g.save_paths.linux, vec!["<xdgData>/Celeste/Saves"]);
}

#[tokio::test]
async fn plume_toml_takes_precedence_and_can_name_or_disable() {
    let s = start_with_manifest(&[
        (
            "mixed",
            Some("steam_appid = 504230\n[saves]\nwindows = [\"<base>/Custom\"]"),
        ),
        ("named", Some("[saves]\nludusavi = \"Odd Title\"")),
        (
            "config",
            Some("steam_appid = 504230\n[saves]\ninclude_config = true"),
        ),
        (
            "off",
            Some("steam_appid = 504230\n[saves]\ndisabled = true"),
        ),
    ])
    .await;

    // explicit Windows templates win; Linux still comes from Ludusavi
    let g = game(&s, "mixed").await;
    assert_eq!(g.save_paths.source, SavePathSource::Manifest);
    assert_eq!(g.save_paths.windows, vec!["<base>/Custom"]);
    assert_eq!(g.save_paths.linux, vec!["<xdgData>/Celeste/Saves"]);
    assert_eq!(g.save_paths.ludusavi_name.as_deref(), Some("Celeste"));

    let g = game(&s, "named").await;
    assert_eq!(g.save_paths.source, SavePathSource::Ludusavi);
    assert_eq!(g.save_paths.ludusavi_name.as_deref(), Some("Odd Title"));

    let g = game(&s, "config").await;
    assert!(g
        .save_paths
        .windows
        .contains(&"<winAppData>/Celeste/settings.celeste".to_string()));

    let g = game(&s, "off").await;
    assert_eq!(g.save_paths.source, SavePathSource::None);
    assert!(g.save_paths.is_empty());
}

#[tokio::test]
async fn detected_paths_validation_and_precedence() {
    let s = start_with_manifest(&[("celeste", None), ("nothing-known", None)]).await;
    let post = |id: &str, body: serde_json::Value| {
        s.client
            .post(s.url(&format!("/games/{id}/save-paths/detected")))
            .json(&body)
            .send()
    };

    // no manifest/ludusavi set: detected is used
    let r = post(
        "nothing-known",
        json!({"platform": "windows", "templates": ["<winAppData>/Foo/Saves", "<winAppData>/Foo/Saves"]}),
    )
    .await
    .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let g = game(&s, "nothing-known").await;
    assert_eq!(g.save_paths.source, SavePathSource::Detected);
    assert_eq!(g.save_paths.windows, vec!["<winAppData>/Foo/Saves"]);

    // replaces previous templates for that platform
    post(
        "nothing-known",
        json!({"platform": "windows", "templates": ["<base>/saves", "<winDocuments>/Foo"]}),
    )
    .await
    .unwrap();
    post(
        "nothing-known",
        json!({"platform": "linux", "templates": ["<xdgConfig>/foo", "<home>/.foo"]}),
    )
    .await
    .unwrap();
    let g = game(&s, "nothing-known").await;
    assert_eq!(
        g.save_paths.windows,
        vec!["<base>/saves", "<winDocuments>/Foo"]
    );
    assert_eq!(g.save_paths.linux.len(), 2);

    // ludusavi and detected are merged per platform (detected corrects a wrong/incomplete
    // Ludusavi entry); detected alone fills platforms Ludusavi lacks (macos here)
    post(
        "celeste",
        json!({"platform": "windows", "templates": ["<base>/Saves"]}),
    )
    .await
    .unwrap();
    post(
        "celeste",
        json!({"platform": "macos", "templates": ["<home>/Library/Foo"]}),
    )
    .await
    .unwrap();
    let g = game(&s, "celeste").await;
    assert_eq!(g.save_paths.source, SavePathSource::Ludusavi);
    assert_eq!(
        g.save_paths.windows,
        vec!["<winAppData>/Celeste/Saves", "<base>/Saves"]
    );
    assert_eq!(g.save_paths.macos, vec!["<home>/Library/Foo"]);

    // empty list clears the platform
    post(
        "nothing-known",
        json!({"platform": "linux", "templates": []}),
    )
    .await
    .unwrap();
    assert!(game(&s, "nothing-known").await.save_paths.linux.is_empty());

    // validation
    for bad in [
        "/etc/passwd",
        "C:/Users/x",
        "<base>/../../etc",
        "<unknown>/x",
        "",
        "relative/path",
    ] {
        let r = post(
            "nothing-known",
            json!({"platform": "linux", "templates": [bad]}),
        )
        .await
        .unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{bad:?}");
        let err: ApiError = r.json().await.unwrap();
        assert_eq!(err.code, "bad_request");
    }
    let r = post("nope", json!({"platform": "linux", "templates": []}))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = post("celeste", json!({"platform": "beos", "templates": []}))
        .await
        .unwrap();
    assert!(r.status().is_client_error());
}

#[tokio::test]
async fn detected_paths_not_overridden_by_scan_and_removed_with_game() {
    let s = start_with_manifest(&[("nothing-known", None)]).await;
    s.client
        .post(s.url("/games/nothing-known/save-paths/detected"))
        .json(&json!({"platform": "linux", "templates": ["<xdgData>/foo"]}))
        .send()
        .await
        .unwrap();
    s.client.post(s.url("/library/scan")).send().await.unwrap();
    assert_eq!(
        game(&s, "nothing-known").await.save_paths.linux,
        vec!["<xdgData>/foo"]
    );
    std::fs::remove_dir_all(s.library.join("nothing-known")).unwrap();
    s.client.post(s.url("/library/scan")).send().await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM detected_save_paths")
        .fetch_one(s.state.db())
        .await
        .unwrap();
    assert_eq!(n, 0);
}

// ---- download -----------------------------------------------------------------------------

#[derive(Default)]
struct Mock {
    body: Mutex<String>,
    etag: Mutex<String>,
    fail: Mutex<bool>,
    hits: AtomicUsize,
    inm: Mutex<Vec<Option<String>>>,
}

async fn serve_manifest(State(m): State<Arc<Mock>>, h: HeaderMap) -> impl IntoResponse {
    m.hits.fetch_add(1, Ordering::SeqCst);
    let inm = h
        .get(header::IF_NONE_MATCH)
        .map(|v| v.to_str().unwrap().to_string());
    m.inm.lock().unwrap().push(inm.clone());
    if *m.fail.lock().unwrap() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let etag = m.etag.lock().unwrap().clone();
    if inm.as_deref() == Some(etag.as_str()) {
        return StatusCode::NOT_MODIFIED.into_response();
    }
    ([(header::ETAG, etag)], m.body.lock().unwrap().clone()).into_response()
}

#[tokio::test]
async fn manifest_download_uses_etag_and_keeps_cache_on_failure() {
    let mock = Arc::new(Mock::default());
    *mock.body.lock().unwrap() = MANIFEST.to_string();
    *mock.etag.lock().unwrap() = "\"v1\"".to_string();
    let base = spawn_router(
        axum::Router::new()
            .route("/manifest.yaml", get(serve_manifest))
            .with_state(mock.clone()),
    )
    .await;
    let url = format!("{base}/manifest.yaml");

    let s = TestServer::start_full(
        |lib| {
            write_game(
                lib,
                "later-game",
                &[("a", b"x")],
                Some("steam_appid = 31337"),
            )
        },
        |_| {},
        |c| {
            c.ludusavi.enabled = true;
            c.ludusavi.url = url.clone();
            c.ludusavi.refresh_hours = 0;
        },
    )
    .await;
    s.state.wait_for_ludusavi().await;
    assert!(s.data.join("ludusavi/manifest.yaml").is_file());
    assert_eq!(
        std::fs::read_to_string(s.data.join("ludusavi/manifest.etag")).unwrap(),
        "\"v1\""
    );
    assert_eq!(mock.hits.load(Ordering::SeqCst), 1);
    assert_eq!(
        game(&s, "later-game").await.save_paths.source,
        SavePathSource::None
    );

    // unchanged -> 304, index untouched
    assert!(!s.state.refresh_ludusavi().await.unwrap());
    assert_eq!(mock.hits.load(Ordering::SeqCst), 2);
    assert_eq!(
        mock.inm.lock().unwrap().last().unwrap().as_deref(),
        Some("\"v1\"")
    );
    assert!(s.state.ludusavi_index().is_some());

    // new manifest: all games are re-matched
    *mock.body.lock().unwrap() = format!(
        "{MANIFEST}\nLater Game:\n  files:\n    \"<base>/later\":\n      tags: [save]\n  steam:\n    id: 31337\n"
    );
    *mock.etag.lock().unwrap() = "\"v2\"".to_string();
    assert!(s.state.refresh_ludusavi().await.unwrap());
    let g = game(&s, "later-game").await;
    assert_eq!(g.save_paths.ludusavi_name.as_deref(), Some("Later Game"));
    assert_eq!(
        std::fs::read_to_string(s.data.join("ludusavi/manifest.etag")).unwrap(),
        "\"v2\""
    );

    // server errors / garbage keep the cached copy and index
    *mock.fail.lock().unwrap() = true;
    assert!(s.state.refresh_ludusavi().await.is_err());
    *mock.fail.lock().unwrap() = false;
    *mock.body.lock().unwrap() = "- not\n- a mapping".to_string();
    *mock.etag.lock().unwrap() = "\"v3\"".to_string();
    assert!(s.state.refresh_ludusavi().await.is_err());
    assert!(
        std::fs::read_to_string(s.data.join("ludusavi/manifest.yaml"))
            .unwrap()
            .contains("Later Game")
    );
    assert_eq!(
        game(&s, "later-game")
            .await
            .save_paths
            .ludusavi_name
            .as_deref(),
        Some("Later Game")
    );
}

#[tokio::test]
async fn disabled_download_still_loads_local_manifest_and_missing_is_fine() {
    // manifest file present, downloads disabled (for_dirs default)
    let s = start_with_manifest(&[("celeste", None)]).await;
    assert_eq!(s.state.ludusavi_index().unwrap().len(), 3);
    assert!(!s.state.refresh_ludusavi().await.unwrap());
    // nothing at all: no index, server works, no matches
    let s = TestServer::start_prepared(
        |lib| write_game(lib, "celeste", &[("a", b"x")], None),
        |_| {},
    )
    .await;
    s.state.wait_for_ludusavi().await;
    assert!(s.state.ludusavi_index().is_none());
    assert_eq!(
        game(&s, "celeste").await.save_paths.source,
        SavePathSource::None
    );
}
