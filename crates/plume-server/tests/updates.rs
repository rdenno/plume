//! Updating a game's files from the dashboard, and putting the previous ones back.

mod common;

use std::io::Write;
use std::path::Path;
use std::time::Duration;

use common::TestServer;
use plume_core::api::GameInfo;
use plume_core::manifest::GameManifest;
use serde_json::{json, Value};

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn zip_bytes(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    for (name, data) in entries {
        w.start_file(*name, opts).unwrap();
        w.write_all(data.as_bytes()).unwrap();
    }
    w.finish().unwrap().into_inner()
}

async fn server(prepare: impl FnOnce(&Path), imports: Option<&Path>) -> TestServer {
    let imports = imports.map(Path::to_path_buf);
    TestServer::start_prepared(prepare, move |c| {
        c.manage_library = true;
        c.imports_dir = imports;
    })
    .await
}

async fn files(s: &TestServer, id: &str) -> Vec<(String, String)> {
    let m: GameManifest = s
        .get(&format!("/games/{id}/manifest"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut out = Vec::new();
    for f in m.files {
        let body = s
            .get(&format!("/games/{id}/files/{}", f.path))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        out.push((f.path, body));
    }
    out.sort();
    out
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut v: Vec<_> = list
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
    v.sort();
    v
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

async fn post(s: &TestServer, path: &str, body: Value) -> reqwest::Response {
    s.client.post(s.url(path)).json(&body).send().await.unwrap()
}

/// Start an update and wait for it; returns the error it ended with, if any.
async fn update(s: &TestServer, id: &str, body: Value) -> Option<String> {
    let r = post(s, &format!("/games/{id}/update"), body).await;
    if !r.status().is_success() {
        let v: Value = r.json().await.unwrap();
        return Some(format!("refused: {}", v["message"]));
    }
    for _ in 0..400 {
        let v: Value = s
            .get(&format!("/games/{id}/update"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if v["running"]["finished"] == json!(true) {
            return v["running"]["error"].as_str().map(str::to_string);
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("update of {id} did not finish");
}

#[tokio::test]
async fn a_full_version_replaces_the_files_and_can_be_undone() {
    let imports = tempfile::tempdir().unwrap();
    write(&imports.path().join("Hollow v2/game.exe"), "v2");
    write(&imports.path().join("Hollow v2/data/new.pak"), "new");
    let s = server(
        |lib| {
            write(&lib.join("Hollow/game.exe"), "v1");
            write(&lib.join("Hollow/data/old.pak"), "old");
            write(
                &lib.join("Hollow/plume.toml"),
                "# mine\ntitle = \"Hollow\"\nversion = \"1.0\"\n",
            );
        },
        Some(imports.path()),
    )
    .await;
    let err = update(
        &s,
        "hollow",
        json!({"source": {"kind": "path", "root": "imports", "path": "Hollow v2"}, "mode": "full", "version": "2.0"}),
    )
    .await;
    assert_eq!(err, None);
    assert_eq!(
        files(&s, "hollow").await,
        pairs(&[("data/new.pak", "new"), ("game.exe", "v2")])
    );
    let g = info(&s, "hollow").await;
    assert_eq!(g.version.as_deref(), Some("2.0"));
    let fu = g.file_update.expect("file_update");
    assert!(fu.trial && fu.backup_until.is_some());
    assert_eq!(
        (fu.version_from.as_deref(), fu.version_to.as_deref()),
        (Some("1.0"), Some("2.0"))
    );
    // Its own settings came along; the imports copy stays (not asked to delete it).
    let toml = std::fs::read_to_string(s.library.join("Hollow/plume.toml")).unwrap();
    assert!(
        toml.contains("# mine") && toml.contains("version = \"2.0\""),
        "{toml}"
    );
    assert!(imports.path().join("Hollow v2/game.exe").is_file());

    // Restore: as it was.
    assert!(post(&s, "/games/hollow/update/restore", json!({}))
        .await
        .status()
        .is_success());
    assert_eq!(
        files(&s, "hollow").await,
        pairs(&[("data/old.pak", "old"), ("game.exe", "v1")])
    );
    let g = info(&s, "hollow").await;
    assert_eq!(g.version.as_deref(), Some("1.0"));
    assert!(g.file_update.is_none());
    assert_eq!(
        std::fs::read_dir(s.library.join(".plume-updates/backups/hollow"))
            .unwrap()
            .count(),
        0
    );
}

#[tokio::test]
async fn a_patch_goes_over_the_files_and_its_source_in_the_library_is_used_up() {
    let s = server(
        |lib| {
            write(&lib.join("Hollow/game.exe"), "v1");
            write(&lib.join("Hollow/data/keep.pak"), "keep");
            // The patch was dropped in the library as a folder of its own.
            write(&lib.join("Hollow Patch/game.exe"), "v1.1");
            write(&lib.join("Hollow Patch/data/extra.pak"), "extra");
        },
        None,
    )
    .await;
    assert!(info(&s, "hollow-patch").await.id == "hollow-patch");
    let err = update(
        &s,
        "hollow",
        json!({"source": {"kind": "path", "root": "library", "path": "Hollow Patch"}, "mode": "patch"}),
    )
    .await;
    assert_eq!(err, None);
    assert_eq!(
        files(&s, "hollow").await,
        pairs(&[
            ("data/extra.pak", "extra"),
            ("data/keep.pak", "keep"),
            ("game.exe", "v1.1")
        ])
    );
    assert!(!s.library.join("Hollow Patch").exists());
    assert_eq!(
        s.get("/games/hollow-patch").send().await.unwrap().status(),
        reqwest::StatusCode::NOT_FOUND
    );
    // Tested: devices may take it on their own; the old files are still kept.
    assert!(post(&s, "/games/hollow/update/tested", json!({}))
        .await
        .status()
        .is_success());
    let fu = info(&s, "hollow").await.file_update.unwrap();
    assert!(!fu.trial && fu.backup_until.is_some());

    assert!(post(&s, "/games/hollow/update/restore", json!({}))
        .await
        .status()
        .is_success());
    assert_eq!(
        files(&s, "hollow").await,
        pairs(&[("data/keep.pak", "keep"), ("game.exe", "v1")])
    );
}

#[tokio::test]
async fn a_game_from_an_archive_becomes_a_folder_and_comes_back_as_it_was() {
    let s = server(
        |lib| {
            std::fs::write(
                lib.join("Hollow.zip"),
                zip_bytes(&[("game.exe", "v1"), ("a.pak", "a")]),
            )
            .unwrap()
        },
        None,
    )
    .await;
    s.state.wait_for_unpack_idle().await;
    s.state.scan().await.unwrap();
    assert_eq!(
        files(&s, "hollow").await,
        pairs(&[("a.pak", "a"), ("game.exe", "v1")])
    );

    // An upload of the new version's archive.
    let up: Value = post(&s, "/updates/uploads", json!({}))
        .await
        .json()
        .await
        .unwrap();
    let uid = up["id"].as_str().unwrap();
    let r = s
        .client
        .put(s.url(&format!("/updates/uploads/{uid}/Hollow v2.zip")))
        .body(zip_bytes(&[
            ("Hollow v2/game.exe", "v2"),
            ("Hollow v2/b.pak", "b"),
        ]))
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    let err = update(
        &s,
        "hollow",
        json!({"source": {"kind": "upload", "id": uid}, "version": "2"}),
    )
    .await;
    assert_eq!(err, None);
    assert_eq!(
        files(&s, "hollow").await,
        pairs(&[("b.pak", "b"), ("game.exe", "v2")])
    );
    assert!(s.library.join("hollow/game.exe").is_file());
    assert!(!s.library.join("Hollow.zip").exists());
    assert!(!s.library.join(".plume-updates/uploads").join(uid).exists());

    // Restore: the archive and its unpacked copy come back, with nothing to unpack again.
    assert!(post(&s, "/games/hollow/update/restore", json!({}))
        .await
        .status()
        .is_success());
    assert!(s.library.join("Hollow.zip").is_file());
    assert!(!s.library.join("hollow").exists());
    let g = info(&s, "hollow").await;
    assert_eq!(g.source.status, plume_core::api::UnpackStatus::Ready);
    assert_eq!(
        files(&s, "hollow").await,
        pairs(&[("a.pak", "a"), ("game.exe", "v1")])
    );
}

#[tokio::test]
async fn a_patch_without_the_release_folder_goes_where_the_game_is() {
    // The release wrapped the game in `game/`, next to junk; the patch is just the game's files.
    let s = server(
        |lib| {
            std::fs::write(
                lib.join("Tower.zip"),
                zip_bytes(&[
                    ("README.txt", "read me"),
                    ("game/Tower.exe", "v1"),
                    ("game/Tower_Data/level0", "l0"),
                ]),
            )
            .unwrap();
            write(&lib.join("Tower Patch/Tower.exe"), "v2");
            write(&lib.join("Tower Patch/Tower_Data/level1"), "l1");
        },
        None,
    )
    .await;
    s.state.wait_for_unpack_idle().await;
    s.state.scan().await.unwrap();
    let err = update(
        &s,
        "tower",
        json!({"source": {"kind": "path", "root": "library", "path": "Tower Patch"}, "mode": "patch"}),
    )
    .await;
    assert_eq!(err, None);
    assert_eq!(
        files(&s, "tower").await,
        pairs(&[
            ("README.txt", "read me"),
            ("game/Tower.exe", "v2"),
            ("game/Tower_Data/level0", "l0"),
            ("game/Tower_Data/level1", "l1"),
        ])
    );
    let h: Value = s
        .get("/games/tower/update")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        h["history"][0]["source"],
        json!("library/Tower Patch → game/")
    );
}

#[tokio::test]
async fn kept_files_can_be_deleted_early_and_mistakes_are_refused() {
    let imports = tempfile::tempdir().unwrap();
    write(&imports.path().join("v2/game.exe"), "v2");
    write(&imports.path().join("notes.txt"), "hi");
    let s = server(
        |lib| write(&lib.join("Hollow/game.exe"), "v1"),
        Some(imports.path()),
    )
    .await;

    for (body, why) in [
        (
            json!({"source": {"kind": "path", "root": "imports", "path": "../x"}}),
            "outside",
        ),
        (
            json!({"source": {"kind": "path", "root": "imports", "path": "notes.txt"}}),
            "not a game",
        ),
        (
            json!({"source": {"kind": "path", "root": "library", "path": "Hollow"}}),
            "itself",
        ),
        (
            json!({"source": {"kind": "path", "root": "elsewhere", "path": "v2"}}),
            "no such root",
        ),
    ] {
        let err = update(&s, "hollow", body).await;
        assert!(
            err.as_deref().is_some_and(|e| e.starts_with("refused")),
            "{why}: {err:?}"
        );
    }

    let listing: Value = s
        .get("/updates/browse?root=imports")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let names: Vec<&str> = listing["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["v2", "notes.txt"]);

    let err = update(
        &s,
        "hollow",
        json!({"source": {"kind": "path", "root": "imports", "path": "v2"}, "delete_source": true}),
    )
    .await;
    assert_eq!(err, None);
    assert!(!imports.path().join("v2").exists());
    let r = s
        .client
        .delete(s.url("/games/hollow/update/backup"))
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    let fu = info(&s, "hollow").await.file_update.unwrap();
    assert!(!fu.trial && fu.backup_until.is_none());
    // Nothing left to restore.
    assert!(!post(&s, "/games/hollow/update/restore", json!({}))
        .await
        .status()
        .is_success());
    assert_eq!(files(&s, "hollow").await, pairs(&[("game.exe", "v2")]));
}

#[tokio::test]
async fn files_still_being_copied_are_refused() {
    let s = TestServer::start_prepared(
        |lib| write(&lib.join("Hollow/game.exe"), "v1"),
        |c| {
            c.manage_library = true;
            c.settle_secs = 60;
        },
    )
    .await;
    // (The game is not even listed yet: it is settling too. The source is looked at first.)
    write(&s.library.join("Hollow v2/game.exe"), "v2");
    let err = update(
        &s,
        "hollow",
        json!({"source": {"kind": "path", "root": "library", "path": "Hollow v2"}}),
    )
    .await;
    assert!(
        err.as_deref()
            .is_some_and(|e| e.contains("still be copying")),
        "{err:?}"
    );
}

#[tokio::test]
async fn updating_needs_manage_library() {
    let s =
        TestServer::start_prepared(|lib| write(&lib.join("Hollow/game.exe"), "v1"), |_| {}).await;
    let r = post(
        &s,
        "/games/hollow/update",
        json!({"source": {"kind": "path", "root": "library", "path": "x"}}),
    )
    .await;
    assert!(!r.status().is_success());
    let v: Value = r.json().await.unwrap();
    assert!(
        v["message"].as_str().unwrap().contains("manage_library"),
        "{v}"
    );
}
