//! Plume launcher (desktop and Android): Tauri shell around the `plume-client` library.

mod android;
mod commands;
mod remote;
mod state;
mod sync_ui;
#[cfg(desktop)]
mod tray;
mod updater;
#[cfg(desktop)]
mod window_fit;

/// Windows groups taskbar buttons and pins by AppUserModelID. The installer's Start menu
/// shortcut carries the bundle identifier; without the same ID on the process, a pinned
/// window becomes a second taskbar icon beside the one that runs. Set before any window.
#[cfg(windows)]
fn set_app_user_model_id() {
    let id: Vec<u16> = "dev.plume.launcher".encode_utf16().chain([0]).collect();
    // SAFETY: a NUL-terminated UTF-16 string that outlives the call.
    unsafe {
        windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(id.as_ptr());
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(windows)]
    set_app_user_model_id();
    let builder = tauri::Builder::default().plugin(android::plugin());
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    // The `--play` screen is its own short-lived process (started by Steam); everything else
    // is one copy of Plume, living in the tray.
    #[cfg(desktop)]
    let main_app = commands::get_launch_args().play.is_none();
    #[cfg(desktop)]
    let builder = if main_app {
        builder
            .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
                tray::on_second_instance(app, args);
            }))
            .plugin(tauri_plugin_autostart::init(
                tauri_plugin_autostart::MacosLauncher::LaunchAgent,
                Some(vec![tray::TRAY_ARG]),
            ))
            .plugin(tauri_plugin_notification::init())
            .on_window_event(|window, event| {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    tray::on_close_requested(window, api);
                }
                #[cfg(windows)]
                if let tauri::WindowEvent::Resized(_) = event {
                    window_fit::on_resized(window);
                }
            })
    } else {
        builder
    };
    #[cfg(not(target_os = "android"))]
    let builder = builder.manage(state::AppState::load());
    builder
        .setup(move |app| {
            // Android has no usable XDG directories; the config needs the app's own paths.
            #[cfg(target_os = "android")]
            {
                use tauri::Manager;
                app.manage(state::AppState::load_android(app.handle()));
            }
            {
                use tauri::Manager;
                let updater = updater::Updater::new(app);
                app.manage(updater);
            }
            // The window starts hidden (tauri.conf.json): shown unless Plume starts into the
            // tray (at login, or after an update installed from the tray).
            #[cfg(desktop)]
            {
                use tauri::Manager;
                let hidden = main_app && tray::start_hidden(app.handle());
                if let Some(w) = app.get_webview_window("main") {
                    window_fit::fit_to_screen(&w);
                    if !hidden {
                        let _ = w.show();
                    }
                }
                if main_app {
                    if let Err(e) = tray::setup(app) {
                        eprintln!("plume: no tray icon: {e}");
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.show();
                        }
                    }
                }
            }
            // The short-lived `--play` screen must not install or remove anything.
            if commands::get_launch_args().play.is_none() {
                remote::spawn(app.handle().clone());
                // Installs the app was closed in the middle of carry on where they stopped.
                tauri::async_runtime::spawn(commands::resume_interrupted(app.handle().clone()));
                updater::spawn(app.handle().clone());
                // Pre-download `umu-run` on Linux so the first Windows game does not hit a missing launcher.
                #[cfg(target_os = "linux")]
                {
                    let handle = app.handle().clone();
                    tauri::async_runtime::spawn(async move {
                        use tauri::Manager;
                        if let Ok(plume) = handle.state::<state::AppState>().plume() {
                            if let Err(e) = plume.ensure_umu().await {
                                eprintln!("plume: background umu-launcher setup failed: {e}");
                            }
                        }
                    });
                }
            } else {
                updater::hold_play_lock(app.handle());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_config,
            commands::save_config,
            commands::test_connection,
            commands::server_info,
            commands::list_games,
            commands::game,
            commands::install,
            commands::verify,
            commands::active_installs,
            commands::uninstall,
            commands::play,
            commands::sync_saves,
            commands::save_history,
            commands::restore_save,
            commands::art,
            commands::art_options,
            commands::art_choose,
            commands::art_upload,
            commands::art_reset,
            commands::playtime,
            commands::achievements,
            commands::achievement_icon,
            commands::metadata_search,
            commands::metadata_match,
            commands::metadata_refresh,
            commands::save_paths,
            commands::steam_status,
            commands::steam_add_shortcuts,
            commands::steam_remove_shortcuts,
            commands::get_launch_args,
            commands::exit_app,
            commands::wishlist,
            commands::wishlist_add,
            commands::save_only_add,
            commands::save_only_remove,
            commands::wishlist_remove,
            commands::discover_home,
            commands::discover_browse,
            commands::discover_categories,
            commands::discover_item,
            commands::discover_wishlist,
            commands::discover_feedback_set,
            commands::discover_feedback_clear,
            commands::launch_candidates,
            commands::pin_launch,
            commands::unpin_launch,
            commands::open_url,
            commands::scan_library,
            commands::devices,
            commands::send_device_command,
            commands::cancel_device_command,
            commands::forget_device,
            commands::resolve_sync_prompt,
            commands::platform_info,
            commands::android_status,
            commands::save_reach,
            commands::android_request_storage,
            commands::android_request_install_permission,
            commands::android_prepare_runtime,
            commands::android_open_runtime_settings,
            commands::android_send_runtime_log,
            updater::app_update_state,
            updater::app_update_check,
            updater::app_update_install,
            updater::app_update_set_mode,
            #[cfg(desktop)]
            tray::autostart_enabled,
            #[cfg(desktop)]
            tray::set_autostart,
            #[cfg(desktop)]
            tray::auto_sync_status,
            #[cfg(desktop)]
            tray::auto_sync_now,
        ])
        .build(tauri::generate_context!())
        .expect("error while running Plume")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                updater::on_exit(app);
            }
        });
}
