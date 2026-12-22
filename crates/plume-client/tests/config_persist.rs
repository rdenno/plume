//! A client opened from a config file writes settings changes back to it. The desktop app
//! relies on this: Settings (server URL, access token) must survive a restart or an update.

use plume_client::{Config, Plume};

#[test]
fn set_config_writes_back_to_the_opened_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    Config {
        library_dir: dir.path().join("games"),
        prefixes_dir: dir.path().join("prefixes"),
        data_dir: dir.path().join("data"),
        ..Config::default()
    }
    .save_to(&path)
    .unwrap();

    let plume = Plume::open(&path).unwrap();
    let mut cfg = plume.config();
    cfg.server_url = "http://plume.example:7878".into();
    cfg.token = Some("secret-token".into());
    plume.set_config(cfg).unwrap();
    drop(plume);

    let reopened = Plume::open(&path).unwrap().config();
    assert_eq!(reopened.token.as_deref(), Some("secret-token"));
    assert_eq!(reopened.server_url, "http://plume.example:7878");
}

#[test]
fn a_client_without_a_file_keeps_changes_in_memory_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let base = Config {
        library_dir: dir.path().join("games"),
        prefixes_dir: dir.path().join("prefixes"),
        data_dir: dir.path().join("data"),
        ..Config::default()
    };
    base.save_to(&path).unwrap();

    let plume = Plume::new(base).unwrap();
    let mut cfg = plume.config();
    cfg.token = Some("secret-token".into());
    plume.set_config(cfg).unwrap();

    assert!(Config::load_from(&path).unwrap().token.is_none());
}
