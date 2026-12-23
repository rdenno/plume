//! Game build file manifests.
//!
//! A manifest lists every file of a game build by relative path (always `/`-separated),
//! byte size and SHA-256. Clients diff it against their local install to decide which
//! files to download.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::hash::{sha256_bytes, sha256_file};
use crate::{Error, Result};

/// Files/directories at the root of a game directory that are metadata, not game data.
pub const RESERVED_NAMES: &[&str] = &["plume.toml", ".plume"];
/// Folders that download tools work in and may leave behind when interrupted (Questarr
/// extracts into `.questarr-extract-*` inside the game folder). Never game data; skipped at
/// any depth.
pub const TOOL_TEMP_DIR_PREFIXES: &[&str] = &[".questarr-"];
/// Suffix used for partially downloaded files.
pub const PARTIAL_SUFFIX: &str = ".plume-part";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// Relative path using `/` separators, e.g. `bin/Game.exe`.
    pub path: String,
    pub size: u64,
    /// Lowercase hex SHA-256.
    pub sha256: String,
    /// Whether the file should be marked executable on Unix.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub executable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameManifest {
    pub game_id: String,
    /// Build version string from `plume.toml`, if any.
    pub version: Option<String>,
    /// Content hash over all entries; changes whenever any file changes.
    pub manifest_hash: String,
    pub total_size: u64,
    pub files: Vec<FileEntry>,
}

impl GameManifest {
    /// Build a manifest from entries (sorted by path) and compute its hash.
    pub fn new(
        game_id: impl Into<String>,
        version: Option<String>,
        mut files: Vec<FileEntry>,
    ) -> Self {
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let total_size = files.iter().map(|f| f.size).sum();
        let manifest_hash = manifest_hash(&files);
        Self {
            game_id: game_id.into(),
            version,
            manifest_hash,
            total_size,
            files,
        }
    }
}

/// Deterministic hash of a list of entries (`path\0size\0sha256\n`, sorted by path).
pub fn manifest_hash(files: &[FileEntry]) -> String {
    let mut sorted: Vec<&FileEntry> = files.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    let mut buf = Vec::with_capacity(sorted.len() * 96);
    for f in sorted {
        buf.extend_from_slice(f.path.as_bytes());
        buf.push(0);
        buf.extend_from_slice(f.size.to_string().as_bytes());
        buf.push(0);
        buf.extend_from_slice(f.sha256.as_bytes());
        buf.push(b'\n');
    }
    sha256_bytes(&buf)
}

/// Validate and normalise a manifest-relative path. Rejects absolute paths, `..`,
/// empty components and backslashes so it is safe to join onto an install directory.
pub fn normalize_rel_path(p: &str) -> Result<String> {
    if p.is_empty() || p.contains('\\') || p.contains('\0') || p.starts_with('/') {
        return Err(Error::UnsafePath(p.to_string()));
    }
    for part in p.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(Error::UnsafePath(p.to_string()));
        }
        // Windows drive letters / ADS.
        if part.contains(':') {
            return Err(Error::UnsafePath(p.to_string()));
        }
    }
    Ok(p.to_string())
}

/// Join a validated relative path onto `root`.
pub fn safe_join(root: &Path, rel: &str) -> Result<PathBuf> {
    let rel = normalize_rel_path(rel)?;
    let mut out = root.to_path_buf();
    for part in rel.split('/') {
        out.push(part);
    }
    Ok(out)
}

/// Convert a filesystem path relative to `root` into a manifest path.
pub fn rel_path_string(root: &Path, path: &Path) -> Result<String> {
    let rel = path
        .strip_prefix(root)
        .map_err(|_| Error::UnsafePath(path.display().to_string()))?;
    let mut parts = Vec::new();
    for c in rel.components() {
        match c {
            Component::Normal(s) => parts.push(
                s.to_str()
                    .ok_or_else(|| Error::UnsafePath(path.display().to_string()))?
                    .to_string(),
            ),
            _ => return Err(Error::UnsafePath(path.display().to_string())),
        }
    }
    normalize_rel_path(&parts.join("/"))
}

/// Information about a file on disk, used for incremental (re)hashing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedFile {
    pub path: String,
    pub size: u64,
    /// Modification time in nanoseconds since the Unix epoch (0 if unavailable).
    pub mtime_ns: i64,
    pub executable: bool,
}

/// Walk a game directory (skipping [`RESERVED_NAMES`] at the root and partial downloads)
/// and return every regular file with its size and mtime, sorted by path. No hashing.
pub fn scan_dir(root: &Path) -> Result<Vec<ScannedFile>> {
    let mut out = Vec::new();
    let walker = walkdir::WalkDir::new(root)
        .follow_links(true)
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            if e.depth() == 1 && RESERVED_NAMES.iter().any(|r| *r == name) {
                return false;
            }
            !(e.depth() > 0
                && e.file_type().is_dir()
                && TOOL_TEMP_DIR_PREFIXES.iter().any(|p| name.starts_with(p)))
        });
    for entry in walker {
        let entry = entry.map_err(|e| {
            let path = e.path().map(Path::to_path_buf).unwrap_or_default();
            Error::io(path, e.into())
        })?;
        if !entry.file_type().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy();
        if name.ends_with(PARTIAL_SUFFIX) {
            continue;
        }
        let md = entry
            .metadata()
            .map_err(|e| Error::io(entry.path(), e.into()))?;
        let rel = rel_path_string(root, entry.path())?;
        out.push(ScannedFile {
            path: rel,
            size: md.len(),
            mtime_ns: mtime_ns(&md),
            executable: is_executable(&md),
        });
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

pub fn mtime_ns(md: &std::fs::Metadata) -> i64 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0)
}

#[cfg(unix)]
fn is_executable(md: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    md.permissions().mode() & 0o111 != 0
}
#[cfg(not(unix))]
fn is_executable(_md: &std::fs::Metadata) -> bool {
    false
}

/// Build a full manifest by hashing every file. `cache` maps path -> (size, mtime_ns, sha256)
/// from a previous scan; unchanged files reuse their cached hash.
pub fn build_manifest(
    game_id: &str,
    version: Option<String>,
    root: &Path,
    cache: &HashMap<String, (u64, i64, String)>,
) -> Result<(GameManifest, Vec<ScannedFile>)> {
    let scanned = scan_dir(root)?;
    let mut entries = Vec::with_capacity(scanned.len());
    for f in &scanned {
        let sha = match cache.get(&f.path) {
            Some((size, mtime, sha)) if *size == f.size && *mtime == f.mtime_ns => sha.clone(),
            _ => sha256_file(&safe_join(root, &f.path)?)?,
        };
        entries.push(FileEntry {
            path: f.path.clone(),
            size: f.size,
            sha256: sha,
            executable: f.executable,
        });
    }
    Ok((GameManifest::new(game_id, version, entries), scanned))
}

/// What a client must do to bring a local install in line with a manifest.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallPlan {
    /// Files missing locally or whose content differs.
    pub download: Vec<FileEntry>,
    /// Files previously installed by Plume that no longer exist in the manifest.
    pub remove: Vec<String>,
    /// Files already correct.
    pub up_to_date: usize,
    /// Bytes to transfer for `download`.
    pub download_bytes: u64,
}

/// Compare a manifest against known local file hashes (`path -> sha256`) and the set of
/// files Plume installed previously.
pub fn plan_install(
    manifest: &GameManifest,
    local_hashes: &BTreeMap<String, String>,
    previously_installed: &[String],
) -> InstallPlan {
    let mut plan = InstallPlan::default();
    for f in &manifest.files {
        match local_hashes.get(&f.path) {
            Some(h) if *h == f.sha256 => plan.up_to_date += 1,
            _ => {
                plan.download_bytes += f.size;
                plan.download.push(f.clone());
            }
        }
    }
    let wanted: std::collections::HashSet<&str> =
        manifest.files.iter().map(|f| f.path.as_str()).collect();
    for p in previously_installed {
        if !wanted.contains(p.as_str()) {
            plan.remove.push(p.clone());
        }
    }
    plan.remove.sort();
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_paths() {
        for bad in [
            "",
            "/etc/passwd",
            "../x",
            "a/../b",
            "a//b",
            "a\\b",
            "C:/x",
            "./a",
        ] {
            assert!(normalize_rel_path(bad).is_err(), "{bad}");
        }
        assert_eq!(normalize_rel_path("bin/Game.exe").unwrap(), "bin/Game.exe");
    }

    #[test]
    fn builds_manifest_and_plans() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("bin")).unwrap();
        std::fs::write(dir.path().join("bin/game.exe"), b"hello").unwrap();
        std::fs::write(dir.path().join("data.pak"), b"world").unwrap();
        std::fs::write(dir.path().join("plume.toml"), b"title='x'").unwrap();
        std::fs::create_dir_all(dir.path().join(".plume")).unwrap();
        std::fs::write(dir.path().join(".plume/cover.png"), b"img").unwrap();
        // An extract Questarr left behind when it was interrupted.
        std::fs::create_dir_all(dir.path().join(".questarr-extract-1a2b/sub")).unwrap();
        std::fs::write(dir.path().join(".questarr-extract-1a2b/sub/half.bin"), b"x").unwrap();

        let (m, _) = build_manifest("g", None, dir.path(), &HashMap::new()).unwrap();
        let paths: Vec<_> = m.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec!["bin/game.exe", "data.pak"]);
        assert_eq!(m.total_size, 10);

        let mut local = BTreeMap::new();
        local.insert("data.pak".to_string(), m.files[1].sha256.clone());
        let plan = plan_install(&m, &local, &["old.dll".to_string(), "data.pak".to_string()]);
        assert_eq!(plan.download.len(), 1);
        assert_eq!(plan.download[0].path, "bin/game.exe");
        assert_eq!(plan.up_to_date, 1);
        assert_eq!(plan.remove, vec!["old.dll".to_string()]);
    }
}
