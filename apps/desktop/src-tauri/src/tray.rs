//! Tray mode (desktop): Plume keeps running in the system tray when its window is closed, can
//! start at login (hidden, `--tray`), syncs saves in the background
//! ([`plume_client::Plume::auto_sync_pass`]) and installs a downloaded update of itself while
//! it sits unused in the tray.
//!
//! The tray menu: Open Plume, the last background sync, Sync saves now, the waiting update
//! (when there is one) and Quit. A left click on the icon opens the window.
//!
//! Not for Android (no tray) or the short-lived `--play` process.

#![cfg_attr(mobile, allow(dead_code, unused_imports))]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use plume_client::{AppUpdates, AutoSyncEvent, Config};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Listener, Manager, WebviewWindow, Wry};
use tokio::sync::Notify;

use crate::state::AppState;
use crate::updater::{self, InstallKind, Phase};

const TRAY_ID: &str = "plume";
/// Started at login (or restarted into the tray by an update): no window until asked.
pub const TRAY_ARG: &str = "--tray";
/// Emitted with each [`AutoSyncEvent`] so an open window can refresh that game.
pub const AUTO_SYNC_EVENT: &str = "auto-sync";
/// After start-up, so the first pass does not compete with loading the library.
const FIRST_PASS_AFTER: Duration = Duration::from_secs(30);
/// Between passes. A changed save goes up one to two passes after the game stops writing it.
const PASS_EVERY: Duration = Duration::from_secs(60);
/// Between quick looks at the process list while a pass saw a game running: its saves go up
/// within this long of it closing (see `Plume::auto_sync_exited`).
const WATCH_EVERY: Duration = Duration::from_secs(10);
/// A restart for an update made while Plume sat in the tray comes back to the tray.
const BACK_TO_TRAY: &str = "start-in-tray-once";

/// Managed state of the tray.
pub struct Tray {
    status: MenuItem<Wry>,
    update: MenuItem<Wry>,
    /// Wakes the background sync (Sync saves now, or settings changed). `true` in `now`: skip
    /// waiting for files to settle, because someone asked.
    wake: Notify,
    now: AtomicBool,
    quitting: AtomicBool,
    /// Said once per run: "Plume is still running in the tray".
    told_hidden: AtomicBool,
    last: Mutex<String>,
    /// The update version whose background install failed: not tried again on its own.
    gave_up_on: Mutex<Option<String>>,
}

fn marker(app: &AppHandle) -> Option<std::path::PathBuf> {
    let dir = app.path().app_local_data_dir().ok()?.join("updates");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join(BACK_TO_TRAY))
}

/// Started into the tray: by login (`--tray`), or by an update installed from the tray a
/// moment ago (an older marker is left over from something else and ignored).
pub fn start_hidden(app: &AppHandle) -> bool {
    let fresh = marker(app).is_some_and(|m| {
        let age = std::fs::metadata(&m)
            .and_then(|md| md.modified())
            .ok()
            .and_then(|t| t.elapsed().ok());
        let removed = std::fs::remove_file(&m).is_ok();
        removed && age.is_some_and(|a| a < Duration::from_secs(10 * 60))
    });
    fresh || std::env::args().any(|a| a == TRAY_ARG)
}

fn config(app: &AppHandle) -> Option<Config> {
    app.state::<AppState>().plume().ok().map(|p| p.config())
}

fn main_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("main")
}

pub fn show_main(app: &AppHandle) {
    if let Some(w) = main_window(app) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn quit(app: &AppHandle) {
    if let Some(t) = app.try_state::<Tray>() {
        t.quitting.store(true, Ordering::SeqCst);
    }
    if let Some(m) = marker(app) {
        let _ = std::fs::remove_file(m);
    }
    app.exit(0);
}

/// Build the tray icon and menu and start the background sync. Call from `setup`.
pub fn setup(app: &tauri::App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open Plume", true, None::<&str>)?;
    let status = MenuItem::with_id(app, "status", "Saves: not synced yet", false, None::<&str>)?;
    let sync = MenuItem::with_id(app, "sync", "Sync saves now", true, None::<&str>)?;
    let update = MenuItem::with_id(app, "update", "Plume is up to date", false, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit Plume", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &open,
            &PredefinedMenuItem::separator(app)?,
            &status,
            &sync,
            &PredefinedMenuItem::separator(app)?,
            &update,
            &PredefinedMenuItem::separator(app)?,
            &quit_item,
        ],
    )?;
    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Plume")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main(app),
            "sync" => sync_now(app),
            "update" => {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = updater::install_and_restart(&app).await {
                        notify(&app, "Plume could not update", &e);
                    }
                });
            }
            "quit" => quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    app.manage(Tray {
        status,
        update,
        wake: Notify::new(),
        now: AtomicBool::new(false),
        quitting: AtomicBool::new(false),
        told_hidden: AtomicBool::new(false),
        last: Mutex::new(String::new()),
        gave_up_on: Mutex::new(None),
    });

    let handle = app.handle().clone();
    app.listen_any(updater::EVENT, move |_| on_update_state(&handle));
    on_update_state(app.handle());
    spawn_sync(app.handle().clone());
    Ok(())
}

/// The main window's close button: hide to the tray instead, when that is on.
pub fn on_close_requested(window: &tauri::Window, api: &tauri::CloseRequestApi) {
    let app = window.app_handle();
    let Some(tray) = app.try_state::<Tray>() else {
        return;
    };
    if window.label() != "main" || tray.quitting.load(Ordering::SeqCst) {
        return;
    }
    if !config(app).is_some_and(|c| c.run_in_tray) {
        return;
    }
    api.prevent_close();
    let _ = window.hide();
    if !tray.told_hidden.swap(true, Ordering::SeqCst) {
        notify(
            app,
            "Plume is still running",
            "It keeps syncing your saves from the tray. Quit it from the tray icon's menu.",
        );
    }
}

/// A second start of Plume (Start menu, desktop icon) shows this one instead.
pub fn on_second_instance(app: &AppHandle, args: Vec<String>) {
    if !args.iter().any(|a| a == TRAY_ARG) {
        show_main(app);
    }
}

pub fn sync_now(app: &AppHandle) {
    if let Some(t) = app.try_state::<Tray>() {
        t.now.store(true, Ordering::SeqCst);
        t.wake.notify_one();
    }
}

/// Settings changed: a pass soon, with the new settings.
pub fn settings_changed(app: &AppHandle) {
    if let Some(t) = app.try_state::<Tray>() {
        t.wake.notify_one();
    }
}

fn notify(app: &AppHandle, title: &str, body: &str) {
    use tauri_plugin_notification::NotificationExt;
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        eprintln!("plume: notification failed: {e}");
    }
}

fn set_status(app: &AppHandle, text: &str) {
    let Some(t) = app.try_state::<Tray>() else {
        return;
    };
    *t.last.lock().unwrap_or_else(|e| e.into_inner()) = text.to_string();
    let _ = t.status.set_text(text);
    if let Some(icon) = app.tray_by_id(TRAY_ID) {
        let _ = icon.set_tooltip(Some(format!("Plume\n{text}")));
    }
}

fn clock() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

fn spawn_sync(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_PASS_AFTER).await;
        loop {
            pass(&app).await;
            // After a pass, never during one: sitting in the tray is the moment for an update.
            maybe_install_update(&app).await;
            let tray = app.state::<Tray>();
            let next = tokio::time::Instant::now() + PASS_EVERY;
            loop {
                let watching = watching(&app);
                let wait = if watching { WATCH_EVERY } else { PASS_EVERY };
                let until = (tokio::time::Instant::now() + wait).min(next);
                tokio::select! {
                    () = tokio::time::sleep_until(until) => {}
                    () = tray.wake.notified() => break,
                }
                if tokio::time::Instant::now() >= next {
                    break;
                }
                if watching {
                    quick_look(&app).await;
                }
            }
        }
    });
}

/// Whether background sync is on and a game seen running is being watched.
fn watching(app: &AppHandle) -> bool {
    app.state::<AppState>()
        .plume()
        .is_ok_and(|p| p.config().auto_sync_saves && p.auto_sync_watching())
}

/// Between passes: sync the saves of a watched game that has just closed.
async fn quick_look(app: &AppHandle) {
    let Ok(plume) = app.state::<AppState>().plume() else {
        return;
    };
    match plume.auto_sync_exited().await {
        Ok(events) if !events.is_empty() => {
            report(app, &events);
            set_status(app, &format!("Saves checked {}", clock()));
        }
        Ok(_) => {}
        Err(e) => set_status(app, &format!("Save sync failed {}: {e}", clock())),
    }
}

/// Tells the window and, where it matters, the user what a pass did.
fn report(app: &AppHandle, events: &[AutoSyncEvent]) {
    for ev in events {
        let _ = app.emit(AUTO_SYNC_EVENT, ev);
        match ev {
            AutoSyncEvent::Downloaded { title, .. } => notify(
                app,
                &format!("{title}: newer saves downloaded"),
                "Plume replaced this device's saves with the newer ones from your server (the old ones are backed up).",
            ),
            AutoSyncEvent::Conflict { title, .. } => notify(
                app,
                &format!("{title}: saves changed on two devices"),
                "Open Plume and press Sync saves to choose which to keep.",
            ),
            AutoSyncEvent::NewerElsewhere {
                title, device_name, ..
            } => notify(
                app,
                &format!("{title}: newer progress on {}", device_name.as_deref().unwrap_or("another device")),
                "The game open here started from older saves. Close it to pick up the newer progress, or keep going and choose at the next sync.",
            ),
            AutoSyncEvent::Failed { title, message, .. } => {
                eprintln!("plume: background sync of {title} failed: {message}");
            }
            AutoSyncEvent::Uploaded { .. } => {}
        }
    }
}

async fn pass(app: &AppHandle) {
    let tray = app.state::<Tray>();
    let asked = tray.now.swap(false, Ordering::SeqCst);
    let Ok(plume) = app.state::<AppState>().plume() else {
        return;
    };
    let cfg = plume.config();
    if !cfg.auto_sync_saves && !asked {
        set_status(app, "Automatic save sync is off");
        return;
    }
    if asked {
        set_status(app, "Syncing saves…");
    }
    match plume.auto_sync_pass_now(asked).await {
        Ok(events) => {
            report(app, &events);
            let failed = events
                .iter()
                .filter(|e| matches!(e, AutoSyncEvent::Failed { .. }))
                .count();
            set_status(
                app,
                &if failed > 0 {
                    format!("Saves checked {} · {failed} could not sync", clock())
                } else {
                    format!("Saves checked {}", clock())
                },
            );
        }
        Err(e) => set_status(app, &format!("Save sync failed {}: {e}", clock())),
    }
}

fn on_update_state(app: &AppHandle) {
    let Some(t) = app.try_state::<Tray>() else {
        return;
    };
    let u = updater::state(app);
    let (text, enabled) = match (u.phase, &u.version) {
        (Phase::Ready, Some(v)) if u.install_kind != InstallKind::Manual => {
            (format!("Install Plume {v} and restart"), true)
        }
        (Phase::Available, Some(v)) if u.install_kind != InstallKind::Manual => {
            (format!("Update to Plume {v} and restart"), true)
        }
        (Phase::Downloading, Some(v)) => (format!("Downloading Plume {v}…"), false),
        (Phase::Installing, _) => ("Installing the update…".to_string(), false),
        _ if !u.enabled => ("Plume updates are off".to_string(), false),
        _ => (format!("Plume {} is up to date", u.current_version), false),
    };
    let _ = t.update.set_text(text);
    let _ = t.update.set_enabled(enabled);
}

/// In automatic mode, a downloaded update installs while Plume sits unused in the tray (its
/// window hidden, no game launched, installed or synced by it, none started from Steam through
/// it) and comes back to the tray; otherwise it waits for quit or the menu, as before. Called
/// from the sync loop between passes. A version whose install failed is left to the user.
async fn maybe_install_update(app: &AppHandle) {
    let u = updater::state(app);
    if u.phase != Phase::Ready
        || u.mode != AppUpdates::Auto
        || u.install_kind != InstallKind::Silent
    {
        return;
    }
    let tray = app.state::<Tray>();
    if tray
        .gave_up_on
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_deref()
        == u.version.as_deref()
    {
        return;
    }
    if main_window(app).is_some_and(|w| w.is_visible().unwrap_or(true)) {
        return;
    }
    let state = app.state::<AppState>();
    let installing = !state
        .installs
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_empty();
    if installing || state.plume().is_ok_and(|p| p.busy()) {
        return;
    }
    let m = marker(app);
    if let Some(m) = &m {
        let _ = std::fs::write(m, b"");
    }
    // Refused (a game started from Steam is running, say) or failed: the marker goes.
    if let Err(e) = updater::install_and_restart(app).await {
        if let Some(m) = &m {
            let _ = std::fs::remove_file(m);
        }
        eprintln!("plume: background update install did not happen: {e}");
        if updater::state(app).phase == Phase::Ready {
            // Not refused for a running game: it failed. Leave this version to the user.
            if !e.contains("still running") {
                *tray.gave_up_on.lock().unwrap_or_else(|e| e.into_inner()) = u.version.clone();
            }
        }
    }
}

#[tauri::command]
pub fn autostart_enabled(app: AppHandle) -> Result<bool, String> {
    use tauri_plugin_autostart::ManagerExt;
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_autostart(app: AppHandle, enabled: bool) -> Result<bool, String> {
    use tauri_plugin_autostart::ManagerExt;
    let al = app.autolaunch();
    if enabled { al.enable() } else { al.disable() }.map_err(|e| e.to_string())?;
    al.is_enabled().map_err(|e| e.to_string())
}

/// The tray's last background-sync line, for the Settings page.
#[tauri::command]
pub fn auto_sync_status(app: AppHandle) -> String {
    app.try_state::<Tray>()
        .map(|t| t.last.lock().unwrap_or_else(|e| e.into_inner()).clone())
        .unwrap_or_default()
}

#[tauri::command]
pub fn auto_sync_now(app: AppHandle) {
    sync_now(&app);
}
