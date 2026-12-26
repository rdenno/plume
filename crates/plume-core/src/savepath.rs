//! Save path templates (Ludusavi placeholder syntax) and their resolution to
//! [`SaveRoot`]s on this machine, natively or inside a Wine/Proton prefix.
//!
//! Supported placeholders: `<base>`, `<root>`, `<game>`, `<home>`, `<storeUserId>`,
//! `<winAppData>`, `<winLocalAppData>`, `<winLocalAppDataLow>`, `<winDocuments>`,
//! `<winPublic>`, `<winProgramData>`, `<winDir>`, `<xdgData>`, `<xdgConfig>`.
//! Templates containing other placeholders (e.g. `<regHkcu>`) are ignored.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::bundle::{alias_for, SaveRoot};
use crate::meta::{GameMeta, Platform};

/// User name Proton uses inside prefixes.
pub const PROTON_USER: &str = "steamuser";

/// Everything needed to expand placeholders on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathContext {
    /// Game install directory.
    pub base: PathBuf,
    /// User home directory.
    pub home: PathBuf,
    /// When the Windows build runs under Wine/Proton, the prefix directory
    /// (the one containing `drive_c`). Windows placeholders resolve inside it.
    pub wine_prefix: Option<PathBuf>,
    pub wine_user: String,
    /// Native Windows known folders (only used when `windows_native`).
    pub windows_native: bool,
    pub win_appdata: Option<PathBuf>,
    pub win_local_appdata: Option<PathBuf>,
    /// The Documents known folder, when it is not `<home>/Documents`: OneDrive's folder backup
    /// moves it to `<home>/OneDrive/Documents`, and games follow it there.
    #[serde(default)]
    pub win_documents: Option<PathBuf>,
    pub win_public: Option<PathBuf>,
    pub win_program_data: Option<PathBuf>,
    pub win_dir: Option<PathBuf>,
    pub xdg_data: Option<PathBuf>,
    pub xdg_config: Option<PathBuf>,
}

impl PathContext {
    /// Context for running a Windows build under a Wine/Proton prefix.
    pub fn wine(base: PathBuf, home: PathBuf, prefix: PathBuf) -> Self {
        Self {
            base,
            home,
            wine_prefix: Some(prefix),
            wine_user: PROTON_USER.into(),
            windows_native: false,
            win_appdata: None,
            win_local_appdata: None,
            win_documents: None,
            win_public: None,
            win_program_data: None,
            win_dir: None,
            xdg_data: None,
            xdg_config: None,
        }
    }

    /// Context for a native build on the current OS, reading known folders from env.
    pub fn native(base: PathBuf, home: PathBuf) -> Self {
        let env = |k: &str| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        Self {
            base,
            wine_prefix: None,
            wine_user: PROTON_USER.into(),
            windows_native: cfg!(windows),
            win_appdata: env("APPDATA"),
            win_local_appdata: env("LOCALAPPDATA"),
            win_documents: None,
            win_public: env("PUBLIC"),
            win_program_data: env("PROGRAMDATA"),
            win_dir: env("WINDIR"),
            xdg_data: env("XDG_DATA_HOME").or_else(|| Some(home.join(".local/share"))),
            xdg_config: env("XDG_CONFIG_HOME").or_else(|| Some(home.join(".config"))),
            home,
        }
    }

    /// The native Windows Documents folder: the known folder when it was found, else
    /// `<home>/Documents`.
    pub fn documents(&self) -> PathBuf {
        self.win_documents
            .clone()
            .unwrap_or_else(|| self.home.join("Documents"))
    }

    fn wine_user_dir(&self, prefix: &Path) -> PathBuf {
        prefix.join("drive_c").join("users").join(&self.wine_user)
    }

    /// Expand a single placeholder name (without angle brackets).
    fn placeholder(&self, name: &str) -> Option<String> {
        let p = |b: PathBuf| Some(to_slash(&b));
        if let Some(prefix) = &self.wine_prefix {
            let user = self.wine_user_dir(prefix);
            let c = prefix.join("drive_c");
            return match name {
                "base" => p(self.base.clone()),
                "root" => p(self.base.parent().unwrap_or(&self.base).to_path_buf()),
                "game" => self
                    .base
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string()),
                "home" => p(user),
                "storeUserId" => Some("*".into()),
                "winAppData" => p(user.join("AppData/Roaming")),
                "winLocalAppData" => p(user.join("AppData/Local")),
                "winLocalAppDataLow" => p(user.join("AppData/LocalLow")),
                "winDocuments" => p(user.join("Documents")),
                "winPublic" => p(c.join("users/Public")),
                "winProgramData" => p(c.join("ProgramData")),
                "winDir" => p(c.join("windows")),
                _ => None,
            };
        }
        match name {
            "base" => p(self.base.clone()),
            "root" => p(self.base.parent().unwrap_or(&self.base).to_path_buf()),
            "game" => self
                .base
                .file_name()
                .map(|s| s.to_string_lossy().to_string()),
            "home" => p(self.home.clone()),
            "storeUserId" => Some("*".into()),
            "winAppData" if self.windows_native => self
                .win_appdata
                .clone()
                .or_else(|| Some(self.home.join("AppData/Roaming")))
                .and_then(p),
            "winLocalAppData" if self.windows_native => self
                .win_local_appdata
                .clone()
                .or_else(|| Some(self.home.join("AppData/Local")))
                .and_then(p),
            "winLocalAppDataLow" if self.windows_native => p(self.home.join("AppData/LocalLow")),
            "winDocuments" if self.windows_native => p(self.documents()),
            "winPublic" if self.windows_native => self.win_public.clone().and_then(p),
            "winProgramData" if self.windows_native => self.win_program_data.clone().and_then(p),
            "winDir" if self.windows_native => self.win_dir.clone().and_then(p),
            "xdgData" if !self.windows_native => self.xdg_data.clone().and_then(p),
            "xdgConfig" if !self.windows_native => self.xdg_config.clone().and_then(p),
            _ => None,
        }
    }

    /// Expand all placeholders in `template`. Returns `None` if any is unsupported here.
    pub fn expand(&self, template: &str) -> Option<String> {
        let mut out = String::new();
        let mut rest = template.trim();
        while let Some(start) = rest.find('<') {
            out.push_str(&rest[..start]);
            let after = &rest[start + 1..];
            let end = after.find('>')?;
            out.push_str(&self.placeholder(&after[..end])?);
            rest = &after[end + 1..];
        }
        out.push_str(rest);
        Some(out.replace('\\', "/"))
    }

    /// Resolve a template into a [`SaveRoot`]: the longest glob-free directory prefix becomes
    /// `base`, and any remaining components become a glob pattern. A template that names an
    /// existing file becomes its parent directory + an exact pattern.
    pub fn resolve(&self, template: &str) -> Option<SaveRoot> {
        let expanded = self.expand(template)?;
        let alias = alias_for(template);
        let parts: Vec<&str> = expanded.split('/').collect();
        let glob_at = parts.iter().position(|p| p.contains(['*', '?', '[']));
        let (base_parts, pat_parts) = match glob_at {
            Some(i) => (&parts[..i], &parts[i..]),
            None => (&parts[..], &parts[..0]),
        };
        let base = from_slash(&base_parts.join("/"));
        if pat_parts.is_empty() {
            if base.is_file() {
                let name = base.file_name()?.to_string_lossy().to_string();
                return Some(SaveRoot {
                    alias,
                    base: base.parent()?.to_path_buf(),
                    patterns: vec![glob::Pattern::escape(&name)],
                });
            }
            return Some(SaveRoot {
                alias,
                base,
                patterns: vec![],
            });
        }
        let pattern = pat_parts.join("/");
        // A glob naming directories should include everything below them. Without a dot the
        // last part may name either (`saves*` folders, or `Slot_*_*v*save` files): match both.
        let last = pat_parts.last().copied().unwrap_or_default();
        let patterns = if pattern.ends_with("**") || last.contains('.') {
            vec![pattern]
        } else {
            vec![pattern.clone(), format!("{pattern}/**")]
        };
        Some(SaveRoot {
            alias,
            base,
            patterns,
        })
    }
}

fn to_slash(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

fn from_slash(s: &str) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(s.replace('/', "\\"))
    } else {
        PathBuf::from(s)
    }
}

// ---------------------------------------------------------------------------------------
// Ludusavi manifest support
// ---------------------------------------------------------------------------------------

/// One game entry of the Ludusavi manifest (only the fields Plume uses).
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct LudusaviGame {
    pub files: BTreeMap<String, LudusaviFile>,
    #[serde(rename = "installDir")]
    pub install_dir: BTreeMap<String, serde_json::Value>,
    pub steam: Option<LudusaviSteam>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct LudusaviSteam {
    pub id: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct LudusaviFile {
    pub tags: Vec<String>,
    pub when: Vec<LudusaviWhen>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct LudusaviWhen {
    pub os: Option<String>,
    pub store: Option<String>,
}

/// Select save path templates from a Ludusavi entry for a given platform (use
/// `Platform::Windows` for Windows builds running under Proton).
pub fn ludusavi_templates(
    game: &LudusaviGame,
    platform: Platform,
    include_config: bool,
) -> Vec<String> {
    let os = platform.as_str();
    game.files
        .iter()
        // Untagged files count as saves, as in Ludusavi itself, except in the game's own
        // folder (`<base>`, `<root>`), where they tend to be logs or caches.
        .filter(|(path, f)| {
            (f.tags.is_empty() && !path.starts_with("<base>") && !path.starts_with("<root>"))
                || f.tags
                    .iter()
                    .any(|t| t == "save" || (include_config && t == "config"))
        })
        .filter(|(_, f)| {
            f.when.is_empty()
                || f.when.iter().any(|w| match &w.os {
                    None => true,
                    Some(o) => o == os,
                })
        })
        .filter(|(path, _)| {
            // Skip templates that are clearly OS-specific to another platform.
            let win_only = path.contains("<win")
                || path.contains("<regHk")
                || path.starts_with("<home>/AppData/");
            let xdg_only = path.contains("<xdg");
            match platform {
                Platform::Windows => !xdg_only,
                _ => !win_only,
            }
        })
        .map(|(p, _)| p.clone())
        .collect()
}

/// Save templates for a game on a platform: explicit `plume.toml` templates take priority,
/// then the Ludusavi entry (if provided).
pub fn templates_for(
    meta: &GameMeta,
    platform: Platform,
    ludusavi: Option<&LudusaviGame>,
) -> Vec<String> {
    if meta.saves.disabled {
        return vec![];
    }
    let explicit = match platform {
        Platform::Windows => &meta.saves.windows,
        Platform::Linux => &meta.saves.linux,
        Platform::Macos => &meta.saves.macos,
    };
    if !explicit.is_empty() {
        return explicit.clone();
    }
    ludusavi
        .map(|g| ludusavi_templates(g, platform, meta.saves.include_config))
        .unwrap_or_default()
}

/// Effective templates for a platform, in priority order: explicit `plume.toml` `[saves]`,
/// then the server-resolved set (Ludusavi match or detected), then a local Ludusavi entry.
pub fn effective_templates(
    meta: &GameMeta,
    server: Option<&crate::api::SavePathSet>,
    platform: Platform,
    ludusavi: Option<&LudusaviGame>,
) -> Vec<String> {
    if meta.saves.disabled {
        return vec![];
    }
    let explicit = templates_for(meta, platform, None);
    if !explicit.is_empty() {
        return explicit;
    }
    if let Some(s) = server {
        let t = s.for_platform(platform);
        if !t.is_empty() {
            return t.to_vec();
        }
    }
    ludusavi
        .map(|g| ludusavi_templates(g, platform, meta.saves.include_config))
        .unwrap_or_default()
}

impl PathContext {
    /// Inverse of [`PathContext::expand`]: turn an absolute path on this machine into a
    /// portable template by replacing the most specific known folder with its placeholder
    /// (e.g. `/pfx/drive_c/users/steamuser/AppData/Roaming/Foo` -> `<winAppData>/Foo`).
    /// Returns `None` if the path is not under any known folder.
    pub fn templatize(&self, path: &Path) -> Option<String> {
        let target = to_slash(path);
        let names: &[&str] = if self.wine_prefix.is_some() {
            &[
                "winAppData",
                "winLocalAppDataLow",
                "winLocalAppData",
                "winDocuments",
                "winPublic",
                "winProgramData",
                "winDir",
                "base",
                "home",
            ]
        } else {
            &[
                "winAppData",
                "winLocalAppDataLow",
                "winLocalAppData",
                "winDocuments",
                "winPublic",
                "winProgramData",
                "winDir",
                "xdgData",
                "xdgConfig",
                "base",
                "home",
            ]
        };
        let mut best: Option<(usize, String)> = None;
        for name in names {
            let Some(prefix) = self.placeholder(name) else {
                continue;
            };
            let prefix = prefix.trim_end_matches('/').to_string();
            if prefix.is_empty() {
                continue;
            }
            let rest = if target == prefix {
                Some("")
            } else {
                target.strip_prefix(&format!("{prefix}/"))
            };
            if let Some(rest) = rest {
                if best.as_ref().is_none_or(|(len, _)| prefix.len() > *len) {
                    let t = if rest.is_empty() {
                        format!("<{name}>")
                    } else {
                        format!("<{name}>/{rest}")
                    };
                    best = Some((prefix.len(), t));
                }
            }
        }
        best.map(|(_, t)| t)
    }
}

/// Resolve templates into roots, de-duplicating aliases.
pub fn resolve_roots(ctx: &PathContext, templates: &[String]) -> Vec<SaveRoot> {
    let mut seen = std::collections::HashSet::new();
    templates
        .iter()
        .filter_map(|t| ctx.resolve(t))
        .filter(|r| seen.insert(r.alias.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wine_expansion() {
        let ctx = PathContext::wine(
            "/games/celeste".into(),
            "/home/u".into(),
            "/pfx/celeste".into(),
        );
        assert_eq!(
            ctx.expand("<winAppData>/Celeste/Saves").unwrap(),
            "/pfx/celeste/drive_c/users/steamuser/AppData/Roaming/Celeste/Saves"
        );
        assert_eq!(ctx.expand("<base>/Saves").unwrap(), "/games/celeste/Saves");
        assert!(ctx.expand("<regHkcu>/x").is_none());
        assert!(ctx.expand("<xdgData>/x").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn native_linux_expansion_and_globs() {
        let mut ctx = PathContext::native("/games/x".into(), "/home/u".into());
        ctx.xdg_data = Some("/home/u/.local/share".into());
        assert_eq!(
            ctx.expand("<xdgData>/Game").unwrap(),
            "/home/u/.local/share/Game"
        );
        assert!(ctx.expand("<winAppData>/x").is_none());

        let r = ctx.resolve("<home>/.game/<storeUserId>/saves").unwrap();
        assert_eq!(r.base, PathBuf::from("/home/u/.game"));
        assert_eq!(r.patterns, ["*/saves", "*/saves/**"]);
        let r = ctx.resolve("<base>/*.sav").unwrap();
        assert_eq!(r.base, PathBuf::from("/games/x"));
        assert_eq!(r.patterns, vec!["*.sav".to_string()]);
    }

    #[test]
    fn templatize_roundtrip() {
        let ctx = PathContext::wine(
            "/games/celeste".into(),
            "/home/u".into(),
            "/pfx/celeste".into(),
        );
        let p = Path::new("/pfx/celeste/drive_c/users/steamuser/AppData/Roaming/Celeste/Saves");
        let t = ctx.templatize(p).unwrap();
        assert_eq!(t, "<winAppData>/Celeste/Saves");
        assert_eq!(ctx.expand(&t).unwrap(), p.to_str().unwrap());
        assert_eq!(
            ctx.templatize(Path::new(
                "/pfx/celeste/drive_c/users/steamuser/AppData/LocalLow/X"
            ))
            .unwrap(),
            "<winLocalAppDataLow>/X"
        );
        assert_eq!(
            ctx.templatize(Path::new("/games/celeste/Saves")).unwrap(),
            "<base>/Saves"
        );
        assert!(ctx.templatize(Path::new("/etc/x")).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn templatize_native() {
        let mut ctx = PathContext::native("/games/x".into(), "/home/u".into());
        ctx.xdg_data = Some("/home/u/.local/share".into());
        ctx.xdg_config = Some("/home/u/.config".into());
        assert_eq!(
            ctx.templatize(Path::new("/home/u/.local/share/Game/s"))
                .unwrap(),
            "<xdgData>/Game/s"
        );
        assert_eq!(
            ctx.templatize(Path::new("/home/u/.game")).unwrap(),
            "<home>/.game"
        );
    }

    #[test]
    fn effective_priority() {
        let mut meta = GameMeta::default();
        let server = crate::api::SavePathSet {
            source: crate::api::SavePathSource::Ludusavi,
            windows: vec!["<winAppData>/S".into()],
            ..Default::default()
        };
        assert_eq!(
            effective_templates(&meta, Some(&server), Platform::Windows, None),
            vec!["<winAppData>/S"]
        );
        assert!(effective_templates(&meta, Some(&server), Platform::Linux, None).is_empty());
        meta.saves.windows = vec!["<base>/x".into()];
        assert_eq!(
            effective_templates(&meta, Some(&server), Platform::Windows, None),
            vec!["<base>/x"]
        );
    }

    #[test]
    fn ludusavi_selection() {
        let yaml = serde_json::json!({
            "files": {
                "<winAppData>/Foo/save": {"tags": ["save"]},
                "<winAppData>/Foo/config.ini": {"tags": ["config"]},
                "<xdgData>/Foo": {"tags": ["save"], "when": [{"os": "linux"}]},
                "<base>/logs": {"tags": []}
            }
        });
        let g: LudusaviGame = serde_json::from_value(yaml).unwrap();
        assert_eq!(
            ludusavi_templates(&g, Platform::Windows, false),
            vec!["<winAppData>/Foo/save"]
        );
        assert_eq!(ludusavi_templates(&g, Platform::Windows, true).len(), 2);
        // Untagged (Everything is Crab): a save, on Windows only for an AppData path.
        let crab: LudusaviGame = serde_json::from_value(serde_json::json!({
            "files": {
                "<home>/AppData/LocalLow/Odd Dreams Digital/Everything is Crab/SyncedData/Steam/**/Slot_*_*v*save":
                    {"when": [{"store": "steam"}]}
            }
        }))
        .unwrap();
        assert_eq!(ludusavi_templates(&crab, Platform::Windows, false).len(), 1);
        assert!(ludusavi_templates(&crab, Platform::Linux, false).is_empty());
        assert_eq!(
            ludusavi_templates(&g, Platform::Linux, false),
            vec!["<xdgData>/Foo"]
        );
    }

    #[test]
    fn documents_follow_a_moved_known_folder() {
        let mut ctx = PathContext::native("C:/Games/x".into(), "C:/Users/u".into());
        ctx.windows_native = true;
        assert_eq!(
            ctx.expand("<winDocuments>/NBGI/DARK SOULS REMASTERED")
                .as_deref(),
            Some("C:/Users/u/Documents/NBGI/DARK SOULS REMASTERED")
        );
        ctx.win_documents = Some("C:/Users/u/OneDrive/Documents".into());
        assert_eq!(
            ctx.expand("<winDocuments>/NBGI/DARK SOULS REMASTERED")
                .as_deref(),
            Some("C:/Users/u/OneDrive/Documents/NBGI/DARK SOULS REMASTERED")
        );
        assert_eq!(
            ctx.templatize(Path::new("C:/Users/u/OneDrive/Documents/My Games/X"))
                .as_deref(),
            Some("<winDocuments>/My Games/X")
        );
    }

    #[test]
    fn a_dotless_glob_matches_files_too() {
        // Everything is Crab: `<home>/.../SyncedData/Steam/**/Slot_*_*v*save` names files.
        let t = tempfile::tempdir().unwrap();
        let steam = t.path().join("Steam");
        for f in [
            "real/Slot_1_Core_v1.save",
            "real/backup/Slot_1_Core_v1.save",
            "real/other.txt",
        ] {
            let p = steam.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
        let ctx = PathContext::native(steam.clone(), t.path().into());
        let r = ctx.resolve("<base>/**/Slot_*_*v*save").unwrap();
        assert_eq!(r.base, steam);
        let files = crate::bundle::collect_save_files(&[r]).unwrap();
        let mut names: Vec<&str> = files.iter().map(|f| f.entry.as_str()).collect();
        names.sort();
        assert_eq!(names.len(), 2, "{names:?}");
        assert!(names.iter().all(|n| n.ends_with("Slot_1_Core_v1.save")));
    }
}
