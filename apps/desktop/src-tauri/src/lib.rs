//! Plume desktop launcher: Tauri shell around the `plume-client` library.

mod commands;
mod remote;
mod state;
mod sync_ui;

pub fn run() {
    tauri::Builder::default()
        .manage(state::AppState::load())
        .setup(|app| {
            // The short-lived `--play` screen must not install or remove anything.
            if commands::get_launch_args().play.is_none() {
                remote::spawn(app.handle().clone());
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
            commands::uninstall,
            commands::play,
            commands::sync_saves,
            commands::save_history,
            commands::art,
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
            commands::wishlist_remove,
            commands::discover_home,
            commands::discover_browse,
            commands::discover_categories,
            commands::discover_item,
            commands::discover_wishlist,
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
        ])
        .run(tauri::generate_context!())
        .expect("error while running Plume");
}
