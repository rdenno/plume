//! Launch target detection, pinning and precedence (`docs/CONTRACTS.md` §5.2).

mod common;

use std::io::Write;
use std::time::Duration;

use common::{write_game, TestServer};
use plume_core::api::*;
use plume_core::meta::Platform;
use serde_json::json;

fn pe() -> Vec<u8> {
    let mut v = b"MZ\x90\x00".to_vec();
    v.resize(4096, 0);
    v
}

fn elf() -> Vec<u8> {
    let mut v = b"\x7fELF\x02\x01\x01".to_vec();
    v.resize(4096, 0);
    v
}

const GOG_INFO: &str = r#"{"gameId":"1207658924","name":"Hades","playTasks":[
  {"category":"game","isPrimary":true,"name":"Hades","path":"x64/Hades.exe","type":"FileTask","arguments":"-windowed","workingDir":"x64"},
  {"category":"document","name":"Manual","path":"manual.exe","type":"FileTask"}]}"#;

fn gog_game(lib: &std::path::Path) {
    write_game(
        lib,
        "hades",
        &[
            ("goggame-1207658924.info", GOG_INFO.as_bytes()),
            ("x64/Hades.exe", &pe()),
            ("Hades.exe", &pe()),
            ("manual.exe", &pe()),
            ("unins000.exe", &pe()),
            ("other/Tool.exe", &pe()),
            ("steam_appid.txt", b"1145360\n"),
        ],
        None,
    );
}

async fn info(s: &TestServer, id: &str) -> GameInfo {
    let r = s.get(&format!("/games/{id}")).send().await.unwrap();
    assert_eq!(r.status(), 200);
    r.json().await.unwrap()
}

async fn pin(s: &TestServer, id: &str, body: serde_json::Value) -> reqwest::Response {
    s.client
        .post(s.url(&format!("/games/{id}/launch")))
        .json(&body)
        .send()
        .await
        .unwrap()
}

async fn unpin(s: &TestServer, id: &str, platform: &str) -> reqwest::Response {
    s.client
        .delete(s.url(&format!("/games/{id}/launch/{platform}")))
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn gog_info_gives_windows_target_with_no_plume_toml() {
    let s = TestServer::start_prepared(gog_game, |_| {}).await;
    let g = info(&s, "hades").await;
    let w = g.meta.launch.windows.as_ref().expect("windows launch");
    assert_eq!(w.exe, "x64/Hades.exe");
    assert_eq!(w.args, vec!["-windowed"]);
    assert_eq!(w.working_dir.as_deref(), Some("x64"));
    assert_eq!(g.launch_sources.windows, LaunchSource::Gog);
    assert_eq!(g.launch_sources.linux, LaunchSource::None);
    assert!(
        g.platforms.contains(&"windows".to_string()),
        "{:?}",
        g.platforms
    );
    // steam_appid.txt fills meta.steam_appid; the GOG id is remembered for matching.
    assert_eq!(g.meta.steam_appid, Some(1145360));
    assert_eq!(
        s.state.learned_gog_ids().await.unwrap()["hades"],
        1207658924
    );
}

#[tokio::test]
async fn candidates_route_lists_scored_candidates() {
    let s = TestServer::start_prepared(gog_game, |_| {}).await;
    let r = s
        .get("/games/hades/launch/candidates")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let c: Vec<LaunchCandidate> = r.json().await.unwrap();
    assert!(c.len() >= 2, "{c:?}");
    assert_eq!(c[0].exe, "x64/Hades.exe");
    assert_eq!(c[0].source, LaunchSource::Gog);
    assert_eq!(c[0].platform, Platform::Windows);
    assert!(c.windows(2).all(|w| w[0].score >= w[1].score));
    assert!(c.iter().all(|c| !c.exe.contains("unins")), "{c:?}");
    assert!(c.iter().any(|c| c.exe == "other/Tool.exe"));
    assert_eq!(
        s.get("/games/nope/launch/candidates")
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
}

#[tokio::test]
async fn pin_and_unpin_take_precedence_over_detection() {
    let s = TestServer::start_prepared(gog_game, |_| {}).await;
    let r = pin(
        &s,
        "hades",
        json!({"platform": "windows", "exe": "other/Tool.exe", "args": ["--fast"], "working_dir": "other"}),
    )
    .await;
    assert_eq!(r.status(), 200);
    let g: GameInfo = r.json().await.unwrap();
    let w = g.meta.launch.windows.unwrap();
    assert_eq!(
        (w.exe.as_str(), w.args.clone()),
        ("other/Tool.exe", vec!["--fast".to_string()])
    );
    assert_eq!(w.working_dir.as_deref(), Some("other"));
    assert_eq!(g.launch_sources.windows, LaunchSource::Pinned);

    // Survives a rescan and shows in the listing.
    s.client.post(s.url("/library/scan")).send().await.unwrap();
    let listed: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    assert_eq!(listed[0].launch_sources.windows, LaunchSource::Pinned);
    assert_eq!(
        listed[0].meta.launch.windows.as_ref().unwrap().exe,
        "other/Tool.exe"
    );

    // Unpin falls back to the detected target.
    let g: GameInfo = unpin(&s, "hades", "windows").await.json().await.unwrap();
    assert_eq!(g.launch_sources.windows, LaunchSource::Gog);
    assert_eq!(g.meta.launch.windows.unwrap().exe, "x64/Hades.exe");
    // Unpinning again is harmless.
    assert_eq!(unpin(&s, "hades", "windows").await.status(), 200);
}

#[tokio::test]
async fn pin_is_validated() {
    let s = TestServer::start_prepared(gog_game, |_| {}).await;
    for exe in [
        "missing.exe",
        "../etc/passwd",
        "/abs.exe",
        "x64\\Hades.exe",
        "",
    ] {
        let r = pin(&s, "hades", json!({"platform": "windows", "exe": exe})).await;
        assert_eq!(r.status(), 400, "{exe:?}");
        let e: ApiError = r.json().await.unwrap();
        assert_eq!(e.code, "bad_request");
    }
    let r = pin(
        &s,
        "hades",
        json!({"platform": "windows", "exe": "Hades.exe", "working_dir": "../x"}),
    )
    .await;
    assert_eq!(r.status(), 400);
    assert_eq!(
        pin(&s, "nope", json!({"platform": "windows", "exe": "a.exe"}))
            .await
            .status(),
        404
    );
    assert_eq!(unpin(&s, "hades", "amiga").await.status(), 400);
    assert_eq!(unpin(&s, "nope", "windows").await.status(), 404);
}

#[tokio::test]
async fn plume_toml_beats_pin_and_detection() {
    let s = TestServer::start_prepared(
        |lib| {
            write_game(
                lib,
                "hades",
                &[
                    ("goggame-1207658924.info", GOG_INFO.as_bytes()),
                    ("x64/Hades.exe", &pe()),
                    ("custom/run.exe", &pe()),
                    ("other/Tool.exe", &pe()),
                ],
                Some("[launch.windows]\nexe = \"custom/run.exe\"\n"),
            )
        },
        |_| {},
    )
    .await;
    let g = info(&s, "hades").await;
    assert_eq!(
        g.meta.launch.windows.as_ref().unwrap().exe,
        "custom/run.exe"
    );
    assert_eq!(g.launch_sources.windows, LaunchSource::Manifest);
    // A pin is stored but plume.toml still wins.
    let g: GameInfo = pin(
        &s,
        "hades",
        json!({"platform": "windows", "exe": "other/Tool.exe"}),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(
        g.meta.launch.windows.as_ref().unwrap().exe,
        "custom/run.exe"
    );
    assert_eq!(g.launch_sources.windows, LaunchSource::Manifest);
    // Another platform is independent: pin linux while windows stays on plume.toml.
    let g: GameInfo = pin(
        &s,
        "hades",
        json!({"platform": "linux", "exe": "other/Tool.exe"}),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(g.launch_sources.linux, LaunchSource::Pinned);
    assert_eq!(g.launch_sources.windows, LaunchSource::Manifest);
}

#[tokio::test]
async fn heuristics_pick_unity_exe_and_linux_binary() {
    let s = TestServer::start_prepared(
        |lib| {
            write_game(
                lib,
                "cool-game",
                &[
                    ("CoolGame.exe", &pe()),
                    ("CoolGame_Data/level0", b"data"),
                    ("UnityCrashHandler64.exe", &pe()),
                    ("UnityPlayer.dll", b"dll"),
                    ("CoolGame.x86_64", &elf()),
                    ("CoolGame_Data/Plugins/x.so", &elf()),
                    ("vcredist_x64.exe", &pe()),
                ],
                None,
            )
        },
        |_| {},
    )
    .await;
    let g = info(&s, "cool-game").await;
    assert_eq!(g.meta.launch.windows.as_ref().unwrap().exe, "CoolGame.exe");
    assert_eq!(g.launch_sources.windows, LaunchSource::Detected);
    assert_eq!(g.meta.launch.linux.as_ref().unwrap().exe, "CoolGame.x86_64");
    assert_eq!(g.launch_sources.linux, LaunchSource::Detected);
    assert_eq!(g.launch_sources.macos, LaunchSource::None);
}

#[tokio::test]
async fn game_from_zip_is_launchable_without_plume_toml() {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
    for (name, data) in [
        ("Cool Zip Game/Cool Zip Game.exe", pe()),
        ("Cool Zip Game/unins000.exe", pe()),
        ("Cool Zip Game/data/pack.dat", b"pack".to_vec()),
    ] {
        w.start_file(name, opts).unwrap();
        w.write_all(&data).unwrap();
    }
    let bytes = w.finish().unwrap().into_inner();
    let s = TestServer::start_prepared(
        |lib| std::fs::write(lib.join("Cool Zip Game v1.0.zip"), &bytes).unwrap(),
        |_| {},
    )
    .await;
    tokio::time::timeout(Duration::from_secs(30), s.state.wait_for_unpack_idle())
        .await
        .unwrap();
    let g = info(&s, "cool-zip-game").await;
    assert_eq!(g.source.status, UnpackStatus::Ready);
    let w = g.meta.launch.windows.as_ref().expect("launchable");
    assert_eq!(w.exe, "Cool Zip Game.exe");
    assert_eq!(g.launch_sources.windows, LaunchSource::Detected);
    let c: Vec<LaunchCandidate> = s
        .get("/games/cool-zip-game/launch/candidates")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(c[0].exe, "Cool Zip Game.exe");
}

const LUDUSAVI: &str = r#"
Odd Title:
  files:
    "<base>/odd-saves":
      tags: [save]
  installDir:
    odd-title: {}
  launch:
    "<base>/bin/RealOddGame.exe":
      - when:
          - os: windows
            store: steam
    "<base>/bin32/RealOddGame.exe":
      - when:
          - os: windows
            bit: 32
  steam:
    id: 424242
Launch Only:
  launch:
    "<base>/lo/Starter.exe":
      - when:
          - os: windows
  steam:
    id: 555
"#;

#[tokio::test]
async fn ludusavi_launch_entries_are_used_when_the_index_loads() {
    let s = TestServer::start_full(
        |lib| {
            write_game(
                lib,
                "odd-title",
                &[
                    ("bin/RealOddGame.exe", &pe()),
                    ("bin32/RealOddGame.exe", &pe()),
                    ("engine.exe", &pe()),
                ],
                None,
            );
            // Matched only through steam_appid.txt -> Ludusavi steam id.
            write_game(
                lib,
                "unrelated-name",
                &[
                    ("lo/Starter.exe", &pe()),
                    ("zzz.exe", &pe()),
                    ("steam_appid.txt", b"555"),
                ],
                None,
            );
        },
        |data| {
            let d = data.join("ludusavi");
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("manifest.yaml"), LUDUSAVI).unwrap();
        },
        |c| c.ludusavi.enabled = false,
    )
    .await;
    s.state.wait_for_ludusavi().await;
    let g = info(&s, "odd-title").await;
    assert_eq!(g.launch_sources.windows, LaunchSource::Ludusavi, "{g:?}");
    assert_eq!(
        g.meta.launch.windows.as_ref().unwrap().exe,
        "bin/RealOddGame.exe"
    );
    let c: Vec<LaunchCandidate> = s
        .get("/games/odd-title/launch/candidates")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(c[0].source, LaunchSource::Ludusavi);

    // Launch-only Ludusavi entries (no save paths) matched via the learned Steam id.
    let g = info(&s, "unrelated-name").await;
    assert_eq!(
        g.meta.launch.windows.as_ref().unwrap().exe,
        "lo/Starter.exe"
    );
    assert_eq!(g.launch_sources.windows, LaunchSource::Ludusavi);
    // ... but they provide no save paths.
    assert_eq!(g.save_paths.source, SavePathSource::None);
}

#[tokio::test]
async fn learned_gog_id_fulfils_wishlist() {
    let s = TestServer::start_prepared(gog_game, |_| {}).await;
    let item: WishlistItem = s
        .client
        .post(s.url("/wishlist"))
        .json(&json!({"title": "A Completely Different Title", "gog_id": 1207658924u64}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(item.status, WishlistStatus::Wanted);
    let report: ScanReport = s
        .client
        .post(s.url("/library/scan"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(report.wishlist_fulfilled, vec![item.id]);
    let items: Vec<WishlistItem> = s
        .get("/wishlist")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(items[0].status, WishlistStatus::Available);
    assert_eq!(items[0].game_id.as_deref(), Some("hades"));
}

#[tokio::test]
async fn removed_game_drops_its_pins_and_detection() {
    let s = TestServer::start_prepared(gog_game, |_| {}).await;
    pin(
        &s,
        "hades",
        json!({"platform": "windows", "exe": "Hades.exe"}),
    )
    .await;
    std::fs::remove_dir_all(s.library.join("hades")).unwrap();
    s.client.post(s.url("/library/scan")).send().await.unwrap();
    let pins: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM launch_pins")
        .fetch_one(s.state.db())
        .await
        .unwrap();
    let det: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM game_launch")
        .fetch_one(s.state.db())
        .await
        .unwrap();
    assert_eq!((pins, det), (0, 0));
}
