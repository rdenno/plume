//! Save-only games: saves of a game installed elsewhere, kept without a library folder.

mod common;

use common::{bundle, write_game, TestServer};
use plume_core::api::*;
use reqwest::StatusCode;
use serde_json::json;

async fn create(s: &TestServer, body: serde_json::Value) -> reqwest::Response {
    s.client
        .post(s.url("/save-only-games"))
        .json(&body)
        .send()
        .await
        .unwrap()
}

async fn code_of(resp: reqwest::Response) -> (StatusCode, String) {
    let st = resp.status();
    (st, resp.json::<ApiError>().await.unwrap().code)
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

async fn upload(s: &TestServer, id: &str, b: &plume_core::bundle::Bundle) -> reqwest::Response {
    s.client
        .put(s.url(&format!("/games/{id}/saves")))
        .header(HDR_DEVICE_ID, "pc-1")
        .header(HDR_DEVICE_NAME, "PC")
        .header(HDR_PARENT_REV, "")
        .body(b.bytes.clone())
        .send()
        .await
        .unwrap()
}

fn library_game(lib: &std::path::Path) {
    write_game(lib, "celeste", &[("celeste.bin", b"MZ")], None);
}

#[tokio::test]
async fn a_save_only_game_keeps_saves_and_survives_scans() {
    let s = TestServer::start_prepared(library_game, |_| {}).await;

    let r = create(
        &s,
        json!({ "title": "  Hades II ", "steam_appid": 1145350 }),
    )
    .await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let g: GameInfo = r.json().await.unwrap();
    assert_eq!((g.id.as_str(), g.title.as_str()), ("hades-ii", "Hades II"));
    assert!(g.save_only);
    assert_eq!((g.total_size, g.file_count), (0, 0));
    assert_eq!(g.meta.steam_appid, Some(1145350));

    let games: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    let flags: Vec<_> = games.iter().map(|g| (g.id.as_str(), g.save_only)).collect();
    assert_eq!(flags, vec![("celeste", false), ("hades-ii", true)]);

    // The same game twice, or a game that is in the library already, is refused.
    let again = create(&s, json!({ "title": "Hades II" })).await;
    assert_eq!(
        code_of(again).await,
        (StatusCode::CONFLICT, "invalid_state".into())
    );
    let lib = create(&s, json!({ "title": "Celeste" })).await;
    assert_eq!(
        code_of(lib).await,
        (StatusCode::CONFLICT, "invalid_state".into())
    );
    let empty = create(&s, json!({ "title": "  " })).await;
    assert_eq!(empty.status(), StatusCode::BAD_REQUEST);

    // Nothing to install.
    let m = s.get("/games/hades-ii/manifest").send().await.unwrap();
    assert_eq!(
        code_of(m).await,
        (StatusCode::CONFLICT, "invalid_state".into())
    );

    // Saves: upload, history, download.
    let b = bundle(&[("Profile1.sav", b"hades two")]);
    let r = upload(&s, "hades-ii", &b).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let history: Vec<SaveRevision> = s
        .get("/games/hades-ii/saves")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].revision_id, b.revision);
    assert_eq!(history[0].device_name.as_deref(), Some("PC"));
    let bytes = s
        .get(&format!("/games/hades-ii/saves/{}", b.revision))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(bytes.as_ref(), b.bytes.as_slice());
    assert_eq!(
        info(&s, "hades-ii")
            .await
            .latest_save
            .map(|r| r.revision_id),
        Some(b.revision.clone())
    );

    // A scan neither removes nor changes it, even when the library loses its only folder.
    let report = s.state.scan().await.unwrap();
    assert!(
        report.removed.is_empty() && report.updated.is_empty(),
        "{report:?}"
    );
    std::fs::remove_dir_all(s.library.join("celeste")).unwrap();
    let report = s.state.scan().await.unwrap();
    assert_eq!(report.removed, vec!["celeste"]);
    let g = info(&s, "hades-ii").await;
    assert!(g.save_only);
    assert_eq!(g.title, "Hades II");
    assert_eq!(
        g.latest_save.map(|r| r.revision_id),
        Some(b.revision.clone())
    );
}

#[tokio::test]
async fn a_library_folder_with_the_same_id_takes_it_over() {
    let s = TestServer::start().await;
    let r = create(&s, json!({ "title": "Hades II" })).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let b = bundle(&[("Profile1.sav", b"from steam")]);
    assert_eq!(
        upload(&s, "hades-ii", &b).await.status(),
        StatusCode::CREATED
    );

    write_game(&s.library, "Hades II", &[("Hades2.exe", b"MZ")], None);
    let report = s.state.scan().await.unwrap();
    assert_eq!(report.added, vec!["hades-ii"]);
    let g = info(&s, "hades-ii").await;
    assert!(!g.save_only);
    assert_eq!(g.file_count, 1);
    // The save history stays with the game.
    assert_eq!(g.latest_save.map(|r| r.revision_id), Some(b.revision));
    // From now on it is a library game: removing the folder removes it.
    std::fs::remove_dir_all(s.library.join("Hades II")).unwrap();
    let report = s.state.scan().await.unwrap();
    assert_eq!(report.removed, vec!["hades-ii"]);
}

#[tokio::test]
async fn removing_a_save_only_game_keeps_its_history_for_later() {
    let s = TestServer::start_prepared(library_game, |_| {}).await;
    create(&s, json!({ "title": "Hollow Knight" })).await;
    let b = bundle(&[("user1.dat", b"hk")]);
    assert_eq!(
        upload(&s, "hollow-knight", &b).await.status(),
        StatusCode::CREATED
    );

    // Only save-only games are removed this way.
    let r = s
        .client
        .delete(s.url("/save-only-games/celeste"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        code_of(r).await,
        (StatusCode::CONFLICT, "invalid_state".into())
    );

    let r = s
        .client
        .delete(s.url("/save-only-games/hollow-knight"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let gone = s.get("/games/hollow-knight").send().await.unwrap();
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);

    // Added again: its saves are back.
    create(&s, json!({ "title": "Hollow Knight" })).await;
    assert_eq!(
        info(&s, "hollow-knight")
            .await
            .latest_save
            .map(|r| r.revision_id),
        Some(b.revision)
    );
    // The library delete route forgets one too, without touching the library.
    let r = s
        .client
        .delete(s.url("/games/hollow-knight"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let report: ScanReport = r.json().await.unwrap();
    assert_eq!(report.removed, vec!["hollow-knight"]);
    assert!(s.library.join("celeste").is_dir());
}
