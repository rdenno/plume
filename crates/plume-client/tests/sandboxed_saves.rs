//! Android-style save sync (games run inside other apps): saves are synced only when every
//! save location is inside the game folder, so an incomplete set never reaches the cloud.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use plume_client::{
    CommandAction, CommandStatus, Config, ConflictChoice, ConflictInfo, NullProgress, Plume,
    SaveReach, SyncOutcome, SyncUi,
};

struct NoPrompts;

#[async_trait]
impl SyncUi for NoPrompts {
    async fn confirm_offline(&self, _: &str, _: &str) -> bool {
        panic!("unexpected offline prompt")
    }
    async fn resolve_conflict(&self, conflict: &ConflictInfo) -> ConflictChoice {
        panic!("unexpected conflict for {}", conflict.game_id)
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn device(root: &Path, name: &str, url: &str) -> Plume {
    let dir = root.join(name);
    let plume = Plume::new(Config {
        server_url: url.to_string(),
        device_id: format!("device-{name}"),
        device_name: name.to_string(),
        library_dir: dir.join("games"),
        prefixes_dir: dir.join("prefixes"),
        data_dir: dir.join("data"),
        ..Config::default()
    })
    .unwrap();
    plume.set_sandboxed_saves(true);
    plume
}

#[tokio::test(flavor = "multi_thread")]
async fn only_complete_save_sets_are_synced() {
    let tmp = tempfile::tempdir().unwrap();
    let library = tmp.path().join("library");
    for (id, saves) in [
        ("inside", r#"["<base>/saves"]"#),
        ("outside", r#"["<base>/saves", "<winAppData>/Studio"]"#),
    ] {
        write(
            &library.join(id).join("plume.toml"),
            &format!("[launch.windows]\nexe = \"Game.exe\"\n[saves]\nwindows = {saves}\n"),
        );
        write(&library.join(id).join("Game.exe"), "MZ");
    }
    let server_cfg = plume_server::Config::for_dirs(&library, tmp.path().join("server"));
    let (app, _state) = plume_server::build_app(server_cfg).await.unwrap();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let phone = device(tmp.path(), "phone", &url);
    let tablet = device(tmp.path(), "tablet", &url);
    let ui = || Arc::new(NoPrompts);
    for p in [&phone, &tablet] {
        for id in ["inside", "outside"] {
            p.install(id, NullProgress::arc()).await.unwrap();
        }
    }
    let save = |name: &str, id: &str| {
        tmp.path()
            .join(name)
            .join("games")
            .join(id)
            .join("saves/slot.sav")
    };

    // Saves entirely in the game folder sync like anywhere else.
    assert_eq!(
        phone.save_reach("inside").await.unwrap(),
        SaveReach::Reachable
    );
    assert!(!phone.has_unsynced_saves("inside").await.unwrap());
    write(&save("phone", "inside"), "level 3");
    assert!(phone.has_unsynced_saves("inside").await.unwrap());
    let pushed = phone.sync_saves("inside", ui()).await.unwrap();
    assert!(matches!(pushed, SyncOutcome::Pushed { .. }), "{pushed:?}");
    assert!(!phone.has_unsynced_saves("inside").await.unwrap());
    let pulled = tablet.sync_saves("inside", ui()).await.unwrap();
    assert!(matches!(pulled, SyncOutcome::Pulled { .. }), "{pulled:?}");
    assert_eq!(
        std::fs::read_to_string(save("tablet", "inside")).unwrap(),
        "level 3"
    );

    // Part of the save set is out of reach: nothing is uploaded, not even the readable part.
    assert_eq!(
        phone.save_reach("outside").await.unwrap(),
        SaveReach::Sandboxed
    );
    write(&save("phone", "outside"), "partial");
    assert_eq!(
        phone.sync_saves("outside", ui()).await.unwrap(),
        SyncOutcome::NoSavePaths
    );
    assert!(!phone.has_unsynced_saves("outside").await.unwrap());
    assert!(phone.save_history("outside").await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_update_waits_for_saves_that_cannot_be_uploaded() {
    let tmp = tempfile::tempdir().unwrap();
    let library = tmp.path().join("library");
    write(
        &library.join("game/plume.toml"),
        "[launch.windows]\nexe = \"Game.exe\"\n[saves]\nwindows = [\"<base>/saves\"]\n",
    );
    write(&library.join("game/Game.exe"), "version 1");
    let server_cfg = plume_server::Config::for_dirs(&library, tmp.path().join("server"));
    let (app, state) = plume_server::build_app(server_cfg).await.unwrap();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let phone = device(tmp.path(), "phone", &url);
    let pc = device(tmp.path(), "pc", &url);
    phone.install("game", NullProgress::arc()).await.unwrap();
    pc.install("game", NullProgress::arc()).await.unwrap();
    let mut config = phone.config();
    config.remote_manage = true;
    phone.set_config(config).unwrap();
    phone.device_sync(NullProgress::arc()).await.unwrap();

    // Both played: the phone's saves conflict with the cloud.
    write(
        &tmp.path().join("pc/games/game/saves/slot.sav"),
        "from the pc",
    );
    pc.sync_saves("game", Arc::new(NoPrompts)).await.unwrap();
    let slot = tmp.path().join("phone/games/game/saves/slot.sav");
    write(&slot, "from the phone");
    write(&library.join("game/Game.exe"), "version 2, longer");
    state.scan().await.unwrap();

    pc.send_device_command("device-phone", CommandAction::Install, "game")
        .await
        .unwrap();
    let report = phone.device_sync(NullProgress::arc()).await.unwrap();

    let command = &report.executed[0];
    assert_eq!(command.status, CommandStatus::Failed, "{command:?}");
    let exe = tmp.path().join("phone/games/game/Game.exe");
    assert_eq!(std::fs::read_to_string(exe).unwrap(), "version 1");
    assert_eq!(std::fs::read_to_string(slot).unwrap(), "from the phone");
}

/// Android's built-in runtime runs Windows games in Plume's own storage: with its Wine prefix
/// known, saves anywhere in the Windows profile sync (and land in the other device's prefix).
#[tokio::test(flavor = "multi_thread")]
async fn a_readable_wine_prefix_makes_profile_saves_reachable() {
    let tmp = tempfile::tempdir().unwrap();
    let library = tmp.path().join("library");
    write(
        &library.join("game/plume.toml"),
        "[launch.windows]\nexe = \"Game.exe\"\n[saves]\nwindows = [\"<home>/AppData/LocalLow/EHG/Game\"]\n",
    );
    write(&library.join("game/Game.exe"), "MZ");
    let server_cfg = plume_server::Config::for_dirs(&library, tmp.path().join("server"));
    let (app, _state) = plume_server::build_app(server_cfg).await.unwrap();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let phone = device(tmp.path(), "phone", &url);
    let tablet = device(tmp.path(), "tablet", &url);
    phone.install("game", NullProgress::arc()).await.unwrap();
    tablet.install("game", NullProgress::arc()).await.unwrap();
    let prefix = |name: &str| tmp.path().join(name).join("rootfs/home/xuser-1/.wine");
    let save =
        |name: &str| prefix(name).join("drive_c/users/xuser/AppData/LocalLow/EHG/Game/save.json");

    // Another app runs the game: the profile is out of reach.
    assert_eq!(
        phone.save_reach("game").await.unwrap(),
        SaveReach::Sandboxed
    );

    phone.set_windows_prefix(Some((prefix("phone"), "xuser".into())));
    tablet.set_windows_prefix(Some((prefix("tablet"), "xuser".into())));
    assert_eq!(
        phone.save_reach("game").await.unwrap(),
        SaveReach::Reachable
    );
    write(&save("phone"), "rank 7");
    let pushed = phone.sync_saves("game", Arc::new(NoPrompts)).await.unwrap();
    assert!(matches!(pushed, SyncOutcome::Pushed { .. }), "{pushed:?}");
    let pulled = tablet
        .sync_saves("game", Arc::new(NoPrompts))
        .await
        .unwrap();
    assert!(matches!(pulled, SyncOutcome::Pulled { .. }), "{pulled:?}");
    assert_eq!(std::fs::read_to_string(save("tablet")).unwrap(), "rank 7");

    phone.set_windows_prefix(None);
    assert_eq!(
        phone.save_reach("game").await.unwrap(),
        SaveReach::Sandboxed
    );
}

/// A game run by Android's built-in runtime that nothing knows the saves of: the client
/// watches the readable prefix around the session, reports what changed, and the upload right
/// after it pushes the new saves.
#[tokio::test(flavor = "multi_thread")]
async fn saves_are_detected_in_a_readable_wine_prefix() {
    let tmp = tempfile::tempdir().unwrap();
    let library = tmp.path().join("library");
    write(
        &library.join("game/plume.toml"),
        "[launch.windows]\nexe = \"Game.exe\"\n",
    );
    write(&library.join("game/Game.exe"), "MZ");
    let server_cfg = plume_server::Config::for_dirs(&library, tmp.path().join("server"));
    let (app, _state) = plume_server::build_app(server_cfg).await.unwrap();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let phone = device(tmp.path(), "phone", &url);
    let tablet = device(tmp.path(), "tablet", &url);
    phone.install("game", NullProgress::arc()).await.unwrap();
    tablet.install("game", NullProgress::arc()).await.unwrap();
    let prefix = |name: &str| tmp.path().join(name).join("rootfs/home/xuser-1/.wine");
    let profile = |name: &str| prefix(name).join("drive_c/users/xuser");
    // Another game's saves and Wine's own files are already in the shared container prefix.
    write(
        &profile("phone").join("AppData/Roaming/Other/Game/old.sav"),
        "x",
    );
    write(&prefix("phone").join("user.reg"), "WINE REGISTRY");

    // Without a readable prefix the session is not watched.
    assert!(phone.begin_save_detection("game").await.unwrap().is_none());
    phone.set_windows_prefix(Some((prefix("phone"), "xuser".into())));
    tablet.set_windows_prefix(Some((prefix("tablet"), "xuser".into())));
    assert_eq!(phone.save_reach("game").await.unwrap(), SaveReach::None);

    let detection = phone
        .begin_save_detection("game")
        .await
        .unwrap()
        .expect("unknown save locations are detected");
    // The game runs: it saves, and Wine writes its usual files.
    let session = phone.start_external_session("game").unwrap();
    write(
        &profile("phone").join("AppData/LocalLow/EHG/Game/save.json"),
        "rank 7",
    );
    write(
        &profile("phone").join("AppData/LocalLow/EHG/Game/Player.log"),
        "log",
    );
    write(&profile("phone").join("AppData/Local/Temp/x.tmp"), "tmp");
    write(&prefix("phone").join("user.reg"), "WINE REGISTRY 2");
    session.finish().await.unwrap();
    let detected = detection.finish().await.unwrap();
    assert_eq!(detected, vec!["<winLocalAppDataLow>/EHG/Game".to_string()]);

    assert_eq!(
        phone.save_reach("game").await.unwrap(),
        SaveReach::Reachable
    );
    let pushed = phone.sync_saves("game", Arc::new(NoPrompts)).await.unwrap();
    assert!(matches!(pushed, SyncOutcome::Pushed { .. }), "{pushed:?}");
    // The other device learns the location from the server and restores the save there.
    let pulled = tablet
        .sync_saves("game", Arc::new(NoPrompts))
        .await
        .unwrap();
    assert!(matches!(pulled, SyncOutcome::Pulled { .. }), "{pulled:?}");
    assert_eq!(
        std::fs::read_to_string(profile("tablet").join("AppData/LocalLow/EHG/Game/save.json"))
            .unwrap(),
        "rank 7"
    );

    // Known and holding files now: the next session is not watched.
    assert!(phone.begin_save_detection("game").await.unwrap().is_none());
}
