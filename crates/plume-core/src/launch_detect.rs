//! Launch target detection for a game build.
//!
//! [`detect_launch`] inspects a game's file list (plus a handful of tiny files under the
//! game root) and proposes launch targets per platform. All scores are additive and the
//! constants below document each contribution. The function is deterministic: candidates
//! are sorted by score (descending), then platform, then path.
//!
//! Disk access is limited to: `goggame-*.info` (JSON), `steam_appid.txt` (also inside a
//! Goldberg-style `steam_settings/`), and the first
//! 4 bytes of at most [`MAX_MAGIC_READS`] candidate files (PE `MZ` / ELF `\x7fELF`).
//! Missing or unreadable files never cause a failure.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;

use crate::api::{LaunchCandidate, LaunchSource, LaunchSources};
use crate::manifest::FileEntry;
use crate::meta::{LaunchConfig, LaunchTarget, Platform};

// ---- score constants ----------------------------------------------------------------

/// GOG `goggame-*.info` primary play task, or GOG Linux `start.sh` at the root.
pub const SCORE_GOG_PRIMARY: f32 = 1000.0;
/// GOG non-primary play task of category `game`.
pub const SCORE_GOG_TASK: f32 = 400.0;
/// Ludusavi `launch` entry present in the manifest.
pub const SCORE_LUDUSAVI: f32 = 800.0;
/// Ludusavi entry flagged 64-bit / 32-bit.
pub const SCORE_LUDUSAVI_64: f32 = 20.0;
pub const SCORE_LUDUSAVI_32: f32 = -20.0;
/// Base score of a plausible executable found by heuristics.
pub const SCORE_BASE: f32 = 100.0;
/// File name equals the title or slug (after normalization).
pub const SCORE_NAME_EXACT: f32 = 120.0;
/// File name contains / is contained in the title or slug.
pub const SCORE_NAME_CONTAINS: f32 = 70.0;
/// Bigram similarity of at least [`NAME_SIMILARITY_MIN`] to the title or slug.
pub const SCORE_NAME_SIMILAR: f32 = 40.0;
pub const NAME_SIMILARITY_MIN: f32 = 0.6;
/// Penalty per directory level below the root (capped at [`DEPTH_PENALTY_MAX`]).
pub const SCORE_DEPTH_PENALTY: f32 = 8.0;
pub const DEPTH_PENALTY_MAX: f32 = 40.0;
/// `X.exe` next to an `X_Data/` directory.
pub const SCORE_UNITY: f32 = 60.0;
/// Root stub `X.exe` when `*/Binaries/*/*-Shipping.exe` exists.
pub const SCORE_UNREAL_STUB: f32 = 80.0;
/// The `*-Shipping.exe` itself.
pub const SCORE_SHIPPING: f32 = 20.0;
/// Size bonus: 4 points per doubling above 1 MiB, capped at [`SIZE_BONUS_MAX`].
pub const SCORE_SIZE_PER_DOUBLING: f32 = 4.0;
pub const SIZE_BONUS_MAX: f32 = 20.0;
/// 64-bit / 32-bit path or name markers.
pub const SCORE_ARCH_64: f32 = 15.0;
pub const SCORE_ARCH_32: f32 = -15.0;
/// Hard penalties (installers, redistributables, crash handlers). Candidates ending at
/// a score <= 0 are dropped.
pub const PENALTY_INSTALLER: f32 = 300.0;
pub const PENALTY_REPORT: f32 = 200.0;
pub const PENALTY_AUX: f32 = 80.0; // server / editor / benchmark
pub const PENALTY_CONFIG: f32 = 60.0; // config / settings
pub const PENALTY_LAUNCHER: f32 = 30.0; // slight: some games need their launcher
/// Verification could not read the file (kept, but slightly demoted).
pub const PENALTY_UNVERIFIED: f32 = 10.0;

/// Upper bound on file-magic reads.
pub const MAX_MAGIC_READS: usize = 200;

/// Directory names (any path segment) that never contain the main executable.
const SKIP_DIRS: &[&str] = &[
    "_commonredist",
    "__redist",
    "redist",
    "directx",
    "support",
    "tools",
    "__support",
    "installers",
    "commonappdata",
];

const INSTALLER_WORDS: &[&str] = &[
    "unins",
    "uninstall",
    "setup",
    "install",
    "vcredist",
    "vc_redist",
    "vc-redist",
    "dxsetup",
    "dxwebsetup",
    "dotnet",
    "redist",
    "crashhandler",
    "crashpad",
    "crash",
    "prereq",
];

/// A Ludusavi `launch` entry for the game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LudusaviLaunch {
    /// `"<base>/Game.exe"` (the `<base>` / `<root>` prefix is stripped).
    pub template: String,
    pub os: Option<String>,
    pub bit: Option<u8>,
}

pub struct DetectInput<'a> {
    pub root: &'a Path,
    pub files: &'a [FileEntry],
    pub title: &'a str,
    pub slug: &'a str,
    pub ludusavi: &'a [LudusaviLaunch],
}

#[derive(Debug, Clone, Default)]
pub struct DetectedLaunch {
    pub launch: LaunchConfig,
    pub sources: LaunchSources,
    /// All candidates, sorted by score descending.
    pub candidates: Vec<LaunchCandidate>,
    pub gog_id: Option<u64>,
    pub steam_appid: Option<u64>,
    /// Achievement SDKs in the build ([`crate::achievements::detect_sdk`]).
    pub achievements: crate::achievements::SdkDetection,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Magic {
    Pe,
    Elf,
    None,
}

struct Cand {
    platform: Platform,
    exe: String,
    args: Vec<String>,
    working_dir: Option<String>,
    source: LaunchSource,
    score: f32,
    reasons: Vec<String>,
    magic: Magic,
}

fn plat_rank(p: Platform) -> u8 {
    match p {
        Platform::Windows => 0,
        Platform::Linux => 1,
        Platform::Macos => 2,
    }
}

pub fn detect_launch(input: &DetectInput) -> DetectedLaunch {
    let by_lower: HashMap<String, &FileEntry> = input
        .files
        .iter()
        .map(|f| (f.path.to_lowercase(), f))
        .collect();
    let mut out = DetectedLaunch::default();
    let mut cands: Vec<Cand> = Vec::new();

    out.achievements = crate::achievements::detect_sdk(input.files.iter().map(|f| f.path.as_str()));

    // steam_appid.txt at the root, then next to / inside a Goldberg-style `steam_settings/`.
    let mut appid_files = vec!["steam_appid.txt".to_string()];
    for dir in &out.achievements.goldberg_dirs {
        let pre = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        appid_files.push(format!("{pre}steam_settings/steam_appid.txt"));
        appid_files.push(format!("{pre}steam_appid.txt"));
    }
    for rel in appid_files {
        let Some(entry) = by_lower.get(&rel.to_lowercase()) else {
            continue;
        };
        if let Ok(s) = std::fs::read_to_string(input.root.join(&entry.path)) {
            out.steam_appid = s.trim().trim_start_matches('\u{feff}').parse::<u64>().ok();
            if out.steam_appid.is_some() {
                break;
            }
        }
    }

    // GOG info files.
    let mut info_files: Vec<&FileEntry> = input
        .files
        .iter()
        .filter(|f| {
            let l = f.path.to_lowercase();
            !l.contains('/') && l.starts_with("goggame-") && l.ends_with(".info")
        })
        .collect();
    info_files.sort_by(|a, b| a.path.cmp(&b.path));
    for f in info_files {
        let Ok(text) = std::fs::read_to_string(input.root.join(&f.path)) else {
            continue;
        };
        let Ok(json) =
            serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}'))
        else {
            continue;
        };
        let id = json
            .get("gameId")
            .and_then(|v| {
                v.as_str()
                    .and_then(|s| s.parse().ok())
                    .or_else(|| v.as_u64())
            })
            .or_else(|| {
                f.path
                    .to_lowercase()
                    .trim_start_matches("goggame-")
                    .trim_end_matches(".info")
                    .parse()
                    .ok()
            });
        if out.gog_id.is_none() {
            out.gog_id = id;
        }
        let Some(tasks) = json.get("playTasks").and_then(|v| v.as_array()) else {
            continue;
        };
        for t in tasks {
            if t.get("type").and_then(|v| v.as_str()).unwrap_or("FileTask") != "FileTask" {
                continue;
            }
            let primary = t
                .get("isPrimary")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let category = t.get("category").and_then(|v| v.as_str()).unwrap_or("game");
            if !primary && category != "game" {
                continue;
            }
            let Some(path) = t.get("path").and_then(|v| v.as_str()) else {
                continue;
            };
            let norm = path.replace('\\', "/");
            let norm = norm.trim_start_matches("./").trim_start_matches('/');
            let Some(entry) = by_lower.get(&norm.to_lowercase()) else {
                continue;
            };
            let args = t
                .get("arguments")
                .and_then(|v| v.as_str())
                .map(split_args)
                .unwrap_or_default();
            let working_dir = t
                .get("workingDir")
                .and_then(|v| v.as_str())
                .map(|w| w.replace('\\', "/").trim_matches('/').to_string())
                .filter(|w| !w.is_empty() && !w.starts_with('.'));
            let (score, reason) = if primary {
                (SCORE_GOG_PRIMARY, "GOG primary play task")
            } else {
                (SCORE_GOG_TASK, "GOG play task")
            };
            cands.push(Cand {
                platform: Platform::Windows,
                exe: entry.path.clone(),
                args,
                working_dir,
                source: LaunchSource::Gog,
                score,
                reasons: vec![reason.into()],
                magic: Magic::None,
            });
        }
    }

    // GOG Linux start.sh.
    if let Some(e) = by_lower.get("start.sh") {
        cands.push(Cand {
            platform: Platform::Linux,
            exe: e.path.clone(),
            args: vec![],
            working_dir: None,
            source: LaunchSource::Gog,
            score: SCORE_GOG_PRIMARY,
            reasons: vec!["GOG Linux start.sh".into()],
            magic: Magic::None,
        });
    }

    // Ludusavi launch entries.
    for l in input.ludusavi {
        let t = l.template.replace('\\', "/");
        let rel = t
            .strip_prefix("<base>/")
            .or_else(|| t.strip_prefix("<root>/"))
            .unwrap_or(&t)
            .trim_start_matches('/');
        let Some(entry) = by_lower.get(&rel.to_lowercase()) else {
            continue;
        };
        let lower = entry.path.to_lowercase();
        let os = l.os.as_deref().map(|s| s.to_lowercase());
        let platform = match os.as_deref() {
            Some("windows") => Platform::Windows,
            Some("linux") => Platform::Linux,
            Some("mac") | Some("macos") | Some("osx") => Platform::Macos,
            _ if lower.ends_with(".exe") => Platform::Windows,
            _ if lower.contains(".app/") => Platform::Macos,
            _ => Platform::Linux,
        };
        let (bonus, bit) = match l.bit {
            Some(64) => (SCORE_LUDUSAVI_64, "64-bit"),
            Some(32) => (SCORE_LUDUSAVI_32, "32-bit"),
            _ => (0.0, "any-bit"),
        };
        cands.push(Cand {
            platform,
            exe: entry.path.clone(),
            args: vec![],
            working_dir: None,
            source: LaunchSource::Ludusavi,
            score: SCORE_LUDUSAVI + bonus,
            reasons: vec![format!("Ludusavi launch entry ({bit})")],
            magic: Magic::None,
        });
    }

    heuristics(input, &by_lower, &mut cands);

    // Verify magic for heuristic candidates (best first, capped), drop failures.
    let mut order: Vec<usize> = (0..cands.len()).collect();
    order.sort_by(|&a, &b| {
        cands[b]
            .score
            .partial_cmp(&cands[a].score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| cands[a].exe.cmp(&cands[b].exe))
    });
    let mut reads = 0usize;
    let mut drop: HashSet<usize> = HashSet::new();
    for i in order {
        let c = &mut cands[i];
        if c.magic == Magic::None {
            continue;
        }
        if reads >= MAX_MAGIC_READS {
            drop.insert(i);
            continue;
        }
        reads += 1;
        match read_magic(&input.root.join(&c.exe)) {
            Some(m) => {
                let ok = match c.magic {
                    Magic::Pe => m[..2] == *b"MZ",
                    Magic::Elf => m == *b"\x7fELF",
                    Magic::None => true,
                };
                if ok {
                    c.reasons.push(
                        if c.magic == Magic::Pe {
                            "PE executable"
                        } else {
                            "ELF executable"
                        }
                        .into(),
                    );
                } else {
                    drop.insert(i);
                }
            }
            None => {
                c.score -= PENALTY_UNVERIFIED;
                c.reasons.push("unverified".into());
            }
        }
    }
    let mut cands: Vec<Cand> = cands
        .into_iter()
        .enumerate()
        .filter(|(i, c)| !drop.contains(i) && c.score > 0.0)
        .map(|(_, c)| c)
        .collect();

    // Merge duplicates, keep the best.
    cands.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(plat_rank(a.platform).cmp(&plat_rank(b.platform)))
            .then_with(|| a.exe.cmp(&b.exe))
    });
    let mut seen: HashSet<(u8, String)> = HashSet::new();
    cands.retain(|c| seen.insert((plat_rank(c.platform), c.exe.to_lowercase())));

    for c in &cands {
        let (slot, src) = match c.platform {
            Platform::Windows => (&mut out.launch.windows, &mut out.sources.windows),
            Platform::Linux => (&mut out.launch.linux, &mut out.sources.linux),
            Platform::Macos => (&mut out.launch.macos, &mut out.sources.macos),
        };
        if slot.is_none() {
            *slot = Some(LaunchTarget {
                exe: c.exe.clone(),
                args: c.args.clone(),
                working_dir: c.working_dir.clone(),
                env: Default::default(),
            });
            *src = c.source;
        }
    }
    out.candidates = cands
        .into_iter()
        .map(|c| LaunchCandidate {
            platform: c.platform,
            exe: c.exe,
            args: c.args,
            working_dir: c.working_dir,
            source: c.source,
            score: c.score,
            reason: c.reasons.join(", "),
        })
        .collect();
    out
}

fn heuristics(input: &DetectInput, by_lower: &HashMap<String, &FileEntry>, cands: &mut Vec<Cand>) {
    let names: Vec<String> = [input.title, input.slug]
        .iter()
        .map(|s| norm_name(s))
        .filter(|s| !s.is_empty())
        .collect();
    let has_shipping = input.files.iter().any(|f| {
        let l = f.path.to_lowercase();
        l.contains("/binaries/") && l.ends_with("-shipping.exe")
    });
    // Sorted for determinism regardless of input order.
    let mut files: Vec<&FileEntry> = input.files.iter().collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));

    for f in files {
        let lower = f.path.to_lowercase();
        let segs: Vec<&str> = lower.split('/').collect();
        let file = *segs.last().unwrap_or(&"");
        let dirs = &segs[..segs.len().saturating_sub(1)];
        if dirs
            .iter()
            .any(|d| SKIP_DIRS.contains(d) || d.contains("redist"))
        {
            continue;
        }
        let (stem, ext) = match file.rsplit_once('.') {
            Some((s, e)) => (s, e),
            None => (file, ""),
        };

        // Platform / kind.
        let (platform, magic, kind) = if ext == "exe" {
            (Platform::Windows, Magic::Pe, "Windows executable")
        } else if lower.contains(".app/contents/macos/") && dirs.last() == Some(&"macos") {
            (Platform::Macos, Magic::None, "macOS app bundle")
        } else if ext == "sh" && f.executable {
            (Platform::Linux, Magic::None, "shell script")
        } else if ext == "x86_64"
            || ext == "x86"
            || (f.executable && (ext.is_empty() || ext == "bin") && !file.contains(".so"))
        {
            (Platform::Linux, Magic::Elf, "Linux binary")
        } else {
            continue;
        };

        let mut score = SCORE_BASE;
        let mut reasons: Vec<String> = vec![kind.to_string()];
        let add = |s: f32, r: &str, score: &mut f32, reasons: &mut Vec<String>| {
            *score += s;
            reasons.push(r.to_string());
        };

        // Penalties by file name.
        let stem_flat = stem.replace(['-', ' '], "_");
        if INSTALLER_WORDS.iter().any(|w| stem_flat.contains(w)) {
            add(
                -PENALTY_INSTALLER,
                "looks like an installer/crash tool",
                &mut score,
                &mut reasons,
            );
        } else if stem.contains("report") {
            add(
                -PENALTY_REPORT,
                "looks like a report tool",
                &mut score,
                &mut reasons,
            );
        } else if stem.contains("server") || stem.contains("editor") || stem.contains("benchmark") {
            add(-PENALTY_AUX, "auxiliary tool", &mut score, &mut reasons);
        } else if stem.contains("config") || stem.contains("settings") {
            add(
                -PENALTY_CONFIG,
                "config/settings tool",
                &mut score,
                &mut reasons,
            );
        } else if stem.contains("launcher") {
            add(-PENALTY_LAUNCHER, "launcher", &mut score, &mut reasons);
        }

        // Name match.
        let n = norm_name(stem);
        if !n.is_empty() {
            if names.contains(&n) {
                add(SCORE_NAME_EXACT, "matches title", &mut score, &mut reasons);
            } else if names
                .iter()
                .any(|t| n.len() >= 3 && t.len() >= 3 && (t.contains(&n) || n.contains(t.as_str())))
            {
                add(
                    SCORE_NAME_CONTAINS,
                    "similar to title",
                    &mut score,
                    &mut reasons,
                );
            } else if names.iter().any(|t| dice(t, &n) >= NAME_SIMILARITY_MIN) {
                add(
                    SCORE_NAME_SIMILAR,
                    "resembles title",
                    &mut score,
                    &mut reasons,
                );
            }
        }

        // Depth.
        let depth = dirs.len() as f32;
        if depth > 0.0 {
            score -= (depth * SCORE_DEPTH_PENALTY).min(DEPTH_PENALTY_MAX);
        }

        // Unity / Unreal layouts.
        let prefix = if dirs.is_empty() {
            String::new()
        } else {
            format!("{}/", dirs.join("/"))
        };
        let data_dir = format!("{prefix}{stem}_data/");
        if (platform == Platform::Windows || platform == Platform::Linux)
            && (by_lower.keys().any(|k| k.starts_with(&data_dir)))
        {
            add(SCORE_UNITY, "Unity layout", &mut score, &mut reasons);
        }
        if platform == Platform::Windows && has_shipping {
            if stem.ends_with("-shipping") {
                add(
                    SCORE_SHIPPING,
                    "Unreal shipping build",
                    &mut score,
                    &mut reasons,
                );
            } else if dirs.len() <= 1 && !lower.contains("/binaries/") {
                add(
                    SCORE_UNREAL_STUB,
                    "Unreal launcher stub",
                    &mut score,
                    &mut reasons,
                );
            }
        }

        // Size.
        if f.size > (1 << 20) {
            let doublings = (f.size as f64 / (1u64 << 20) as f64).log2() as f32;
            score += (doublings * SCORE_SIZE_PER_DOUBLING).min(SIZE_BONUS_MAX);
        }

        // Architecture.
        let arch = arch_of(dirs, stem);
        match arch {
            Some(true) => add(SCORE_ARCH_64, "64-bit", &mut score, &mut reasons),
            Some(false) => add(SCORE_ARCH_32, "32-bit", &mut score, &mut reasons),
            None => {}
        }

        cands.push(Cand {
            platform,
            exe: f.path.clone(),
            args: vec![],
            working_dir: None,
            source: LaunchSource::Detected,
            score,
            reasons,
            magic,
        });
    }
}

/// `Some(true)` for 64-bit markers, `Some(false)` for 32-bit ones.
fn arch_of(dirs: &[&str], stem: &str) -> Option<bool> {
    let m64 = |s: &str| {
        matches!(
            s,
            "x64" | "win64" | "bin64" | "x86_64" | "amd64" | "linux64" | "x86-64"
        )
    };
    let m32 = |s: &str| matches!(s, "x86" | "win32" | "bin32" | "linux32" | "i386");
    if dirs.iter().any(|d| m64(d)) || m64(stem) || stem.ends_with("64") || stem.ends_with("_x64") {
        return Some(true);
    }
    if dirs.iter().any(|d| m32(d)) || m32(stem) || stem.ends_with("32") || stem.ends_with("_x86") {
        return Some(false);
    }
    None
}

fn read_magic(path: &Path) -> Option<[u8; 4]> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = [0u8; 4];
    let mut n = 0;
    while n < 4 {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => return None,
        }
    }
    Some(buf)
}

/// Lowercase alphanumerics, with common binary suffixes stripped.
fn norm_name(s: &str) -> String {
    let mut n: String = s
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    for suf in ["win64shipping", "shipping", "x8664", "x64", "win64", "64"] {
        if n.len() > suf.len() + 1 && n.ends_with(suf) {
            n.truncate(n.len() - suf.len());
        }
    }
    n
}

fn dice(a: &str, b: &str) -> f32 {
    let bg = |s: &str| -> Vec<(char, char)> {
        let c: Vec<char> = s.chars().collect();
        c.windows(2).map(|w| (w[0], w[1])).collect()
    };
    let (x, y) = (bg(a), bg(b));
    if x.is_empty() || y.is_empty() {
        return 0.0;
    }
    let mut used = vec![false; y.len()];
    let mut hits = 0usize;
    for p in &x {
        if let Some(i) = (0..y.len()).find(|&i| !used[i] && y[i] == *p) {
            used[i] = true;
            hits += 1;
        }
    }
    2.0 * hits as f32 / (x.len() + y.len()) as f32
}

/// Minimal shell-style argument splitting (whitespace, double/single quotes).
fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for c in s.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '"') | (None, '\'') => {
                quote = Some(c);
                started = true;
            }
            (None, c) if c.is_whitespace() => {
                if started || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if started || !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::build_manifest;
    use std::collections::HashMap as Map;

    fn write(root: &Path, rel: &str, content: &[u8], exec: bool) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, content).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = if exec { 0o755 } else { 0o644 };
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        let _ = exec;
    }

    fn pe(size: usize) -> Vec<u8> {
        let mut v = b"MZ\x90\x00".to_vec();
        v.resize(size, 0);
        v
    }
    fn elf() -> Vec<u8> {
        let mut v = b"\x7fELF".to_vec();
        v.resize(64, 0);
        v
    }

    fn run(root: &Path, title: &str, slug: &str, lud: &[LudusaviLaunch]) -> DetectedLaunch {
        let (m, _) = build_manifest("t", None, root, &Map::new()).unwrap();
        detect_launch(&DetectInput {
            root,
            files: &m.files,
            title,
            slug,
            ludusavi: lud,
        })
    }

    #[test]
    fn gog_windows() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        let info = r#"{"gameId":"1207658924","name":"Hades","playTasks":[
          {"category":"game","isPrimary":true,"name":"Hades","path":"Hades.exe","type":"FileTask","arguments":"-windowed \"a b\"","workingDir":"x64"},
          {"category":"document","name":"Settings","path":"Settings.exe","type":"FileTask"}]}"#;
        write(r, "goggame-1207658924.info", info.as_bytes(), false);
        write(r, "Hades.exe", &pe(4096), false);
        write(r, "Settings.exe", &pe(4096), false);
        write(r, "unins000.exe", &pe(4096), false);
        write(r, "__redist/vcredist_x64.exe", &pe(4096), false);
        let out = run(r, "Hades", "hades", &[]);
        assert_eq!(out.gog_id, Some(1207658924));
        let w = out.launch.windows.unwrap();
        assert_eq!(w.exe, "Hades.exe");
        assert_eq!(w.args, vec!["-windowed", "a b"]);
        assert_eq!(w.working_dir.as_deref(), Some("x64"));
        assert_eq!(out.sources.windows, LaunchSource::Gog);
        assert!(out.launch.linux.is_none());
        assert!(!out
            .candidates
            .iter()
            .any(|c| c.exe.contains("unins") || c.exe.contains("vcredist")));
        // sorted desc
        assert!(out.candidates.windows(2).all(|p| p[0].score >= p[1].score));
    }

    #[test]
    fn gog_linux() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        write(r, "start.sh", b"#!/bin/sh\n", true);
        write(r, "game/Foo.x86_64", &elf(), true);
        write(r, "game/libfoo.so", &elf(), true);
        let out = run(r, "Foo", "foo", &[]);
        assert_eq!(out.launch.linux.unwrap().exe, "start.sh");
        assert_eq!(out.sources.linux, LaunchSource::Gog);
        assert!(out.candidates.iter().any(|c| c.exe == "game/Foo.x86_64"));
        assert!(!out.candidates.iter().any(|c| c.exe.ends_with(".so")));
    }

    #[test]
    fn unity() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        write(r, "Hollow Knight.exe", &pe(2 << 20), false);
        write(r, "Hollow Knight_Data/level0", b"x", false);
        write(r, "UnityCrashHandler64.exe", &pe(4096), false);
        write(r, "UnityPlayer.dll", &pe(4096), false);
        let out = run(r, "Hollow Knight", "hollow-knight", &[]);
        let w = out.launch.windows.unwrap();
        assert_eq!(w.exe, "Hollow Knight.exe");
        assert_eq!(out.sources.windows, LaunchSource::Detected);
        assert_eq!(out.candidates.len(), 1);
        assert!(out.candidates[0].reason.contains("Unity"));
    }

    #[test]
    fn unreal_prefers_stub() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        write(r, "Game.exe", &pe(200_000), false);
        write(
            r,
            "Game/Binaries/Win64/Game-Win64-Shipping.exe",
            &pe(80 << 20),
            false,
        );
        write(
            r,
            "Engine/Extras/Redist/en-us/UE4PrereqSetup_x64.exe",
            &pe(4096),
            false,
        );
        let out = run(r, "Some Long Title", "some-long-title", &[]);
        assert_eq!(out.launch.windows.unwrap().exe, "Game.exe");
        assert!(out
            .candidates
            .iter()
            .any(|c| c.exe.ends_with("Shipping.exe")));
        assert!(!out.candidates.iter().any(|c| c.exe.contains("Prereq")));
    }

    #[test]
    fn name_match_tiebreak() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        write(r, "launcher.exe", &pe(3 << 20), false);
        write(r, "config.exe", &pe(3 << 20), false);
        write(r, "Celeste.exe", &pe(1 << 20), false);
        let out = run(r, "Celeste", "celeste", &[]);
        assert_eq!(out.launch.windows.unwrap().exe, "Celeste.exe");
        assert_eq!(out.candidates[0].exe, "Celeste.exe");
    }

    #[test]
    fn ludusavi_prefers_64() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        write(r, "bin/game32", &elf(), true);
        write(r, "bin64/game64", &elf(), true);
        write(r, "random.exe", &pe(100), false);
        let lud = vec![
            LudusaviLaunch {
                template: "<base>/bin/game32".into(),
                os: Some("linux".into()),
                bit: Some(32),
            },
            LudusaviLaunch {
                template: "<base>/bin64/game64".into(),
                os: Some("linux".into()),
                bit: Some(64),
            },
            LudusaviLaunch {
                template: "<base>/missing.exe".into(),
                os: Some("windows".into()),
                bit: None,
            },
            LudusaviLaunch {
                template: "<base>/Random.EXE".into(),
                os: Some("windows".into()),
                bit: None,
            },
        ];
        let out = run(r, "Zzz", "zzz", &lud);
        assert_eq!(out.launch.linux.unwrap().exe, "bin64/game64");
        assert_eq!(out.sources.linux, LaunchSource::Ludusavi);
        assert_eq!(out.launch.windows.unwrap().exe, "random.exe");
        assert_eq!(out.sources.windows, LaunchSource::Ludusavi);
    }

    #[test]
    fn steam_appid() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        write(r, "steam_appid.txt", b"504230\r\n", false);
        write(r, "Celeste.exe", &pe(100), false);
        let out = run(r, "Celeste", "celeste", &[]);
        assert_eq!(out.steam_appid, Some(504230));
        assert_eq!(out.gog_id, None);
    }

    #[test]
    fn goldberg_appid_and_sdk() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        write(r, "Game.exe", &pe(100), false);
        write(r, "bin/steam_api64.dll", b"x", false);
        write(
            r,
            "bin/steam_settings/steam_appid.txt",
            b"\xef\xbb\xbf440\n",
            false,
        );
        write(r, "bin/steam_settings/achievements.json", b"[]", false);
        let out = run(r, "Game", "game", &[]);
        assert_eq!(out.steam_appid, Some(440));
        assert_eq!(
            out.achievements.sdk,
            crate::achievements::AchievementSdk::Goldberg
        );
        assert_eq!(out.achievements.goldberg_dirs, vec!["bin".to_string()]);
    }

    #[test]
    fn macos_app() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        write(r, "Foo.app/Contents/MacOS/Foo", b"\xcf\xfa\xed\xfe", true);
        write(r, "Foo.app/Contents/Info.plist", b"<plist/>", false);
        let out = run(r, "Foo", "foo", &[]);
        assert_eq!(out.launch.macos.unwrap().exe, "Foo.app/Contents/MacOS/Foo");
        assert!(out.launch.windows.is_none());
    }

    #[test]
    fn nothing_launchable() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        write(r, "readme.txt", b"hi", false);
        write(r, "data/level.pak", b"x", false);
        write(r, "unins000.exe", &pe(100), false);
        write(r, "support/tool.exe", &pe(100), false);
        write(r, "fake.exe", b"not a pe file", false);
        let out = run(r, "Nope", "nope", &[]);
        assert!(out.candidates.is_empty());
        assert!(
            out.launch.windows.is_none()
                && out.launch.linux.is_none()
                && out.launch.macos.is_none()
        );
        assert_eq!(out.sources, LaunchSources::default());
    }

    #[test]
    fn missing_root_is_robust() {
        let files = vec![FileEntry {
            path: "A.exe".into(),
            size: 10,
            sha256: String::new(),
            executable: false,
        }];
        let out = detect_launch(&DetectInput {
            root: Path::new("/nonexistent/plume"),
            files: &files,
            title: "A",
            slug: "a",
            ludusavi: &[],
        });
        assert_eq!(out.launch.windows.unwrap().exe, "A.exe");
    }

    #[test]
    fn arg_splitting() {
        assert_eq!(
            split_args("-a  \"b c\" 'd' e=f"),
            vec!["-a", "b c", "d", "e=f"]
        );
        assert!(split_args("").is_empty());
    }
}
