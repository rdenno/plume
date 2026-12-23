//! Play time and achievements (`docs/CONTRACTS.md` §6).

mod common;

use axum::routing::get;
use axum::Router;
use common::{spawn_router, write_game, TestServer};
use plume_core::achievements::*;
use plume_core::api::*;
use plume_core::playtime::*;
use serde_json::json;

fn session(id: &str, dev: &str, start: i64, secs: u64) -> PlaySession {
    PlaySession {
        id: id.into(),
        device_id: dev.into(),
        device_name: Some(format!("{dev} name")),
        platform: PlayPlatform::Proton,
        started_at: start,
        ended_at: start + secs as i64,
        secs,
    }
}

async fn info(s: &TestServer, id: &str) -> GameInfo {
    let r = s.get(&format!("/games/{id}")).send().await.unwrap();
    assert_eq!(r.status(), 200);
    r.json().await.unwrap()
}

#[tokio::test]
async fn sessions_are_idempotent_and_summarized() {
    let s = TestServer::start_prepared(
        |lib| write_game(lib, "game", &[("game.exe", b"MZ")], None),
        |_| {},
    )
    .await;
    let now = chrono::Utc::now().timestamp();
    let list = vec![
        session("s1", "deck", now - 30 * 86400, 3600),
        session("s2", "pc", now - 7200, 1800),
    ];
    let url = s.url("/games/game/playtime/sessions");
    let r = s.client.post(&url).json(&list).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let sum: PlaytimeSummary = r.json().await.unwrap();
    assert_eq!(sum.total_secs, 5400);
    assert_eq!(sum.last_two_weeks_secs, 1800);
    // Re-upload (e.g. after a lost response) changes nothing.
    let sum2: PlaytimeSummary = s
        .client
        .post(&url)
        .json(&list)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sum2.total_secs, 5400);
    assert_eq!(sum2.sessions, 2);

    let g = info(&s, "game").await;
    assert_eq!(g.playtime.total_secs, 5400);
    let list: Vec<GameInfo> = s.get("/games").send().await.unwrap().json().await.unwrap();
    assert_eq!(list[0].playtime, g.playtime);

    let full: Playtime = s
        .get("/games/game/playtime")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(full.by_device.len(), 2);
    assert_eq!(full.by_device[0].device_name.as_deref(), Some("deck name"));

    // Unknown game, bad body.
    let r = s
        .client
        .post(s.url("/games/nope/playtime/sessions"))
        .json(&Vec::<PlaySession>::new())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
    let r = s
        .client
        .post(&url)
        .json(&vec![session("", "d", 0, 1)])
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
}

#[tokio::test]
async fn now_playing_heartbeat() {
    let s = TestServer::start_prepared(
        |lib| write_game(lib, "game", &[("game.exe", b"MZ")], None),
        |_| {},
    )
    .await;
    let np = NowPlaying {
        session_id: "live".into(),
        device_id: "deck".into(),
        device_name: Some("Steam Deck".into()),
        platform: PlayPlatform::Linux,
        started_at: chrono::Utc::now().timestamp() - 60,
        secs: 60,
        heartbeat_at: 0,
    };
    let r = s
        .client
        .put(s.url("/games/game/playtime/now"))
        .json(&np)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    let g = info(&s, "game").await;
    assert_eq!(g.playtime.now_playing.len(), 1);
    assert_eq!(
        g.playtime.now_playing[0].device_name.as_deref(),
        Some("Steam Deck")
    );
    let r = s
        .client
        .delete(s.url("/games/game/playtime/now"))
        .header(HDR_DEVICE_ID, "deck")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    assert!(info(&s, "game").await.playtime.now_playing.is_empty());
}

const DEFS: &str = r#"[
  {"name":"ACH_ONE","displayName":"First","description":"d1","hidden":"0","icon":"img/one.png","icongray":"img/one_gray.png"},
  {"name":"ACH_TWO","displayName":"Second","description":"d2","hidden":"1","icon":"img/two.png"}
]"#;

fn goldberg_game(lib: &std::path::Path) {
    write_game(
        lib,
        "gb",
        &[
            ("Game.exe", b"MZ\x90\x00"),
            ("bin/steam_api64.dll", b"x"),
            ("bin/steam_settings/steam_appid.txt", b"480\n"),
            ("bin/steam_settings/achievements.json", DEFS.as_bytes()),
            ("bin/steam_settings/img/one.png", b"PNG1"),
            ("bin/steam_settings/img/one_gray.png", b"PNG0"),
        ],
        None,
    );
}

#[tokio::test]
async fn goldberg_schema_sync_merge_and_icons() {
    let s = TestServer::start_prepared(goldberg_game, |_| {}).await;
    let g = info(&s, "gb").await;
    assert_eq!(g.achievements.sdk, AchievementSdk::Goldberg);
    assert_eq!(g.achievements.total, 2);
    assert_eq!(g.achievements.schema_origin, Some(SchemaOrigin::Library));
    assert_eq!(g.meta.steam_appid, Some(480));

    let a: GameAchievements = s
        .get("/games/gb/achievements")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let schema = a.schema.unwrap();
    assert_eq!(schema.achievements[1].name, "Second");
    assert!(schema.achievements[1].hidden);
    // ACH_TWO names an icon the game does not have: left out, so clients do not ask for it.
    assert!(schema.achievements[0].icon.is_some());
    assert_eq!(schema.achievements[1].icon, None);
    assert_eq!(schema.achievements[1].icon_locked, None);

    // Device A unlocks ONE, device B unlocks ONE earlier and TWO.
    let sync = |unlocks: Vec<(&str, i64)>| AchievementSync {
        source: AchievementSdk::Goldberg,
        state: AchievementState {
            unlocks: unlocks
                .into_iter()
                .map(|(k, t)| AchievementUnlock {
                    key: k.into(),
                    unlocked_at: t,
                })
                .collect(),
            stats: vec![],
        },
        schema: None,
    };
    let url = s.url("/games/gb/achievements");
    let r = s
        .client
        .post(&url)
        .header(HDR_DEVICE_ID, "a")
        .json(&sync(vec![("ACH_ONE", 2000)]))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let m: GameAchievements = s
        .client
        .post(&url)
        .header(HDR_DEVICE_ID, "b")
        .json(&sync(vec![("ACH_ONE", 1000), ("ACH_TWO", 3000)]))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(m.state.unlock("ACH_ONE").unwrap().unlocked_at, 1000);
    assert!(m.state.is_unlocked("ACH_TWO"));
    let g = info(&s, "gb").await;
    assert_eq!((g.achievements.unlocked, g.achievements.total), (2, 2));
    assert_eq!(g.achievements.last_unlocked_at, Some(3000));

    // Icons come from the game files; locked falls back to unlocked.
    let r = s
        .get("/games/gb/achievements/ACH_ONE/icon")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(&r.bytes().await.unwrap()[..], b"PNG1");
    let r = s
        .get("/games/gb/achievements/ACH_ONE/icon?locked=true")
        .send()
        .await
        .unwrap();
    assert_eq!(&r.bytes().await.unwrap()[..], b"PNG0");
    let r = s
        .get("/games/gb/achievements/ACH_TWO/icon")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404); // file missing
    let r = s
        .get("/games/gb/achievements/NOPE/icon")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);

    // A client schema never replaces library definitions.
    let mut with_schema = sync(vec![]);
    with_schema.schema = Some(AchievementSchema {
        origin: SchemaOrigin::Client,
        achievements: vec![],
        stats: vec![StatDef {
            key: "x".into(),
            kind: StatKind::Int,
            default: 0.0,
            min: None,
            max: None,
            increment_only: false,
        }],
    });
    let m: GameAchievements = s
        .client
        .post(&url)
        .json(&with_schema)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(m.schema.unwrap().origin, SchemaOrigin::Library);
}

#[tokio::test]
async fn client_schema_and_stats_for_unknown_game_files() {
    let s = TestServer::start_prepared(
        |lib| {
            write_game(
                lib,
                "gal",
                &[("Game.exe", b"MZ"), ("Galaxy64.dll", b"x")],
                None,
            )
        },
        |_| {},
    )
    .await;
    let g = info(&s, "gal").await;
    assert_eq!(g.achievements.sdk, AchievementSdk::Galaxy);
    assert_eq!(g.achievements.total, 0);
    let body = json!({
        "source": "galaxy",
        "state": {"unlocks": [], "stats": [
            {"key": "kills", "value": 5.0, "updated_at": 10},
            {"key": "volume", "value": 0.3, "updated_at": 10}]},
        "schema": {"origin": "client", "achievements": [
            {"key": "K1", "name": "One"}],
            "stats": [{"key": "kills", "kind": "int", "increment_only": true}]}
    });
    let url = s.url("/games/gal/achievements");
    let m: GameAchievements = s
        .client
        .post(&url)
        .json(&body)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(m.schema.as_ref().unwrap().origin, SchemaOrigin::Client);
    // A later, older write lowers neither the increment-only stat nor a newer value.
    let body2 = json!({"source": "galaxy", "state": {"unlocks": [], "stats": [
        {"key": "kills", "value": 3.0, "updated_at": 99},
        {"key": "volume", "value": 0.9, "updated_at": 5}]}});
    let m: GameAchievements = s
        .client
        .post(&url)
        .json(&body2)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(m.state.stat("kills"), Some(5.0));
    assert_eq!(m.state.stat("volume"), Some(0.3));
    let r = s
        .client
        .post(&url)
        .json(&json!({"state": {"stats": [{"key": "", "value": 1.0, "updated_at": 1}]}}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
}

#[tokio::test]
async fn steam_rarity_and_guessed_schema() {
    let steam = Router::new().route(
        "/ISteamUserStats/GetGlobalAchievementPercentagesForApp/v2/",
        get(
            |q: axum::extract::Query<std::collections::HashMap<String, String>>| async move {
                assert_eq!(q.get("gameid").map(String::as_str), Some("620"));
                axum::Json(json!({"achievementpercentages": {"achievements": [
                {"name": "ACH_WAKE_UP", "percent": "88.5"},
                {"name": "ACH_SURVIVE", "percent": 12.25}]}}))
            },
        ),
    );
    let base = spawn_router(steam).await;
    let s = TestServer::start_prepared(
        |lib| {
            write_game(
                lib,
                "portal",
                &[("portal2.exe", b"MZ"), ("Galaxy64.dll", b"x")],
                Some("steam_appid = 620\n"),
            )
        },
        |c| {
            c.achievements.steam_rarity = true;
            c.achievements.steam_api_base_url = Some(base.clone());
        },
    )
    .await;
    assert_eq!(s.state.refresh_rarity().await.unwrap(), 1);
    // Fresh: nothing due on the next pass.
    assert_eq!(s.state.refresh_rarity().await.unwrap(), 0);
    let a: GameAchievements = s
        .get("/games/portal/achievements")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let schema = a.schema.unwrap();
    assert_eq!(schema.origin, SchemaOrigin::Steam);
    assert_eq!(schema.achievements[0].name, "Wake Up");
    assert_eq!(schema.achievements[1].global_percent, Some(12.25));
    assert_eq!(info(&s, "portal").await.achievements.total, 2);
}

#[tokio::test]
async fn override_file_in_library_folder() {
    let s = TestServer::start_prepared(
        |lib| {
            write_game(
                lib,
                "ovr",
                &[
                    ("Game.exe", b"MZ"),
                    ("Galaxy64.dll", b"x"),
                    (
                        ".plume/achievements.json",
                        br#"[{"name":"GOG_KEY","displayName":"Real","icon":"i/a.png"}]"#,
                    ),
                    (".plume/i/a.png", b"ICON"),
                ],
                None,
            )
        },
        |_| {},
    )
    .await;
    let g = info(&s, "ovr").await;
    assert_eq!(g.achievements.schema_origin, Some(SchemaOrigin::Override));
    let r = s
        .get("/games/ovr/achievements/GOG_KEY/icon")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(&r.bytes().await.unwrap()[..], b"ICON");
}
