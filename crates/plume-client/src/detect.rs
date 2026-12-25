//! Save location detection: the zero-config fallback for games for which neither
//! `plume.toml`, the server's Ludusavi match nor an earlier detection knows where saves live.
//!
//! Before launch the candidate roots (Proton prefix known folders, XDG folders, the install
//! directory, ...) are snapshotted as `path -> (size, mtime)`; after the game exits the
//! snapshot is repeated and diffed. Changed files are filtered (Wine/Proton internals, logs,
//! caches, files of the game's own manifest), grouped by their directory below the known
//! folder (at most [`GROUP_DEPTH`] levels) and turned into portable templates with
//! [`PathContext::templatize`].
//!
//! Everything except [`snapshot`] is pure and unit tested.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use plume_core::savepath::PathContext;

use crate::config::Config;
use crate::error::{Error, Result};

/// Files larger than this are never save files.
pub(crate) const MAX_FILE_BYTES: u64 = 256 << 20;
/// Hard cap on directory entries visited per snapshot.
const MAX_ENTRIES: usize = 300_000;
/// Directory levels below the known folder that make up a group (`<winAppData>/Pub/Game`).
pub(crate) const GROUP_DEPTH: usize = 2;
/// Never report more than this many templates for one session.
const MAX_TEMPLATES: usize = 8;

/// A directory scanned for changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Root {
    pub path: PathBuf,
    /// Directory levels walked below `path`.
    pub max_depth: usize,
    /// The game's install directory (manifest files are ignored there).
    pub install: bool,
    /// A folder every program on this machine writes to (the real user profile of a native
    /// run, as opposed to a per-game Wine prefix). A change there only counts when its path
    /// names the game (see [`GameNames`]): browsers, chat apps and Plume itself write there
    /// all the time.
    pub shared: bool,
}

/// Names that tie a folder in a shared user folder to one game: its title, its Plume id and
/// its install directory name, compared without case, spaces or punctuation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct GameNames {
    tokens: Vec<String>,
}

/// Lowercase ASCII letters and digits only: `Moomintroll: Winter's Warmth` ->
/// `moomintrollwinterswarmth`.
fn squash(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Shortest folder name or game name compared at all; shorter ones match too much.
const MIN_NAME: usize = 4;

impl GameNames {
    pub(crate) fn new(title: &str, id: &str, install_dir: &Path) -> Self {
        let dir = install_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut tokens: Vec<String> = [title, id, dir.as_str()]
            .iter()
            .map(|s| squash(s))
            .filter(|t| t.len() >= MIN_NAME)
            .collect();
        tokens.sort();
        tokens.dedup();
        Self { tokens }
    }

    /// True when a folder name refers to the game: it contains a game name
    /// (`Nolla_Games_Noita`), or it is the start of one (`Psychopomp` for `Psychopomp Gold`).
    pub(crate) fn matches(&self, component: &str) -> bool {
        let c = squash(component);
        if c.len() < MIN_NAME {
            return false;
        }
        self.tokens
            .iter()
            .any(|t| c.contains(t.as_str()) || (c.len() > MIN_NAME && t.starts_with(&c)))
    }
}

/// Size and modification time of a file at snapshot time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub size: u64,
    pub mtime_ns: i64,
}

pub(crate) type Snapshot = BTreeMap<PathBuf, Stamp>;

fn root(path: PathBuf, max_depth: usize) -> Root {
    Root {
        path,
        max_depth,
        install: false,
        shared: false,
    }
}

fn shared_root(path: PathBuf, max_depth: usize) -> Root {
    Root {
        shared: true,
        ..root(path, max_depth)
    }
}

/// Candidate roots for the run mode described by `ctx` (Proton prefix, native Linux/macOS
/// or native Windows), plus the install directory.
pub(crate) fn candidate_roots(ctx: &PathContext, install_dir: &Path) -> Vec<Root> {
    let mut roots = Vec::new();
    if let Some(prefix) = &ctx.wine_prefix {
        // Not `shared`, so no name check. A Proton prefix belongs to one game. The built-in
        // runtime on Android has one prefix (`<rootfs>/home/xuser-<n>/.wine`) for every game,
        // but only one game runs at a time, the diff only covers this session, and nothing
        // but Wine and the game writes there (no browsers or chat apps as in a real profile).
        // So every change is the game's, and saves in publisher folders that do not name the
        // game (`<winLocalAppDataLow>/EHG/TOB`) are kept. What Wine and Winlator write
        // meanwhile is noise: `Microsoft`, `Temp`, `wine`, `cnc-ddraw`, `*.reg` and the
        // installs below `windows/`, which is not a root.
        let c = prefix.join("drive_c");
        let user = c.join("users").join(&ctx.wine_user);
        for sub in [
            "AppData/Roaming",
            "AppData/Local",
            "AppData/LocalLow",
            "Documents",
            "Saved Games",
        ] {
            roots.push(root(user.join(sub), 6));
        }
        roots.push(root(c.join("ProgramData"), 4));
    } else if ctx.windows_native {
        let home = &ctx.home;
        roots.push(shared_root(
            ctx.win_appdata
                .clone()
                .unwrap_or_else(|| home.join("AppData/Roaming")),
            6,
        ));
        roots.push(shared_root(
            ctx.win_local_appdata
                .clone()
                .unwrap_or_else(|| home.join("AppData/Local")),
            6,
        ));
        roots.push(shared_root(home.join("AppData/LocalLow"), 6));
        roots.push(shared_root(home.join("Documents"), 6));
        roots.push(shared_root(home.join("Saved Games"), 6));
    } else {
        if let Some(d) = &ctx.xdg_data {
            roots.push(shared_root(d.clone(), 6));
        }
        if let Some(d) = &ctx.xdg_config {
            roots.push(shared_root(d.clone(), 6));
        }
        if cfg!(target_os = "macos") {
            roots.push(shared_root(ctx.home.join("Library/Application Support"), 6));
        }
        roots.push(shared_root(ctx.home.clone(), 4));
    }
    roots.push(Root {
        path: install_dir.to_path_buf(),
        max_depth: 6,
        install: true,
        shared: false,
    });
    roots
}

/// Directories never descended into by exact path: Plume's own data and other launchers.
pub(crate) fn skip_paths(cfg: &Config, ctx: &PathContext) -> Vec<PathBuf> {
    let mut v = vec![
        cfg.data_dir.clone(),
        cfg.library_dir.clone(),
        cfg.prefixes_dir.clone(),
    ];
    if ctx.wine_prefix.is_none() && !ctx.windows_native {
        let h = &ctx.home;
        v.push(h.join(".steam"));
        v.push(h.join(".var"));
        v.push(h.join(".cache"));
        v.push(h.join(".local/share"));
        v.push(h.join(".local/state"));
        v.push(h.join(".config"));
        v.push(h.join(".mozilla"));
        v.push(h.join(".thumbnails"));
        v.push(h.join(".npm"));
        v.push(h.join(".cargo"));
        v.push(h.join(".rustup"));
        v.push(h.join(".ssh"));
        v.push(h.join(".gnupg"));
        if let Some(d) = &ctx.xdg_data {
            v.push(d.join("Steam"));
            v.push(d.join("Trash"));
        }
    }
    v
}

// The XDG roots are walked as their own roots; the home root skips them (and the other
// roots nested in it) by `nested` exclusion in `snapshot`, so `.local/share` / `.config`
// appearing in `skip_paths` only prevents the *home* walk from entering them. The dedicated
// XDG roots start inside those directories and are therefore unaffected (skips apply to
// directories entered, never to a root itself).

const IGNORED_DIRS: &[&str] = &[
    "cache",
    "caches",
    ".cache",
    "shadercache",
    "gpucache",
    "dxcache",
    "d3dscache",
    "nvidia",
    "nvidia corporation",
    "amd",
    "mesa_shader_cache",
    "mesa_shader_cache_db",
    "crashdumps",
    "crashes",
    "crashpad",
    "logs",
    "log",
    "temp",
    "tmp",
    "microsoft",
    "wine",
    "winetricks",
    "package cache",
    "webcache",
    "code cache",
    "blob_storage",
    "dawncache",
    "cef",
    "temporary internet files",
    "pulse",
    "fontconfig",
    "dconf",
    "pressure-vessel",
    "proton",
    "umu",
    "trash",
    "node_modules",
    ".git",
    // Winlator copies the cnc-ddraw wrapper's shaders to `ProgramData` on every launch.
    "cnc-ddraw",
];

const IGNORED_FILES: &[&str] = &[
    ".ds_store",
    "thumbs.db",
    "desktop.ini",
    "user.reg",
    "system.reg",
    "userdef.reg",
    ".update-timestamp",
    "pfx.lock",
    "tracked_files",
];

const IGNORED_EXTENSIONS: &[&str] = &[
    "log",
    "reg",
    "tmp",
    "lock",
    "pid",
    "dmp",
    "mdmp",
    "plume-part",
    // Programs are never saves: Winlator puts a `version.dll` next to Unity 6 games, and
    // launchers and updaters rewrite their own executables.
    "exe",
    "dll",
    "dxvk-cache",
];

fn ignored_dir_name(name: &str) -> bool {
    let l = name.to_lowercase();
    IGNORED_DIRS.contains(&l.as_str())
}

fn ignored_file_name(name: &str) -> bool {
    let l = name.to_lowercase();
    if IGNORED_FILES.contains(&l.as_str()) {
        return true;
    }
    // `foo.log`, `foo.log.1`, `foo.reg`, ...
    l.split('.')
        .skip(1)
        .any(|ext| IGNORED_EXTENSIONS.contains(&ext))
}

/// True when a path relative to its candidate root is Wine/Proton noise, a log or a cache.
pub(crate) fn is_noise(rel: &Path) -> bool {
    let comps: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let Some((file, dirs)) = comps.split_last() else {
        return true;
    };
    dirs.iter().any(|d| ignored_dir_name(d)) || ignored_file_name(file)
}

/// Walk the roots (blocking). Bounded by depth, by [`MAX_ENTRIES`] and by the ignore rules,
/// which prune whole directories early. Symlinks are never followed.
pub(crate) fn snapshot(roots: &[Root], skip: &[PathBuf]) -> Snapshot {
    let mut out = Snapshot::new();
    let mut visited = 0usize;
    'roots: for r in roots {
        let nested: Vec<&Path> = roots
            .iter()
            .filter(|o| o.path != r.path && o.path.starts_with(&r.path))
            .map(|o| o.path.as_path())
            .collect();
        let mut stack = vec![(r.path.clone(), 0usize)];
        while let Some((dir, depth)) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                visited += 1;
                if visited > MAX_ENTRIES {
                    tracing::warn!("save detection: too many entries, snapshot truncated");
                    break 'roots;
                }
                let Ok(ft) = entry.file_type() else { continue };
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if ft.is_symlink() {
                    continue;
                }
                if ft.is_dir() {
                    if depth + 1 >= r.max_depth
                        || ignored_dir_name(&name)
                        || skip.contains(&path)
                        || nested.iter().any(|n| *n == path)
                    {
                        continue;
                    }
                    stack.push((path, depth + 1));
                } else if ft.is_file() {
                    if ignored_file_name(&name) {
                        continue;
                    }
                    let Ok(md) = entry.metadata() else { continue };
                    if md.len() > MAX_FILE_BYTES {
                        continue;
                    }
                    let mtime_ns = md
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map_or(0, |d| d.as_nanos() as i64);
                    out.insert(
                        path,
                        Stamp {
                            size: md.len(),
                            mtime_ns,
                        },
                    );
                }
            }
        }
    }
    out
}

/// [`snapshot`] on a blocking thread.
pub(crate) async fn snapshot_async(roots: Vec<Root>, skip: Vec<PathBuf>) -> Result<Snapshot> {
    tokio::task::spawn_blocking(move || snapshot(&roots, &skip))
        .await
        .map_err(|e| Error::Other(format!("save detection task failed: {e}")))
}

/// Files that are new or changed (size or mtime) in `after` relative to `before`.
pub(crate) fn changed_files(before: &Snapshot, after: &Snapshot) -> Vec<PathBuf> {
    after
        .iter()
        .filter(|(p, st)| before.get(*p) != Some(*st))
        .map(|(p, _)| p.clone())
        .collect()
}

/// Most specific root containing `path`.
fn best_root<'a>(roots: &'a [Root], path: &Path) -> Option<&'a Root> {
    roots
        .iter()
        .filter(|r| path.starts_with(&r.path))
        .max_by_key(|r| r.path.components().count())
}

/// Group changed files into candidate save locations (absolute paths): the directory at
/// most [`GROUP_DEPTH`] levels below the known folder, or the file itself when it sits
/// directly in the known folder. Nested groups collapse into their ancestor; the busiest
/// groups come first and at most [`MAX_TEMPLATES`] are kept.
///
/// `manifest_files` are install-relative `/`-separated paths of the game's own files.
/// Changes in [`Root::shared`] folders count only when a folder on their path matches `names`.
pub(crate) fn group_changes(
    changed: &[PathBuf],
    roots: &[Root],
    manifest_files: &HashSet<String>,
    names: &GameNames,
) -> Vec<PathBuf> {
    let mut counts: BTreeMap<PathBuf, usize> = BTreeMap::new();
    for f in changed {
        let Some(r) = best_root(roots, f) else {
            continue;
        };
        let Ok(rel) = f.strip_prefix(&r.path) else {
            continue;
        };
        if is_noise(rel) {
            continue;
        }
        if r.install {
            let key = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            if manifest_files.contains(&key) {
                continue;
            }
        }
        let comps: Vec<_> = rel.components().collect();
        let dirs = &comps[..comps.len().saturating_sub(1)];
        // In a shared folder the group reaches at least down to the folder naming the game,
        // so `Godot/app_userdata/<Game>` never widens to every Godot game's data.
        let named = dirs
            .iter()
            .position(|d| names.matches(&d.as_os_str().to_string_lossy()));
        if r.shared && named.is_none() {
            continue;
        }
        let min_take = if r.shared {
            named.map_or(0, |i| i + 1)
        } else {
            0
        };
        let group = if dirs.is_empty() {
            f.clone()
        } else {
            // `~/Documents/My Games/Foo` style layouts need one level more under home.
            let extra = usize::from(
                !r.install
                    && r.max_depth == 4
                    && dirs[0].as_os_str().eq_ignore_ascii_case("documents"),
            );
            let take = dirs.len().min((GROUP_DEPTH + extra).max(min_take));
            let mut p = r.path.clone();
            for c in &dirs[..take] {
                p.push(c.as_os_str());
            }
            p
        };
        *counts.entry(group).or_default() += 1;
    }
    // Collapse nested groups into their shallowest ancestor.
    let keys: Vec<PathBuf> = counts.keys().cloned().collect();
    let mut merged: BTreeMap<PathBuf, usize> = BTreeMap::new();
    for (p, n) in &counts {
        let anc = keys
            .iter()
            .filter(|k| *k != p && p.starts_with(k))
            .min_by_key(|k| k.components().count());
        *merged.entry(anc.unwrap_or(p).clone()).or_default() += n;
    }
    let mut v: Vec<(PathBuf, usize)> = merged.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v.truncate(MAX_TEMPLATES);
    v.into_iter().map(|(p, _)| p).collect()
}

/// Diff two snapshots into portable templates (sorted, de-duplicated).
pub(crate) fn derive_templates(
    ctx: &PathContext,
    roots: &[Root],
    manifest_files: &HashSet<String>,
    names: &GameNames,
    before: &Snapshot,
    after: &Snapshot,
) -> Vec<String> {
    let changed = changed_files(before, after);
    let mut out: Vec<String> = group_changes(&changed, roots, manifest_files, names)
        .iter()
        .filter_map(|p| ctx.templatize(p))
        .collect();
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PFX: &str = "/pfx/g";
    const USER: &str = "/pfx/g/drive_c/users/steamuser";

    fn wine_ctx() -> PathContext {
        PathContext::wine("/lib/g".into(), "/home/u".into(), PFX.into())
    }

    fn proton_roots() -> Vec<Root> {
        candidate_roots(&wine_ctx(), Path::new("/lib/g"))
    }

    fn pb(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    fn derive(changed: &[&str], manifest: &[&str]) -> Vec<String> {
        let ctx = wine_ctx();
        let roots = proton_roots();
        let changed: Vec<PathBuf> = changed.iter().map(|s| pb(s)).collect();
        let manifest: HashSet<String> = manifest.iter().map(|s| s.to_string()).collect();
        let mut v: Vec<String> = group_changes(&changed, &roots, &manifest, &GameNames::default())
            .iter()
            .filter_map(|p| ctx.templatize(p))
            .collect();
        v.sort();
        v
    }

    #[test]
    fn proton_candidate_roots() {
        let roots = proton_roots();
        let paths: Vec<_> = roots.iter().map(|r| r.path.clone()).collect();
        for sub in [
            "AppData/Roaming",
            "AppData/Local",
            "AppData/LocalLow",
            "Documents",
            "Saved Games",
        ] {
            assert!(paths.contains(&pb(&format!("{USER}/{sub}"))), "{sub}");
        }
        assert!(paths.contains(&pb("/pfx/g/drive_c/ProgramData")));
        assert!(roots.last().unwrap().install);
    }

    #[test]
    fn proton_appdata_save_is_grouped_at_depth_two() {
        let t = derive(
            &[
                &format!("{USER}/AppData/Roaming/Publisher/Game/slot1.sav"),
                &format!("{USER}/AppData/Roaming/Publisher/Game/Profiles/p1/a.dat"),
            ],
            &[],
        );
        assert_eq!(t, vec!["<winAppData>/Publisher/Game".to_string()]);
    }

    #[test]
    fn depth_is_capped_and_shallow_dirs_stay_shallow() {
        let t = derive(
            &[
                &format!("{USER}/AppData/LocalLow/Studio/Game/a/b/c/save.bin"),
                &format!("{USER}/Documents/OneLevel/save.dat"),
            ],
            &[],
        );
        assert_eq!(
            t,
            vec![
                "<winDocuments>/OneLevel".to_string(),
                "<winLocalAppDataLow>/Studio/Game".to_string()
            ]
        );
    }

    #[test]
    fn file_directly_in_known_folder_is_its_own_group() {
        let t = derive(&[&format!("{USER}/Documents/slot.sav")], &[]);
        assert_eq!(t, vec!["<winDocuments>/slot.sav".to_string()]);
    }

    #[test]
    fn wine_internals_logs_and_caches_are_ignored() {
        let t = derive(
            &[
                &format!("{USER}/AppData/Local/Microsoft/Windows/x.dat"),
                &format!("{USER}/AppData/Local/Temp/foo.tmp"),
                &format!("{USER}/AppData/Roaming/Game/output.log"),
                &format!("{USER}/AppData/Roaming/Game/logs/today.txt"),
                &format!("{USER}/AppData/Roaming/Game/Cache/blob.bin"),
                &format!("{USER}/AppData/Local/Game/shadercache/a.bin"),
                &format!("{USER}/AppData/Local/Game/GPUCache/b.bin"),
                &format!("{USER}/AppData/Local/D3DSCache/c.bin"),
                &format!("{USER}/AppData/Local/NVIDIA/DXCache/d.bin"),
                &format!("{USER}/AppData/Local/CrashDumps/e.dmp"),
                &format!("{USER}/AppData/Local/Game/crashes/f.bin"),
                &format!("{USER}/AppData/Local/wine/mono/g.msi"),
                "/pfx/g/drive_c/ProgramData/Microsoft/h.dat",
            ],
            &[],
        );
        assert!(t.is_empty(), "{t:?}");
        // ...but a real save next to them is kept
        let t = derive(
            &[
                &format!("{USER}/AppData/Roaming/Game/output.log"),
                &format!("{USER}/AppData/Roaming/Game/save0.sav"),
            ],
            &[],
        );
        assert_eq!(t, vec!["<winAppData>/Game".to_string()]);
    }

    #[test]
    fn manifest_files_in_install_dir_are_ignored_but_new_saves_detected() {
        let t = derive(
            &[
                "/lib/g/data/level1.pak",
                "/lib/g/game.exe",
                "/lib/g/Saves/slot0.sav",
                "/lib/g/Saves/slot1.sav",
            ],
            &["data/level1.pak", "game.exe"],
        );
        assert_eq!(t, vec!["<base>/Saves".to_string()]);
        // nothing but manifest files => nothing to report
        let t = derive(&["/lib/g/game.exe"], &["game.exe"]);
        assert!(t.is_empty());
        // a new top-level file in the install dir is its own group
        let t = derive(&["/lib/g/profile.cfg"], &["game.exe"]);
        assert_eq!(t, vec!["<base>/profile.cfg".to_string()]);
    }

    #[test]
    fn nested_groups_collapse_and_busiest_wins() {
        let t = derive(
            &[
                &format!("{USER}/AppData/Roaming/Game/a.sav"),
                &format!("{USER}/AppData/Roaming/Game/Deep/b.sav"),
            ],
            &[],
        );
        assert_eq!(t, vec!["<winAppData>/Game".to_string()]);
        let many: Vec<String> = (0..12)
            .map(|i| format!("{USER}/AppData/Roaming/G{i}/x.sav"))
            .collect();
        let refs: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(derive(&refs, &[]).len(), MAX_TEMPLATES);
    }

    #[test]
    fn unrelated_paths_are_dropped() {
        assert!(derive(&["/etc/passwd"], &[]).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn native_linux_xdg_layout() {
        let mut ctx = PathContext::native("/lib/g".into(), "/home/u".into());
        ctx.xdg_data = Some("/home/u/.local/share".into());
        ctx.xdg_config = Some("/home/u/.config".into());
        let roots = candidate_roots(&ctx, Path::new("/lib/g"));
        let changed = vec![
            pb("/home/u/.local/share/StudioX/Game/slot.sav"),
            pb("/home/u/.config/StudioX/Game/settings.ini"),
            pb("/home/u/.mygame/saves/s1.sav"),
            pb("/home/u/Documents/My Games/Foo/Saves/s.sav"),
            pb("/home/u/.local/share/Foo/logs/x.txt"),
            pb("/home/u/.config/BrowserCo/profile/cookies.sqlite"),
        ];
        let names = GameNames::new("Game", "game", Path::new("/lib/g"));
        let mut t: Vec<String> = group_changes(&changed, &roots, &HashSet::new(), &names)
            .iter()
            .filter_map(|p| ctx.templatize(p))
            .collect();
        t.sort();
        assert_eq!(
            t,
            vec![
                "<home>/.mygame/saves".to_string(),
                "<home>/Documents/My Games/Foo".to_string(),
                "<xdgConfig>/StudioX/Game".to_string(),
                "<xdgData>/StudioX/Game".to_string(),
            ]
        );
    }

    /// A native Windows run sees every program's writes to the real profile. Only folders
    /// that name the game may become save locations (a browser profile once did).
    #[test]
    fn native_windows_keeps_only_folders_naming_the_game() {
        let mut ctx = PathContext::wine("/games/tob".into(), "/home/u".into(), "/unused".into());
        ctx.wine_prefix = None;
        ctx.windows_native = true;
        ctx.win_appdata = Some("/home/u/AppData/Roaming".into());
        ctx.win_local_appdata = Some("/home/u/AppData/Local".into());
        let roots = candidate_roots(&ctx, Path::new("/games/tob"));
        assert!(roots.iter().filter(|r| !r.install).all(|r| r.shared));
        let changed = vec![
            pb("/home/u/AppData/Roaming/Claude/state.json"),
            pb("/home/u/AppData/Roaming/Mozilla/Firefox/Profiles/x/places.sqlite"),
            pb("/home/u/AppData/Local/Google/Chrome/User Data/Default/History"),
            pb("/home/u/AppData/Local/dev.plume.launcher/EBWebView/Local State"),
            pb("/home/u/AppData/LocalLow/EHG/TowersOfBabble/save.json"),
            pb("/home/u/Documents/My Games/Towers of Babble/settings.ini"),
        ];
        let names = GameNames::new(
            "Towers of Babble",
            "towers-of-babble",
            Path::new("/games/tob"),
        );
        let mut groups = group_changes(&changed, &roots, &HashSet::new(), &names);
        groups.sort();
        assert_eq!(
            groups,
            vec![
                pb("/home/u/AppData/LocalLow/EHG/TowersOfBabble"),
                pb("/home/u/Documents/My Games/Towers of Babble"),
            ]
        );
        // Nothing at all when no folder names the game.
        let other = GameNames::new("Noita", "noita", Path::new("/games/noita"));
        assert!(group_changes(&changed[..4], &roots, &HashSet::new(), &other).is_empty());
    }

    const CONTAINER: &str = "/data/rootfs/home/xuser-1/.wine";
    const XUSER: &str = "/data/rootfs/home/xuser-1/.wine/drive_c/users/xuser";

    /// Android's built-in runtime: one Winlator container prefix for every game, user `xuser`.
    fn container_ctx() -> PathContext {
        let mut ctx =
            PathContext::wine("/sdcard/Plume/tob".into(), "/data".into(), CONTAINER.into());
        ctx.wine_user = "xuser".into();
        ctx
    }

    fn derive_container(changed: &[&str], names: &GameNames) -> Vec<String> {
        let ctx = container_ctx();
        let roots = candidate_roots(&ctx, Path::new("/sdcard/Plume/tob"));
        let changed: Vec<PathBuf> = changed.iter().map(|s| pb(s)).collect();
        let mut v: Vec<String> = group_changes(&changed, &roots, &HashSet::new(), names)
            .iter()
            .filter_map(|p| ctx.templatize(p))
            .collect();
        v.sort();
        v
    }

    #[test]
    fn container_prefix_roots_are_the_xuser_profile_and_not_shared() {
        let roots = candidate_roots(&container_ctx(), Path::new("/sdcard/Plume/tob"));
        let paths: Vec<_> = roots.iter().map(|r| r.path.clone()).collect();
        for sub in [
            "AppData/Roaming",
            "AppData/Local",
            "AppData/LocalLow",
            "Documents",
        ] {
            assert!(paths.contains(&pb(&format!("{XUSER}/{sub}"))), "{sub}");
        }
        assert!(paths.contains(&pb(&format!("{CONTAINER}/drive_c/ProgramData"))));
        assert!(roots.iter().all(|r| !r.shared), "{roots:?}");
        assert_eq!(
            roots.iter().filter(|r| r.install).count(),
            1,
            "the install dir is watched too"
        );
    }

    #[test]
    fn container_prefix_saves_need_no_name_match() {
        // The folders name neither the title nor the id: still the game's (one game at a time).
        let names = GameNames::new("Towers of Babble", "towers-of-babble", Path::new("/x/tob"));
        let t = derive_container(
            &[
                &format!("{XUSER}/AppData/LocalLow/EHG/TOB/save.json"),
                &format!("{XUSER}/AppData/LocalLow/EHG/TOB/Player.log"),
                &format!("{XUSER}/Documents/My Games/Babble/slot1.sav"),
                "/sdcard/Plume/tob/Saves/s0.dat",
            ],
            &names,
        );
        assert_eq!(
            t,
            vec![
                "<base>/Saves".to_string(),
                "<winDocuments>/My Games/Babble".to_string(),
                "<winLocalAppDataLow>/EHG/TOB".to_string(),
            ]
        );
    }

    #[test]
    fn container_prefix_wine_and_winlator_housekeeping_is_ignored() {
        let t = derive_container(
            &[
                &format!("{XUSER}/AppData/Local/Temp/winhandler.tmp"),
                &format!("{XUSER}/AppData/Local/Temp/abc/x.bin"),
                &format!("{XUSER}/AppData/Roaming/Microsoft/Windows/Start Menu/Game.lnk"),
                &format!("{XUSER}/AppData/Local/Microsoft/Windows/INetCache/a"),
                &format!("{XUSER}/AppData/Local/wine/mono/x"),
                &format!("{XUSER}/AppData/LocalLow/Unity/Caches/c.bin"),
                &format!("{XUSER}/AppData/LocalLow/EHG/TOB/Player-prev.log"),
                &format!("{CONTAINER}/drive_c/ProgramData/cnc-ddraw/Shaders/a.glsl"),
                &format!("{CONTAINER}/drive_c/ProgramData/cnc-ddraw/ddraw.ini"),
                &format!("{CONTAINER}/drive_c/ProgramData/Microsoft/Windows/Start Menu/x.lnk"),
                // Not under any root: registry and Wine's own installs.
                &format!("{CONTAINER}/user.reg"),
                &format!("{CONTAINER}/drive_c/windows/system32/d3d11.dll"),
                // Winlator's Unity 6 pointer fix and DXVK's cache next to the executable.
                "/sdcard/Plume/tob/version.dll",
                "/sdcard/Plume/tob/Game.dxvk-cache",
            ],
            &GameNames::default(),
        );
        assert!(t.is_empty(), "{t:?}");
    }

    #[test]
    fn game_names_match_publisher_style_folders() {
        let n = GameNames::new(
            "Psychopomp Gold",
            "psychopomp-gold",
            Path::new("/g/Psychopomp Gold"),
        );
        assert!(n.matches("Psychopomp"));
        assert!(n.matches("psychopomp-gold"));
        assert!(!n.matches("Psy"));
        let noita = GameNames::new("Noita", "noita", Path::new("/g/noita"));
        assert!(noita.matches("Nolla_Games_Noita"));
        assert!(!noita.matches("Mozilla"));
        let m = GameNames::new(
            "Moomintroll: Winter's Warmth",
            "moomintroll-winters-warmth",
            Path::new("/g/x"),
        );
        assert!(m.matches("Moomintroll Winter's Warmth"));
        assert!(!m.matches("Hyper Games"));
    }

    #[test]
    fn noise_rules() {
        assert!(is_noise(Path::new("a/b/Game.log")));
        assert!(is_noise(Path::new("user.reg")));
        assert!(is_noise(Path::new("Game/Logs/x.txt")));
        assert!(is_noise(Path::new("a/output.log.1")));
        assert!(!is_noise(Path::new("Game/slot1.sav")));
        assert!(!is_noise(Path::new("catalog/slot1.sav"))); // not a "log" dir
    }

    #[test]
    fn snapshot_and_diff_on_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        let w = |p: &str, c: &str| {
            let f = r.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, c).unwrap();
        };
        w("share/Game/old.sav", "1");
        w("share/Game/Cache/c.bin", "x");
        w("install/data.pak", "d");
        let roots = vec![
            root(r.join("share"), 6),
            Root {
                path: r.join("install"),
                max_depth: 6,
                install: true,
                shared: false,
            },
        ];
        let before = snapshot(&roots, &[]);
        assert_eq!(before.len(), 2, "cache dir must be pruned: {before:?}");
        w("share/Game/old.sav", "changed!");
        w("share/Game/new.sav", "n");
        w("share/Game/output.log", "l");
        w("install/Saves/s.sav", "s");
        let after = snapshot(&roots, &[]);
        let changed = changed_files(&before, &after);
        assert_eq!(changed.len(), 3, "{changed:?}");
        let manifest: HashSet<String> = ["data.pak".to_string()].into();
        let groups = group_changes(&changed, &roots, &manifest, &GameNames::default());
        assert_eq!(groups.len(), 2);
        assert!(groups.contains(&r.join("share/Game")));
        assert!(groups.contains(&r.join("install/Saves")));
    }

    #[test]
    fn snapshot_respects_skip_and_depth_and_nested_roots() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        for p in [
            "home/a/b/c/d/deep.sav",
            "home/a/ok.sav",
            "home/plume/own.sav",
            "home/inner/x.sav",
        ] {
            let f = r.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "x").unwrap();
        }
        let roots = vec![root(r.join("home"), 3), root(r.join("home/inner"), 3)];
        let snap = snapshot(&roots, &[r.join("home/plume")]);
        let names: Vec<String> = snap
            .keys()
            .map(|p| {
                p.strip_prefix(r)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert_eq!(names, vec!["home/a/ok.sav", "home/inner/x.sav"]);
    }
}
