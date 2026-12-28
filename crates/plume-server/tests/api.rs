mod common;

use std::time::Duration;

use common::{bundle, write_game, TestServer};
use plume_core::api::*;
use reqwest::StatusCode;
use serde_json::json;

const META: &str = r#"
title = "Hollow Knight"
version = "1.5.0"
igdb_id = 14593
[launch.windows]
exe = "hk.exe"
"#;

fn hk(lib: &std::path::Path) {
    write_game(
        lib,
        "hollow-knight",
        &[
            ("hk.exe", b"MZ-binary"),
            ("data/level.dat", b"0123456789abcdef"),
        ],
        Some(META),
    );
    std::fs::create_dir_all(lib.join("hollow-knight/.plume")).unwrap();
    std::fs::write(lib.join("hollow-knight/.plume/cover.png"), b"\x89PNGfake").unwrap();
}

async fn err_of(resp: reqwest::Response) -> (StatusCode, ApiError) {
    let st = resp.status();
    (st, resp.json().await.unwrap())
}

#[tokio::test]
async fn scan_lists_games_and_manifest() {
    let s = TestServer::start_prepared(hk, |_| {}).await;
    write_game(&s.library, "plain-game", &[("a.bin", b"hi")], None);
    // directories that yield no slug at all are skipped
    write_game(&s.library, "(+)", &[("a.txt", b"hi")], None);

    let report: ScanReport = s
        .client
        .post(s.url("/library/scan"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(report.added, vec!["plain-game"]);
    assert_eq!(report.unchanged, 1);

    let info: ServerInfo = s
        .client
        .get(s.url("/info"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!info.auth_required);

    let games: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    assert_eq!(games.len(), 2);
    assert_eq!(games[0].title, "Hollow Knight");
    assert_eq!(games[1].title, "Plain Game");
    assert!(games[0].has_cover && !games[1].has_cover);
    assert_eq!(games[0].platforms, vec!["windows"]);
    assert_eq!(games[0].total_size, 9 + 16);

    let m: plume_core::manifest::GameManifest = s
        .get("/games/hollow-knight/manifest")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let paths: Vec<_> = m.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, vec!["data/level.dat", "hk.exe"]);
    assert_eq!(m.manifest_hash, games[0].manifest_hash);
    assert_eq!(
        m.files[1].sha256,
        plume_core::hash::sha256_bytes(b"MZ-binary")
    );

    let cover = s.get("/games/hollow-knight/cover").send().await.unwrap();
    assert_eq!(cover.status(), 200);
    assert_eq!(cover.headers()["content-type"], "image/png");
    assert_eq!(
        s.get("/games/plain-game/cover")
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert_eq!(s.get("/games/nope").send().await.unwrap().status(), 404);
}

#[tokio::test]
async fn scan_slugifies_directory_names() {
    let s = TestServer::start_prepared(hk, |_| {}).await;
    write_game(
        &s.library,
        "Kaizen - A Factory Story",
        &[("Kaizen.exe", b"MZ-kaizen")],
        None,
    );
    // a renamed copy of an existing game does not replace it
    write_game(&s.library, "Hollow Knight", &[("x.exe", b"MZ")], None);

    let report = s.state.scan().await.unwrap();
    assert_eq!(report.added, vec!["kaizen-a-factory-story"]);
    assert!(
        report
            .errors
            .iter()
            .any(|e| e.starts_with("Hollow Knight:")),
        "{:?}",
        report.errors
    );

    let g: GameInfo = s
        .get("/games/kaizen-a-factory-story")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(g.title, "Kaizen - A Factory Story");
    let body = s
        .get("/games/kaizen-a-factory-story/files/Kaizen.exe")
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(&body[..], b"MZ-kaizen");
}

#[tokio::test]
async fn rescan_detects_changes_and_removals() {
    let s = TestServer::start_prepared(hk, |_| {}).await;
    let rescan = || async { s.state.scan().await.unwrap() };
    let r = rescan().await;
    assert_eq!((r.added.len(), r.updated.len(), r.unchanged), (0, 0, 1));

    std::fs::write(s.library.join("hollow-knight/data/level.dat"), b"changed!").unwrap();
    let r = rescan().await;
    assert_eq!(r.updated, vec!["hollow-knight"]);
    let m: plume_core::manifest::GameManifest = s
        .get("/games/hollow-knight/manifest")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let f = m.files.iter().find(|f| f.path == "data/level.dat").unwrap();
    assert_eq!(f.sha256, plume_core::hash::sha256_bytes(b"changed!"));

    std::fs::remove_dir_all(s.library.join("hollow-knight")).unwrap();
    let r = rescan().await;
    assert_eq!(r.removed, vec!["hollow-knight"]);
    assert_eq!(
        s.get("/games/hollow-knight").send().await.unwrap().status(),
        404
    );
}

#[tokio::test]
async fn folders_without_game_files_are_not_games_and_do_not_fulfil_the_wishlist() {
    let s = TestServer::start_prepared(hk, |_| {}).await;
    for title in ["BioShock Remastered", "Undertale", "Hollow Knight"] {
        let r = s
            .client
            .post(s.url("/wishlist"))
            .json(&json!({ "title": title }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 201);
    }
    // What a failed import leaves behind, and a folder whose files were deleted.
    write_game(
        &s.library,
        "BioShock Remastered",
        &[("codex.nfo", b"release info"), ("cover.jpg", b"jpg")],
        None,
    );
    std::fs::create_dir_all(s.library.join("Undertale")).unwrap();
    let r = s.state.scan().await.unwrap();
    assert!(r.added.is_empty(), "{r:?}");
    assert_eq!(
        r.errors
            .iter()
            .filter(|e| e.contains("no game files"))
            .count(),
        2,
        "{r:?}"
    );
    let games: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    assert_eq!(
        games.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
        vec!["hollow-knight"]
    );
    let wish: Vec<WishlistItem> = s
        .get("/wishlist")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let status = |t: &str| wish.iter().find(|w| w.title == t).unwrap().status;
    assert_eq!(status("BioShock Remastered"), WishlistStatus::Wanted);
    assert_eq!(status("Undertale"), WishlistStatus::Wanted);
    // In the library: fulfilled, so off the wishlist.
    assert!(wish.iter().all(|w| w.title != "Hollow Knight"), "{wish:?}");

    // A listed game whose files are deleted, leaving its release info, is removed.
    std::fs::remove_file(s.library.join("hollow-knight/hk.exe")).unwrap();
    std::fs::remove_dir_all(s.library.join("hollow-knight/data")).unwrap();
    std::fs::write(s.library.join("hollow-knight/readme.txt"), b"hi").unwrap();
    let r = s.state.scan().await.unwrap();
    assert_eq!(r.removed, vec!["hollow-knight"], "{r:?}");
}

#[tokio::test]
async fn invalid_plume_toml_reports_error_but_serves_game() {
    let s = TestServer::start_prepared(
        |lib| {
            write_game(
                lib,
                "broken",
                &[("x.bin", b"1")],
                Some("title = [unterminated"),
            )
        },
        |_| {},
    )
    .await;
    let report = s.state.scan().await.unwrap();
    assert_eq!(report.errors.len(), 1, "{report:?}");
    assert!(report.errors[0].starts_with("broken:"));
    let g: GameInfo = s
        .get("/games/broken")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(g.title, "Broken");
}

#[tokio::test]
async fn range_requests_return_partial_content() {
    let s = TestServer::start_prepared(hk, |_| {}).await;
    let full = s
        .get("/games/hollow-knight/files/data/level.dat")
        .send()
        .await
        .unwrap();
    assert_eq!(full.status(), 200);
    assert_eq!(full.headers()["accept-ranges"], "bytes");
    assert_eq!(full.bytes().await.unwrap().as_ref(), b"0123456789abcdef");

    let part = s
        .get("/games/hollow-knight/files/data/level.dat")
        .header("range", "bytes=4-9")
        .send()
        .await
        .unwrap();
    assert_eq!(part.status(), 206);
    assert_eq!(part.headers()["content-range"], "bytes 4-9/16");
    assert_eq!(part.bytes().await.unwrap().as_ref(), b"456789");
}

#[tokio::test]
async fn files_outside_manifest_are_not_served() {
    let s = TestServer::start_prepared(hk, |_| {}).await;
    write_game(&s.library, "other", &[("secret.txt", b"top secret")], None);
    s.state.scan().await.unwrap();

    for path in [
        "%2e%2e/other/secret.txt",
        "data/%2e%2e/%2e%2e/other/secret.txt",
        "..%2fother%2fsecret.txt",
        "%2fetc%2fpasswd",
        "plume.toml",
        ".plume/cover.png",
        "nope.txt",
    ] {
        let r = s
            .get(&format!("/games/hollow-knight/files/{path}"))
            .send()
            .await
            .unwrap();
        assert!(
            r.status() == 400 || r.status() == 404,
            "{path} -> {}",
            r.status()
        );
        let (_, e) = err_of(r).await;
        assert!(e.code == "bad_request" || e.code == "not_found");
    }
}

#[tokio::test]
async fn auth_required_and_accepted() {
    let s =
        TestServer::start_prepared(hk, |c| c.tokens = vec!["s3cret".into(), "other".into()]).await;

    // info and dashboard are public
    let info: ServerInfo = s
        .client
        .get(s.url("/info"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(info.auth_required);
    let dash = s.client.get(&s.base).send().await.unwrap();
    assert_eq!(dash.status(), 200);
    assert!(dash.text().await.unwrap().contains("Plume"));

    let r = s.get("/games").send().await.unwrap();
    let (st, e) = err_of(r).await;
    assert_eq!(
        (st, e.code.as_str()),
        (StatusCode::UNAUTHORIZED, "unauthorized")
    );
    assert_eq!(
        s.get("/games")
            .bearer_auth("wrong")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        s.get("/games")
            .bearer_auth("s3cret")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        s.get("/games")
            .bearer_auth("other")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        s.get("/games?token=s3cret").send().await.unwrap().status(),
        200
    );
    assert_eq!(
        s.get("/games?token=nope").send().await.unwrap().status(),
        401
    );
    assert_eq!(
        s.get("/games/hollow-knight/cover?token=s3cret")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
}

struct Up<'a> {
    s: &'a TestServer,
}

impl Up<'_> {
    async fn put(
        &self,
        body: &plume_core::bundle::Bundle,
        parent: Option<&str>,
        force: bool,
        claimed: Option<&str>,
    ) -> reqwest::Response {
        let mut req = self
            .s
            .client
            .put(self.s.url("/games/hollow-knight/saves"))
            .header(HDR_DEVICE_ID, "dev-1")
            .header(HDR_DEVICE_NAME, "Deck")
            .header(HDR_PARENT_REV, parent.unwrap_or(""))
            .body(body.bytes.clone());
        if force {
            req = req.header(HDR_FORCE, "true");
        }
        if let Some(c) = claimed {
            req = req.header(HDR_REVISION, c);
        }
        req.send().await.unwrap()
    }
}

#[tokio::test]
async fn save_upload_flow() {
    let s = TestServer::start_prepared(hk, |c| c.save_retention = 2).await;
    let up = Up { s: &s };
    let b1 = bundle(&[("slot1.sav", b"one")]);
    let b2 = bundle(&[("slot1.sav", b"two")]);
    let b3 = bundle(&[("slot1.sav", b"three")]);
    let b4 = bundle(&[("slot1.sav", b"four")]);

    // no saves yet
    let r = s
        .get("/games/hollow-knight/saves/latest")
        .send()
        .await
        .unwrap();
    let (st, e) = err_of(r).await;
    assert_eq!((st, e.code.as_str()), (StatusCode::NOT_FOUND, "no_saves"));

    // create
    let r = up.put(&b1, None, false, Some(&b1.revision)).await;
    assert_eq!(r.status(), 201);
    let resp: SaveUploadResponse = r.json().await.unwrap();
    assert_eq!(resp.status, "created");
    assert_eq!(resp.revision.revision_id, b1.revision);
    assert_eq!(resp.revision.device_name.as_deref(), Some("Deck"));
    assert_eq!(resp.revision.file_count, 1);
    assert_eq!(resp.revision.content_size, 3);
    assert!(resp.revision.parent_rev.is_none());

    // unchanged
    let r = up.put(&b1, Some(&b1.revision), false, None).await;
    assert_eq!(r.status(), 200);
    assert_eq!(
        r.json::<SaveUploadResponse>().await.unwrap().status,
        "unchanged"
    );

    // second revision with proper parent
    let r = up.put(&b2, Some(&b1.revision), false, None).await;
    assert_eq!(r.status(), 201);

    // conflict: stale parent, or no parent
    for parent in [Some(b1.revision.as_str()), None] {
        let r = up.put(&b3, parent, false, None).await;
        assert_eq!(r.status(), 409);
        let e: ApiError = r.json().await.unwrap();
        assert_eq!(e.code, "conflict");
        assert_eq!(e.head.unwrap().revision_id, b2.revision);
    }

    // force overrides
    let r = up.put(&b3, Some(&b1.revision), true, None).await;
    assert_eq!(r.status(), 201);
    let latest: SaveRevision = s
        .get("/games/hollow-knight/saves/latest")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(latest.revision_id, b3.revision);

    // retention = 2: b1 pruned, b2 + b3 kept; the blob is gone too
    let hist: Vec<SaveRevision> = s
        .get("/games/hollow-knight/saves")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ids: Vec<_> = hist.iter().map(|h| h.revision_id.clone()).collect();
    assert_eq!(ids, vec![b3.revision.clone(), b2.revision.clone()]);
    assert_eq!(
        s.get(&format!("/games/hollow-knight/saves/{}", b1.revision))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );

    // restored: re-upload b2 (existing in history) becomes head again
    let r = up.put(&b2, Some(&b3.revision), false, None).await;
    assert_eq!(r.status(), 200);
    let resp: SaveUploadResponse = r.json().await.unwrap();
    assert_eq!(resp.status, "restored");
    let latest: SaveRevision = s
        .get("/games/hollow-knight/saves/latest")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(latest.revision_id, b2.revision);

    // head is never pruned, even when it is the oldest
    let r = up.put(&b4, Some(&b2.revision), false, None).await;
    assert_eq!(r.status(), 201);
    let hist: Vec<SaveRevision> = s
        .get("/games/hollow-knight/saves")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(hist.len(), 2);
    assert_eq!(hist[0].revision_id, b4.revision);

    // download returns the exact bundle
    let dl = s
        .get(&format!("/games/hollow-knight/saves/{}", b4.revision))
        .send()
        .await
        .unwrap();
    assert_eq!(dl.status(), 200);
    assert_eq!(dl.headers()["content-type"], "application/zstd");
    assert_eq!(dl.bytes().await.unwrap().as_ref(), b4.bytes.as_slice());

    // the game listing exposes the head
    let g: GameInfo = s
        .get("/games/hollow-knight")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(g.latest_save.unwrap().revision_id, b4.revision);
}

#[tokio::test]
async fn save_upload_validation() {
    let s = TestServer::start_prepared(hk, |c| c.max_save_bytes = 1024).await;
    let up = Up { s: &s };
    let b = bundle(&[("a.sav", b"data")]);

    let r = up.put(&b, None, false, Some("deadbeef")).await;
    let (st, e) = err_of(r).await;
    assert_eq!(
        (st, e.code.as_str()),
        (StatusCode::BAD_REQUEST, "revision_mismatch")
    );

    let garbage = plume_core::bundle::Bundle {
        bytes: b"not a zstd stream".to_vec(),
        ..b.clone()
    };
    let (st, e) = err_of(up.put(&garbage, None, false, None).await).await;
    assert_eq!(
        (st, e.code.as_str()),
        (StatusCode::BAD_REQUEST, "bad_request")
    );

    // missing device id
    let r = s
        .client
        .put(s.url("/games/hollow-knight/saves"))
        .body(b.bytes.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(err_of(r).await.1.code, "bad_request");

    // unknown game
    let r = s
        .client
        .put(s.url("/games/ghost/saves"))
        .header(HDR_DEVICE_ID, "d")
        .body(b.bytes.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);

    // oversized compressed body
    let big = vec![7u8; 4096];
    let r = s
        .client
        .put(s.url("/games/hollow-knight/saves"))
        .header(HDR_DEVICE_ID, "d")
        .body(big)
        .send()
        .await
        .unwrap();
    let (st, e) = err_of(r).await;
    assert_eq!(
        (st, e.code.as_str()),
        (StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large")
    );

    // nothing was stored
    let hist: Vec<SaveRevision> = s
        .get("/games/hollow-knight/saves")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(hist.is_empty());
}

#[tokio::test]
async fn wishlist_crud_and_fulfilment() {
    let s = TestServer::start_prepared(hk, |_| {}).await;
    let post = |body: serde_json::Value| s.client.post(s.url("/wishlist")).json(&body).send();

    let r = post(json!({"title": "  "})).await.unwrap();
    assert_eq!(r.status(), 400);

    let r = post(json!({"title": "Celeste", "steam_appid": 504230}))
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    let celeste: WishlistItem = r.json().await.unwrap();
    assert_eq!(celeste.status, WishlistStatus::Wanted);
    let by_title: WishlistItem = post(json!({"title": "Hollow-Knight!"}))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let by_igdb: WishlistItem = post(json!({"title": "Something else", "igdb_id": 14593}))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let removed: WishlistItem = post(json!({"title": "Gone"}))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let r = s
        .client
        .patch(s.url(&format!("/wishlist/{}", celeste.id)))
        .json(&json!({"status": "downloading", "notes": "soon"}))
        .send()
        .await
        .unwrap();
    let patched: WishlistItem = r.json().await.unwrap();
    assert_eq!(patched.status, WishlistStatus::Downloading);
    assert_eq!(patched.notes.as_deref(), Some("soon"));
    assert_eq!(
        s.client
            .patch(s.url("/wishlist/9999"))
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );

    assert_eq!(
        s.client
            .delete(s.url(&format!("/wishlist/{}", removed.id)))
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    assert_eq!(
        s.client
            .delete(s.url(&format!("/wishlist/{}", removed.id)))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );

    // nothing fulfilled yet by a scan (matches were already in the library, scan flips them)
    let report = s.state.scan().await.unwrap();
    let mut fulfilled = report.wishlist_fulfilled.clone();
    fulfilled.sort();
    assert_eq!(fulfilled, vec![by_title.id, by_igdb.id]);

    let items: Vec<WishlistItem> = s
        .get("/wishlist")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    // Fulfilled items leave the wishlist; Celeste is still wanted.
    assert_eq!(
        items.iter().map(|i| i.id).collect::<Vec<_>>(),
        vec![celeste.id]
    );

    // Celeste appears in the library -> matched by steam appid even with a different title
    write_game(
        &s.library,
        "celeste-2018",
        &[("c.exe", b"x")],
        Some("steam_appid = 504230"),
    );
    let report = s.state.scan().await.unwrap();
    assert_eq!(report.wishlist_fulfilled, vec![celeste.id]);
    assert!(s
        .get("/wishlist")
        .send()
        .await
        .unwrap()
        .json::<Vec<WishlistItem>>()
        .await
        .unwrap()
        .is_empty());
    // fulfilled items are gone, so nothing is fulfilled twice
    assert!(s.state.scan().await.unwrap().wishlist_fulfilled.is_empty());
}

#[tokio::test]
async fn concurrent_scans_serialize() {
    let s = TestServer::start_prepared(hk, |_| {}).await;
    let (a, b, c) = tokio::join!(s.state.scan(), s.state.scan(), s.state.scan());
    for r in [a, b, c] {
        let r = r.unwrap();
        assert_eq!(r.unchanged, 1);
        assert!(r.added.is_empty());
    }
}

#[tokio::test]
async fn webhooks_are_delivered_with_signature() {
    use axum::{extract::State, http::HeaderMap, routing::post, Router};
    use std::sync::Arc;
    use tokio::sync::mpsc;

    type Msg = (HeaderMap, Vec<u8>);
    let (tx, mut rx) = mpsc::unbounded_channel::<Msg>();
    let app = Router::new()
        .route(
            "/hook",
            post(
                |State(tx): State<Arc<mpsc::UnboundedSender<Msg>>>,
                 h: HeaderMap,
                 b: axum::body::Bytes| async move {
                    let _ = tx.send((h, b.to_vec()));
                },
            ),
        )
        .with_state(Arc::new(tx));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hook_url = format!("http://{}/hook", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });

    let s = TestServer::start_with(|c| {
        c.webhooks = vec![plume_server::WebhookConfig {
            url: hook_url,
            events: vec![
                "wishlist.added".into(),
                "library.game_added".into(),
                "library.game_removed".into(),
            ],
            secret: Some("hunter2".into()),
        }];
        c.manage_library = true;
    })
    .await;

    // filtered-out event first, then a delivered one
    let r = s
        .client
        .post(s.url("/wishlist"))
        .json(&json!({"title": "Hades"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    let (headers, body) = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(headers[HDR_EVENT], "wishlist.added");
    let expected = plume_server::webhooks::sign("hunter2", &body);
    assert_eq!(headers[HDR_SIGNATURE].to_str().unwrap(), expected);
    let payload: WebhookPayload = serde_json::from_slice(&body).unwrap();
    assert_eq!(payload.event, "wishlist.added");
    assert_eq!(payload.data["title"], "Hades");

    write_game(&s.library, "new-game", &[("a", b"1")], None);
    s.state.scan().await.unwrap();
    let (headers, body) = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(headers[HDR_EVENT], "library.game_added");
    let payload: WebhookPayload = serde_json::from_slice(&body).unwrap();
    assert_eq!(payload.data["game_id"], "new-game");

    // Gone from the folder, or deleted on purpose: only the second says `deleted`.
    async fn removed(rx: &mut mpsc::UnboundedReceiver<Msg>) -> serde_json::Value {
        let (headers, body) = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(headers[HDR_EVENT], "library.game_removed");
        serde_json::from_slice::<WebhookPayload>(&body)
            .unwrap()
            .data
    }
    std::fs::remove_dir_all(s.library.join("new-game")).unwrap();
    s.state.scan().await.unwrap();
    let data = removed(&mut rx).await;
    assert_eq!(
        (data["game_id"].as_str(), data["deleted"].as_bool()),
        (Some("new-game"), Some(false))
    );
    write_game(&s.library, "other-game", &[("a", b"1")], None);
    s.state.scan().await.unwrap();
    let _added = rx.recv().await;
    let r = s
        .client
        .delete(s.url("/games/other-game"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let data = removed(&mut rx).await;
    assert_eq!(
        (data["game_id"].as_str(), data["deleted"].as_bool()),
        (Some("other-game"), Some(true))
    );

    // removal is not subscribed -> nothing arrives
    s.client.delete(s.url("/wishlist/1")).send().await.unwrap();
    assert!(tokio::time::timeout(Duration::from_millis(500), rx.recv())
        .await
        .is_err());
}

#[tokio::test]
async fn dashboard_and_assets() {
    let s = TestServer::start().await;
    let r = s.client.get(&s.base).send().await.unwrap();
    assert!(r.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("text/html"));
    let icon = s
        .client
        .get(format!("{}/assets/plume-icon.svg", s.base))
        .send()
        .await
        .unwrap();
    assert_eq!(icon.headers()["content-type"], "image/svg+xml");
    let r = s
        .client
        .get(format!("{}/nope", s.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
}

#[tokio::test]
async fn webhooks_registered_at_runtime_replace_config_ones_and_survive_restart() {
    use axum::{extract::State, http::HeaderMap, routing::post, Router};
    use std::sync::Arc;
    use tokio::sync::mpsc;

    type Msg = (HeaderMap, Vec<u8>);
    let (tx, mut rx) = mpsc::unbounded_channel::<Msg>();
    let app = Router::new()
        .route(
            "/hook",
            post(
                |State(tx): State<Arc<mpsc::UnboundedSender<Msg>>>,
                 h: HeaderMap,
                 b: axum::body::Bytes| async move {
                    let _ = tx.send((h, b.to_vec()));
                },
            ),
        )
        .with_state(Arc::new(tx));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hook_url = format!("http://{}/hook", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });

    // plume.toml has the same receiver with an old secret.
    let old = hook_url.clone();
    let s = TestServer::start_with(move |c| {
        c.webhooks = vec![plume_server::WebhookConfig {
            url: old,
            events: vec![],
            secret: Some("old".into()),
        }];
    })
    .await;

    for (body, code) in [
        (json!({"url": "ftp://x"}), 400),
        (json!({"url": hook_url, "events": ["nope"]}), 400),
    ] {
        let r = s
            .client
            .put(s.url("/webhooks/plume-questarr"))
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), code, "{body}");
    }
    let r = s
        .client
        .put(s.url("/webhooks/bad name"))
        .json(&json!({"url": hook_url}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);

    let r = s
        .client
        .put(s.url("/webhooks/plume-questarr"))
        .json(&json!({"url": hook_url, "events": ["wishlist.added"], "secret": "new"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let list: Vec<WebhookInfo> = s
        .get("/webhooks")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list.len(), 2);
    assert!(list.iter().all(|w| w.has_secret));
    assert!(!serde_json::to_string(&list).unwrap().contains("new\""));

    s.client
        .post(s.url("/wishlist"))
        .json(&json!({"title": "Hades"}))
        .send()
        .await
        .unwrap();
    let (headers, body) = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    // One delivery, signed with the registered secret.
    assert_eq!(
        headers[HDR_SIGNATURE].to_str().unwrap(),
        plume_server::webhooks::sign("new", &body)
    );
    assert!(tokio::time::timeout(Duration::from_millis(300), rx.recv())
        .await
        .is_err());

    // Kept in the database: a fresh state loads it.
    let rows = plume_server::db::list_webhooks(s.state.db()).await.unwrap();
    assert_eq!(rows.len(), 1);
    let r = s
        .client
        .delete(s.url("/webhooks/plume-questarr"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    let r = s
        .client
        .delete(s.url("/webhooks/plume-questarr"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
}

#[tokio::test]
async fn acquisition_progress_shows_on_wishlist_items_and_games() {
    let s = TestServer::start_prepared(
        |lib| write_game(lib, "hades", &[("Hades.exe", b"1")], None),
        |_| {},
    )
    .await;
    let item: WishlistItem = s
        .client
        .post(s.url("/wishlist"))
        .json(&json!({"title": "Celeste"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(item.progress.is_none());
    let r = s
        .client
        .put(s.url(&format!("/wishlist/{}/progress", item.id)))
        .json(
            &json!({"stage": "downloading", "percent": 143.0, "eta_secs": 60,
                      "detail": "Celeste-RUNE", "source": "questarr"}),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let list: Vec<WishlistItem> = s
        .get("/wishlist")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let p = list[0].progress.clone().expect("progress");
    assert_eq!(p.stage, AcquisitionStage::Downloading);
    assert_eq!(p.percent, Some(100.0), "clamped");
    assert_eq!(p.detail.as_deref(), Some("Celeste-RUNE"));
    assert!(p.updated_at > 0);

    // Unknown targets and stages are refused.
    let r = s
        .client
        .put(s.url("/wishlist/999/progress"))
        .json(&json!({"stage": "downloading"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
    let r = s
        .client
        .put(s.url(&format!("/wishlist/{}/progress", item.id)))
        .json(&json!({"stage": "teleporting"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 422);

    // Fulfilled: no progress shown any more.
    s.client
        .patch(s.url(&format!("/wishlist/{}", item.id)))
        .json(&json!({"status": "available"}))
        .send()
        .await
        .unwrap();
    let list: Vec<WishlistItem> = s
        .get("/wishlist")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(list[0].progress.is_none());

    // Library game: an update on its way.
    let r = s
        .client
        .put(s.url("/games/hades/progress"))
        .json(&json!({"stage": "update_available", "detail": "v1.2"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let g: GameInfo = s
        .get("/games/hades")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        g.acquisition.map(|a| a.stage),
        Some(AcquisitionStage::UpdateAvailable)
    );
    let all: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    assert!(all[0].acquisition.is_some());
    s.client
        .delete(s.url("/games/hades/progress"))
        .send()
        .await
        .unwrap();
    let g: GameInfo = s
        .get("/games/hades")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(g.acquisition.is_none());
    let r = s
        .client
        .put(s.url("/games/nope/progress"))
        .json(&json!({"stage": "queued"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
}

#[tokio::test]
async fn deleting_a_game_needs_manage_library() {
    let s = TestServer::start_prepared(hk, |_| {}).await;
    let r = s
        .client
        .delete(s.url("/games/hollow-knight"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 409);
    assert!(s.library.join("hollow-knight/hk.exe").exists());
}

#[tokio::test]
async fn a_deleted_game_leaves_no_folder_and_takes_its_wishlist_item_along() {
    let s = TestServer::start_prepared(hk, |c| c.manage_library = true).await;
    let r = s
        .client
        .post(s.url("/wishlist"))
        .json(&json!({ "title": "Hollow Knight" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    s.state.scan().await.unwrap();
    let wish: Vec<WishlistItem> = s
        .get("/wishlist")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    // Fulfilled by the game in the library: off the wishlist already.
    assert!(wish.is_empty(), "{wish:?}");

    let r = s
        .client
        .delete(s.url("/games/hollow-knight"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let report: ScanReport = r.json().await.unwrap();
    assert_eq!(report.removed, vec!["hollow-knight"]);
    assert!(!s.library.join("hollow-knight").exists());
    assert!(s.library.exists());
    assert_eq!(
        s.get("/games/hollow-knight").send().await.unwrap().status(),
        404
    );
    let wish: Vec<WishlistItem> = s
        .get("/wishlist")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(wish.is_empty(), "{wish:?}");
    assert_eq!(
        s.client
            .delete(s.url("/games/hollow-knight"))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
}

#[tokio::test]
async fn a_game_that_leaves_the_library_takes_its_fulfilled_wishlist_item_along() {
    let s = TestServer::start_prepared(hk, |_| {}).await;
    for title in ["Hollow Knight", "Silksong"] {
        s.client
            .post(s.url("/wishlist"))
            .json(&json!({ "title": title }))
            .send()
            .await
            .unwrap();
    }
    s.state.scan().await.unwrap();
    // Deleted some other way (Questarr, by hand): the next scan notices.
    std::fs::remove_dir_all(s.library.join("hollow-knight")).unwrap();
    s.state.scan().await.unwrap();
    let wish: Vec<WishlistItem> = s
        .get("/wishlist")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        wish.iter()
            .map(|w| (w.title.as_str(), w.status))
            .collect::<Vec<_>>(),
        vec![("Silksong", WishlistStatus::Wanted)]
    );
}

async fn listed(s: &TestServer) -> Vec<String> {
    let games: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    games.into_iter().map(|g| g.id).collect()
}

#[tokio::test]
async fn a_folder_still_being_copied_is_listed_once_it_settles() {
    let s = TestServer::start_prepared(|_| {}, |c| c.settle_secs = 2).await;
    write_game(&s.library, "fresh", &[("game.bin", b"half")], None);
    let report = s.state.scan().await.unwrap();
    assert_eq!(report.settling, vec!["fresh"]);
    assert!(report.added.is_empty());
    assert!(listed(&s).await.is_empty());
    // The rescan queued for it lists it, without anyone asking.
    tokio::time::sleep(Duration::from_millis(3500)).await;
    assert_eq!(listed(&s).await, vec!["fresh"]);
    let before: GameInfo = s
        .get("/games/fresh")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // A new build being copied over it: devices keep getting the old one until it is quiet.
    std::fs::write(s.library.join("fresh/game.bin"), b"newer build").unwrap();
    let report = s.state.scan().await.unwrap();
    assert_eq!(report.settling, vec!["fresh"]);
    let during: GameInfo = s
        .get("/games/fresh")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(during.manifest_hash, before.manifest_hash);
    tokio::time::sleep(Duration::from_millis(2200)).await;
    let report = s.state.scan().await.unwrap();
    assert_eq!(report.updated, vec!["fresh"]);
}

#[tokio::test]
async fn a_game_briefly_missing_keeps_its_place() {
    let s = TestServer::start_prepared(hk, |c| c.settle_secs = 2).await;
    tokio::time::sleep(Duration::from_millis(2200)).await;
    s.state.scan().await.unwrap();
    assert_eq!(listed(&s).await, vec!["hollow-knight"]);
    // Questarr moves the old copy aside before copying a new one in.
    let aside = s.library.join(".questarr-replaced");
    std::fs::create_dir_all(&aside).unwrap();
    std::fs::rename(s.library.join("hollow-knight"), aside.join("hollow-knight")).unwrap();
    let report = s.state.scan().await.unwrap();
    assert!(report.removed.is_empty(), "{report:?}");
    assert_eq!(report.settling, vec!["hollow-knight"]);
    assert_eq!(listed(&s).await, vec!["hollow-knight"]);
    // It does not come back: removed once it stayed away.
    tokio::time::sleep(Duration::from_millis(2200)).await;
    let report = s.state.scan().await.unwrap();
    assert_eq!(report.removed, vec!["hollow-knight"]);
}

#[tokio::test]
async fn an_empty_library_keeps_every_game() {
    let s = TestServer::start_prepared(
        |lib| {
            hk(lib);
            write_game(lib, "celeste", &[("celeste.bin", b"c")], None);
        },
        |_| {},
    )
    .await;
    assert_eq!(listed(&s).await.len(), 2);
    for d in ["hollow-knight", "celeste"] {
        std::fs::remove_dir_all(s.library.join(d)).unwrap();
    }
    let report = s.state.scan().await.unwrap();
    assert!(report.removed.is_empty(), "{report:?}");
    assert!(
        report.errors.iter().any(|e| e.contains("missing or empty")),
        "{:?}",
        report.errors
    );
    assert_eq!(listed(&s).await.len(), 2);
    // One game coming back is enough to trust the folder again.
    write_game(&s.library, "celeste", &[("celeste.bin", b"c")], None);
    let report = s.state.scan().await.unwrap();
    assert_eq!(report.removed, vec!["hollow-knight"]);
}

#[tokio::test]
async fn an_earlier_save_can_be_made_current_again() {
    let s = TestServer::start_prepared(hk, |_| {}).await;
    let up = Up { s: &s };
    let b1 = bundle(&[("slot1.sav", b"eradicator")]);
    let b2 = bundle(&[("slot1.sav", b"kept local")]);
    assert_eq!(up.put(&b1, None, false, None).await.status(), 201);
    assert_eq!(
        up.put(&b2, Some(&b1.revision), false, None).await.status(),
        201
    );

    let r = s
        .client
        .post(s.url(&format!(
            "/games/hollow-knight/saves/{}/restore",
            b1.revision
        )))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(
        r.json::<SaveRevision>().await.unwrap().revision_id,
        b1.revision
    );
    let latest: SaveRevision = s
        .get("/games/hollow-knight/saves/latest")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(latest.revision_id, b1.revision);
    // Nothing is lost: the replaced save is still in the history.
    let hist: Vec<SaveRevision> = s
        .get("/games/hollow-knight/saves")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(hist.iter().any(|h| h.revision_id == b2.revision));
    // A device that synced b2 uploads on top of the restored one only after pulling it.
    assert_eq!(
        up.put(&b2, Some(&b2.revision), false, None).await.status(),
        409
    );

    let missing = s
        .client
        .post(s.url("/games/hollow-knight/saves/nope/restore"))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), 404);
}
