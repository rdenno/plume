//! Tauri commands wrapping the `plume-client` facade. Errors are mapped to `String`.

use std::sync::Arc;

use base64::Engine;
use plume_client::Platform;
use plume_client::{
    default_launcher, BrowsePage, BrowseQuery, CommandAction, Config, Device, DeviceCommand,
    DiscoverCategory, DiscoverDetail, DiscoverFeedback, DiscoverFeedbackRequest, DiscoverHome,
    GameInfo, GameView, InstallProgress, LaunchCandidate, LaunchPin, MetadataCandidate,
    MetadataMatchRequest, PlayOptions, PlayReport, Plume, ProgressSink, SavePathReport, SaveReach,
    SteamLauncher, SteamShortcutResult, SteamStatus, SyncOutcome,
};
use plume_core::api::{
    NewSaveOnlyGame, NewWishlistItem, SaveRevision, ScanReport, ServerInfo, WishlistItem,
};
use plume_core::sync::ConflictChoice;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::android;
use crate::state::{ActiveInstall, AppState, PromptAnswer};
use crate::sync_ui::{self, TauriSyncUi};

type CmdResult<T> = Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

struct EmitProgress(AppHandle);

impl ProgressSink for EmitProgress {
    fn on_progress(&self, p: &InstallProgress) {
        let _ = self.0.emit("install-progress", p);
        let state = self.0.state::<AppState>();
        let mut installs = state.installs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(a) = installs.get_mut(&p.game_id) {
            a.progress = Some(p.clone());
        }
        if ANDROID {
            let note = notification(&installs);
            drop(installs);
            if let Some(note) = note.filter(|n| notify_due(n.2)) {
                let app = self.0.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = android::keep_installing(&app, Some((&note.0, &note.1, note.2))).await;
                });
            }
        }
    }
}

/// What the Android notification says about the installs running: title, text, percent.
fn notification(
    installs: &std::collections::HashMap<String, ActiveInstall>,
) -> Option<(String, String, i32)> {
    let mut all: Vec<&ActiveInstall> = installs.values().collect();
    all.sort_by(|a, b| a.game_id.cmp(&b.game_id));
    let first = all.first()?;
    let percent = first
        .progress
        .as_ref()
        .filter(|p| p.bytes_total > 0)
        .map_or(-1, |p| {
            (p.bytes_done.saturating_mul(100) / p.bytes_total) as i32
        });
    let verb = if first.verify {
        "Verifying"
    } else {
        "Installing"
    };
    let text = match (all.len(), percent) {
        (1, p) if p >= 0 => format!("{p} %"),
        (1, _) => "Starting…".to_string(),
        (n, p) if p >= 0 => format!("{p} % · {} more waiting", n - 1),
        (n, _) => format!("{} more waiting", n - 1),
    };
    Some((format!("{verb} {}", first.title), text, percent))
}

/// Notification updates: when the percentage moves, at most once a second.
fn notify_due(percent: i32) -> bool {
    static LAST: std::sync::Mutex<Option<(i32, std::time::Instant)>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let due = match *last {
        Some((p, at)) => p != percent && at.elapsed() >= std::time::Duration::from_secs(1),
        None => true,
    };
    if due {
        *last = Some((percent, std::time::Instant::now()));
    }
    due
}

/// What an install ended with, for pages that did not start it (a resumed one).
#[derive(Debug, Clone, Serialize)]
struct InstallState<'a> {
    game_id: &'a str,
    title: &'a str,
    verify: bool,
    /// `started`, `done` or `failed`.
    state: &'a str,
    message: Option<String>,
}

/// Install (or verify) `id`, telling every page about it and keeping the app alive in the
/// background on Android while it runs.
pub async fn run_install(app: &AppHandle, id: &str, verify: bool) -> CmdResult<()> {
    let plume = app.state::<AppState>().plume()?;
    if ANDROID {
        android::require_storage(app).await?;
        sync_ui::upload_pending_saves(app, &plume, id).await?;
    }
    let title = match plume.game(id).await {
        Ok(v) => v.info.title,
        Err(_) => id.to_string(),
    };
    {
        let state = app.state::<AppState>();
        let mut installs = state.installs.lock().unwrap_or_else(|e| e.into_inner());
        installs.insert(
            id.to_string(),
            ActiveInstall {
                game_id: id.to_string(),
                title: title.clone(),
                verify,
                progress: None,
            },
        );
    }
    let _ = app.emit(
        "install-state",
        InstallState {
            game_id: id,
            title: &title,
            verify,
            state: "started",
            message: None,
        },
    );
    if ANDROID {
        let note = notification(
            &app.state::<AppState>()
                .installs
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
        );
        if let Some(n) = note {
            if let Err(e) = android::keep_installing(app, Some((&n.0, &n.1, n.2))).await {
                eprintln!("plume: {e}");
            }
        }
    }
    let sink = Arc::new(EmitProgress(app.clone()));
    let mut result = if verify {
        plume.verify(id, sink).await.map(|_| ()).map_err(err)
    } else {
        plume.install(id, sink).await.map(|_| ()).map_err(err)
    };
    if ANDROID && result.is_ok() && !verify {
        result = android::after_install(app, &plume, id).await;
    }
    let rest = {
        let state = app.state::<AppState>();
        let mut installs = state.installs.lock().unwrap_or_else(|e| e.into_inner());
        installs.remove(id);
        notification(&installs)
    };
    if ANDROID {
        let _ = android::keep_installing(
            app,
            rest.as_ref().map(|n| (n.0.as_str(), n.1.as_str(), n.2)),
        )
        .await;
    }
    let _ = app.emit(
        "install-state",
        InstallState {
            game_id: id,
            title: &title,
            verify,
            state: if result.is_ok() { "done" } else { "failed" },
            message: result.as_ref().err().cloned(),
        },
    );
    result
}

/// Installs interrupted last time (the app was closed or stopped part-way), resumed with what
/// is on disk already, one after the other.
pub async fn resume_interrupted(app: AppHandle) {
    let Ok(plume) = app.state::<AppState>().plume() else {
        return;
    };
    for (id, verify) in plume.interrupted_installs() {
        eprintln!("plume: resuming the interrupted install of {id}");
        if let Err(e) = run_install(&app, &id, verify).await {
            eprintln!("plume: resumed install of {id} failed: {e}");
        }
    }
}

#[tauri::command]
pub fn active_installs(state: State<'_, AppState>) -> Vec<ActiveInstall> {
    let installs = state.installs.lock().unwrap_or_else(|e| e.into_inner());
    installs.values().cloned().collect()
}

#[tauri::command]
pub async fn get_config(state: State<'_, AppState>) -> CmdResult<Config> {
    Ok(state.plume()?.config())
}

/// Persists the config, then verifies the server connection. The config is saved even when
/// the connection test fails (the error is returned so the UI can show it).
#[tauri::command]
pub async fn save_config(
    app: AppHandle,
    state: State<'_, AppState>,
    mut config: Config,
) -> CmdResult<ServerInfo> {
    let plume = state.plume()?;
    // Not a setting: the form may have been opened before the id changed (Android).
    let current = plume.config();
    config.device_id = current.device_id;
    // Changed on its own (`app_update_set_mode`), applied right away; the form may be older.
    config.app_updates = current.app_updates;
    plume.set_config(config).map_err(err)?;
    state.art.lock().map_err(err)?.clear();
    state.sync_now.notify_one();
    #[cfg(desktop)]
    crate::tray::settings_changed(&app);
    #[cfg(mobile)]
    let _ = app;
    plume
        .server_info()
        .await
        .map_err(|e| format!("Settings saved, but the server connection failed: {e}"))
}

/// Tests a candidate config without saving it.
#[tauri::command]
pub async fn test_connection(config: Config) -> CmdResult<ServerInfo> {
    Plume::new(config)
        .map_err(err)?
        .server_info()
        .await
        .map_err(err)
}

#[tauri::command]
pub async fn server_info(state: State<'_, AppState>) -> CmdResult<ServerInfo> {
    state.plume()?.server_info().await.map_err(err)
}

#[tauri::command]
pub async fn list_games(state: State<'_, AppState>) -> CmdResult<Vec<GameView>> {
    state.plume()?.list_games().await.map_err(err)
}

#[tauri::command]
pub async fn game(state: State<'_, AppState>, id: String) -> CmdResult<GameView> {
    state.plume()?.game(&id).await.map_err(err)
}

const ANDROID: bool = cfg!(target_os = "android");

#[tauri::command]
pub async fn install(app: AppHandle, id: String) -> CmdResult<()> {
    run_install(&app, &id, false).await
}

#[tauri::command]
pub async fn verify(app: AppHandle, id: String) -> CmdResult<()> {
    run_install(&app, &id, true).await
}

#[tauri::command]
pub async fn uninstall(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    remove_prefix: bool,
) -> CmdResult<()> {
    let plume = state.plume()?;
    let mut package = None;
    let mut install_dir = None;
    if ANDROID {
        android::require_storage(&app).await?;
    }
    // Every platform: saves not in the cloud yet are uploaded (conflicts asked about) first.
    sync_ui::upload_pending_saves(&app, &plume, &id).await?;
    if ANDROID {
        install_dir = plume
            .installed()
            .into_iter()
            .find(|r| r.game_id == id)
            .map(|r| r.install_dir);
        if let Some(dir) = &install_dir {
            package = android::apk_package(&app, dir).await;
        }
    }
    plume.uninstall(&id, remove_prefix).await.map_err(err)?;
    if let Some(dir) = install_dir {
        plume_client::android::remove_handoff_files(&dir, &id);
    }
    if let Some(package) = package {
        android::uninstall_package(&app, &package).await?;
    }
    Ok(())
}

#[derive(Serialize)]
pub struct PlayResult {
    #[serde(flatten)]
    report: PlayReport,
    /// Android: what was started in another app (Plume cannot wait for it to exit).
    #[serde(skip_serializing_if = "Option::is_none")]
    handoff: Option<String>,
}

#[tauri::command]
pub async fn play(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    skip_sync: bool,
) -> CmdResult<PlayResult> {
    let plume = state.plume()?;
    if ANDROID {
        let played = android::play(&app, &plume, &id, skip_sync).await?;
        let watched = played.session.is_some();
        let (played_secs, post_sync) = played.session.unwrap_or((0, None));
        return Ok(PlayResult {
            report: PlayReport {
                game_id: id,
                pre_sync: played.pre_sync,
                command: played.command,
                exit_code: None,
                played_secs,
                post_sync,
                achievements_unlocked: Vec::new(),
            },
            // The built-in runtime is watched like a desktop game: a message only on trouble.
            handoff: (!watched || !played.message.is_empty()).then_some(played.message),
        });
    }
    let ui = Arc::new(TauriSyncUi::new(app));
    let opts = PlayOptions {
        skip_sync,
        dry_run: false,
    };
    let report = plume.play(&id, ui, opts).await.map_err(err)?;
    Ok(PlayResult {
        report,
        handoff: None,
    })
}

#[tauri::command]
pub async fn sync_saves(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> CmdResult<SyncOutcome> {
    let ui = Arc::new(TauriSyncUi::new(app));
    state.plume()?.sync_saves(&id, ui).await.map_err(err)
}

#[tauri::command]
pub async fn save_history(state: State<'_, AppState>, id: String) -> CmdResult<Vec<SaveRevision>> {
    state.plume()?.save_history(&id).await.map_err(err)
}

/// Make an earlier cloud save the current one.
#[tauri::command]
pub async fn restore_save(
    state: State<'_, AppState>,
    id: String,
    revision: String,
) -> CmdResult<SaveRevision> {
    state
        .plume()?
        .restore_save(&id, &revision)
        .await
        .map_err(err)
}

#[tauri::command]
pub async fn playtime(
    state: State<'_, AppState>,
    id: String,
) -> CmdResult<plume_core::playtime::Playtime> {
    state.plume()?.playtime(&id).await.map_err(err)
}

#[tauri::command]
pub async fn achievements(
    state: State<'_, AppState>,
    id: String,
) -> CmdResult<plume_core::achievements::GameAchievements> {
    state.plume()?.achievements(&id).await.map_err(err)
}

/// An achievement icon as a `data:` URL (cached like art), or `None`.
#[tauri::command]
pub async fn achievement_icon(
    state: State<'_, AppState>,
    id: String,
    key: String,
    locked: bool,
) -> CmdResult<Option<String>> {
    let slot = format!("achievement:{key}:{locked}");
    if let Some(hit) = state.art.lock().map_err(err)?.get(&id, &slot) {
        return Ok(Some(hit));
    }
    let Some((content_type, bytes)) = state
        .plume()?
        .achievement_icon(&id, &key, locked)
        .await
        .map_err(err)?
    else {
        return Ok(None);
    };
    let url = format!(
        "data:{content_type};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    );
    state
        .art
        .lock()
        .map_err(err)?
        .insert(&id, &slot, url.clone());
    Ok(Some(url))
}

/// Returns art (`cover`, `hero`, `logo` or `header`) as a `data:` URL (cached in a bounded
/// in-memory LRU), or `None` if the game has none.
#[tauri::command]
pub async fn art(
    state: State<'_, AppState>,
    id: String,
    kind: String,
    rev: Option<i64>,
) -> CmdResult<Option<String>> {
    // The art revision is part of the key: art changed elsewhere (picked on another device)
    // is fetched again once the game list says so.
    let slot = format!("{kind}#{}", rev.unwrap_or(0));
    if let Some(hit) = state.art.lock().map_err(err)?.get(&id, &slot) {
        return Ok(Some(hit));
    }
    let Some((content_type, bytes)) = state.plume()?.art(&id, &kind).await.map_err(err)? else {
        return Ok(None);
    };
    let url = format!(
        "data:{content_type};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    );
    state
        .art
        .lock()
        .map_err(err)?
        .insert(&id, &slot, url.clone());
    Ok(Some(url))
}

/// Images offered for a game's art of `kind`.
#[tauri::command]
pub async fn art_options(
    state: State<'_, AppState>,
    id: String,
    kind: String,
) -> CmdResult<Vec<plume_client::ArtOption>> {
    state.plume()?.art_options(&id, &kind).await.map_err(err)
}

/// Use the image at `url` as the game's art of `kind`, for every device.
#[tauri::command]
pub async fn art_choose(
    state: State<'_, AppState>,
    id: String,
    kind: String,
    url: String,
) -> CmdResult<GameInfo> {
    let info = state
        .plume()?
        .art_choose(&id, &kind, &url)
        .await
        .map_err(err)?;
    state.art.lock().map_err(err)?.remove_game(&id);
    Ok(info)
}

/// Use an image file (sent base64-encoded) as the game's art of `kind`.
#[tauri::command]
pub async fn art_upload(
    state: State<'_, AppState>,
    id: String,
    kind: String,
    data: String,
) -> CmdResult<GameInfo> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.as_bytes())
        .map_err(|e| format!("reading the image: {e}"))?;
    let info = state
        .plume()?
        .art_upload(&id, &kind, bytes)
        .await
        .map_err(err)?;
    state.art.lock().map_err(err)?.remove_game(&id);
    Ok(info)
}

/// Back to the art Plume picks itself for `kind`.
#[tauri::command]
pub async fn art_reset(
    state: State<'_, AppState>,
    id: String,
    kind: String,
) -> CmdResult<GameInfo> {
    let info = state.plume()?.art_reset(&id, &kind).await.map_err(err)?;
    state.art.lock().map_err(err)?.remove_game(&id);
    Ok(info)
}

#[tauri::command]
pub async fn metadata_search(
    state: State<'_, AppState>,
    q: String,
) -> CmdResult<Vec<MetadataCandidate>> {
    state.plume()?.metadata_search(&q).await.map_err(err)
}

#[tauri::command]
pub async fn metadata_match(
    state: State<'_, AppState>,
    id: String,
    req: MetadataMatchRequest,
) -> CmdResult<GameInfo> {
    let info = state.plume()?.metadata_match(&id, req).await.map_err(err)?;
    state.art.lock().map_err(err)?.remove_game(&id);
    Ok(info)
}

#[tauri::command]
pub async fn metadata_refresh(state: State<'_, AppState>, id: String) -> CmdResult<GameInfo> {
    let info = state.plume()?.metadata_refresh(&id).await.map_err(err)?;
    state.art.lock().map_err(err)?.remove_game(&id);
    Ok(info)
}

#[tauri::command]
pub async fn save_paths(state: State<'_, AppState>, id: String) -> CmdResult<SavePathReport> {
    state.plume()?.save_paths(&id).await.map_err(err)
}

#[tauri::command]
pub fn steam_status(state: State<'_, AppState>) -> CmdResult<SteamStatus> {
    Ok(state.plume()?.steam_status())
}

/// Steam shortcuts launch this very executable with `--play <id>`.
fn launcher() -> SteamLauncher {
    match std::env::current_exe() {
        Ok(exe) => SteamLauncher::Desktop { exe },
        Err(_) => default_launcher(),
    }
}

#[tauri::command]
pub async fn steam_add_shortcuts(
    state: State<'_, AppState>,
    ids: Vec<String>,
) -> CmdResult<Vec<SteamShortcutResult>> {
    state
        .plume()?
        .steam_add_shortcuts(&ids, launcher())
        .await
        .map_err(err)
}

#[tauri::command]
pub async fn steam_remove_shortcuts(
    state: State<'_, AppState>,
    ids: Vec<String>,
) -> CmdResult<usize> {
    state
        .plume()?
        .steam_remove_shortcuts(&ids)
        .await
        .map_err(err)
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct LaunchArgs {
    /// Big Picture should start (flag or auto-detected Steam Deck / SteamOS / gamescope).
    pub big_picture: bool,
    /// `--big-picture` was passed explicitly (overrides the stored UI preference).
    pub forced: bool,
    /// `--play <id>`: open straight into the launch screen for this game.
    pub play: Option<String>,
}

/// Parses `--big-picture`, `--play <id>` / `--play=<id>` and the environment.
pub fn parse_launch_args<I, F>(args: I, env: F) -> LaunchArgs
where
    I: IntoIterator<Item = String>,
    F: Fn(&str) -> Option<String>,
{
    let mut forced = false;
    let mut play = None;
    let mut it = args.into_iter().skip(1);
    while let Some(a) = it.next() {
        if a == "--big-picture" {
            forced = true;
        } else if a == "--play" {
            play = it.next().filter(|v| !v.is_empty());
        } else if let Some(v) = a.strip_prefix("--play=") {
            play = Some(v.to_string()).filter(|v| !v.is_empty());
        }
    }
    let truthy = |k: &str| env(k).is_some_and(|v| !v.is_empty() && v != "0");
    let gamescope =
        env("XDG_CURRENT_DESKTOP").is_some_and(|v| v.to_lowercase().contains("gamescope"));
    LaunchArgs {
        big_picture: forced || truthy("SteamDeck") || truthy("SteamOS") || gamescope,
        forced,
        play,
    }
}

#[tauri::command]
pub fn get_launch_args() -> LaunchArgs {
    parse_launch_args(std::env::args(), |k| std::env::var(k).ok())
}

/// Quits the app (used by the `--play` screen once the session is over).
#[tauri::command]
pub fn exit_app(app: AppHandle) {
    app.exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        std::iter::once("plume-desktop")
            .chain(a.iter().copied())
            .map(String::from)
            .collect()
    }

    #[test]
    fn parses_flags_and_env() {
        let none = |_: &str| None;
        assert_eq!(
            parse_launch_args(args(&[]), none),
            LaunchArgs {
                big_picture: false,
                forced: false,
                play: None
            }
        );
        let r = parse_launch_args(args(&["--play", "halo"]), none);
        assert_eq!(r.play.as_deref(), Some("halo"));
        let r = parse_launch_args(args(&["--play=halo", "--big-picture"]), none);
        assert!(r.big_picture && r.forced && r.play.as_deref() == Some("halo"));
        let deck = |k: &str| (k == "SteamDeck").then(|| "1".to_string());
        let r = parse_launch_args(args(&[]), deck);
        assert!(r.big_picture && !r.forced);
        let gs = |k: &str| (k == "XDG_CURRENT_DESKTOP").then(|| "KDE:gamescope".to_string());
        assert!(parse_launch_args(args(&[]), gs).big_picture);
        let off = |k: &str| (k == "SteamDeck").then(|| "0".to_string());
        assert!(!parse_launch_args(args(&[]), off).big_picture);
    }

    #[test]
    fn only_web_urls_open() {
        assert!(is_web_url("https://www.gog.com/en/game/celeste"));
        assert!(is_web_url("http://example.com/a?b=c"));
        assert!(!is_web_url("file:///etc/passwd"));
        assert!(!is_web_url("javascript:alert(1)"));
        assert!(!is_web_url("https://a.com/x y"));
        assert!(!is_web_url("steam://run/1"));
    }
}

#[tauri::command]
pub async fn wishlist(state: State<'_, AppState>) -> CmdResult<Vec<WishlistItem>> {
    state.plume()?.wishlist().await.map_err(err)
}

#[tauri::command]
pub async fn wishlist_add(
    state: State<'_, AppState>,
    item: NewWishlistItem,
) -> CmdResult<WishlistItem> {
    state.plume()?.wishlist_add(item).await.map_err(err)
}

#[tauri::command]
pub async fn wishlist_remove(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    state.plume()?.wishlist_remove(id).await.map_err(err)
}

/// Add a game installed outside Plume (on Steam, say) whose saves Plume keeps.
#[tauri::command]
pub async fn save_only_add(
    state: State<'_, AppState>,
    game: NewSaveOnlyGame,
) -> CmdResult<GameInfo> {
    state.plume()?.save_only_add(game).await.map_err(err)
}

/// Forget a save-only game; its cloud saves stay on the server.
#[tauri::command]
pub async fn save_only_remove(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    state.plume()?.save_only_remove(&id).await.map_err(err)
}

/// The Discover store front (sections + categories). The frontend caches it for the session.
#[tauri::command]
pub async fn discover_home(state: State<'_, AppState>) -> CmdResult<DiscoverHome> {
    state.plume()?.discover_home().await.map_err(err)
}

#[tauri::command]
pub async fn discover_browse(
    state: State<'_, AppState>,
    query: BrowseQuery,
) -> CmdResult<BrowsePage> {
    state.plume()?.discover_browse(query).await.map_err(err)
}

#[tauri::command]
pub async fn discover_categories(state: State<'_, AppState>) -> CmdResult<Vec<DiscoverCategory>> {
    state.plume()?.discover_categories().await.map_err(err)
}

#[tauri::command]
pub async fn discover_item(state: State<'_, AppState>, key: String) -> CmdResult<DiscoverDetail> {
    state.plume()?.discover_item(&key).await.map_err(err)
}

/// Adds a Discover item to the wishlist (idempotent on the server).
#[tauri::command]
pub async fn discover_wishlist(state: State<'_, AppState>, key: String) -> CmdResult<WishlistItem> {
    state.plume()?.discover_wishlist(&key).await.map_err(err)
}

/// "Not interested" / "More like this" on a Discover item.
#[tauri::command]
pub async fn discover_feedback_set(
    state: State<'_, AppState>,
    key: String,
    request: DiscoverFeedbackRequest,
) -> CmdResult<DiscoverFeedback> {
    state
        .plume()?
        .discover_feedback_set(&key, &request)
        .await
        .map_err(err)
}

/// Undo feedback on a Discover item.
#[tauri::command]
pub async fn discover_feedback_clear(state: State<'_, AppState>, key: String) -> CmdResult<()> {
    state
        .plume()?
        .discover_feedback_clear(&key)
        .await
        .map_err(err)
}

#[tauri::command]
pub async fn launch_candidates(
    state: State<'_, AppState>,
    id: String,
) -> CmdResult<Vec<LaunchCandidate>> {
    state.plume()?.launch_candidates(&id).await.map_err(err)
}

#[tauri::command]
pub async fn pin_launch(
    state: State<'_, AppState>,
    id: String,
    pin: LaunchPin,
) -> CmdResult<GameInfo> {
    state.plume()?.pin_launch(&id, pin).await.map_err(err)
}

#[tauri::command]
pub async fn unpin_launch(
    state: State<'_, AppState>,
    id: String,
    platform: Platform,
) -> CmdResult<GameInfo> {
    state
        .plume()?
        .unpin_launch(&id, platform)
        .await
        .map_err(err)
}

/// Only plain web links may be opened (store pages, video pages).
fn is_web_url(url: &str) -> bool {
    let l = url.to_ascii_lowercase();
    (l.starts_with("https://") || l.starts_with("http://"))
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// Opens a store/video link in the system browser.
#[tauri::command]
pub async fn open_url(app: AppHandle, url: String) -> CmdResult<()> {
    if !is_web_url(&url) {
        return Err(format!("refusing to open non-web URL: {url}"));
    }
    if ANDROID {
        return android::open_url(&app, &url).await;
    }
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler").arg(&url);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(&url);
        c
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(&url);
        c
    };
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("could not open the browser: {e}"))
}

#[tauri::command]
pub async fn scan_library(state: State<'_, AppState>) -> CmdResult<ScanReport> {
    state.plume()?.scan_library().await.map_err(err)
}

/// Answers a pending `sync-conflict` (`keep_local` | `use_cloud` | `cancel`) or
/// `sync-offline` (`launch` | `abort`) prompt.
#[tauri::command]
pub async fn resolve_sync_prompt(
    state: State<'_, AppState>,
    request_id: String,
    choice: String,
) -> CmdResult<()> {
    let answer = match choice.as_str() {
        "keep_local" => PromptAnswer::Conflict(ConflictChoice::KeepLocal),
        "use_cloud" => PromptAnswer::Conflict(ConflictChoice::UseCloud),
        "cancel" => PromptAnswer::Conflict(ConflictChoice::Cancel),
        "launch" => PromptAnswer::Offline(true),
        "abort" => PromptAnswer::Offline(false),
        other => return Err(format!("unknown choice: {other}")),
    };
    let tx = state
        .pending
        .lock()
        .map_err(err)?
        .remove(&request_id)
        .ok_or_else(|| format!("no pending prompt with id {request_id}"))?;
    // The receiver may have been dropped (play aborted); that's fine.
    let _ = tx.send(answer);
    Ok(())
}

#[tauri::command]
pub async fn devices(state: State<'_, AppState>) -> CmdResult<Vec<Device>> {
    state.plume()?.devices().await.map_err(err)
}

#[tauri::command]
pub async fn send_device_command(
    state: State<'_, AppState>,
    device_id: String,
    action: CommandAction,
    game_id: String,
) -> CmdResult<DeviceCommand> {
    let plume = state.plume()?;
    let cmd = plume
        .send_device_command(&device_id, action, &game_id)
        .await
        .map_err(err)?;
    // A command for this very machine need not wait for the next poll.
    if device_id == plume.config().device_id {
        state.sync_now.notify_one();
    }
    Ok(cmd)
}

#[tauri::command]
pub async fn cancel_device_command(
    state: State<'_, AppState>,
    device_id: String,
    command_id: i64,
) -> CmdResult<()> {
    state
        .plume()?
        .cancel_device_command(&device_id, command_id)
        .await
        .map_err(err)
}

#[tauri::command]
pub async fn forget_device(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    state.plume()?.forget_device(&id).await.map_err(err)
}

#[derive(Serialize)]
pub struct PlatformInfo {
    android: bool,
}

/// Which launcher this is. On Android it also replaces the placeholder device name with the
/// phone's model.
#[tauri::command]
pub async fn platform_info(app: AppHandle, state: State<'_, AppState>) -> CmdResult<PlatformInfo> {
    if ANDROID {
        if let Ok(plume) = state.plume() {
            let mut config = plume.config();
            if config.device_name == android::DEFAULT_DEVICE_NAME {
                if let Ok(info) = android::device_info(&app).await {
                    config.device_name = info.device_name;
                    plume.set_config(config).map_err(err)?;
                }
            }
        }
    }
    Ok(PlatformInfo { android: ANDROID })
}

#[tauri::command]
pub async fn android_status(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<android::AndroidStatus> {
    let status = android::status(&app, &state.plume()?).await?;
    if status.storage_access {
        // Just granted, maybe: look for games that are already on the device.
        state.sync_now.notify_one();
    }
    Ok(status)
}

/// Android: whether the launcher can read a game's saves.
#[tauri::command]
pub async fn save_reach(
    #[allow(unused_variables)] app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> CmdResult<SaveReach> {
    let plume = state.plume()?;
    #[cfg(target_os = "android")]
    android::refresh_windows_prefix(&app, &plume).await;
    plume.save_reach(&id).await.map_err(err)
}

#[tauri::command]
pub async fn android_request_storage(app: AppHandle) -> CmdResult<()> {
    android::request_storage_access(&app).await
}

#[tauri::command]
pub async fn android_request_install_permission(app: AppHandle) -> CmdResult<()> {
    android::request_install_permission(&app).await
}

/// Set up the built-in Windows runtime ahead of the first Windows game (runs in the
/// background; `android_status` reports progress).
#[tauri::command]
pub async fn android_prepare_runtime(app: AppHandle) -> CmdResult<android::RuntimeStatus> {
    android::prepare_runtime(&app).await
}

/// Send the log of the last game run by the built-in runtime to the server.
#[tauri::command]
pub async fn android_send_runtime_log(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    android::send_runtime_log(&app, &state.plume()?, "manual").await
}

/// Winlator's own settings screens (graphics driver, DXVK, Box64, input controls).
#[tauri::command]
pub async fn android_open_runtime_settings(app: AppHandle) -> CmdResult<()> {
    android::open_runtime_settings(&app).await
}
