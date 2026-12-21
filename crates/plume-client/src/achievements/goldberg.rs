//! Finds and reads the files of a Goldberg-style Steam API implementation (Goldberg, gbe_fork)
//! the user set up themselves. Plume never installs, downloads or changes the emulator: it only
//! reads its definitions and progress files, and adds unlocks from other devices to the
//! progress file before a launch.
//!
//! Everything is found automatically, using the same rules as the emulator:
//! * the library directory: any directory of the install that holds `steam_settings/` next to
//!   a `steam_api`/`steamclient` library (found on disk, so a setup added after install counts);
//! * the app id: `steam_settings/steam_appid.txt`, `steam_appid.txt` next to the library or in
//!   the install root, then `SteamAppId`/`SteamGameId`;
//! * the save base: `GseSavePath`, `[user::saves] local_save_path` in any
//!   `steam_settings/configs.*.ini`, the original Goldberg's `local_save.txt`, then
//!   `%APPDATA%` (inside the Wine prefix under Proton) or `$XDG_DATA_HOME`/`~/.local/share`,
//!   with the configured `saves_folder_name` or either default folder name.
//!
//! When the app id is unknown, every `<base>/<folder>/<n>/achievements.json` whose keys all
//! belong to the game's definitions is used.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use plume_core::achievements::goldberg::{
    ini_value, merge_progress, parse_definitions, parse_progress, parse_stat_definitions,
    SAVE_FOLDER_NAMES,
};
use plume_core::achievements::{
    detect_sdk, AchievementDef, AchievementSchema, AchievementUnlock, SchemaOrigin, StatDef,
};
use plume_core::savepath::PathContext;

/// Stop walking an install after this many entries (pathological trees).
const WALK_LIMIT: usize = 200_000;
const WALK_DEPTH: usize = 8;

const STEAM_LIB_NAMES: &[&str] = &[
    "steam_api.dll",
    "steam_api64.dll",
    "libsteam_api.so",
    "libsteam_api.dylib",
    "steamclient.dll",
    "steamclient64.dll",
    "steamclient.so",
];

/// One emulator setup inside an install.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Site {
    /// Absolute directory of the Steam API library.
    pub lib_dir: PathBuf,
    /// The same, game-relative (`/`-separated, empty for the root).
    pub rel_dir: String,
    pub appid: Option<String>,
    pub defs: Vec<AchievementDef>,
    pub stats: Vec<StatDef>,
    /// Progress files, most likely first. Not all exist.
    pub progress: Vec<PathBuf>,
}

impl Site {
    /// Definitions as a schema (origin `Client`: found on this device).
    pub fn schema(&self) -> AchievementSchema {
        AchievementSchema {
            origin: SchemaOrigin::Client,
            achievements: self.defs.clone(),
            stats: self.stats.clone(),
        }
    }

    fn defined(&self, key: &str) -> bool {
        self.defs.iter().any(|d| d.key == key)
    }
}

/// Game-relative, `/`-separated paths of Steam API libraries and `steam_settings` files.
fn walk_relevant(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), String::new(), 0usize)];
    let mut seen = 0usize;
    while let Some((dir, rel, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            seen += 1;
            if seen > WALK_LIMIT {
                return out;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            let path = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if depth < WALK_DEPTH {
                    stack.push((e.path(), path, depth + 1));
                }
            } else {
                let lower = name.to_lowercase();
                let in_settings = path
                    .split('/')
                    .any(|s| s.eq_ignore_ascii_case("steam_settings"));
                if STEAM_LIB_NAMES.contains(&lower.as_str()) || in_settings {
                    out.push(path);
                }
            }
        }
    }
    out
}

fn read_trimmed(path: &Path) -> Option<String> {
    let s = std::fs::read_to_string(path).ok()?;
    let s = s.trim_start_matches('\u{feff}').trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// A file in `dir` matched case-insensitively (Linux installs of Windows games vary).
fn child_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    if exact.exists() {
        return Some(exact);
    }
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name))
        .map(|e| e.path())
}

fn digits(s: &str) -> Option<String> {
    let d: String = s
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    (!d.is_empty() && d != "0").then_some(d)
}

fn find_appid(lib_dir: &Path, settings: &Path, install_dir: &Path) -> Option<String> {
    [
        child_ci(settings, "steam_appid.txt"),
        child_ci(lib_dir, "steam_appid.txt"),
        child_ci(install_dir, "steam_appid.txt"),
    ]
    .into_iter()
    .flatten()
    .find_map(|p| read_trimmed(&p).and_then(|s| digits(&s)))
    .or_else(|| {
        ["SteamAppId", "SteamGameId"]
            .iter()
            .find_map(|k| std::env::var(k).ok().and_then(|v| digits(&v)))
    })
}

/// A path from an emulator config or env var, made absolute for this machine. Under Proton,
/// Windows paths map into the prefix (`C:`) or the host (`Z:`).
fn host_path(raw: &str, rel_base: &Path, pctx: &PathContext) -> Option<PathBuf> {
    let raw = raw.trim().trim_matches('"');
    if raw.is_empty() {
        return None;
    }
    let bytes = raw.as_bytes();
    let drive = bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic();
    if drive {
        let rest = raw[2..].replace('\\', "/");
        let rest = rest.trim_start_matches('/');
        if cfg!(windows) && pctx.wine_prefix.is_none() {
            return Some(PathBuf::from(raw));
        }
        let prefix = pctx.wine_prefix.as_ref()?;
        let root = match bytes[0].to_ascii_lowercase() {
            b'z' => PathBuf::from("/"),
            b'c' => prefix.join("drive_c"),
            _ => return None,
        };
        return Some(root.join(rest));
    }
    let norm = if pctx.wine_prefix.is_some() {
        raw.replace('\\', "/")
    } else {
        raw.to_string()
    };
    let p = PathBuf::from(&norm);
    if p.is_absolute() {
        Some(p)
    } else {
        Some(rel_base.join(p))
    }
}

/// `%APPDATA%` (or its Linux equivalent) as the emulator inside the game sees it.
fn roaming_base(pctx: &PathContext) -> Option<PathBuf> {
    if let Some(prefix) = &pctx.wine_prefix {
        return Some(
            prefix
                .join("drive_c")
                .join("users")
                .join(&pctx.wine_user)
                .join("AppData")
                .join("Roaming"),
        );
    }
    if pctx.windows_native {
        return pctx.win_appdata.clone();
    }
    pctx.xdg_data
        .clone()
        .or_else(|| Some(pctx.home.join(".local/share")))
}

/// Every `configs.*.ini` in `steam_settings`, concatenated (the emulator merges them).
fn settings_ini(settings: &Path) -> String {
    let mut out = String::new();
    if let Ok(rd) = std::fs::read_dir(settings) {
        let mut files: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().to_lowercase())
                    .is_some_and(|n| n.starts_with("configs.") && n.ends_with(".ini"))
            })
            .collect();
        files.sort();
        for f in files {
            if let Ok(s) = std::fs::read_to_string(&f) {
                out.push_str(&s);
                out.push('\n');
            }
        }
    }
    out
}

/// Directories that hold `<appid>/achievements.json`, most likely first.
fn save_bases(lib_dir: &Path, settings: &Path, pctx: &PathContext) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let ini = settings_ini(settings);
    let native_env = std::env::var("GseSavePath").ok().filter(|v| !v.is_empty());
    if let Some(p) = native_env.and_then(|v| host_path(&v, lib_dir, pctx)) {
        out.push(p);
    }
    if let Some(p) =
        ini_value(&ini, "user::saves", "local_save_path").and_then(|v| host_path(&v, lib_dir, pctx))
    {
        out.push(p);
    }
    for f in [
        child_ci(lib_dir, "local_save.txt"),
        child_ci(settings, "local_save.txt"),
    ]
    .into_iter()
    .flatten()
    {
        let name = std::fs::read_to_string(&f).unwrap_or_default();
        let name = name.trim_start_matches('\u{feff}').trim();
        out.push(if name.is_empty() {
            lib_dir.to_path_buf()
        } else {
            host_path(name, lib_dir, pctx).unwrap_or_else(|| lib_dir.join(name))
        });
    }
    if let Some(roaming) = roaming_base(pctx) {
        let mut names: Vec<String> = Vec::new();
        if let Some(n) = ini_value(&ini, "user::saves", "saves_folder_name") {
            names.push(n);
        }
        names.extend(SAVE_FOLDER_NAMES.iter().map(|s| s.to_string()));
        for n in names {
            let p = roaming.join(n);
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// Progress files for an unknown app id: numeric folders whose unlocked keys are all defined.
fn guess_progress(bases: &[PathBuf], defs: &[AchievementDef]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for b in bases {
        let Ok(rd) = std::fs::read_dir(b) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if digits(&name).as_deref() != Some(name.as_str()) {
                continue;
            }
            let f = e.path().join("achievements.json");
            let Ok(bytes) = std::fs::read(&f) else {
                continue;
            };
            let Ok(keys) = serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(
                strip_bom(&bytes),
            ) else {
                continue;
            };
            if !keys.is_empty() && keys.keys().all(|k| defs.iter().any(|d| &d.key == k)) {
                out.push(f);
            }
        }
    }
    out
}

fn strip_bom(b: &[u8]) -> &[u8] {
    b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b)
}

fn safe_rel(rel: &str) -> bool {
    Path::new(rel)
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
}

/// Find every emulator setup with achievement definitions in an install. Blocking (walks the
/// install directory).
pub(crate) fn locate(install_dir: &Path, pctx: &PathContext) -> Vec<Site> {
    let paths = walk_relevant(install_dir);
    let det = detect_sdk(paths.iter().map(String::as_str));
    let mut sites = Vec::new();
    for rel in det.goldberg_dirs {
        if !safe_rel(&rel) {
            continue;
        }
        let lib_dir = install_dir.join(&rel);
        let Some(settings) = child_ci(&lib_dir, "steam_settings") else {
            continue;
        };
        let settings_rel = if rel.is_empty() {
            "steam_settings".to_string()
        } else {
            format!("{rel}/steam_settings")
        };
        let Some(defs) = child_ci(&settings, "achievements.json")
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| parse_definitions(&b, &settings_rel).ok())
            .filter(|d| !d.is_empty())
        else {
            continue; // no achievements configured: the emulator records nothing
        };
        let stats = child_ci(&settings, "stats.json")
            .or_else(|| child_ci(&settings, "stats.txt"))
            .and_then(|p| std::fs::read(p).ok())
            .map(|b| parse_stat_definitions(&b))
            .unwrap_or_default();
        let appid = find_appid(&lib_dir, &settings, install_dir);
        let bases = save_bases(&lib_dir, &settings, pctx);
        let progress = match &appid {
            Some(id) => bases
                .iter()
                .map(|b| b.join(id).join("achievements.json"))
                .collect(),
            None => guess_progress(&bases, &defs),
        };
        sites.push(Site {
            lib_dir,
            rel_dir: rel,
            appid,
            defs,
            stats,
            progress,
        });
    }
    sites
}

fn mtime_secs(p: &Path) -> Option<i64> {
    let m = std::fs::metadata(p).ok()?.modified().ok()?;
    Some(
        m.duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64),
    )
}

/// Modification times of the progress files (to notice writes cheaply while the game runs).
pub(crate) fn fingerprint(sites: &[Site]) -> Vec<Option<SystemTime>> {
    sites
        .iter()
        .flat_map(|s| s.progress.iter())
        .map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
        .collect()
}

/// Union of the unlocks in every existing progress file (earliest time wins). Unknown times
/// fall back to the file's modification time.
pub(crate) fn read_unlocks(sites: &[Site]) -> Vec<AchievementUnlock> {
    let mut out: Vec<AchievementUnlock> = Vec::new();
    for s in sites {
        for p in &s.progress {
            let Ok(bytes) = std::fs::read(p) else {
                continue;
            };
            let fallback = mtime_secs(p).unwrap_or_else(|| chrono::Utc::now().timestamp());
            match parse_progress(&bytes, fallback) {
                Ok(list) => {
                    for u in list.into_iter().filter(|u| s.defined(&u.key)) {
                        match out.iter_mut().find(|o| o.key == u.key) {
                            Some(o) => o.unlocked_at = earliest(o.unlocked_at, u.unlocked_at),
                            None => out.push(u),
                        }
                    }
                }
                Err(e) => tracing::debug!("{}: {e}", p.display()),
            }
        }
    }
    out.sort_by(|a, b| a.key.cmp(&b.key));
    out
}

fn earliest(a: i64, b: i64) -> i64 {
    match (a > 0, b > 0) {
        (true, true) => a.min(b),
        (true, false) => a,
        _ => b,
    }
}

/// Add unlocks from other devices to the progress file the emulator will read: the first
/// existing one, or the most likely one when none exists yet. Returns the files written.
pub(crate) fn write_unlocks(sites: &[Site], unlocks: &[AchievementUnlock]) -> Vec<PathBuf> {
    let mut written = Vec::new();
    if unlocks.is_empty() {
        return written;
    }
    for s in sites {
        let target = s
            .progress
            .iter()
            .find(|p| p.exists())
            .or_else(|| s.appid.as_ref().and(s.progress.first()));
        let Some(target) = target else { continue };
        let existing = std::fs::read(target).ok();
        match merge_progress(existing.as_deref(), unlocks, Some(&s.defs)) {
            Ok(Some(bytes)) => {
                if let Err(e) = write_atomic(target, &bytes) {
                    tracing::warn!("cannot update {}: {e}", target.display());
                } else {
                    written.push(target.clone());
                }
            }
            Ok(None) => {}
            Err(e) => tracing::warn!("not touching {}: {e}", target.display()),
        }
    }
    written
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.plume-tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

/// Keys unlocked in `now` but not in `before`.
pub(crate) fn new_keys(before: &BTreeSet<String>, now: &[AchievementUnlock]) -> Vec<String> {
    now.iter()
        .filter(|u| !before.contains(&u.key))
        .map(|u| u.key.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &Path, s: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    }

    const DEFS: &str = r#"[{"name":"ACH_WIN","displayName":"Win","description":"","hidden":"0",
        "icon":"img/win.jpg","icongray":"img/win_g.jpg"},{"name":"ACH_LOSE","displayName":"Lose"}]"#;

    fn ctx(root: &Path) -> PathContext {
        let mut c = PathContext::native(root.join("game"), root.join("home"));
        c.windows_native = false;
        c.xdg_data = Some(root.join("home/.local/share"));
        c
    }

    #[test]
    fn locates_settings_appid_and_xdg_progress() {
        let t = tempfile::tempdir().unwrap();
        let game = t.path().join("game");
        write(&game.join("bin/steam_api64.dll"), "x");
        write(&game.join("bin/steam_settings/achievements.json"), DEFS);
        write(&game.join("bin/steam_settings/steam_appid.txt"), "480\n");
        let sites = locate(&game, &ctx(t.path()));
        assert_eq!(sites.len(), 1);
        let s = &sites[0];
        assert_eq!(s.rel_dir, "bin");
        assert_eq!(s.appid.as_deref(), Some("480"));
        assert_eq!(s.defs.len(), 2);
        assert_eq!(
            s.defs[0].icon.as_deref(),
            Some("bin/steam_settings/img/win.jpg")
        );
        assert_eq!(
            s.progress[0],
            t.path()
                .join("home/.local/share/GSE Saves/480/achievements.json")
        );

        // Nothing yet: unlocks from the server create the most likely file.
        assert!(read_unlocks(&sites).is_empty());
        let server = vec![
            AchievementUnlock {
                key: "ACH_WIN".into(),
                unlocked_at: 1_700_000_000,
            },
            AchievementUnlock {
                key: "NOT_DEFINED".into(),
                unlocked_at: 1,
            },
        ];
        let w = write_unlocks(&sites, &server);
        assert_eq!(w, vec![s.progress[0].clone()]);
        let back = read_unlocks(&sites);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].unlocked_at, 1_700_000_000);
        // Writing again changes nothing.
        assert!(write_unlocks(&sites, &server).is_empty());
    }

    #[test]
    fn local_save_path_and_original_goldberg_folder() {
        let t = tempfile::tempdir().unwrap();
        let game = t.path().join("game");
        write(&game.join("steam_api.dll"), "x");
        write(&game.join("steam_settings/achievements.json"), DEFS);
        write(&game.join("steam_appid.txt"), "70");
        write(
            &game.join("steam_settings/configs.user.ini"),
            "[user::saves]\nlocal_save_path=./saves\nsaves_folder_name=Mine\n",
        );
        let sites = locate(&game, &ctx(t.path()));
        let s = &sites[0];
        assert_eq!(s.progress[0], game.join("./saves/70/achievements.json"));
        assert_eq!(
            s.progress[1],
            t.path().join("home/.local/share/Mine/70/achievements.json")
        );
        assert!(s.progress.contains(
            &t.path()
                .join("home/.local/share/Goldberg SteamEmu Saves/70/achievements.json")
        ));

        // An existing file in a later candidate is read and written.
        let orig = t
            .path()
            .join("home/.local/share/Goldberg SteamEmu Saves/70/achievements.json");
        write(
            &orig,
            r#"{"ACH_LOSE":{"earned":true,"earned_time":0},"ACH_WIN":{"earned":false,"earned_time":0}}"#,
        );
        let u = read_unlocks(&sites);
        assert_eq!(u.len(), 1);
        assert_eq!(u[0].key, "ACH_LOSE");
        assert!(u[0].unlocked_at > 0, "unknown time falls back to mtime");
        let w = write_unlocks(
            &sites,
            &[AchievementUnlock {
                key: "ACH_WIN".into(),
                unlocked_at: 5,
            }],
        );
        assert_eq!(w, vec![orig.clone()]);
        assert_eq!(read_unlocks(&sites).len(), 2);
    }

    #[test]
    fn proton_prefix_and_unknown_appid() {
        let t = tempfile::tempdir().unwrap();
        let game = t.path().join("game");
        write(&game.join("Steam_Api64.DLL"), "x");
        write(&game.join("steam_settings/achievements.json"), DEFS);
        let prefix = t.path().join("prefix");
        let pctx = PathContext::wine(game.clone(), t.path().join("home"), prefix.clone());
        let saves = prefix.join("drive_c/users/steamuser/AppData/Roaming/GSE Saves");
        write(
            &saves.join("123/achievements.json"),
            r#"{"ACH_WIN":{"earned":true,"earned_time":1650000000}}"#,
        );
        write(
            &saves.join("999/achievements.json"),
            r#"{"OTHER_GAME":{"earned":true,"earned_time":1}}"#,
        );
        let sites = locate(&game, &pctx);
        assert_eq!(sites.len(), 1);
        assert_eq!(sites[0].appid, None);
        assert_eq!(sites[0].progress, vec![saves.join("123/achievements.json")]);
        assert_eq!(read_unlocks(&sites)[0].unlocked_at, 1_650_000_000);
    }

    #[test]
    fn windows_paths_under_proton() {
        let t = tempfile::tempdir().unwrap();
        let prefix = t.path().join("pfx");
        let pctx = PathContext::wine(t.path().join("g"), t.path().join("h"), prefix.clone());
        assert_eq!(
            host_path(r"Z:\home\me\saves", Path::new("/x"), &pctx),
            Some(PathBuf::from("/home/me/saves"))
        );
        assert_eq!(
            host_path(r"C:\saves", Path::new("/x"), &pctx),
            Some(prefix.join("drive_c/saves"))
        );
        assert_eq!(
            host_path(r"saves\here", Path::new("/x"), &pctx),
            Some(PathBuf::from("/x/saves/here"))
        );
        assert_eq!(host_path(r"D:\nope", Path::new("/x"), &pctx), None);
    }

    #[test]
    fn steam_only_and_settings_without_definitions_are_ignored() {
        let t = tempfile::tempdir().unwrap();
        let game = t.path().join("game");
        write(&game.join("steam_api64.dll"), "x");
        assert!(locate(&game, &ctx(t.path())).is_empty());
        write(&game.join("steam_settings/steam_appid.txt"), "480");
        assert!(locate(&game, &ctx(t.path())).is_empty());
    }
}
