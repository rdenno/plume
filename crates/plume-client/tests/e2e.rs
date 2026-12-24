//! End-to-end test: real `plume-server` in-process, two simulated devices, a tiny shell-script
//! game. Covers install (with resume), play + upload, pull on a second device, conflicts
//! (KeepLocal / UseCloud / Cancel), updates, verify, offline play and pending uploads.
#![cfg(unix)]

use std::collections::VecDeque;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use plume_client::{
    CommandAction, CommandStatus, Config, ConflictChoice, ConflictInfo, DeviceCommand, Error,
    InstallPhase, InstallProgress, NullProgress, PlayOptions, Plume, ProgressSink, SyncOutcome,
    SyncUi,
};

const GAME: &str = "testgame";
const TOKEN: &str = "tok";

// ---------------------------------------------------------------------------------------
// Server harness: runs on its own runtime/thread so "stopping" it kills open connections.
// ---------------------------------------------------------------------------------------

struct TestServer {
    port: u16,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl TestServer {
    fn start(library: &Path, data: &Path, port: u16) -> TestServer {
        let mut cfg = plume_server::Config::for_dirs(library, data);
        cfg.tokens = vec![TOKEN.to_string()];
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let (port_tx, port_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async move {
                let (app, _state) = plume_server::build_app(cfg).await.unwrap();
                let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
                    .await
                    .unwrap();
                port_tx.send(listener.local_addr().unwrap().port()).unwrap();
                tokio::spawn(async move {
                    axum::serve(listener, app).await.unwrap();
                });
                let _ = stop_rx.await;
            });
            // Dropping the runtime aborts every task and closes every connection.
            rt.shutdown_background();
        });
        let port = port_rx.recv().unwrap();
        TestServer {
            port,
            stop: Some(stop_tx),
            thread: Some(thread),
        }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn stop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        if let Some(t) = self.thread.take() {
            t.join().unwrap();
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop();
    }
}

// ---------------------------------------------------------------------------------------
// Scripted UI / progress
// ---------------------------------------------------------------------------------------

#[derive(Default)]
struct ScriptedUi {
    conflicts: Mutex<VecDeque<ConflictChoice>>,
    seen_conflicts: Mutex<Vec<ConflictInfo>>,
    launch_offline: Mutex<bool>,
    offline_asked: AtomicUsize,
}

impl ScriptedUi {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
    fn answer_conflict(&self, c: ConflictChoice) {
        self.conflicts.lock().unwrap().push_back(c);
    }
    fn set_launch_offline(&self, v: bool) {
        *self.launch_offline.lock().unwrap() = v;
    }
}

#[async_trait]
impl SyncUi for ScriptedUi {
    async fn confirm_offline(&self, game_id: &str, _title: &str) -> bool {
        assert_eq!(game_id, GAME);
        self.offline_asked.fetch_add(1, Ordering::SeqCst);
        *self.launch_offline.lock().unwrap()
    }
    async fn resolve_conflict(&self, conflict: &ConflictInfo) -> ConflictChoice {
        self.seen_conflicts.lock().unwrap().push(conflict.clone());
        self.conflicts
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected conflict dialog")
    }
}

/// A UI that must never be consulted.
struct NoDialogs;

#[async_trait]
impl SyncUi for NoDialogs {
    async fn confirm_offline(&self, _: &str, _: &str) -> bool {
        panic!("offline dialog not expected")
    }
    async fn resolve_conflict(&self, _: &ConflictInfo) -> ConflictChoice {
        panic!("conflict dialog not expected")
    }
}

#[derive(Default)]
struct Recorder(Mutex<Vec<InstallProgress>>);

impl ProgressSink for Recorder {
    fn on_progress(&self, p: &InstallProgress) {
        self.0.lock().unwrap().push(p.clone());
    }
}

// ---------------------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------------------

fn big_bytes() -> Vec<u8> {
    // Deterministic pseudo-random 600 KiB so a partial download is non-trivial.
    let mut x: u32 = 0x1234_5678;
    (0..600 * 1024)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        })
        .collect()
}

const RUN_SH: &str = r#"#!/bin/sh
here=$(cd "$(dirname "$0")" && pwd)
saves="$here/../../home/saves"
mkdir -p "$saves"
if [ -f "$here/next-save.txt" ]; then
  cp "$here/next-save.txt" "$saves/slot1.sav"
  rm "$here/next-save.txt"
fi
exit 0
"#;

fn write(path: &Path, bytes: impl AsRef<[u8]>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn make_library(root: &Path) -> PathBuf {
    let lib = root.join("server-library");
    let g = lib.join(GAME);
    write(
        &g.join("plume.toml"),
        r#"
title = "Test Game"
version = "1.0"
[launch.linux]
exe = "run.sh"
[launch.macos]
exe = "run.sh"
[saves]
linux = ["<home>/saves"]
macos = ["<home>/saves"]
"#,
    );
    write(&g.join("run.sh"), RUN_SH);
    std::fs::set_permissions(g.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    write(&g.join("data/big.bin"), big_bytes());
    write(&g.join("data/small.txt"), "hello");
    write(&g.join("data/extra.txt"), "to be removed later");
    lib
}

struct Device {
    name: &'static str,
    plume: Plume,
    root: PathBuf,
}

impl Device {
    fn new(root: &Path, name: &'static str, url: &str) -> Device {
        let droot = root.join(name);
        let cfg = Config {
            server_url: url.to_string(),
            token: Some(TOKEN.into()),
            device_id: format!("device-{name}"),
            device_name: format!("Device {name}"),
            library_dir: droot.join("games"),
            prefixes_dir: droot.join("prefixes"),
            data_dir: droot.join("data"),
            home_override: Some(droot.join("home")),
            ..Config::default()
        };
        Device {
            name,
            plume: Plume::new(cfg).unwrap(),
            root: droot,
        }
    }
    fn install_dir(&self) -> PathBuf {
        self.root.join("games").join(GAME)
    }
    fn save_file(&self) -> PathBuf {
        self.root.join("home/saves/slot1.sav")
    }
    fn read_save(&self) -> String {
        std::fs::read_to_string(self.save_file()).unwrap_or_default()
    }
    /// Make the next game run write `content` into the save slot.
    fn script_next_save(&self, content: &str) {
        write(&self.install_dir().join("next-save.txt"), content);
    }
    fn backups(&self) -> usize {
        std::fs::read_dir(self.plume.backup_dir(GAME))
            .map(|d| d.count())
            .unwrap_or(0)
    }
    fn record(&self) -> plume_client::InstallRecord {
        self.plume
            .installed()
            .into_iter()
            .find(|r| r.game_id == GAME)
            .unwrap_or_else(|| panic!("{} has no install record", self.name))
    }
    async fn play(&self, ui: Arc<dyn SyncUi>, skip_sync: bool) -> plume_client::PlayReport {
        self.plume
            .play(
                GAME,
                ui,
                PlayOptions {
                    skip_sync,
                    dry_run: false,
                },
            )
            .await
            .unwrap()
    }
}

// ---------------------------------------------------------------------------------------
// The scenario
// ---------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn full_scenario() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("plume_client=debug")
        .with_test_writer()
        .try_init();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let library = make_library(root);
    let server_data = root.join("server-data");
    let mut server = TestServer::start(&library, &server_data, 0);
    let url = server.url();

    let a = Device::new(root, "a", &url);
    let b = Device::new(root, "b", &url);

    // --- server info / library listing ----------------------------------------------
    let info = a.plume.server_info().await.unwrap();
    assert!(info.auth_required);
    let games = a.plume.list_games().await.unwrap();
    assert_eq!(games.len(), 1);
    assert_eq!(games[0].info.title, "Test Game");
    assert!(games[0].install.is_none());
    assert!(!games[0].update_available);

    // A wrong token is reported as Unauthorized.
    let mut bad = a.plume.config();
    bad.token = Some("nope".into());
    let bad_client = Plume::new(Config {
        data_dir: root.join("bad"),
        ..bad
    })
    .unwrap();
    assert!(matches!(
        bad_client.list_games().await,
        Err(Error::Unauthorized)
    ));

    // --- install on A, resuming an interrupted download ------------------------------
    let big = big_bytes();
    let part = a.install_dir().join("data/big.bin.plume-part");
    write(&part, &big[..200_000]);
    let rec = Arc::new(Recorder::default());
    let report = a.plume.install(GAME, rec.clone()).await.unwrap();
    assert_eq!(report.downloaded_files, 4, "{report:?}"); // run.sh + 3 data files
    assert_eq!(report.up_to_date_files, 0);
    assert!(!part.exists(), "partial file must be renamed away");
    assert_eq!(
        std::fs::read(a.install_dir().join("data/big.bin")).unwrap(),
        big
    );
    let mode = std::fs::metadata(a.install_dir().join("run.sh"))
        .unwrap()
        .permissions()
        .mode();
    assert_ne!(mode & 0o111, 0, "run.sh must be executable");
    {
        let events = rec.0.lock().unwrap();
        assert_eq!(events.last().unwrap().phase, InstallPhase::Done);
        assert!(events.iter().any(|e| e.phase == InstallPhase::Downloading));
        let mut last = 0;
        for e in events
            .iter()
            .filter(|e| e.phase == InstallPhase::Downloading)
        {
            assert!(e.bytes_done <= e.bytes_total);
            assert!(e.bytes_done + 1_000_000 >= last); // roughly monotone (retries may dip)
            last = e.bytes_done;
        }
    }
    // Re-install is a cheap no-op.
    let again = a.plume.install(GAME, NullProgress::arc()).await.unwrap();
    assert_eq!(again.downloaded_files, 0);
    assert_eq!(again.up_to_date_files, 4);
    let view = a.plume.game(GAME).await.unwrap();
    assert!(view.install.is_some());
    assert!(!view.update_available);

    // --- play on A: first run uploads the save ---------------------------------------
    a.script_next_save("A1");
    let r = a.play(Arc::new(NoDialogs), false).await;
    assert_eq!(r.pre_sync, SyncOutcome::UpToDate);
    assert_eq!(r.exit_code, Some(0));
    let rev_a1 = match &r.post_sync {
        Some(SyncOutcome::Pushed { revision }) => revision.clone(),
        other => panic!("expected Pushed, got {other:?}"),
    };
    assert_eq!(a.record().last_synced_rev.as_deref(), Some(rev_a1.as_str()));
    assert!(a.record().last_played_at.is_some());
    assert_eq!(a.plume.save_history(GAME).await.unwrap().len(), 1);

    // --- device B: install, first launch pulls A's save ------------------------------
    b.plume.install(GAME, NullProgress::arc()).await.unwrap();
    let r = b.play(Arc::new(NoDialogs), false).await;
    assert_eq!(
        r.pre_sync,
        SyncOutcome::Pulled {
            revision: rev_a1.clone()
        }
    );
    assert_eq!(b.read_save(), "A1");
    assert_eq!(r.post_sync, Some(SyncOutcome::UpToDate));

    // dry run reports the command without launching
    let dry = b
        .plume
        .play(
            GAME,
            Arc::new(NoDialogs),
            PlayOptions {
                skip_sync: true,
                dry_run: true,
            },
        )
        .await
        .unwrap();
    assert_eq!(dry.exit_code, None);
    assert!(dry.command[0].ends_with("run.sh"));

    // --- conflict #1: KeepLocal ------------------------------------------------------
    // B changes its save without syncing; A changes and uploads meanwhile.
    b.script_next_save("B2");
    b.play(Arc::new(NoDialogs), true).await;
    assert_eq!(b.read_save(), "B2");
    a.script_next_save("A2");
    let r = a.play(Arc::new(NoDialogs), false).await;
    assert!(matches!(r.post_sync, Some(SyncOutcome::Pushed { .. })));

    let ui = ScriptedUi::new();
    ui.answer_conflict(ConflictChoice::KeepLocal);
    let out = b.plume.sync_saves(GAME, ui.clone()).await.unwrap();
    let kept_rev = match out {
        SyncOutcome::KeptLocal { revision } => revision,
        other => panic!("expected KeptLocal, got {other:?}"),
    };
    {
        let seen = ui.seen_conflicts.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].title, "Test Game");
        assert_eq!(seen[0].local.device_name.as_deref(), Some("Device b"));
        assert_eq!(seen[0].cloud.device_name.as_deref(), Some("Device a"));
        assert_eq!(seen[0].local.file_count, 1);
        assert_eq!(seen[0].cloud.file_count, 1);
        assert!(seen[0].local.modified_at.is_some());
        assert_ne!(seen[0].local.revision, seen[0].cloud.revision);
    }
    assert_eq!(
        b.backups(),
        1,
        "cloud save must be backed up before overwrite"
    );
    assert_eq!(b.read_save(), "B2");
    let head = a.plume.save_history(GAME).await.unwrap();
    assert_eq!(head[0].revision_id, kept_rev);
    assert_eq!(head[0].device_name.as_deref(), Some("Device b"));

    // --- conflict #2: UseCloud -------------------------------------------------------
    a.script_next_save("A3");
    a.play(Arc::new(NoDialogs), true).await; // local change, not synced
    b.script_next_save("B3");
    let r = b.play(Arc::new(NoDialogs), false).await;
    assert_eq!(r.pre_sync, SyncOutcome::UpToDate);
    assert!(matches!(r.post_sync, Some(SyncOutcome::Pushed { .. })));
    let ui = ScriptedUi::new();
    ui.answer_conflict(ConflictChoice::UseCloud);
    let out = a.plume.sync_saves(GAME, ui).await.unwrap();
    assert!(matches!(out, SyncOutcome::UsedCloud { .. }), "{out:?}");
    assert_eq!(a.read_save(), "B3");
    assert_eq!(
        a.backups(),
        1,
        "local save must be backed up before overwrite"
    );

    // --- conflict #3: Cancel aborts the launch ---------------------------------------
    b.script_next_save("B4");
    b.play(Arc::new(NoDialogs), true).await;
    a.script_next_save("A4");
    let r = a.play(Arc::new(NoDialogs), false).await;
    assert_eq!(r.pre_sync, SyncOutcome::UpToDate); // B's B4 was never uploaded
    assert!(matches!(r.post_sync, Some(SyncOutcome::Pushed { .. })));
    let ui = ScriptedUi::new();
    ui.answer_conflict(ConflictChoice::Cancel);
    let r = b.play(ui, false).await;
    assert_eq!(r.pre_sync, SyncOutcome::Cancelled);
    assert!(r.command.is_empty());
    assert_eq!(r.post_sync, None);
    assert_eq!(b.read_save(), "B4", "cancel must not touch local saves");

    // --- server update: changed + removed files, verify ------------------------------
    write(
        &library.join(GAME).join("data/small.txt"),
        "hello, updated world",
    );
    std::fs::remove_file(library.join(GAME).join("data/extra.txt")).unwrap();
    let scan = b.plume.scan_library().await.unwrap();
    assert_eq!(scan.updated, vec![GAME.to_string()]);
    let view = b.plume.game(GAME).await.unwrap();
    assert!(view.update_available);
    let upd = b.plume.install(GAME, NullProgress::arc()).await.unwrap();
    assert_eq!(upd.downloaded_files, 1);
    assert_eq!(upd.removed_files, 1);
    assert!(!b.install_dir().join("data/extra.txt").exists());
    assert_eq!(
        std::fs::read_to_string(b.install_dir().join("data/small.txt")).unwrap(),
        "hello, updated world"
    );
    assert!(!b.plume.game(GAME).await.unwrap().update_available);
    // corrupt a file (same size, new mtime): verify detects and repairs it
    std::fs::write(
        b.install_dir().join("data/small.txt"),
        "HELLO, UPDATED WORLD",
    )
    .unwrap();
    let v = b.plume.verify(GAME, NullProgress::arc()).await.unwrap();
    assert_eq!(v.downloaded_files, 1);
    assert_eq!(
        std::fs::read_to_string(b.install_dir().join("data/small.txt")).unwrap(),
        "hello, updated world"
    );

    // --- offline: dialog, play offline, pending upload, later push --------------------
    // Bring A's install up to date too, and make sure it is in sync.
    a.plume.install(GAME, NullProgress::arc()).await.unwrap();
    let r = a.play(Arc::new(NoDialogs), false).await;
    assert_eq!(r.pre_sync, SyncOutcome::UpToDate);
    let port = server.port;
    server.stop();

    let ui = ScriptedUi::new();
    ui.set_launch_offline(false);
    a.script_next_save("A-offline");
    let r = a.play(ui.clone(), false).await;
    assert_eq!(r.pre_sync, SyncOutcome::Cancelled);
    assert!(r.command.is_empty());
    assert_eq!(ui.offline_asked.load(Ordering::SeqCst), 1);
    assert!(
        a.install_dir().join("next-save.txt").exists(),
        "game must not have run"
    );

    ui.set_launch_offline(true);
    let r = a.play(ui.clone(), false).await;
    assert_eq!(r.pre_sync, SyncOutcome::Offline);
    assert_eq!(r.exit_code, Some(0));
    assert_eq!(r.post_sync, Some(SyncOutcome::PendingUpload));
    assert_eq!(a.read_save(), "A-offline");
    assert!(a.record().pending_upload);
    assert!(a.plume.list_games().await.unwrap_err().is_unreachable());
    assert_eq!(a.plume.installed().len(), 1, "installed() works offline");
    assert!(
        std::fs::read_to_string(root.join("a/data/state.json"))
            .unwrap()
            .contains("pending_sessions"),
        "offline play session must be queued"
    );

    // Server comes back (same port, same data): pending upload is pushed on next launch.
    let _server = TestServer::start(&library, &server_data, port);
    let r = a.play(Arc::new(NoDialogs), false).await;
    let pushed = match r.pre_sync {
        SyncOutcome::Pushed { revision } => revision,
        other => panic!("expected Pushed, got {other:?}"),
    };
    assert!(!a.record().pending_upload);
    assert_eq!(a.record().last_synced_rev.as_deref(), Some(pushed.as_str()));
    let hist = a.plume.save_history(GAME).await.unwrap();
    assert_eq!(hist[0].revision_id, pushed);

    // --- play time: every real launch is one session, offline ones included -----------
    // A: A1, A2, A3, A4, pre-offline, offline, after restart. B: first, B2, B3, B4.
    let pt = a.plume.playtime(GAME).await.unwrap();
    assert_eq!(pt.summary.sessions, 11, "{pt:?}");
    let per = |dev: &str| pt.recent.iter().filter(|s| s.device_id == dev).count();
    assert_eq!(per("device-a"), 7);
    assert_eq!(per("device-b"), 4);
    assert!(pt.summary.last_played_at.is_some());
    assert!(pt.summary.now_playing.is_empty(), "{pt:?}");
    assert_eq!(pt.by_platform.len(), 1);
    assert!(!std::fs::read_to_string(root.join("a/data/state.json"))
        .unwrap()
        .contains("pending_sessions"));
    assert!(!root.join("a/data/playtime-active.json").exists());
    let view = a.plume.game(GAME).await.unwrap();
    assert_eq!(view.info.playtime.sessions, 11);

    // --- uninstall -------------------------------------------------------------------
    // B still has the save it kept out of the cancelled conflict: not uninstalled until the
    // conflict is settled.
    let err = b.plume.uninstall(GAME, true).await.unwrap_err();
    assert!(err.to_string().contains("not in the cloud yet"), "{err}");
    assert!(b.install_dir().join("data/big.bin").exists());
    let ui = ScriptedUi::new();
    ui.answer_conflict(ConflictChoice::UseCloud);
    b.plume.sync_saves(GAME, ui).await.unwrap();
    b.plume.uninstall(GAME, true).await.unwrap();
    assert!(b.plume.installed().is_empty());
    assert!(!b.install_dir().exists());
    assert!(matches!(
        b.plume
            .play(GAME, Arc::new(NoDialogs), PlayOptions::default())
            .await,
        Err(Error::NotInstalled(_))
    ));
}

#[tokio::test]
async fn busy_guard_prevents_concurrent_operations() {
    let tmp = tempfile::tempdir().unwrap();
    let library = make_library(tmp.path());
    let server = TestServer::start(&library, &tmp.path().join("sd"), 0);
    let a = Device::new(tmp.path(), "a", &server.url());
    let p1 = a.plume.clone();
    let p2 = a.plume.clone();
    let (r1, r2) = tokio::join!(
        p1.install(GAME, NullProgress::arc()),
        p2.install(GAME, NullProgress::arc())
    );
    let busy = [&r1, &r2]
        .iter()
        .filter(|r| matches!(r, Err(Error::Busy(_))))
        .count();
    let ok = [&r1, &r2].iter().filter(|r| r.is_ok()).count();
    // Either they truly overlapped (one Busy) or the first finished before the second began.
    assert!(ok >= 1 && busy + ok == 2, "{r1:?} {r2:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn local_uninstall_uploads_saves_and_deleted_games_stay_until_uninstalled() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let library = make_library(root);
    // A second game, so deleting the first does not empty the library.
    write(&library.join("other/game.bin"), "other");
    let data = root.join("sd");
    let mut server = TestServer::start(&library, &data, 0);
    let port = server.port;
    let a = Device::new(root, "a", &server.url());
    a.plume.install(GAME, NullProgress::arc()).await.unwrap();
    a.script_next_save("played");
    a.play(Arc::new(NoDialogs), false).await;
    assert_eq!(a.plume.save_history(GAME).await.unwrap().len(), 1);

    // Saves changed since the last sync: offline, the uninstall is refused and nothing goes.
    write(&a.save_file(), "changed offline");
    server.stop();
    let err = a.plume.uninstall(GAME, false).await.unwrap_err();
    assert!(err.to_string().contains("not uninstalled"), "{err}");
    assert!(a.install_dir().join("data/big.bin").exists());
    assert_eq!(a.plume.installed().len(), 1);

    // Online again: they are uploaded first, then the game is removed.
    let server = TestServer::start(&library, &data, port);
    a.plume.uninstall(GAME, false).await.unwrap();
    assert!(!a.install_dir().exists());
    assert_eq!(a.plume.save_history(GAME).await.unwrap().len(), 2);

    // Deleted from the server while installed: still listed, and it can be uninstalled.
    a.plume.install(GAME, NullProgress::arc()).await.unwrap();
    std::fs::remove_dir_all(library.join(GAME)).unwrap();
    a.plume.scan_library().await.unwrap();
    let games = a.plume.list_games().await.unwrap();
    let g = games
        .iter()
        .find(|g| g.info.id == GAME)
        .expect("still listed");
    assert!(g.removed_from_server && g.install.is_some() && !g.update_available);
    assert_eq!(g.info.title, "Test Game");
    assert!(games
        .iter()
        .any(|g| g.info.id == "other" && !g.removed_from_server));
    assert!(a.plume.game(GAME).await.unwrap().removed_from_server);
    a.plume.uninstall(GAME, false).await.unwrap();
    assert!(!a.install_dir().exists());
    let games = a.plume.list_games().await.unwrap();
    assert!(games.iter().all(|g| g.info.id != GAME));
    assert!(matches!(a.plume.game(GAME).await, Err(Error::NotFound(_))));
    drop(server);
}

// ---------------------------------------------------------------------------------------
// Zero-config saves: detection on the first device, server-provided paths on the second
// ---------------------------------------------------------------------------------------

const AUTO: &str = "autosave";

/// Writes a save plus noise (log, cache) into the XDG data dir (derived from the device's
/// fake home: install dir is `<dev>/games/autosave`, home is `<dev>/home`).
const AUTO_RUN_SH: &str = r#"#!/bin/sh
here=$(cd "$(dirname "$0")" && pwd)
home="$here/../../home"
d="$home/.local/share/e2e-studio/autosave"
mkdir -p "$d/logs" "$home/.cache/junk"
if [ -f "$here/next-save.txt" ]; then
  cp "$here/next-save.txt" "$d/slot1.sav"
  rm "$here/next-save.txt"
fi
echo noise > "$d/logs/out.txt"
echo noise > "$d/game.log"
echo noise > "$home/.cache/junk/c.bin"
exit 0
"#;

fn make_auto_library(root: &Path) -> PathBuf {
    let lib = root.join("server-library");
    let g = lib.join(AUTO);
    // Deliberately no [saves] section: the save location must be learned.
    write(
        &g.join("plume.toml"),
        "title = \"Auto Save\"\n[launch.linux]\nexe = \"run.sh\"\n[launch.macos]\nexe = \"run.sh\"\n",
    );
    write(&g.join("run.sh"), AUTO_RUN_SH);
    std::fs::set_permissions(g.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    write(&g.join("data/level.pak"), "assets");
    lib
}

#[derive(Default)]
struct StatusLog(Mutex<Vec<String>>);

#[async_trait]
impl SyncUi for StatusLog {
    async fn confirm_offline(&self, _: &str, _: &str) -> bool {
        panic!("offline dialog not expected")
    }
    async fn resolve_conflict(&self, _: &ConflictInfo) -> ConflictChoice {
        panic!("conflict dialog not expected")
    }
    fn on_status(&self, _id: &str, message: &str) {
        self.0.lock().unwrap().push(message.to_string());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn zero_config_save_detection_and_second_device() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("plume_client=debug")
        .with_test_writer()
        .try_init();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let library = make_auto_library(root);
    let server = TestServer::start(&library, &root.join("server-data"), 0);
    let a = Device::new(root, "a", &server.url());
    let b = Device::new(root, "b", &server.url());
    let save_a = a
        .root
        .join("home/.local/share/e2e-studio/autosave/slot1.sav");
    let save_b = b
        .root
        .join("home/.local/share/e2e-studio/autosave/slot1.sav");

    a.plume.install(AUTO, NullProgress::arc()).await.unwrap();
    let before = a.plume.save_paths(AUTO).await.unwrap();
    assert_eq!(before.source, plume_client::SavePathSource::None);
    assert!(before.templates.is_empty());

    // --- first play on A: nothing known, so the session is watched --------------------
    write(&a.root.join("games").join(AUTO).join("next-save.txt"), "D1");
    let ui = Arc::new(StatusLog::default());
    let r = a
        .plume
        .play(AUTO, ui.clone(), PlayOptions::default())
        .await
        .unwrap();
    assert_eq!(r.pre_sync, SyncOutcome::NoSavePaths);
    assert_eq!(r.exit_code, Some(0));
    let rev = match &r.post_sync {
        Some(SyncOutcome::Pushed { revision }) => revision.clone(),
        other => panic!("expected Pushed from detected paths, got {other:?}"),
    };
    {
        let st = ui.0.lock().unwrap();
        let running = st
            .iter()
            .position(|m| m == "Running")
            .expect("Running status");
        let launching = st.iter().position(|m| m.starts_with("Launching")).unwrap();
        assert!(launching < running);
    }
    let after = a.plume.save_paths(AUTO).await.unwrap();
    assert_eq!(after.source, plume_client::SavePathSource::Detected);
    assert_eq!(
        after.templates,
        vec!["<xdgData>/e2e-studio/autosave".to_string()],
        "logs, caches and the install dir must not be reported"
    );
    assert_eq!(after.roots, vec![save_a.parent().unwrap().to_path_buf()]);
    assert_eq!(a.plume.save_history(AUTO).await.unwrap().len(), 1);

    // The server now tells every device (GameInfo.save_paths).
    let info = a.plume.game(AUTO).await.unwrap().info;
    let platform = plume_client::Platform::current();
    assert_eq!(
        info.save_paths.for_platform(platform),
        ["<xdgData>/e2e-studio/autosave".to_string()]
    );

    // --- device B: first launch pulls the save using the server-provided paths --------
    b.plume.install(AUTO, NullProgress::arc()).await.unwrap();
    let bp = b.plume.save_paths(AUTO).await.unwrap();
    assert_eq!(bp.templates, after.templates);
    assert_ne!(bp.source, plume_client::SavePathSource::None);
    assert_eq!(bp.roots, vec![save_b.parent().unwrap().to_path_buf()]);
    let r = b
        .plume
        .play(AUTO, Arc::new(NoDialogs2), PlayOptions::default())
        .await
        .unwrap();
    assert_eq!(r.pre_sync, SyncOutcome::Pulled { revision: rev });
    assert_eq!(std::fs::read_to_string(&save_b).unwrap(), "D1");
    assert_eq!(r.post_sync, Some(SyncOutcome::UpToDate));

    // --- cached paths keep working offline --------------------------------------------
    drop(server);
    let paths = a.plume.save_paths(AUTO).await.unwrap();
    assert_eq!(paths.templates, after.templates);
}

/// Like [`NoDialogs`] but for the `autosave` game id.
struct NoDialogs2;

#[async_trait]
impl SyncUi for NoDialogs2 {
    async fn confirm_offline(&self, _: &str, _: &str) -> bool {
        panic!("offline dialog not expected")
    }
    async fn resolve_conflict(&self, _: &ConflictInfo) -> ConflictChoice {
        panic!("conflict dialog not expected")
    }
}

// ---------------------------------------------------------------------------------------
// Steam shortcuts
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn steam_shortcuts_are_added_and_removed() {
    let tmp = tempfile::tempdir().unwrap();
    let library = make_library(tmp.path());
    let server = TestServer::start(&library, &tmp.path().join("sd"), 0);
    let a = Device::new(tmp.path(), "a", &server.url());
    let steam = a.root.join("home/.local/share/Steam");
    let cfg_dir = steam.join("userdata/4242/config");
    std::fs::create_dir_all(&cfg_dir).unwrap();

    let st = a.plume.steam_status();
    assert_eq!(st.steam_root.as_deref(), Some(steam.as_path()));
    assert_eq!(st.users, vec!["4242".to_string()]);

    let launcher = plume_client::SteamLauncher::Desktop {
        exe: "/usr/bin/plume-desktop".into(),
    };
    let r = a
        .plume
        .steam_add_shortcuts(&[GAME.to_string()], launcher.clone())
        .await
        .unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].user, "4242");
    assert!(r[0].app_id & 0x8000_0000 != 0);
    let vdf = std::fs::read(cfg_dir.join("shortcuts.vdf")).unwrap();
    let text = String::from_utf8_lossy(&vdf);
    assert!(text.contains("Test Game"));
    assert!(text.contains("--play testgame"));
    assert!(text.contains("plume:testgame"));
    // idempotent
    a.plume
        .steam_add_shortcuts(&[GAME.to_string()], launcher)
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&std::fs::read(cfg_dir.join("shortcuts.vdf")).unwrap())
            .matches("plume:testgame")
            .count(),
        1
    );
    assert_eq!(
        a.plume
            .steam_remove_shortcuts(&[GAME.to_string()])
            .await
            .unwrap(),
        1
    );
    assert!(
        !String::from_utf8_lossy(&std::fs::read(cfg_dir.join("shortcuts.vdf")).unwrap())
            .contains("plume:testgame")
    );
}

/// A Ludusavi entry that points at the wrong folder must not leave a game without cloud
/// saves: the known folder stays empty through the session, so the client detects the real
/// location, reports it, and the server merges it into the set every device receives.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_ludusavi_entry_is_corrected_by_detection() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let library = make_auto_library(root);
    let server_data = root.join("server-data");
    write(
        &server_data.join("ludusavi/manifest.yaml"),
        "---\n\"Auto Save\":\n  files:\n    \"<xdgData>/wrong-place\":\n      tags:\n        - save\n      when:\n        - os: linux\n",
    );
    let server = TestServer::start(&library, &server_data, 0);
    let a = Device::new(root, "a", &server.url());
    a.plume.install(AUTO, NullProgress::arc()).await.unwrap();

    // The manifest is indexed in the background; wait for the match.
    let mut matched = false;
    for _ in 0..100 {
        let p = a.plume.save_paths(AUTO).await.unwrap();
        if p.source == plume_client::SavePathSource::Ludusavi {
            assert_eq!(p.templates, vec!["<xdgData>/wrong-place".to_string()]);
            matched = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(matched, "server never matched the Ludusavi entry");

    write(&a.root.join("games").join(AUTO).join("next-save.txt"), "W1");
    let r = a
        .plume
        .play(AUTO, Arc::new(StatusLog::default()), PlayOptions::default())
        .await
        .unwrap();
    assert!(
        matches!(r.post_sync, Some(SyncOutcome::Pushed { .. })),
        "the real save must be uploaded, got {:?}",
        r.post_sync
    );
    let info = a.plume.game(AUTO).await.unwrap().info;
    assert_eq!(
        info.save_paths.linux,
        vec![
            "<xdgData>/wrong-place".to_string(),
            "<xdgData>/e2e-studio/autosave".to_string()
        ]
    );
    // The detected directory (slot1.sav plus the game's own log files inside it) was uploaded.
    let head = &a.plume.save_history(AUTO).await.unwrap()[0];
    assert!(head.file_count >= 1);
}

// ---------------------------------------------------------------------------------------
// Remote management: one device queues commands, another executes them.
// ---------------------------------------------------------------------------------------

#[derive(Default)]
struct CommandLog(Mutex<Vec<CommandStatus>>);

impl ProgressSink for CommandLog {
    fn on_progress(&self, _: &InstallProgress) {}
    fn on_command(&self, c: &DeviceCommand) {
        self.0.lock().unwrap().push(c.status);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_commands_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let library = make_library(tmp.path());
    let server = TestServer::start(&library, &tmp.path().join("server-data"), 0);
    let desk = Device::new(tmp.path(), "desk", &server.url());
    let deck = Device::new(tmp.path(), "deck", &server.url());
    let deck_id = "device-deck";
    let sync = |d: &Device| {
        let plume = d.plume.clone();
        async move { plume.device_sync(NullProgress::arc()).await.unwrap() }
    };

    // Not opted in: reports itself, refuses commands.
    let r = sync(&deck).await;
    assert!(!r.accepts_commands && r.executed.is_empty());
    let err = desk
        .plume
        .send_device_command(deck_id, CommandAction::Install, GAME)
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Api { status: 400, .. }), "{err}");

    let mut cfg = deck.plume.config();
    cfg.remote_manage = true;
    deck.plume.set_config(cfg).unwrap();
    sync(&deck).await;

    // Queued while the device is away, executed on its next pass.
    let cmd = desk
        .plume
        .send_device_command(deck_id, CommandAction::Install, GAME)
        .await
        .unwrap();
    assert_eq!(cmd.status, CommandStatus::Pending);
    let log = Arc::new(CommandLog::default());
    let r = deck.plume.device_sync(log.clone()).await.unwrap();
    assert_eq!(r.executed.len(), 1);
    assert_eq!(
        r.executed[0].status,
        CommandStatus::Done,
        "{:?}",
        r.executed
    );
    assert_eq!(
        *log.0.lock().unwrap(),
        [CommandStatus::Running, CommandStatus::Done]
    );
    assert!(deck.install_dir().join("data/big.bin").exists());
    let devices = desk.plume.devices().await.unwrap();
    let seen = devices.iter().find(|d| d.id == deck_id).unwrap();
    assert!(seen.online && seen.free_bytes.is_some());
    assert_eq!(seen.installed[0].game_id, GAME);
    assert_eq!(seen.commands.last().unwrap().progress, Some(1.0));

    // Installing what is already current leaves files the game changed alone.
    let small = deck.install_dir().join("data/small.txt");
    write(&small, "changed by the game");
    desk.plume
        .send_device_command(deck_id, CommandAction::Install, GAME)
        .await
        .unwrap();
    assert_eq!(sync(&deck).await.executed[0].status, CommandStatus::Done);
    assert_eq!(
        std::fs::read_to_string(&small).unwrap(),
        "changed by the game"
    );

    // A cancelled command never runs.
    let cmd = desk
        .plume
        .send_device_command(deck_id, CommandAction::Uninstall, GAME)
        .await
        .unwrap();
    desk.plume
        .cancel_device_command(deck_id, cmd.id)
        .await
        .unwrap();
    assert!(sync(&deck).await.executed.is_empty());
    assert!(deck.install_dir().join("run.sh").exists());

    // Saves that were never uploaded are uploaded before an uninstall; player files and
    // the prefix stay.
    deck.script_next_save("from the deck");
    deck.plume
        .play(GAME, Arc::new(NoDialogs), PlayOptions::default())
        .await
        .unwrap();
    write(&deck.save_file(), "changed, not uploaded");
    write(
        &deck.install_dir().join("data/small.txt"),
        "edited by the game",
    );
    write(&deck.install_dir().join("data/user.cfg"), "settings");
    let prefix_file = deck.root.join("prefixes").join(GAME).join("marker");
    write(&prefix_file, "prefix");
    desk.plume
        .send_device_command(deck_id, CommandAction::Uninstall, GAME)
        .await
        .unwrap();
    let r = sync(&deck).await;
    assert_eq!(
        r.executed[0].status,
        CommandStatus::Done,
        "{:?}",
        r.executed
    );
    assert!(deck.plume.installed().is_empty());
    assert!(!deck.install_dir().join("data/big.bin").exists());
    assert!(deck.install_dir().join("data/small.txt").exists());
    assert!(deck.install_dir().join("data/user.cfg").exists());
    assert!(prefix_file.exists());
    assert_eq!(deck.read_save(), "changed, not uploaded");
    assert_eq!(desk.plume.save_history(GAME).await.unwrap().len(), 2);

    // With a save conflict the uninstall is refused and nothing is removed.
    desk.plume
        .send_device_command(deck_id, CommandAction::Install, GAME)
        .await
        .unwrap();
    // A command left `running` by an interrupted session is resumed.
    let queued = desk.plume.devices().await.unwrap();
    let id = queued
        .iter()
        .find(|d| d.id == deck_id)
        .and_then(|d| d.commands.last())
        .unwrap()
        .id;
    reqwest::Client::new()
        .patch(format!(
            "{}/api/v1/devices/{deck_id}/commands/{id}",
            server.url()
        ))
        .bearer_auth(TOKEN)
        .header("content-type", "application/json")
        .body(r#"{"status":"running"}"#)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(sync(&deck).await.executed[0].status, CommandStatus::Done);
    sync_cloud(&deck).await;
    desk.plume.install(GAME, NullProgress::arc()).await.unwrap();
    sync_cloud(&desk).await;
    write(&desk.save_file(), "newer on the desk");
    sync_cloud(&desk).await;
    write(&deck.save_file(), "diverged on the deck");
    desk.plume
        .send_device_command(deck_id, CommandAction::Uninstall, GAME)
        .await
        .unwrap();
    let r = sync(&deck).await;
    assert_eq!(r.executed[0].status, CommandStatus::Failed);
    let why = r.executed[0].message.clone().unwrap();
    assert!(why.contains("not uploaded"), "{why}");
    assert!(deck.install_dir().join("data/big.bin").exists());
    assert_eq!(deck.read_save(), "diverged on the deck");

    desk.plume.forget_device(deck_id).await.unwrap();
    assert!(desk.plume.devices().await.unwrap().is_empty());
}

/// An app reinstall loses config and state but not the games: they are found again, only when
/// complete, and the device does not show up twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reinstalled_app_finds_its_games_and_its_identity() {
    let tmp = tempfile::tempdir().unwrap();
    let library = make_library(tmp.path());
    let server = TestServer::start(&library, &tmp.path().join("server-data"), 0);
    let phone = Device::new(tmp.path(), "phone", &server.url());
    phone
        .plume
        .install(GAME, NullProgress::arc())
        .await
        .unwrap();
    phone.plume.device_sync(NullProgress::arc()).await.unwrap();
    let before = phone.record();
    assert!(phone.plume.recover_installs().await.unwrap().is_empty());

    let reinstall = |id: &str| {
        std::fs::remove_dir_all(phone.root.join("data")).unwrap();
        let mut cfg = phone.plume.config();
        cfg.device_id = id.into();
        Plume::new(cfg).unwrap()
    };
    let big = phone.install_dir().join("data/big.bin");
    write(&phone.root.join("games/holiday-photos/a.jpg"), "x");

    // Complete: installed again, as the same build.
    let app = reinstall("random-id");
    assert!(app.installed().is_empty());
    assert_eq!(app.recover_installs().await.unwrap(), [GAME]);
    let found = app.installed();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].manifest_hash, before.manifest_hash);
    assert_eq!(found[0].size_bytes, before.size_bytes);
    assert!(!app.game(GAME).await.unwrap().update_available);
    let v = app.verify(GAME, NullProgress::arc()).await.unwrap();
    assert_eq!(v.downloaded_files, 0);

    // The stable id replaces the random one, and its entry goes.
    app.device_sync(NullProgress::arc()).await.unwrap();
    assert_eq!(app.devices().await.unwrap().len(), 2);
    assert!(app.change_device_id("device-phone").await.unwrap());
    assert!(!app.change_device_id("device-phone").await.unwrap());
    app.device_sync(NullProgress::arc()).await.unwrap();
    let devices = app.devices().await.unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, "device-phone");
    assert_eq!(devices[0].installed[0].game_id, GAME);

    // A damaged file: recorded as a different build, and the update repairs it.
    write(&big, "cut short");
    let app = reinstall("device-phone");
    assert_eq!(app.recover_installs().await.unwrap(), [GAME]);
    assert!(app.game(GAME).await.unwrap().update_available);
    let r = app.install(GAME, NullProgress::arc()).await.unwrap();
    assert_eq!(r.downloaded_files, 1);
    assert_eq!(std::fs::read(&big).unwrap(), big_bytes());
    assert!(!app.game(GAME).await.unwrap().update_available);

    // A missing file: not installed; a remote install fetches just that file and reports the
    // whole game.
    std::fs::remove_file(&big).unwrap();
    let app = reinstall("device-phone");
    assert!(app.recover_installs().await.unwrap().is_empty());
    assert!(app.installed().is_empty());
    let mut cfg = app.config();
    cfg.remote_manage = true;
    app.set_config(cfg).unwrap();
    app.device_sync(NullProgress::arc()).await.unwrap();
    app.send_device_command("device-phone", CommandAction::Install, GAME)
        .await
        .unwrap();
    // Not while a command is waiting for the current id.
    assert!(!app.change_device_id("other").await.unwrap());
    let r = app.device_sync(NullProgress::arc()).await.unwrap();
    assert_eq!(r.executed[0].status, CommandStatus::Done);
    let files = app.game(GAME).await.unwrap().info.file_count;
    let message = r.executed[0].message.clone().unwrap();
    assert!(
        message.starts_with(&format!("installed and checked ({files} files, ")),
        "{message}"
    );
    assert_eq!(std::fs::read(&big).unwrap(), big_bytes());
}

/// Sync a device's saves with the server; no dialog is expected.
async fn sync_cloud(d: &Device) {
    d.plume.sync_saves(GAME, Arc::new(NoDialogs)).await.unwrap();
}

// ---------------------------------------------------------------------------------------
// Achievements from a Goldberg-style setup the user added after install
// ---------------------------------------------------------------------------------------

const ACH: &str = "achgame";

/// Plays the emulator: copies what it finds in its progress file to `seen.json`, then writes
/// `next.json` as the new progress (the real emulator also rewrites the whole file).
const ACH_RUN_SH: &str = r#"#!/bin/sh
here=$(cd "$(dirname "$0")" && pwd)
d="$here/../../home/.local/share/GSE Saves/480"
mkdir -p "$d"
if [ -f "$d/achievements.json" ]; then cp "$d/achievements.json" "$here/seen.json"; fi
if [ -f "$here/next.json" ]; then
  cp "$here/next.json" "$d/achievements.json"
  rm "$here/next.json"
fi
exit 0
"#;

const ACH_DEFS: &str = r#"[
  {"name":"ACH_A","displayName":"First","description":"Do the first thing","hidden":"0",
   "icon":"img/a.png","icongray":"img/a_gray.png"},
  {"name":"ACH_B","displayName":{"english":"Second"},"description":"","hidden":"1"}
]"#;

#[derive(Default)]
struct Notices(Mutex<Vec<plume_client::AchievementNotice>>);

#[async_trait]
impl SyncUi for Notices {
    async fn confirm_offline(&self, _: &str, _: &str) -> bool {
        panic!("offline dialog not expected")
    }
    async fn resolve_conflict(&self, _: &ConflictInfo) -> ConflictChoice {
        panic!("conflict dialog not expected")
    }
    fn on_achievement(&self, n: &plume_client::AchievementNotice) {
        self.0.lock().unwrap().push(n.clone());
    }
}

fn add_goldberg(install: &Path) {
    // What a user does by hand: settings next to the (already shipped) Steam API library.
    write(&install.join("steam_settings/achievements.json"), ACH_DEFS);
    write(&install.join("steam_settings/steam_appid.txt"), "480");
    write(&install.join("steam_settings/img/a.png"), "PNGDATA");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn goldberg_achievements_follow_the_player() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("plume_client=debug")
        .with_test_writer()
        .try_init();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let lib = root.join("server-library");
    let g = lib.join(ACH);
    write(
        &g.join("plume.toml"),
        "title = \"Ach Game\"\n[launch.linux]\nexe = \"run.sh\"\n[launch.macos]\nexe = \"run.sh\"\n\
         [saves]\nlinux = [\"<home>/achsaves\"]\nmacos = [\"<home>/achsaves\"]\n",
    );
    write(&g.join("run.sh"), ACH_RUN_SH);
    std::fs::set_permissions(g.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    write(&g.join("libsteam_api.so"), "fake steam api");
    let server = TestServer::start(&lib, &root.join("server-data"), 0);
    let a = Device::new(root, "a", &server.url());
    let b = Device::new(root, "b", &server.url());

    // The server only sees a Steam API library: not capturable on its own.
    let info = a.plume.game(ACH).await.unwrap().info;
    assert_eq!(
        info.achievements.sdk,
        plume_client::plume_core::achievements::AchievementSdk::Steam
    );

    // --- device A: unlock ACH_A -------------------------------------------------------
    a.plume.install(ACH, NullProgress::arc()).await.unwrap();
    let ia = a.root.join("games").join(ACH);
    add_goldberg(&ia);
    write(
        &ia.join("next.json"),
        r#"{"ACH_A":{"earned":true,"earned_time":1700000000}}"#,
    );
    let ui = Arc::new(Notices::default());
    let r = a
        .plume
        .play(ACH, ui.clone(), PlayOptions::default())
        .await
        .unwrap();
    assert_eq!(r.achievements_unlocked, vec!["ACH_A".to_string()]);
    {
        let n = ui.0.lock().unwrap();
        assert_eq!(n.len(), 1, "{n:?}");
        assert_eq!(n[0].name, "First");
        assert_eq!(n[0].total, 2);
        assert_eq!(n[0].unlocked, 1);
        assert_eq!(n[0].unlocked_at, 1_700_000_000);
    }
    let got = a.plume.achievements(ACH).await.unwrap();
    assert_eq!(
        got.sdk,
        plume_client::plume_core::achievements::AchievementSdk::Goldberg
    );
    let schema = got
        .schema
        .as_ref()
        .expect("schema uploaded from the install");
    assert_eq!(schema.achievements.len(), 2);
    assert_eq!(schema.achievements[1].name, "Second");
    assert!(got.state.is_unlocked("ACH_A"));
    // Icons of client-found definitions come from the local install.
    let (ct, bytes) = a
        .plume
        .achievement_icon(ACH, "ACH_A", false)
        .await
        .unwrap()
        .expect("local icon");
    assert_eq!(ct, "image/png");
    assert_eq!(bytes, b"PNGDATA");
    let summary = a.plume.game(ACH).await.unwrap().info.achievements;
    assert_eq!((summary.unlocked, summary.total), (1, 2));

    // --- device B: A's unlock is in the emulator's file before launch; unlock ACH_B -----
    b.plume.install(ACH, NullProgress::arc()).await.unwrap();
    let ib = b.root.join("games").join(ACH);
    add_goldberg(&ib);
    write(
        &ib.join("next.json"),
        r#"{"ACH_A":{"earned":true,"earned_time":1700000000},
            "ACH_B":{"earned":true,"earned_time":1700000500}}"#,
    );
    let ui = Arc::new(Notices::default());
    let r = b
        .plume
        .play(ACH, ui.clone(), PlayOptions::default())
        .await
        .unwrap();
    let seen = std::fs::read_to_string(ib.join("seen.json")).expect("progress file written");
    assert!(
        seen.contains("ACH_A") && seen.contains("1700000000"),
        "{seen}"
    );
    assert_eq!(r.achievements_unlocked, vec!["ACH_B".to_string()]);
    assert_eq!(ui.0.lock().unwrap().len(), 1);
    assert_eq!(ui.0.lock().unwrap()[0].unlocked, 2);
    let got = a.plume.achievements(ACH).await.unwrap();
    assert_eq!(got.state.unlocks.len(), 2);
    assert_eq!(
        got.state.unlock("ACH_B").unwrap().unlocked_at,
        1_700_000_500
    );

    // Playing again without new unlocks uploads nothing new and notifies nothing.
    let ui = Arc::new(Notices::default());
    let r = b
        .plume
        .play(ACH, ui.clone(), PlayOptions::default())
        .await
        .unwrap();
    assert!(r.achievements_unlocked.is_empty());
    assert!(ui.0.lock().unwrap().is_empty());
}

/// An install cut short (here: the server went away) is remembered and picked up again; one
/// that fails for good is not.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_interrupted_install_is_remembered_until_it_finishes() {
    let tmp = tempfile::tempdir().unwrap();
    let library = make_library(tmp.path());
    let data = tmp.path().join("sd");
    let mut server = TestServer::start(&library, &data, 0);
    let port = server.port;
    let a = Device::new(tmp.path(), "a", &server.url());
    assert!(a.plume.interrupted_installs().is_empty());

    server.stop();
    let e = a
        .plume
        .install(GAME, NullProgress::arc())
        .await
        .unwrap_err();
    assert!(e.is_unreachable(), "{e}");
    assert_eq!(
        a.plume.interrupted_installs(),
        vec![(GAME.to_string(), false)]
    );

    // As after an app restart: the server is back, the interrupted install runs again.
    let _server = TestServer::start(&library, &data, port);
    for (id, verify) in a.plume.interrupted_installs() {
        assert!(!verify);
        a.plume.install(&id, NullProgress::arc()).await.unwrap();
    }
    assert!(a.plume.interrupted_installs().is_empty());
    assert_eq!(a.plume.installed().len(), 1);

    // Failing for good (no such game) leaves nothing to resume.
    assert!(a
        .plume
        .install("no-such-game", NullProgress::arc())
        .await
        .is_err());
    assert!(a.plume.interrupted_installs().is_empty());
}
