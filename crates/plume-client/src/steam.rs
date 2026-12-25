//! Steam "non-Steam game" shortcuts: lets Steam (Big Picture, Steam Deck game mode) launch
//! Plume games. Writes `userdata/<id>/config/shortcuts.vdf` (binary VDF) and the grid art.
//!
//! The VDF reader/writer keeps every entry and field it does not know about, in order, so
//! a round trip leaves other shortcuts untouched. Our shortcuts are identified by a tag
//! `plume:<game_id>` in the entry's `tags` map.

use std::path::{Path, PathBuf};

use plume_core::api::ART_KINDS;

use crate::error::{Error, Result};
use crate::types::{SteamLauncher, SteamShortcutResult, SteamStatus};
use crate::Plume;

// ---------------------------------------------------------------------------------------
// Binary VDF
// ---------------------------------------------------------------------------------------

const T_MAP: u8 = 0x00;
const T_STR: u8 = 0x01;
const T_INT: u8 = 0x02;
const T_FLOAT: u8 = 0x03;
const T_COLOR: u8 = 0x06;
const T_U64: u8 = 0x07;
const T_END: u8 = 0x08;

/// A binary VDF value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Vdf {
    Map(Vec<(String, Vdf)>),
    /// NUL-terminated string, kept as raw bytes so non-UTF-8 content survives round trips.
    Str(Vec<u8>),
    Int(i32),
    /// IEEE float, kept as its bit pattern.
    Float(u32),
    Color(u32),
    U64(u64),
}

impl Vdf {
    fn str(s: &str) -> Vdf {
        Vdf::Str(s.as_bytes().to_vec())
    }
    fn as_string(&self) -> Option<String> {
        match self {
            Vdf::Str(b) => Some(String::from_utf8_lossy(b).into_owned()),
            _ => None,
        }
    }
}

type Entries = Vec<(String, Vdf)>;

fn vdf_err(msg: &str) -> Error {
    Error::Other(format!("invalid shortcuts.vdf: {msg}"))
}

fn read_cstr(b: &[u8], pos: &mut usize) -> Result<Vec<u8>> {
    let rest = b.get(*pos..).ok_or_else(|| vdf_err("truncated"))?;
    let n = rest
        .iter()
        .position(|c| *c == 0)
        .ok_or_else(|| vdf_err("unterminated string"))?;
    let out = rest[..n].to_vec();
    *pos += n + 1;
    Ok(out)
}

fn read_n<const N: usize>(b: &[u8], pos: &mut usize) -> Result<[u8; N]> {
    let s = b
        .get(*pos..*pos + N)
        .ok_or_else(|| vdf_err("truncated number"))?;
    *pos += N;
    let mut a = [0u8; N];
    a.copy_from_slice(s);
    Ok(a)
}

fn parse_entries(b: &[u8], pos: &mut usize, top: bool, depth: usize) -> Result<Entries> {
    if depth > 32 {
        return Err(vdf_err("nesting too deep"));
    }
    let mut out = Vec::new();
    loop {
        let Some(&t) = b.get(*pos) else {
            return if top {
                Ok(out)
            } else {
                Err(vdf_err("truncated map"))
            };
        };
        *pos += 1;
        if t == T_END {
            return Ok(out);
        }
        let key = String::from_utf8_lossy(&read_cstr(b, pos)?).into_owned();
        let val = match t {
            T_MAP => Vdf::Map(parse_entries(b, pos, false, depth + 1)?),
            T_STR => Vdf::Str(read_cstr(b, pos)?),
            T_INT => Vdf::Int(i32::from_le_bytes(read_n::<4>(b, pos)?)),
            T_FLOAT => Vdf::Float(u32::from_le_bytes(read_n::<4>(b, pos)?)),
            T_COLOR => Vdf::Color(u32::from_le_bytes(read_n::<4>(b, pos)?)),
            T_U64 => Vdf::U64(u64::from_le_bytes(read_n::<8>(b, pos)?)),
            other => return Err(vdf_err(&format!("unsupported value type 0x{other:02x}"))),
        };
        out.push((key, val));
    }
}

/// Parse a binary VDF document into its root entries (for `shortcuts.vdf`: a single
/// `shortcuts` map).
pub(crate) fn parse_vdf(bytes: &[u8]) -> Result<Entries> {
    let mut pos = 0;
    parse_entries(bytes, &mut pos, true, 0)
}

fn write_entries(out: &mut Vec<u8>, entries: &[(String, Vdf)]) {
    for (k, v) in entries {
        let t = match v {
            Vdf::Map(_) => T_MAP,
            Vdf::Str(_) => T_STR,
            Vdf::Int(_) => T_INT,
            Vdf::Float(_) => T_FLOAT,
            Vdf::Color(_) => T_COLOR,
            Vdf::U64(_) => T_U64,
        };
        out.push(t);
        out.extend_from_slice(k.as_bytes());
        out.push(0);
        match v {
            Vdf::Map(m) => {
                write_entries(out, m);
                out.push(T_END);
            }
            Vdf::Str(s) => {
                out.extend_from_slice(s);
                out.push(0);
            }
            Vdf::Int(i) => out.extend_from_slice(&i.to_le_bytes()),
            Vdf::Float(i) | Vdf::Color(i) => out.extend_from_slice(&i.to_le_bytes()),
            Vdf::U64(i) => out.extend_from_slice(&i.to_le_bytes()),
        }
    }
}

/// Serialize root entries (terminated by the root's end marker).
pub(crate) fn write_vdf(root: &[(String, Vdf)]) -> Vec<u8> {
    let mut out = Vec::new();
    write_entries(&mut out, root);
    out.push(T_END);
    out
}

// ---------------------------------------------------------------------------------------
// Shortcut entries
// ---------------------------------------------------------------------------------------

/// What we want Steam to launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Shortcut {
    pub game_id: String,
    pub app_name: String,
    /// Quoted executable, e.g. `"/usr/bin/plume-desktop"`.
    pub exe: String,
    /// Quoted start directory.
    pub start_dir: String,
    pub launch_options: String,
}

/// Steam's id for a non-Steam shortcut: `crc32(quoted exe + app name) | 0x80000000`.
pub(crate) fn shortcut_app_id(exe_quoted: &str, app_name: &str) -> u32 {
    let mut h = crc32fast::Hasher::new();
    h.update(exe_quoted.as_bytes());
    h.update(app_name.as_bytes());
    h.finalize() | 0x8000_0000
}

fn tag_for(game_id: &str) -> String {
    format!("plume:{game_id}")
}

fn quote(p: &Path) -> String {
    format!("\"{}\"", p.display())
}

impl Shortcut {
    pub(crate) fn new(game_id: &str, title: &str, launcher: &SteamLauncher) -> Shortcut {
        let (exe, opts) = match launcher {
            SteamLauncher::Desktop { exe } => (exe, format!("--play {game_id}")),
            SteamLauncher::Cli { exe } => (exe, format!("play {game_id} --yes")),
        };
        let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
        Shortcut {
            game_id: game_id.to_string(),
            app_name: title.to_string(),
            exe: quote(exe),
            start_dir: quote(&dir),
            launch_options: opts,
        }
    }

    pub(crate) fn app_id(&self) -> u32 {
        shortcut_app_id(&self.exe, &self.app_name)
    }
}

fn find_key<'a>(e: &'a Entries, key: &str) -> Option<&'a Vdf> {
    e.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v)
}

fn set_field(e: &mut Entries, key: &str, v: Vdf) {
    match e.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
        Some((_, slot)) => *slot = v,
        None => e.push((key.to_string(), v)),
    }
}

fn entry_tags(e: &Entries) -> Vec<String> {
    match find_key(e, "tags") {
        Some(Vdf::Map(m)) => m.iter().filter_map(|(_, v)| v.as_string()).collect(),
        _ => vec![],
    }
}

fn entry_has_tag(e: &Entries, tag: &str) -> bool {
    entry_tags(e).iter().any(|t| t == tag)
}

fn entry_app_id(e: &Entries) -> Option<u32> {
    match find_key(e, "appid") {
        Some(Vdf::Int(i)) => Some(*i as u32),
        _ => None,
    }
}

/// The `shortcuts` map of a parsed document, created when missing.
fn shortcuts_mut(root: &mut Entries) -> &mut Entries {
    let idx = match root
        .iter()
        .position(|(k, _)| k.eq_ignore_ascii_case("shortcuts"))
    {
        Some(i) => i,
        None => {
            root.push(("shortcuts".into(), Vdf::Map(vec![])));
            root.len() - 1
        }
    };
    if !matches!(root[idx].1, Vdf::Map(_)) {
        root[idx].1 = Vdf::Map(vec![]);
    }
    match &mut root[idx].1 {
        Vdf::Map(m) => m,
        _ => unreachable!(),
    }
}

fn new_entry(sc: &Shortcut, app_id: u32) -> Entries {
    let s = Vdf::str;
    vec![
        ("appid".into(), Vdf::Int(app_id as i32)),
        ("AppName".into(), s(&sc.app_name)),
        ("Exe".into(), s(&sc.exe)),
        ("StartDir".into(), s(&sc.start_dir)),
        ("icon".into(), s("")),
        ("ShortcutPath".into(), s("")),
        ("LaunchOptions".into(), s(&sc.launch_options)),
        ("IsHidden".into(), Vdf::Int(0)),
        ("AllowDesktopConfig".into(), Vdf::Int(1)),
        ("AllowOverlay".into(), Vdf::Int(1)),
        ("OpenVR".into(), Vdf::Int(0)),
        ("Devkit".into(), Vdf::Int(0)),
        ("DevkitGameID".into(), s("")),
        ("DevkitOverrideAppID".into(), Vdf::Int(0)),
        ("LastPlayTime".into(), Vdf::Int(0)),
        ("FlatpakAppID".into(), s("")),
        (
            "tags".into(),
            Vdf::Map(vec![("0".into(), s(&tag_for(&sc.game_id)))]),
        ),
    ]
}

/// Insert or update our shortcut for `sc.game_id` in a parsed `shortcuts.vdf`. Existing
/// entries (ours or not) keep every field we do not manage. Returns the Steam app id.
pub(crate) fn upsert_shortcut(root: &mut Entries, sc: &Shortcut) -> u32 {
    let app_id = sc.app_id();
    let tag = tag_for(&sc.game_id);
    let list = shortcuts_mut(root);
    for (_, v) in list.iter_mut() {
        let Vdf::Map(e) = v else { continue };
        if entry_has_tag(e, &tag) {
            set_field(e, "appid", Vdf::Int(app_id as i32));
            set_field(e, "AppName", Vdf::str(&sc.app_name));
            set_field(e, "Exe", Vdf::str(&sc.exe));
            set_field(e, "StartDir", Vdf::str(&sc.start_dir));
            set_field(e, "LaunchOptions", Vdf::str(&sc.launch_options));
            return app_id;
        }
    }
    let next = list
        .iter()
        .filter_map(|(k, _)| k.parse::<usize>().ok())
        .max()
        .map_or(0, |m| m + 1);
    list.push((next.to_string(), Vdf::Map(new_entry(sc, app_id))));
    app_id
}

/// Remove our shortcut(s) for `game_id`. Returns the removed entries' app ids.
pub(crate) fn remove_shortcut(root: &mut Entries, game_id: &str) -> Vec<u32> {
    let tag = tag_for(game_id);
    let list = shortcuts_mut(root);
    let mut removed = Vec::new();
    list.retain(|(_, v)| match v {
        Vdf::Map(e) if entry_has_tag(e, &tag) => {
            removed.extend(entry_app_id(e));
            false
        }
        _ => true,
    });
    if !removed.is_empty() && list.iter().all(|(k, _)| k.parse::<usize>().is_ok()) {
        // Steam expects "0", "1", ... without gaps.
        for (i, (k, _)) in list.iter_mut().enumerate() {
            *k = i.to_string();
        }
    }
    removed
}

/// App ids of the shortcuts we manage in a document, with their game ids.
#[cfg(test)]
pub(crate) fn managed_shortcuts(root: &mut Entries) -> Vec<(String, u32)> {
    let list = shortcuts_mut(root);
    let mut out = Vec::new();
    for (_, v) in list.iter() {
        let Vdf::Map(e) = v else { continue };
        for t in entry_tags(e) {
            if let Some(id) = t.strip_prefix("plume:") {
                out.push((id.to_string(), entry_app_id(e).unwrap_or(0)));
            }
        }
    }
    out
}

fn grid_names(app_id: u32) -> [(&'static str, String); 4] {
    [
        ("cover", format!("{app_id}p.jpg")),
        ("hero", format!("{app_id}_hero.jpg")),
        ("logo", format!("{app_id}_logo.png")),
        ("header", format!("{app_id}.jpg")),
    ]
}

// ---------------------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------------------

fn read_shortcuts(path: &Path) -> Result<Entries> {
    match std::fs::read(path) {
        Ok(b) if b.is_empty() => Ok(vec![]),
        Ok(b) => parse_vdf(&b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(Error::io(path, e)),
    }
}

/// Write atomically (temp file + rename), keeping the previous file as `shortcuts.vdf.bak`.
fn write_shortcuts(path: &Path, root: &Entries) -> Result<()> {
    use std::io::Write;
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
    if path.exists() {
        let bak = path.with_extension("vdf.bak");
        std::fs::copy(path, &bak).map_err(|e| Error::io(&bak, e))?;
    }
    let tmp = path.with_extension("vdf.tmp");
    {
        let mut f = std::fs::File::create(&tmp).map_err(|e| Error::io(&tmp, e))?;
        f.write_all(&write_vdf(root))
            .map_err(|e| Error::io(&tmp, e))?;
        f.sync_all().map_err(|e| Error::io(&tmp, e))?;
    }
    std::fs::rename(&tmp, path).map_err(|e| Error::io(path, e))
}

/// Steam installation directories that exist under `home` (de-duplicated by real path).
pub(crate) fn steam_roots(home: &Path) -> Vec<PathBuf> {
    let mut cands: Vec<PathBuf> = vec![
        home.join(".steam/steam"),
        home.join(".local/share/Steam"),
        home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
        home.join("Library/Application Support/Steam"),
    ];
    if cfg!(windows) {
        cands.push(PathBuf::from(r"C:\Program Files (x86)\Steam"));
    }
    let mut seen = std::collections::HashSet::new();
    cands
        .into_iter()
        .filter(|p| p.join("userdata").is_dir() || p.join("steamapps").is_dir())
        .filter(|p| seen.insert(std::fs::canonicalize(p).unwrap_or_else(|_| p.clone())))
        .collect()
}

/// Every `"key" "value"` value named `key` in a text VDF file (`appmanifest_*.acf`,
/// `libraryfolders.vdf`), with `\\` unescaped. Nesting is ignored: one pair per line.
fn vdf_text_values(text: &str, key: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let parts: Vec<&str> = l.trim().split('"').collect();
            (parts.len() >= 5 && parts[1].eq_ignore_ascii_case(key))
                .then(|| parts[3].replace("\\\\", "\\"))
        })
        .collect()
}

/// Steam library folders of an installation: its own, then those `libraryfolders.vdf` lists.
fn library_folders(root: &Path) -> Vec<PathBuf> {
    let mut out = vec![root.to_path_buf()];
    let listed = std::fs::read_to_string(root.join("steamapps/libraryfolders.vdf"))
        .map(|t| vdf_text_values(&t, "path"))
        .unwrap_or_default();
    for p in listed.into_iter().map(PathBuf::from) {
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// A game Steam installed on this device.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct SteamApp {
    /// `steamapps/common/<installdir>`, when it exists.
    pub install_dir: Option<PathBuf>,
    /// The Wine prefix Steam made to run it through Proton (`compatdata/<appid>/pfx`).
    pub proton_prefix: Option<PathBuf>,
}

/// Where Steam installed `appid` on this device (from its `appmanifest_<appid>.acf`), if it did.
pub(crate) fn steam_app(home: &Path, appid: u64) -> Option<SteamApp> {
    for root in steam_roots(home) {
        for lib in library_folders(&root) {
            let apps = lib.join("steamapps");
            let Ok(text) = std::fs::read_to_string(apps.join(format!("appmanifest_{appid}.acf")))
            else {
                continue;
            };
            let install_dir = vdf_text_values(&text, "installdir")
                .into_iter()
                .next()
                .map(|d| apps.join("common").join(d))
                .filter(|d| d.is_dir());
            let prefix = apps.join("compatdata").join(appid.to_string()).join("pfx");
            return Some(SteamApp {
                install_dir,
                proton_prefix: prefix.join("drive_c").is_dir().then_some(prefix),
            });
        }
    }
    None
}

/// Numeric user ids under `<root>/userdata` (the anonymous user `0` is skipped).
pub(crate) fn steam_users(root: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(root.join("userdata"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n != "0" && !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        .collect();
    v.sort();
    v
}

/// Best-effort check whether the Steam client is running.
fn steam_running(root: Option<&Path>) -> bool {
    if cfg!(unix) {
        let name = if cfg!(target_os = "macos") {
            "steam_osx"
        } else {
            "steam"
        };
        if std::process::Command::new("pgrep")
            .args(["-x", name])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            return true;
        }
        if let Some(r) = root {
            let pid = std::fs::read_to_string(r.join("steam.pid"))
                .ok()
                .and_then(|t| t.trim().parse::<u32>().ok());
            if let Some(pid) = pid {
                return Path::new(&format!("/proc/{pid}")).exists();
            }
        }
    }
    false
}

/// The default launcher: `plume-desktop` next to the running executable or on `PATH`, else
/// the current executable as CLI.
pub fn default_launcher() -> SteamLauncher {
    let name = if cfg!(windows) {
        "plume-desktop.exe"
    } else {
        "plume-desktop"
    };
    let current = std::env::current_exe().ok();
    if let Some(dir) = current.as_ref().and_then(|c| c.parent()) {
        let cand = dir.join(name);
        if cand.is_file() {
            return SteamLauncher::Desktop { exe: cand };
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let cand = dir.join(name);
            if cand.is_file() {
                return SteamLauncher::Desktop { exe: cand };
            }
        }
    }
    SteamLauncher::Cli {
        exe: current.unwrap_or_else(|| PathBuf::from("plume")),
    }
}

/// Everything needed to write one game's shortcut and grid art.
struct Spec {
    shortcut: Shortcut,
    art: Vec<(&'static str, Vec<u8>)>,
}

fn apply_adds(config_dir: &Path, specs: &[Spec], user: &str) -> Result<Vec<SteamShortcutResult>> {
    let vdf = config_dir.join("shortcuts.vdf");
    let mut root = read_shortcuts(&vdf)?;
    let mut results = Vec::new();
    for s in specs {
        let app_id = upsert_shortcut(&mut root, &s.shortcut);
        let mut art_written = Vec::new();
        if !s.art.is_empty() {
            let grid = config_dir.join("grid");
            std::fs::create_dir_all(&grid).map_err(|e| Error::io(&grid, e))?;
            for (kind, name) in grid_names(app_id) {
                if let Some((_, bytes)) = s.art.iter().find(|(k, _)| *k == kind) {
                    let p = grid.join(&name);
                    std::fs::write(&p, bytes).map_err(|e| Error::io(&p, e))?;
                    art_written.push(name);
                }
            }
        }
        results.push(SteamShortcutResult {
            game_id: s.shortcut.game_id.clone(),
            app_id,
            user: user.to_string(),
            art_written,
        });
    }
    write_shortcuts(&vdf, &root)?;
    Ok(results)
}

fn apply_removes(config_dir: &Path, ids: &[String]) -> Result<usize> {
    let vdf = config_dir.join("shortcuts.vdf");
    if !vdf.exists() {
        return Ok(0);
    }
    let mut root = read_shortcuts(&vdf)?;
    let mut count = 0;
    for id in ids {
        for app_id in remove_shortcut(&mut root, id) {
            count += 1;
            for (_, name) in grid_names(app_id) {
                let _ = std::fs::remove_file(config_dir.join("grid").join(name));
            }
        }
    }
    if count > 0 {
        write_shortcuts(&vdf, &root)?;
    }
    Ok(count)
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| Error::Other(format!("background task failed: {e}")))?
}

impl Plume {
    /// Steam installation, users and whether Steam is running.
    pub fn steam_status(&self) -> SteamStatus {
        let home = self.inner.cfg().home_dir();
        let roots = steam_roots(&home);
        let mut users: Vec<String> = roots.iter().flat_map(|r| steam_users(r)).collect();
        users.sort();
        users.dedup();
        SteamStatus {
            running: steam_running(roots.first().map(PathBuf::as_path)),
            steam_root: roots.into_iter().next(),
            users,
        }
    }

    fn steam_targets(&self) -> Result<Vec<(PathBuf, String)>> {
        let home = self.inner.cfg().home_dir();
        let roots = steam_roots(&home);
        if roots.is_empty() {
            return Err(Error::Other(
                "Steam installation not found (looked in ~/.steam/steam, \
                 ~/.local/share/Steam and the Flatpak location)"
                    .into(),
            ));
        }
        let targets: Vec<(PathBuf, String)> = roots
            .iter()
            .flat_map(|r| {
                steam_users(r)
                    .into_iter()
                    .map(|u| (r.join("userdata").join(&u).join("config"), u))
            })
            .collect();
        Ok(targets)
    }

    /// Add (or update) non-Steam shortcuts for `ids` in every Steam user's `shortcuts.vdf`
    /// and copy the game art into Steam's grid folder. Steam must be restarted afterwards
    /// (see [`Plume::steam_status`]).
    pub async fn steam_add_shortcuts(
        &self,
        ids: &[String],
        launcher: SteamLauncher,
    ) -> Result<Vec<SteamShortcutResult>> {
        let targets = self.steam_targets()?;
        if targets.is_empty() {
            return Err(Error::Other(
                "no Steam user found; log in to Steam on this device once first".into(),
            ));
        }
        let mut specs = Vec::new();
        for id in ids {
            let (title, art) = match self.game(id).await {
                Ok(g) => {
                    let mut art = Vec::new();
                    for kind in ART_KINDS {
                        let have = match *kind {
                            "cover" => g.info.art.cover || g.info.has_cover,
                            "hero" => g.info.art.hero,
                            "logo" => g.info.art.logo,
                            _ => g.info.art.header,
                        };
                        if !have {
                            continue;
                        }
                        match self.art(id, kind).await {
                            Ok(Some((_, bytes))) => art.push((*kind, bytes)),
                            Ok(None) => {}
                            Err(e) => tracing::warn!("fetching {kind} art of {id}: {e}"),
                        }
                    }
                    (g.info.title, art)
                }
                Err(e) if e.is_unreachable() => {
                    let title = self
                        .inner
                        .read_state(|s| s.games.get(id).map(|r| r.title.clone()))
                        .ok_or(e)?;
                    (title, Vec::new())
                }
                Err(e) => return Err(e),
            };
            specs.push(Spec {
                shortcut: Shortcut::new(id, &title, &launcher),
                art,
            });
        }
        if steam_running(self.steam_status().steam_root.as_deref()) {
            tracing::warn!("Steam is running: restart it to see the new shortcuts");
        }
        blocking(move || {
            let mut results = Vec::new();
            for (config_dir, user) in &targets {
                results.extend(apply_adds(config_dir, &specs, user)?);
            }
            Ok(results)
        })
        .await
    }

    /// Remove the shortcuts (and grid art) Plume added for `ids`. Returns how many
    /// shortcut entries were removed across all Steam users.
    pub async fn steam_remove_shortcuts(&self, ids: &[String]) -> Result<usize> {
        let targets = match self.steam_targets() {
            Ok(t) => t,
            Err(_) => return Ok(0),
        };
        let ids = ids.to_vec();
        blocking(move || {
            let mut n = 0;
            for (config_dir, _) in &targets {
                n += apply_removes(config_dir, &ids)?;
            }
            Ok(n)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &str) -> Vdf {
        Vdf::str(v)
    }

    /// A hand-built `shortcuts.vdf` with a foreign entry that has fields and types we do
    /// not manage (including a float, a u64 and nested maps).
    fn fixture() -> Vec<u8> {
        let foreign: Entries = vec![
            ("appid".into(), Vdf::Int(-1_234_567_890)),
            ("AppName".into(), s("Some Other Game")),
            ("Exe".into(), s("\"/opt/other/run\"")),
            ("StartDir".into(), s("\"/opt/other/\"")),
            ("icon".into(), s("/opt/other/icon.png")),
            ("LaunchOptions".into(), s("--fullscreen")),
            ("IsHidden".into(), Vdf::Int(0)),
            ("LastPlayTime".into(), Vdf::Int(1_700_000_000)),
            ("MyCustomField".into(), s("keep me")),
            ("MyFloat".into(), Vdf::Float(0x3f80_0000)),
            ("MyBig".into(), Vdf::U64(0x0123_4567_89ab_cdef)),
            (
                "tags".into(),
                Vdf::Map(vec![("0".into(), s("Favorites")), ("1".into(), s("Co-op"))]),
            ),
            (
                "Nested".into(),
                Vdf::Map(vec![(
                    "x".into(),
                    Vdf::Map(vec![("y".into(), Vdf::Int(7))]),
                )]),
            ),
        ];
        let root: Entries = vec![(
            "shortcuts".into(),
            Vdf::Map(vec![("0".into(), Vdf::Map(foreign))]),
        )];
        write_vdf(&root)
    }

    #[test]
    fn vdf_wire_format() {
        let root: Entries = vec![(
            "shortcuts".into(),
            Vdf::Map(vec![(
                "0".into(),
                Vdf::Map(vec![
                    ("appid".into(), Vdf::Int(1)),
                    ("AppName".into(), s("A")),
                ]),
            )]),
        )];
        let mut want = Vec::new();
        want.extend(b"\x00shortcuts\x00");
        want.extend(b"\x000\x00");
        want.extend(b"\x02appid\x00\x01\x00\x00\x00");
        want.extend(b"\x01AppName\x00A\x00");
        want.extend(b"\x08\x08\x08");
        assert_eq!(write_vdf(&root), want);
        assert_eq!(parse_vdf(&want).unwrap(), root);
    }

    #[test]
    fn round_trip_is_byte_identical() {
        let bytes = fixture();
        let parsed = parse_vdf(&bytes).unwrap();
        assert_eq!(write_vdf(&parsed), bytes);
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_vdf(b"\x00shortcuts\x00\x01abc").is_err());
        assert!(parse_vdf(b"\x09x\x00").is_err());
        assert!(parse_vdf(b"\x02k\x00\x01").is_err());
        assert!(parse_vdf(b"").unwrap().is_empty());
    }

    #[test]
    fn app_id_has_high_bit_and_is_stable() {
        let exe = "\"/usr/bin/plume-desktop\"";
        let id = shortcut_app_id(exe, "Celeste");
        assert!(id & 0x8000_0000 != 0);
        assert_eq!(id, shortcut_app_id(exe, "Celeste"));
        assert_ne!(id, shortcut_app_id(exe, "Hades"));
        let expected = crc32fast::hash(format!("{exe}Celeste").as_bytes()) | 0x8000_0000;
        assert_eq!(id, expected);
        // Reference value computed independently: crc32("abc") = 0x352441c2.
        assert_eq!(crc32fast::hash(b"abc"), 0x3524_41c2);
        // The stored int32 is the same bit pattern.
        assert_eq!((id as i32) as u32, id);
    }

    fn launcher() -> SteamLauncher {
        SteamLauncher::Desktop {
            exe: "/usr/bin/plume-desktop".into(),
        }
    }

    #[test]
    fn upsert_preserves_unknown_entries_and_fields() {
        let mut root = parse_vdf(&fixture()).unwrap();
        let sc = Shortcut::new("celeste", "Celeste", &launcher());
        assert_eq!(sc.exe, "\"/usr/bin/plume-desktop\"");
        assert_eq!(sc.start_dir, "\"/usr/bin\"");
        assert_eq!(sc.launch_options, "--play celeste");
        let app_id = upsert_shortcut(&mut root, &sc);
        assert_eq!(app_id, shortcut_app_id(&sc.exe, "Celeste"));

        let Vdf::Map(list) = &root[0].1 else { panic!() };
        assert_eq!(list.len(), 2);
        // the foreign entry is untouched
        let original = parse_vdf(&fixture()).unwrap();
        let Vdf::Map(orig_list) = &original[0].1 else {
            panic!()
        };
        assert_eq!(list[0], orig_list[0]);
        // ours is appended with key "1" and carries the tag
        assert_eq!(list[1].0, "1");
        let Vdf::Map(e) = &list[1].1 else { panic!() };
        assert_eq!(find_key(e, "appid"), Some(&Vdf::Int(app_id as i32)));
        assert_eq!(find_key(e, "AppName"), Some(&s("Celeste")));
        assert!(entry_has_tag(e, "plume:celeste"));

        // it serializes and parses back
        let again = parse_vdf(&write_vdf(&root)).unwrap();
        assert_eq!(again, root);
    }

    #[test]
    fn upsert_updates_in_place_and_keeps_user_edits() {
        let mut root = vec![];
        let sc = Shortcut::new("celeste", "Celeste", &launcher());
        upsert_shortcut(&mut root, &sc);
        // the user customizes the entry in Steam
        {
            let list = shortcuts_mut(&mut root);
            let Vdf::Map(e) = &mut list[0].1 else {
                panic!()
            };
            set_field(e, "LastPlayTime", Vdf::Int(42));
            set_field(e, "Custom", s("x"));
            if let Some((_, Vdf::Map(t))) = e.iter_mut().find(|(k, _)| k == "tags") {
                t.push(("1".into(), s("Mine")));
            }
        }
        let sc2 = Shortcut::new(
            "celeste",
            "Celeste",
            &SteamLauncher::Cli {
                exe: "/bin/plume".into(),
            },
        );
        let id2 = upsert_shortcut(&mut root, &sc2);
        let list = shortcuts_mut(&mut root);
        assert_eq!(list.len(), 1, "must update, not duplicate");
        let Vdf::Map(e) = &list[0].1 else { panic!() };
        assert_eq!(find_key(e, "LaunchOptions"), Some(&s("play celeste --yes")));
        assert_eq!(find_key(e, "Exe"), Some(&s("\"/bin/plume\"")));
        assert_eq!(find_key(e, "appid"), Some(&Vdf::Int(id2 as i32)));
        assert_eq!(find_key(e, "LastPlayTime"), Some(&Vdf::Int(42)));
        assert_eq!(find_key(e, "Custom"), Some(&s("x")));
        assert!(entry_has_tag(e, "plume:celeste"));
        assert!(entry_has_tag(e, "Mine"));
    }

    #[test]
    fn remove_only_touches_ours_and_renumbers() {
        let mut root = parse_vdf(&fixture()).unwrap();
        for (id, name) in [("a", "A"), ("b", "B")] {
            upsert_shortcut(&mut root, &Shortcut::new(id, name, &launcher()));
        }
        assert_eq!(managed_shortcuts(&mut root).len(), 2);
        let removed = remove_shortcut(&mut root, "a");
        assert_eq!(removed.len(), 1);
        assert!(remove_shortcut(&mut root, "nope").is_empty());
        let list = shortcuts_mut(&mut root);
        let keys: Vec<_> = list.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, vec!["0", "1"]);
        assert_eq!(
            managed_shortcuts(&mut root),
            vec![(
                "b".to_string(),
                shortcut_app_id("\"/usr/bin/plume-desktop\"", "B")
            )]
        );
    }

    #[test]
    fn files_are_written_atomically_with_backup_and_grid_art() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = tmp.path().join("userdata/1000/config");
        let spec = |id: &str, name: &str| Spec {
            shortcut: Shortcut::new(id, name, &launcher()),
            art: vec![("cover", b"JPG".to_vec()), ("logo", b"PNG".to_vec())],
        };
        let r = apply_adds(&cfg, &[spec("celeste", "Celeste")], "1000").unwrap();
        assert_eq!(r.len(), 1);
        let app_id = r[0].app_id;
        assert_eq!(
            r[0].art_written,
            vec![format!("{app_id}p.jpg"), format!("{app_id}_logo.png")]
        );
        assert_eq!(
            std::fs::read(cfg.join(format!("grid/{app_id}p.jpg"))).unwrap(),
            b"JPG"
        );
        assert!(
            !cfg.join("shortcuts.vdf.bak").exists(),
            "no backup of a new file"
        );
        // second write keeps a backup and does not duplicate
        apply_adds(
            &cfg,
            &[spec("celeste", "Celeste"), spec("hades", "Hades")],
            "1000",
        )
        .unwrap();
        assert!(cfg.join("shortcuts.vdf.bak").exists());
        assert!(!cfg.join("shortcuts.vdf.tmp").exists());
        let mut root = read_shortcuts(&cfg.join("shortcuts.vdf")).unwrap();
        assert_eq!(managed_shortcuts(&mut root).len(), 2);
        // remove deletes the entry and its art
        assert_eq!(
            apply_removes(&cfg, &["celeste".into(), "zzz".into()]).unwrap(),
            1
        );
        assert!(!cfg.join(format!("grid/{app_id}p.jpg")).exists());
        let mut root = read_shortcuts(&cfg.join("shortcuts.vdf")).unwrap();
        assert_eq!(managed_shortcuts(&mut root).len(), 1);
    }

    #[test]
    fn discovers_roots_and_users() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        // Only roots under this test's home: a real Steam install (C:\Program Files (x86)\Steam
        // on Windows) may exist on the machine running the tests.
        let roots_here = || -> Vec<PathBuf> {
            steam_roots(h)
                .into_iter()
                .filter(|p| p.starts_with(h))
                .collect()
        };
        assert!(roots_here().is_empty());
        let real = h.join(".local/share/Steam");
        std::fs::create_dir_all(real.join("userdata/12345/config")).unwrap();
        std::fs::create_dir_all(real.join("userdata/0")).unwrap();
        std::fs::create_dir_all(real.join("userdata/anonymous")).unwrap();
        #[cfg(unix)]
        {
            std::fs::create_dir_all(h.join(".steam")).unwrap();
            std::os::unix::fs::symlink(&real, h.join(".steam/steam")).unwrap();
        }
        let roots = roots_here();
        assert_eq!(roots.len(), 1, "symlinked duplicates collapse: {roots:?}");
        assert_eq!(steam_users(&roots[0]), vec!["12345".to_string()]);
    }

    #[test]
    fn finds_a_steam_game_in_another_library_with_its_proton_prefix() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join(".local/share/Steam");
        let sd = home.path().join("sdcard");
        std::fs::create_dir_all(root.join("steamapps")).unwrap();
        // Windows paths are escaped (`\\`) in the file.
        let listed = sd.to_string_lossy().replace('\\', "\\\\");
        std::fs::write(
            root.join("steamapps/libraryfolders.vdf"),
            format!(
                "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{listed}\"\n\t}}\n}}\n"
            ),
        )
        .unwrap();
        let apps = sd.join("steamapps");
        std::fs::create_dir_all(apps.join("common/Hades II")).unwrap();
        std::fs::write(
            apps.join("appmanifest_918273645.acf"),
            "\"AppState\"\n{\n\t\"appid\"\t\t\"918273645\"\n\t\"installdir\"\t\t\"Hades II\"\n}\n",
        )
        .unwrap();
        let app = steam_app(home.path(), 918273645).unwrap();
        assert_eq!(app.install_dir, Some(apps.join("common/Hades II")));
        assert_eq!(app.proton_prefix, None);

        let pfx = apps.join("compatdata/918273645/pfx");
        std::fs::create_dir_all(pfx.join("drive_c")).unwrap();
        assert_eq!(
            steam_app(home.path(), 918273645).unwrap().proton_prefix,
            Some(pfx)
        );
        assert_eq!(steam_app(home.path(), 918273645 + 1), None);
    }
}
