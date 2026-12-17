//! Resolving save roots, Ludusavi lookups and local save backups.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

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

/// Does `plume.toml` need the Ludusavi manifest for this run mode (no explicit templates)?
pub(crate) fn needs_ludusavi(meta: &GameMeta, mode: RunMode) -> bool {
    let explicit = match mode_platform(mode) {
        Platform::Windows => &meta.saves.windows,
        Platform::Linux => &meta.saves.linux,
        Platform::Macos => &meta.saves.macos,
    };
    !meta.saves.disabled && explicit.is_empty()
}

fn mode_platform(mode: RunMode) -> Platform {
    match mode {
        RunMode::Proton => Platform::Windows,
        RunMode::Native(p) => p,
    }
}

/// Resolve the save roots of a game for this machine. Windows builds under Proton resolve
/// inside the game's prefix; native builds use real known folders.
pub fn resolve_save_roots(
    cfg: &Config,
    game_id: &str,
    meta: &GameMeta,
    install_dir: &Path,
    mode: RunMode,
    ludusavi: Option<&LudusaviGame>,
) -> Vec<SaveRoot> {
    let home = cfg.home_dir();
    let platform = mode_platform(mode);
    let ctx = match mode {
        RunMode::Proton => PathContext::wine(
            install_dir.to_path_buf(),
            home,
            cfg.prefixes_dir.join(game_id),
        ),
        RunMode::Native(_) => PathContext::native(install_dir.to_path_buf(), home),
    };
    let templates = templates_for(meta, platform, ludusavi);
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
        assert!(!needs_ludusavi(&m, RunMode::Proton));
        assert!(needs_ludusavi(&meta(""), RunMode::Proton));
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
