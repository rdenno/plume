//! Plume desktop launcher: Tauri shell around the `plume-client` library.

mod commands;
mod state;
mod sync_ui;

pub fn run() {
    tauri::Builder::default()
        .manage(state::AppState::load())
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
            commands::cover,
            commands::wishlist,
            commands::wishlist_add,
            commands::wishlist_remove,
            commands::scan_library,
            commands::resolve_sync_prompt,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Plume");
}
