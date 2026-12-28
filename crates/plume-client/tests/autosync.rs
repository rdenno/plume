//! Background save sync (`Plume::auto_sync_pass`): uploads once save files settle, downloads
//! only for save-only games known not to be running, and never resolves a conflict.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use plume_client::{
    AutoSyncEvent, Config, ConflictChoice, ConflictInfo, NewSaveOnlyGame, Plume, SyncOutcome,
    SyncUi,
};

const APPID: u64 = 918273645;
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

/// Steam has the game installed on this device (nothing runs from that folder).
fn fake_steam(root: &Path, name: &str) {
    let apps = root.join(name).join("home/.steam/steam/steamapps");
    std::fs::create_dir_all(apps.join("common/Hollow Test")).unwrap();
    write(
        &apps.join(format!("appmanifest_{APPID}.acf")),
        &format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"{APPID}\"\n\t\"installdir\"\t\t\"Hollow Test\"\n}}\n"),
    );
}

fn save_file(root: &Path, name: &str) -> PathBuf {
    root.join(name).join("home/HollowTest/saves/slot1.sav")
}

async fn server(tmp: &Path) -> String {
    let library = tmp.join("library");
    std::fs::create_dir_all(&library).unwrap();
    let data = tmp.join("server");
    write(&data.join("ludusavi/manifest.yaml"), MANIFEST);
    let (app, state) = plume_server::build_app(plume_server::Config::for_dirs(&library, &data))
        .await
        .unwrap();
    state.wait_for_ludusavi().await;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

/// Two devices that both synced the save-only game once.
async fn two_devices(tmp: &Path, steam_on_deck: bool) -> (Plume, Plume) {
    let url = server(tmp).await;
    fake_steam(tmp, "pc");
    if steam_on_deck {
        fake_steam(tmp, "deck");
    }
    let pc = device(tmp, "pc", &url);
    let deck = device(tmp, "deck", &url);
    pc.save_only_add(NewSaveOnlyGame {
        title: "Hollow Test".into(),
        steam_appid: Some(APPID),
        ..Default::default()
    })
    .await
    .unwrap();
    write(&save_file(tmp, "pc"), "chapter 2");
    let pushed = pc
        .sync_saves("hollow-test", Arc::new(NoPrompts))
        .await
        .unwrap();
    assert!(matches!(pushed, SyncOutcome::Pushed { .. }), "{pushed:?}");
    let pulled = deck
        .sync_saves("hollow-test", Arc::new(NoPrompts))
        .await
        .unwrap();
    assert!(matches!(pulled, SyncOutcome::Pulled { .. }), "{pulled:?}");
    (pc, deck)
}

fn kinds(events: &[AutoSyncEvent]) -> Vec<&'static str> {
    events
        .iter()
        .map(|e| match e {
            AutoSyncEvent::Uploaded { .. } => "uploaded",
            AutoSyncEvent::Downloaded { .. } => "downloaded",
            AutoSyncEvent::Conflict { .. } => "conflict",
            AutoSyncEvent::NewerElsewhere { .. } => "newer_elsewhere",
            AutoSyncEvent::Failed { .. } => "failed",
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn uploads_once_saves_settle_and_downloads_where_safe() {
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path();
    let (pc, deck) = two_devices(t, true).await;

    // Nothing changed: nothing to do.
    assert!(pc.auto_sync_pass().await.unwrap().is_empty());
    assert!(deck.auto_sync_pass().await.unwrap().is_empty());

    // A save written outside Plume goes up once the files are the same two passes in a row.
    write(&save_file(t, "pc"), "chapter 3");
    assert!(
        pc.auto_sync_pass().await.unwrap().is_empty(),
        "still settling"
    );
    assert_eq!(kinds(&pc.auto_sync_pass().await.unwrap()), ["uploaded"]);
    assert!(pc.auto_sync_pass().await.unwrap().is_empty());

    // The other device, with unchanged saves and the game not running, takes it.
    assert_eq!(kinds(&deck.auto_sync_pass().await.unwrap()), ["downloaded"]);
    assert_eq!(
        std::fs::read_to_string(save_file(t, "deck")).unwrap(),
        "chapter 3"
    );
    assert!(deck.auto_sync_pass().await.unwrap().is_empty());

    // Both change: a conflict, reported once and left alone on both sides.
    write(&save_file(t, "pc"), "pc's chapter 4");
    pc.auto_sync_pass().await.unwrap();
    assert_eq!(kinds(&pc.auto_sync_pass().await.unwrap()), ["uploaded"]);
    write(&save_file(t, "deck"), "deck's chapter 4");
    assert_eq!(kinds(&deck.auto_sync_pass().await.unwrap()), ["conflict"]);
    assert!(deck.auto_sync_pass().await.unwrap().is_empty(), "said once");
    assert_eq!(
        std::fs::read_to_string(save_file(t, "deck")).unwrap(),
        "deck's chapter 4"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn never_downloads_without_knowing_the_game_is_not_running() {
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path();
    // The deck has no Steam install of it: where it runs from is unknown.
    let (pc, deck) = two_devices(t, false).await;
    write(&save_file(t, "pc"), "chapter 3");
    pc.auto_sync_pass().await.unwrap();
    assert_eq!(kinds(&pc.auto_sync_pass().await.unwrap()), ["uploaded"]);

    for _ in 0..3 {
        assert!(deck.auto_sync_pass().await.unwrap().is_empty());
    }
    assert_eq!(
        std::fs::read_to_string(save_file(t, "deck")).unwrap(),
        "chapter 2"
    );
    // "Sync saves" still brings it down when asked.
    let pulled = deck
        .sync_saves("hollow-test", Arc::new(NoPrompts))
        .await
        .unwrap();
    assert!(matches!(pulled, SyncOutcome::Pulled { .. }), "{pulled:?}");
}

/// A stand-in for the game: a harmless system program copied into the install folder.
fn run_from(dir: &Path) -> std::process::Child {
    #[cfg(windows)]
    let (src, args) = (
        PathBuf::from(r"C:\Windows\System32\PING.EXE"),
        vec!["-n", "60", "127.0.0.1"],
    );
    #[cfg(not(windows))]
    let (src, args) = (PathBuf::from("/bin/sleep"), vec!["60"]);
    let exe = dir.join(src.file_name().unwrap());
    std::fs::copy(&src, &exe).unwrap();
    std::process::Command::new(&exe)
        .args(args)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn never_downloads_while_the_game_runs() {
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path();
    let (pc, deck) = two_devices(t, true).await;
    write(&save_file(t, "pc"), "chapter 3");
    pc.auto_sync_pass().await.unwrap();
    assert_eq!(kinds(&pc.auto_sync_pass().await.unwrap()), ["uploaded"]);

    let game = t.join("deck/home/.steam/steam/steamapps/common/Hollow Test");
    let mut running = run_from(&game);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    // The game started from older saves than the cloud has: said once.
    let first = deck.auto_sync_pass().await.unwrap();
    assert_eq!(kinds(&first), ["newer_elsewhere"]);
    let AutoSyncEvent::NewerElsewhere { device_name, .. } = &first[0] else {
        unreachable!()
    };
    assert_eq!(device_name.as_deref(), Some("pc"));
    for _ in 0..2 {
        assert!(deck.auto_sync_pass().await.unwrap().is_empty());
    }
    assert_eq!(
        std::fs::read_to_string(save_file(t, "deck")).unwrap(),
        "chapter 2"
    );
    // No Plume launch tracks it, so the pass says it is playing, for other devices to see.
    let now = pc
        .playtime("hollow-test")
        .await
        .unwrap()
        .summary
        .now_playing;
    assert_eq!(
        now.iter().map(|n| n.device_id.as_str()).collect::<Vec<_>>(),
        ["device-deck"]
    );
    running.kill().unwrap();
    running.wait().unwrap();

    // Once it has exited, the newer saves come down and it is no longer playing.
    assert_eq!(kinds(&deck.auto_sync_pass().await.unwrap()), ["downloaded"]);
    let now = pc
        .playtime("hollow-test")
        .await
        .unwrap()
        .summary
        .now_playing;
    assert!(now.is_empty(), "{now:?}");
    assert_eq!(
        std::fs::read_to_string(save_file(t, "deck")).unwrap(),
        "chapter 3"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn uploads_as_soon_as_a_watched_game_closes() {
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path();
    let (pc, _deck) = two_devices(t, true).await;
    assert!(!pc.auto_sync_watching());

    // Played without Plume's launcher (or Plume quit mid-game): the pass sees it running.
    let game = t.join("pc/home/.steam/steam/steamapps/common/Hollow Test");
    let mut running = run_from(&game);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    write(&save_file(t, "pc"), "chapter 3");
    assert!(pc.auto_sync_pass().await.unwrap().is_empty());
    assert!(pc.auto_sync_watching());
    // While it runs, the quick look does nothing.
    assert!(pc.auto_sync_exited().await.unwrap().is_empty());
    assert!(pc.auto_sync_watching());

    // Once it exits, the next quick look uploads: no second full pass needed.
    running.kill().unwrap();
    running.wait().unwrap();
    assert_eq!(kinds(&pc.auto_sync_exited().await.unwrap()), ["uploaded"]);
    assert!(!pc.auto_sync_watching());
    assert!(pc.auto_sync_exited().await.unwrap().is_empty());
    assert!(pc.auto_sync_pass().await.unwrap().is_empty());
}

/// Answers a conflict with "cancel", keeping what it was shown.
#[derive(Default)]
struct Shown(std::sync::Mutex<Option<ConflictInfo>>);

#[async_trait]
impl SyncUi for Shown {
    async fn confirm_offline(&self, _: &str, _: &str) -> bool {
        panic!("unexpected offline prompt")
    }
    async fn resolve_conflict(&self, conflict: &ConflictInfo) -> ConflictChoice {
        *self.0.lock().unwrap() = Some(conflict.clone());
        ConflictChoice::Cancel
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conflict_lists_the_saves_made_since_this_device_synced() {
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path();
    let (pc, deck) = two_devices(t, true).await;
    let synced = deck.save_history("hollow-test").await.unwrap()[0].clone();
    // The PC plays on twice while the deck's game stays open on the old progress.
    for text in ["chapter 3", "chapter 4"] {
        write(&save_file(t, "pc"), text);
        pc.sync_saves("hollow-test", Arc::new(NoPrompts))
            .await
            .unwrap();
    }
    write(&save_file(t, "deck"), "chapter 2, more side quests");
    let ui = Arc::new(Shown::default());
    let out = deck.sync_saves("hollow-test", ui.clone()).await.unwrap();
    assert_eq!(out, SyncOutcome::Cancelled);
    let shown = ui.0.lock().unwrap().clone().unwrap();
    assert_eq!(shown.last_synced_at, Some(synced.created_at));
    assert_eq!(shown.since_sync.len(), 2);
    assert!(shown
        .since_sync
        .iter()
        .all(|r| r.device_name.as_deref() == Some("pc")));
    assert_eq!(shown.since_sync[0].revision_id, shown.cloud.revision);
}
