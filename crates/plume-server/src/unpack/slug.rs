//! Game slug derivation from installer / archive file names.
//!
//! `setup_hollow_knight_1.5.78.11833_(64bit)_(51298).exe` -> `hollow-knight`,
//! `Celeste v1.4.zip` -> `celeste`, `stardew_valley_1_6_9_24310_70161.sh` -> `stardew-valley`.

use std::collections::BTreeMap;

/// Words that carry no title information.
const NOISE: &[&str] = &[
    "setup",
    "gog",
    "installer",
    "install",
    "win",
    "windows",
    "win32",
    "win64",
    "linux",
    "mac",
    "macos",
    "osx",
    "x64",
    "x86",
    "x86_64",
    "amd64",
    "64bit",
    "32bit",
    "64-bit",
    "32-bit",
    "en",
    "eng",
    "multi",
    "multilingual",
    "drmfree",
    "portable",
    "offline",
    "full",
];

/// Words that introduce a version, e.g. `build 123`, `version 1.2`.
const VERSION_WORDS: &[&str] = &["build", "version", "ver", "rev", "release"];

/// Archive extensions (longest first so `.tar.gz` beats `.gz`).
pub const KNOWN_EXTS: &[&str] = &[
    ".tar.gz", ".tar.xz", ".tar.zst", ".tar.bz2", ".tar.bz", ".tgz", ".txz", ".tzst", ".tbz2",
    ".tbz", ".tar", ".zip", ".7z", ".rar", ".exe", ".sh", ".dmg", ".pkg", ".bin", ".iso",
];

/// File name without its recognised archive/installer extension.
pub fn strip_known_ext(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    for e in KNOWN_EXTS {
        if lower.ends_with(e) {
            return &name[..name.len() - e.len()];
        }
    }
    name
}

fn is_dotted_version(p: &str) -> bool {
    let p = p.strip_prefix(['v', 'V']).unwrap_or(p);
    let p = match p.as_bytes() {
        [.., d, l] if d.is_ascii_digit() && l.is_ascii_alphabetic() => &p[..p.len() - 1],
        _ => p,
    };
    let mut parts = p.split('.');
    let first = parts.next().unwrap_or("");
    let mut n = 1;
    if first.is_empty() || !first.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    for part in parts {
        n += 1;
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    n >= 2
}

fn is_v_number(p: &str) -> bool {
    let b = p.as_bytes();
    b.len() >= 2 && (b[0] == b'v' || b[0] == b'V') && b[1].is_ascii_digit()
}

fn is_number(p: &str) -> bool {
    !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())
}

fn clean(piece: &str) -> String {
    piece
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase()
}

/// Remove `(...)` and `[...]` groups.
fn strip_groups(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0usize;
    for c in s.chars() {
        match c {
            '(' | '[' | '{' => {
                depth += 1;
                out.push(' ');
            }
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// Derive a slug from a loose archive/installer file name. `None` if nothing usable remains.
pub fn slug_from_file_name(file_name: &str) -> Option<String> {
    slug_from_stem(strip_known_ext(file_name))
}

/// Like [`slug_from_file_name`] for an already extension-less stem.
pub fn slug_from_stem(stem: &str) -> Option<String> {
    let s = strip_groups(stem);
    let pieces: Vec<&str> = s
        .split([' ', '_', '-', '+', ','])
        .flat_map(|p| {
            // Scene-style `Game.Name.v1.2`: split on dots unless the piece is a version.
            if is_dotted_version(p) || is_v_number(p) {
                vec![p]
            } else {
                p.split('.').collect()
            }
        })
        .map(|p| p.trim_matches('.'))
        .filter(|p| !p.is_empty())
        .collect();

    // Cut at the first version marker (never at the very first piece: that is the title).
    let mut cut = pieces.len();
    for (i, p) in pieces.iter().enumerate() {
        if i == 0 {
            continue;
        }
        let lower = p.to_ascii_lowercase();
        let version_word = VERSION_WORDS.contains(&lower.as_str())
            && pieces.get(i + 1).is_some_and(|n| {
                n.bytes().next().is_some_and(|b| b.is_ascii_digit()) || is_v_number(n)
            });
        if is_dotted_version(p) || is_v_number(p) || version_word {
            cut = i;
            break;
        }
    }
    let mut kept: Vec<String> = pieces[..cut]
        .iter()
        .filter(|p| !NOISE.contains(&p.to_ascii_lowercase().as_str()))
        .map(|p| (*p).to_string())
        .collect();

    // Trailing run of plain numbers = underscore-separated version / build ids.
    let mut run_start = kept.len();
    while run_start > 0 && is_number(&kept[run_start - 1]) {
        run_start -= 1;
    }
    let run = kept.len() - run_start;
    if run_start > 0 && run > 0 {
        let first_is_year = kept[run_start].len() == 4
            && kept[run_start]
                .parse::<u32>()
                .is_ok_and(|y| (1980..=2099).contains(&y));
        // Keep a year-like first number ("cyberpunk 2077 2 0 0 1234") or a lone short number
        // ("portal 2"); everything else in the run is version / build noise.
        let keep =
            usize::from((run >= 2 && first_is_year) || (run == 1 && kept[run_start].len() < 5));
        kept.truncate(run_start + keep);
    }

    let cleaned: Vec<String> = kept
        .iter()
        .map(|p| clean(p))
        .filter(|p| !p.is_empty())
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    let slug = cleaned.join("-");
    plume_core::meta::is_valid_slug(&slug).then_some(slug)
}

/// Slug for a game directory in the library: its own name when that is already a valid slug
/// (so existing ids never change), else derived like an archive name
/// (`Kaizen - A Factory Story` -> `kaizen-a-factory-story`).
pub fn slug_from_dir_name(name: &str) -> Option<String> {
    if plume_core::meta::is_valid_slug(name) {
        return Some(name.to_string());
    }
    if name.starts_with('.') {
        return None;
    }
    slug_from_stem(name)
}

/// Default display title for a directory whose name is not itself a slug: the name without
/// `(...)` / `[...]` groups and with whitespace collapsed (`Hades [GOG]` -> `Hades`).
pub fn title_from_dir_name(name: &str) -> Option<String> {
    let t = strip_groups(name)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let t = t.trim_matches(|c: char| c == '-' || c == '_' || c.is_whitespace());
    (!t.is_empty()).then(|| t.to_string())
}

/// Assign slugs to the library's directory names. Returns `slug -> directory name` and a
/// warning per directory that was skipped (no usable slug, or another directory already has
/// it; a directory whose name *is* the slug wins, then the first by name).
pub fn assign_dir_slugs<'a>(
    names: impl IntoIterator<Item = &'a str>,
) -> (BTreeMap<String, String>, Vec<String>) {
    let mut names: Vec<&str> = names.into_iter().filter(|n| !n.starts_with('.')).collect();
    // Exact-slug names first so they keep their id, then by name for a stable result.
    names.sort_by_key(|n| (!plume_core::meta::is_valid_slug(n), *n));
    let mut out = BTreeMap::new();
    let mut warnings = Vec::new();
    for name in names {
        match slug_from_dir_name(name) {
            None => warnings.push(format!(
                "{name}: cannot derive a game slug from this directory name, skipped"
            )),
            Some(slug) => {
                if let Some(other) = out.get(&slug) {
                    warnings.push(format!(
                        "{name}: same game slug `{slug}` as directory {other}, skipped"
                    ));
                } else {
                    out.insert(slug, name.to_string());
                }
            }
        }
    }
    (out, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_names() {
        let d = |n: &str| slug_from_dir_name(n);
        assert_eq!(d("hollow-knight").as_deref(), Some("hollow-knight"));
        // already valid: kept verbatim, even with a version in it
        assert_eq!(d("celeste-1.4").as_deref(), Some("celeste-1.4"));
        assert_eq!(d("Megabonk").as_deref(), Some("megabonk"));
        assert_eq!(
            d("Kaizen - A Factory Story").as_deref(),
            Some("kaizen-a-factory-story")
        );
        assert_eq!(d("Celeste v1.4 [GOG]").as_deref(), Some("celeste"));
        assert_eq!(d(".hidden"), None);
        assert_eq!(d("()"), None);

        assert_eq!(
            title_from_dir_name("Kaizen - A Factory Story").as_deref(),
            Some("Kaizen - A Factory Story")
        );
        assert_eq!(
            title_from_dir_name("Hades  [GOG]").as_deref(),
            Some("Hades")
        );
    }

    #[test]
    fn slug_collisions() {
        let (m, w) = assign_dir_slugs(["Megabonk", "megabonk", "Kaizen", "()", ".git"]);
        assert_eq!(m.get("megabonk").map(String::as_str), Some("megabonk"));
        assert_eq!(m.get("kaizen").map(String::as_str), Some("Kaizen"));
        assert_eq!(m.len(), 2);
        assert_eq!(w.len(), 2, "{w:?}");
    }

    fn s(n: &str) -> Option<String> {
        slug_from_file_name(n)
    }

    #[test]
    fn gog_names() {
        assert_eq!(
            s("setup_hollow_knight_1.5.78.11833_(64bit)_(51298).exe").as_deref(),
            Some("hollow-knight")
        );
        assert_eq!(s("Celeste v1.4.zip").as_deref(), Some("celeste"));
        assert_eq!(
            s("stardew_valley_1_6_9_24310_70161.sh").as_deref(),
            Some("stardew-valley")
        );
        assert_eq!(
            s("setup_the_witcher_3_wild_hunt_4.04_(64bit)_(12345).exe").as_deref(),
            Some("the-witcher-3-wild-hunt")
        );
        assert_eq!(
            s("gog_cyberpunk_2077_2.0.0.1234.sh").as_deref(),
            Some("cyberpunk-2077")
        );
        assert_eq!(s("Hades (GOG).zip").as_deref(), Some("hades"));
        assert_eq!(s("Portal 2.7z").as_deref(), Some("portal-2"));
        assert_eq!(
            s("Dead_Cells_v35_Linux.tar.gz").as_deref(),
            Some("dead-cells")
        );
        assert_eq!(
            s("setup_baldurs_gate_3_1.0.0.1_(64bit)_(54321)-1.bin").as_deref(),
            Some("baldurs-gate-3")
        );
        assert_eq!(s("setup.exe"), None);
        assert_eq!(s("Game.build.123.zip").as_deref(), Some("game"));
    }
}
