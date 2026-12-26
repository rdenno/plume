//! Resolving save roots, the optional local Ludusavi fallback and local save backups.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use plume_core::api::{DetectedSavePaths, SavePathSet, SavePathSource};
use plume_core::bundle::SaveRoot;
use plume_core::meta::{GameMeta, Platform};
use plume_core::savepath::{resolve_roots, templates_for, LudusaviGame, PathContext};

use crate::config::Config;
use crate::error::{Error, Result};
use crate::launch::RunMode;

/// Backups older than this are deleted.
pub(crate) const BACKUP_RETENTION: Duration = Duration::from_secs(30 * 24 * 3600);

pub(crate) type LudusaviIndex = BTreeMap<String, LudusaviGame>;

/// Parse a Ludusavi `manifest.yaml`.
pub(crate) fn load_ludusavi(path: &Path) -> Result<LudusaviIndex> {
    let text = std::fs::read_to_string(path).map_err(|e| Error::io(path, e))?;
    serde_yaml::from_str(&text)
        .map_err(|e| Error::Config(format!("invalid Ludusavi manifest {}: {e}", path.display())))
}

/// Find the Ludusavi entry for a game: `saves.ludusavi`, then the title, then Steam app id.
pub(crate) fn find_ludusavi<'a>(
    index: &'a LudusaviIndex,
    meta: &GameMeta,
    title: &str,
) -> Option<&'a LudusaviGame> {
    if let Some(name) = &meta.saves.ludusavi {
        if let Some(g) = index.get(name) {
            return Some(g);
        }
    }
    if let Some(g) = index.get(title) {
        return Some(g);
    }
    let appid = meta.steam_appid?;
    index
        .values()
        .find(|g| g.steam.as_ref().and_then(|s| s.id) == Some(appid))
}

pub(crate) fn mode_platform(mode: RunMode) -> Platform {
    match mode {
        RunMode::Proton => Platform::Windows,
        RunMode::Native(p) => p,
    }
}

/// Expansion context for a game on this machine. Windows builds under Proton resolve inside
/// the game's prefix; native builds use real known folders. When `home_override` is set
/// (tests, sandboxes) the XDG folders derive from it instead of the environment.
pub(crate) fn path_context(
    cfg: &Config,
    game_id: &str,
    install_dir: &Path,
    mode: RunMode,
) -> PathContext {
    let home = cfg.home_dir();
    match mode {
        RunMode::Proton => PathContext::wine(
            install_dir.to_path_buf(),
            home,
            cfg.prefixes_dir.join(game_id),
        ),
        RunMode::Native(_) => {
            let mut ctx = PathContext::native(install_dir.to_path_buf(), home.clone());
            if cfg.home_override.is_some() {
                ctx.xdg_data = Some(home.join(".local/share"));
                ctx.xdg_config = Some(home.join(".config"));
            } else if cfg!(windows) {
                // The real Documents folder (Windows' known folder): OneDrive's folder backup
                // moves it, and games save there, not in `<home>/Documents`.
                ctx.win_documents = dirs::document_dir().filter(|d| *d != home.join("Documents"));
            }
            ctx
        }
    }
}

/// The server's save path set, completed with templates this device detected itself for
/// platforms the server has none for yet.
pub(crate) fn merged_server_set(
    server: Option<&SavePathSet>,
    detected: &[DetectedSavePaths],
) -> SavePathSet {
    let mut set = server.cloned().unwrap_or_default();
    for d in detected {
        let slot = match d.platform {
            Platform::Windows => &mut set.windows,
            Platform::Linux => &mut set.linux,
            Platform::Macos => &mut set.macos,
        };
        if slot.is_empty() && !d.templates.is_empty() {
            *slot = d.templates.clone();
            if set.source == SavePathSource::None {
                set.source = SavePathSource::Detected;
            }
        }
    }
    set
}

/// Where the effective templates for `platform` come from.
pub(crate) fn template_source(
    meta: &GameMeta,
    set: &SavePathSet,
    platform: Platform,
    used_local_ludusavi: bool,
) -> SavePathSource {
    if meta.saves.disabled {
        return SavePathSource::None;
    }
    if !templates_for(meta, platform, None).is_empty() {
        return SavePathSource::Manifest;
    }
    if !set.for_platform(platform).is_empty() {
        return match set.source {
            SavePathSource::None => SavePathSource::Detected,
            s => s,
        };
    }
    if used_local_ludusavi {
        SavePathSource::Ludusavi
    } else {
        SavePathSource::None
    }
}

/// Resolve the save roots of a game for this machine from `plume.toml` and an optional
/// local Ludusavi entry only (no server-provided paths; see [`effective_templates`]).
pub fn resolve_save_roots(
    cfg: &Config,
    game_id: &str,
    meta: &GameMeta,
    install_dir: &Path,
    mode: RunMode,
    ludusavi: Option<&LudusaviGame>,
) -> Vec<SaveRoot> {
    let ctx = path_context(cfg, game_id, install_dir, mode);
    let templates = templates_for(meta, mode_platform(mode), ludusavi);
    resolve_roots(&ctx, &templates)
}

/// Directory holding local save backups of a game.
pub(crate) fn backup_dir(cfg: &Config, game_id: &str) -> PathBuf {
    cfg.data_dir.join("save-backups").join(game_id)
}

/// Write `bytes` to `<backup dir>/<timestamp>-<rev8>.tar.zst`.
pub(crate) fn write_backup(
    cfg: &Config,
    game_id: &str,
    revision: &str,
    bytes: &[u8],
) -> Result<PathBuf> {
    let dir = backup_dir(cfg, game_id);
    std::fs::create_dir_all(&dir).map_err(|e| Error::io(&dir, e))?;
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%S");
    let rev8: String = revision.chars().take(8).collect();
    let path = dir.join(format!("{stamp}-{rev8}.tar.zst"));
    std::fs::write(&path, bytes).map_err(|e| Error::io(&path, e))?;
    Ok(path)
}

/// Delete backups older than `max_age`. Best effort.
pub(crate) fn prune_backups(dir: &Path, max_age: Duration) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in rd.flatten() {
        let path = entry.path();
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age > max_age);
        if old && path.extension().is_some_and(|e| e == "zst") {
            let _ = std::fs::remove_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(toml: &str) -> GameMeta {
        GameMeta::parse(toml).unwrap()
    }

    fn cfg(home: &Path) -> Config {
        Config {
            prefixes_dir: "/pfx".into(),
            home_override: Some(home.to_path_buf()),
            ..Config::default()
        }
    }

    #[test]
    fn proton_resolves_inside_prefix() {
        let m = meta("[saves]\nwindows = [\"<winAppData>/Foo/Saves\", \"<base>/slot.sav\"]\n");
        let roots = resolve_save_roots(
            &cfg(Path::new("/home/u")),
            "foo",
            &m,
            Path::new("/lib/foo"),
            RunMode::Proton,
            None,
        );
        assert_eq!(roots.len(), 2);
        assert_eq!(
            roots[0].base,
            PathBuf::from("/pfx/foo/drive_c/users/steamuser/AppData/Roaming/Foo/Saves")
        );
    }

    #[test]
    fn native_linux_uses_home_override_and_linux_templates() {
        let m = meta(
            "[saves]\nlinux = [\"<home>/.foo/saves\"]\nwindows = [\"<winAppData>/ignored\"]\n",
        );
        let roots = resolve_save_roots(
            &cfg(Path::new("/home/u")),
            "foo",
            &m,
            Path::new("/lib/foo"),
            RunMode::Native(Platform::Linux),
            None,
        );
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].base, PathBuf::from("/home/u/.foo/saves"));
    }

    #[test]
    fn disabled_or_empty_yields_no_roots() {
        let m = meta("[saves]\ndisabled = true\nlinux = [\"<home>/x\"]\n");
        let c = cfg(Path::new("/h"));
        assert!(resolve_save_roots(
            &c,
            "g",
            &m,
            Path::new("/l"),
            RunMode::Native(Platform::Linux),
            None
        )
        .is_empty());
    }

    #[test]
    fn ludusavi_lookup_and_fallback_templates() {
        let yaml = r#"
Celeste:
  files:
    "<winAppData>/Celeste/Saves":
      tags: [save]
  steam:
    id: 504230
Other Title:
  files: {}
"#;
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("manifest.yaml");
        std::fs::write(&p, yaml).unwrap();
        let idx = load_ludusavi(&p).unwrap();
        let m = meta("steam_appid = 504230\n");
        assert!(find_ludusavi(&idx, &m, "Celeste").is_some());
        assert!(find_ludusavi(&idx, &m, "Something else").is_some()); // by appid
        assert!(find_ludusavi(&idx, &meta(""), "Something else").is_none());
        let g = find_ludusavi(&idx, &m, "Celeste");
        let roots = resolve_save_roots(
            &cfg(Path::new("/h")),
            "celeste",
            &m,
            Path::new("/l/celeste"),
            RunMode::Proton,
            g,
        );
        assert_eq!(roots.len(), 1);
        assert!(roots[0].base.ends_with("AppData/Roaming/Celeste/Saves"));
    }

    #[test]
    fn merged_set_fills_missing_platforms_from_detected() {
        let det = vec![DetectedSavePaths {
            platform: Platform::Windows,
            templates: vec!["<winAppData>/Foo".into()],
        }];
        let s = merged_server_set(None, &det);
        assert_eq!(s.windows, vec!["<winAppData>/Foo".to_string()]);
        assert_eq!(s.source, SavePathSource::Detected);
        // the server's own set wins
        let server = SavePathSet {
            source: SavePathSource::Ludusavi,
            windows: vec!["<winAppData>/Real".into()],
            ..Default::default()
        };
        let s = merged_server_set(Some(&server), &det);
        assert_eq!(s.windows, vec!["<winAppData>/Real".to_string()]);
        assert_eq!(s.source, SavePathSource::Ludusavi);
        assert_eq!(
            template_source(&meta(""), &s, Platform::Windows, false),
            SavePathSource::Ludusavi
        );
        assert_eq!(
            template_source(&meta(""), &s, Platform::Linux, false),
            SavePathSource::None
        );
        assert_eq!(
            template_source(
                &meta("[saves]\nlinux=[\"<home>/x\"]"),
                &s,
                Platform::Linux,
                false
            ),
            SavePathSource::Manifest
        );
    }

    #[cfg(unix)]
    #[test]
    fn native_context_uses_home_override_for_xdg() {
        let c = cfg(Path::new("/home/u"));
        let ctx = path_context(&c, "g", Path::new("/l/g"), RunMode::Native(Platform::Linux));
        assert_eq!(ctx.xdg_data, Some(PathBuf::from("/home/u/.local/share")));
        assert_eq!(ctx.xdg_config, Some(PathBuf::from("/home/u/.config")));
    }

    #[test]
    fn backups_are_written_and_pruned() {
        let dir = tempfile::tempdir().unwrap();
        let c = Config {
            data_dir: dir.path().to_path_buf(),
            ..Config::default()
        };
        let p = write_backup(&c, "g", "abcdef0123456789", b"data").unwrap();
        assert!(p
            .file_name()
            .unwrap()
            .to_string_lossy()
            .ends_with("-abcdef01.tar.zst"));
        prune_backups(&backup_dir(&c, "g"), BACKUP_RETENTION);
        assert!(p.exists());
        prune_backups(&backup_dir(&c, "g"), Duration::ZERO);
        std::thread::sleep(Duration::from_millis(20));
        prune_backups(&backup_dir(&c, "g"), Duration::ZERO);
        assert!(!p.exists());
    }
}
