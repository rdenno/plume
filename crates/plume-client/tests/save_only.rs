//! Save-only games: installed some other way, with only their saves in Plume. They sync from
//! the save folders the server resolves, and cannot be installed, verified or launched.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use plume_client::{
    Config, ConflictChoice, ConflictInfo, Error, NewSaveOnlyGame, NullProgress, PlayOptions, Plume,
    SyncOutcome, SyncUi,
};

const MANIFEST: &str = r#"
Hollow Test:
  files:
    "<home>/HollowTest/saves":
      tags: [save]
  steam:
    id: 918273645
"#;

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
    Plume::new(Config {
        server_url: url.to_string(),
        device_id: format!("device-{name}"),
        device_name: name.to_string(),
        library_dir: dir.join("games"),
        prefixes_dir: dir.join("prefixes"),
        data_dir: dir.join("data"),
        home_override: Some(dir.join("home")),
        ..Config::default()
    })
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_save_only_game_syncs_between_devices_and_cannot_be_installed() {
    let tmp = tempfile::tempdir().unwrap();
    let library = tmp.path().join("library");
    std::fs::create_dir_all(&library).unwrap();
    let data = tmp.path().join("server");
    write(&data.join("ludusavi/manifest.yaml"), MANIFEST);
    let server_cfg = plume_server::Config::for_dirs(&library, &data);
    let (app, state) = plume_server::build_app(server_cfg).await.unwrap();
    state.wait_for_ludusavi().await;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let pc = device(tmp.path(), "pc", &url);
    let deck = device(tmp.path(), "deck", &url);
    let info = pc
        .save_only_add(NewSaveOnlyGame {
            title: "Hollow Test".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(info.id, "hollow-test");
    assert!(info.save_only);
    let id = info.id.as_str();

    // Nothing to install, verify or launch.
    let installed = pc.install(id, NullProgress::arc()).await;
    assert!(
        matches!(installed, Err(Error::SaveOnly(_))),
        "{installed:?}"
    );
    let verified = pc.verify(id, NullProgress::arc()).await;
    assert!(matches!(verified, Err(Error::SaveOnly(_))), "{verified:?}");
    let played = pc
        .play(id, Arc::new(NoPrompts), PlayOptions::default())
        .await;
    assert!(matches!(played, Err(Error::SaveOnly(_))), "{played:?}");
    assert!(pc.installed().is_empty());
    assert!(pc.interrupted_installs().is_empty());

    // Saves where the game keeps them on this device go up, and come down on another.
    let home = |name: &str| tmp.path().join(name).join("home/HollowTest/saves");
    let paths = pc.save_paths(id).await.unwrap();
    assert_eq!(paths.roots, vec![home("pc")]);
    write(&home("pc").join("slot1.sav"), "chapter 2");
    let pushed = pc.sync_saves(id, Arc::new(NoPrompts)).await.unwrap();
    assert!(matches!(pushed, SyncOutcome::Pushed { .. }), "{pushed:?}");
    let pulled = deck.sync_saves(id, Arc::new(NoPrompts)).await.unwrap();
    assert!(matches!(pulled, SyncOutcome::Pulled { .. }), "{pulled:?}");
    assert_eq!(
        std::fs::read_to_string(home("deck").join("slot1.sav")).unwrap(),
        "chapter 2"
    );
    assert_eq!(
        pc.sync_saves(id, Arc::new(NoPrompts)).await.unwrap(),
        SyncOutcome::UpToDate
    );

    // The library shows it with this device's sync state.
    let view = pc.game(id).await.unwrap();
    assert!(view.install.is_none() && view.info.save_only);
    let synced = view.save_sync.expect("sync state");
    assert_eq!(
        synced.last_synced_rev,
        view.info.latest_save.map(|r| r.revision_id)
    );
    assert_eq!(pc.save_only_synced().len(), 1);

    // A game that is neither installed nor save-only does not sync.
    write(&library.join("other/game.bin"), "MZ");
    state.scan().await.unwrap();
    let other = pc.sync_saves("other", Arc::new(NoPrompts)).await;
    assert!(matches!(other, Err(Error::NotInstalled(_))), "{other:?}");

    pc.save_only_remove(id).await.unwrap();
    assert!(pc.save_only_synced().is_empty());
    assert!(matches!(pc.game(id).await, Err(Error::NotFound(_))));
    // Removing it touches no save files.
    assert!(home("pc").join("slot1.sav").is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_follows_a_save_only_game_taken_over_under_another_id() {
    let tmp = tempfile::tempdir().unwrap();
    let library = tmp.path().join("library");
    std::fs::create_dir_all(&library).unwrap();
    let data = tmp.path().join("server");
    write(&data.join("ludusavi/manifest.yaml"), MANIFEST);
    let server_cfg = plume_server::Config::for_dirs(&library, &data);
    let (app, state) = plume_server::build_app(server_cfg).await.unwrap();
    state.wait_for_ludusavi().await;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let pc = device(tmp.path(), "pc", &url);
    pc.save_only_add(NewSaveOnlyGame {
        title: "Hollow Test".into(),
        steam_appid: Some(918273645),
        ..Default::default()
    })
    .await
    .unwrap();
    let home = tmp.path().join("pc/home/HollowTest/saves");
    write(&home.join("slot1.sav"), "chapter 2");
    let pushed = pc
        .sync_saves("hollow-test", Arc::new(NoPrompts))
        .await
        .unwrap();
    assert!(matches!(pushed, SyncOutcome::Pushed { .. }), "{pushed:?}");

    // The files arrive in a folder with another name; plume.toml carries the Steam id.
    write(&library.join("Hollow GOTY/game.exe"), "MZ");
    write(
        &library.join("Hollow GOTY/plume.toml"),
        "steam_appid = 918273645\n",
    );
    let report = state.scan().await.unwrap();
    assert_eq!(
        report.adopted,
        vec![["hollow-test".to_string(), "hollow-goty".to_string()]]
    );

    // Syncing by the old id carries on with the new game, from where it was.
    assert_eq!(
        pc.sync_saves("hollow-test", Arc::new(NoPrompts))
            .await
            .unwrap(),
        SyncOutcome::UpToDate
    );
    let synced: Vec<String> = pc
        .save_only_synced()
        .into_iter()
        .map(|r| r.game_id)
        .collect();
    assert_eq!(synced, vec!["hollow-goty"]);
    let view = pc.game("hollow-goty").await.unwrap();
    assert!(!view.info.save_only && view.install.is_none());
    assert!(view.save_sync.is_some());
    write(&home.join("slot1.sav"), "chapter 3");
    let pushed = pc
        .sync_saves("hollow-goty", Arc::new(NoPrompts))
        .await
        .unwrap();
    assert!(matches!(pushed, SyncOutcome::Pushed { .. }), "{pushed:?}");
}
