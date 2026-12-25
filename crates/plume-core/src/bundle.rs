//! Deterministic save bundles.
//!
//! A save "set" is a list of [`SaveRoot`]s (directories, optionally filtered by glob
//! patterns). Each root has a stable, platform-independent `alias` so the same save
//! taken on Windows and on Linux/Proton maps to identical archive entry names:
//! `<alias>/<relative/path>`.
//!
//! The **revision id** of a save set is content-addressed: SHA-256 over the sorted list of
//! `entry\0size\0sha256\n` lines (see [`crate::manifest::manifest_hash`]). It does not
//! depend on compression settings, timestamps or the archive library version, so every
//! device and the server compute the same id for the same save contents. The archive
//! itself is a `tar.zst` with entries in sorted order and normalised ownership.

use std::collections::{BTreeMap, HashSet};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::hash::{sha256_file, sha256_reader};
use crate::manifest::{manifest_hash, normalize_rel_path, rel_path_string, safe_join, FileEntry};
use crate::{Error, Result};

/// Revision id of an empty save set (SHA-256 of the empty string).
pub const EMPTY_REV: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// zstd level used for bundles.
pub const ZSTD_LEVEL: i32 = 9;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveRoot {
    /// Stable single-component name for this root inside archives (see [`alias_for`]).
    pub alias: String,
    /// Directory on disk the root resolves to on this machine.
    pub base: PathBuf,
    /// Glob patterns relative to `base` selecting files. Empty = every file under `base`.
    #[serde(default)]
    pub patterns: Vec<String>,
}

/// Turn a save path template (e.g. `<winAppData>/Foo/Saves`) into a stable archive alias
/// (`winAppData_Foo_Saves`).
pub fn alias_for(template: &str) -> String {
    let mut out = String::with_capacity(template.len());
    let mut last_us = false;
    for c in template.chars() {
        let mapped = if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
            Some(c)
        } else if c == '<' || c == '>' {
            None
        } else {
            Some('_')
        };
        if let Some(m) = mapped {
            if m == '_' {
                if last_us || out.is_empty() {
                    continue;
                }
                last_us = true;
            } else {
                last_us = false;
            }
            out.push(m);
        }
    }
    let trimmed = out.trim_matches('_').trim_matches('.').to_string();
    if trimmed.is_empty() {
        "root".to_string()
    } else {
        trimmed
    }
}

/// A concrete file belonging to a save set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveFile {
    /// Archive entry name: `<alias>/<rel>`.
    pub entry: String,
    pub abs: PathBuf,
    pub size: u64,
    pub sha256: String,
}

/// Enumerate every file in the save set, sorted by entry name. Missing roots are skipped.
/// A log file (`Player.log`, `game.log.1`): it changes on every launch, so it would make every
/// session look like new progress and upload a revision. Skipped in save folders unless a
/// template names the file itself.
fn is_log_file(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel).to_ascii_lowercase();
    let mut parts = name.split('.').skip(1).peekable();
    while let Some(ext) = parts.next() {
        if ext == "log" && parts.all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) {
            return true;
        }
    }
    false
}

pub fn collect_save_files(roots: &[SaveRoot]) -> Result<Vec<SaveFile>> {
    let mut map: BTreeMap<String, SaveFile> = BTreeMap::new();
    for root in roots {
        normalize_rel_path(&root.alias)?;
        if root.alias.contains('/') {
            return Err(Error::UnsafePath(root.alias.clone()));
        }
        if !root.base.is_dir() {
            continue;
        }
        let patterns: Vec<glob::Pattern> = root
            .patterns
            .iter()
            .map(|p| {
                glob::Pattern::new(p)
                    .map_err(|e| Error::InvalidMetadata(format!("bad glob {p}: {e}")))
            })
            .collect::<Result<_>>()?;
        let opts = glob::MatchOptions {
            case_sensitive: true,
            require_literal_separator: false,
            require_literal_leading_dot: false,
        };
        for entry in walkdir::WalkDir::new(&root.base).follow_links(true) {
            let entry = entry.map_err(|e| {
                let path = e.path().map(Path::to_path_buf).unwrap_or_default();
                Error::io(path, e.into())
            })?;
            if !entry.file_type().is_file() {
                continue;
            }
            let rel = rel_path_string(&root.base, entry.path())?;
            if !patterns.is_empty() && !patterns.iter().any(|p| p.matches_with(&rel, opts)) {
                continue;
            }
            // A pattern without wildcards names the file itself: keep it even if it is a log.
            let named = root.patterns.iter().any(|p| p == &rel);
            if is_log_file(&rel) && !named {
                continue;
            }
            let size = entry
                .metadata()
                .map_err(|e| Error::io(entry.path(), e.into()))?
                .len();
            let name = format!("{}/{}", root.alias, rel);
            map.insert(
                name.clone(),
                SaveFile {
                    entry: name,
                    abs: entry.path().to_path_buf(),
                    size,
                    sha256: sha256_file(entry.path())?,
                },
            );
        }
    }
    Ok(map.into_values().collect())
}

/// Revision id for a set of files.
pub fn revision_of(files: &[SaveFile]) -> String {
    let entries: Vec<FileEntry> = files
        .iter()
        .map(|f| FileEntry {
            path: f.entry.clone(),
            size: f.size,
            sha256: f.sha256.clone(),
            executable: false,
        })
        .collect();
    manifest_hash(&entries)
}

/// Compute the current revision id of the save set without building an archive.
pub fn local_revision(roots: &[SaveRoot]) -> Result<String> {
    Ok(revision_of(&collect_save_files(roots)?))
}

/// A built bundle.
#[derive(Debug, Clone)]
pub struct Bundle {
    pub revision: String,
    pub bytes: Vec<u8>,
    pub file_count: usize,
    /// Uncompressed size of all files.
    pub content_size: u64,
}

/// Build a deterministic `tar.zst` bundle of the save set.
pub fn create_bundle(roots: &[SaveRoot]) -> Result<Bundle> {
    let files = collect_save_files(roots)?;
    let revision = revision_of(&files);
    let mut tar_buf = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut tar_buf);
        builder.mode(tar::HeaderMode::Deterministic);
        for f in &files {
            let data = std::fs::read(&f.abs).map_err(|e| Error::io(&f.abs, e))?;
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_uid(0);
            header.set_gid(0);
            header.set_mtime(0);
            header.set_entry_type(tar::EntryType::Regular);
            builder
                .append_data(&mut header, &f.entry, Cursor::new(data))
                .map_err(Error::RawIo)?;
        }
        builder.finish().map_err(Error::RawIo)?;
    }
    let mut enc = zstd::Encoder::new(Vec::new(), ZSTD_LEVEL)?;
    enc.write_all(&tar_buf)?;
    let bytes = enc.finish()?;
    Ok(Bundle {
        revision,
        bytes,
        file_count: files.len(),
        content_size: files.iter().map(|f| f.size).sum(),
    })
}

/// Summary of a bundle's contents computed by reading it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleInfo {
    pub revision: String,
    pub files: Vec<FileEntry>,
    pub content_size: u64,
}

fn decoder(bytes: &[u8], max_content: u64) -> Result<impl Read + '_> {
    let dec =
        zstd::Decoder::new(Cursor::new(bytes)).map_err(|e| Error::InvalidBundle(e.to_string()))?;
    // Guard against decompression bombs: tar overhead is small, allow 2x + 1 MiB.
    Ok(dec.take(max_content.saturating_mul(2).saturating_add(1 << 20)))
}

/// Read a bundle, validate every entry name and compute its revision id.
/// `max_content` bounds the total uncompressed size accepted.
pub fn inspect_bundle(bytes: &[u8], max_content: u64) -> Result<BundleInfo> {
    let mut archive = tar::Archive::new(decoder(bytes, max_content)?);
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for entry in archive
        .entries()
        .map_err(|e| Error::InvalidBundle(e.to_string()))?
    {
        let entry = entry.map_err(|e| Error::InvalidBundle(e.to_string()))?;
        let ty = entry.header().entry_type();
        if ty.is_dir() {
            continue;
        }
        if !ty.is_file() {
            return Err(Error::InvalidBundle(format!(
                "unsupported entry type {ty:?}"
            )));
        }
        let name = entry
            .path()
            .map_err(|e| Error::InvalidBundle(e.to_string()))?
            .to_str()
            .ok_or_else(|| Error::InvalidBundle("non-UTF-8 entry name".into()))?
            .to_string();
        let name = normalize_rel_path(&name)?;
        if !name.contains('/') {
            return Err(Error::InvalidBundle(format!(
                "entry {name} has no root alias"
            )));
        }
        if !seen.insert(name.clone()) {
            return Err(Error::InvalidBundle(format!("duplicate entry {name}")));
        }
        let size = entry
            .header()
            .size()
            .map_err(|e| Error::InvalidBundle(e.to_string()))?;
        total += size;
        if total > max_content {
            return Err(Error::InvalidBundle("bundle exceeds size limit".into()));
        }
        let sha256 = sha256_reader(entry).map_err(|e| Error::InvalidBundle(e.to_string()))?;
        files.push(FileEntry {
            path: name,
            size,
            sha256,
            executable: false,
        });
    }
    let revision = manifest_hash(&files);
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(BundleInfo {
        revision,
        files,
        content_size: total,
    })
}

/// Result of applying a bundle.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplyReport {
    pub written: usize,
    pub removed: usize,
    /// Entries whose alias does not match any local root (not written).
    pub skipped: Vec<String>,
}

/// Replace the save set on disk with the contents of `bytes`: files in the bundle are
/// written (atomically, via temp file + rename) and files currently in the save set but
/// absent from the bundle are deleted. Entries for unknown aliases are skipped.
pub fn apply_bundle(bytes: &[u8], roots: &[SaveRoot], max_content: u64) -> Result<ApplyReport> {
    // Validate fully before touching the disk.
    let info = inspect_bundle(bytes, max_content)?;
    let by_alias: BTreeMap<&str, &SaveRoot> = roots.iter().map(|r| (r.alias.as_str(), r)).collect();
    let mut report = ApplyReport::default();

    let incoming: HashSet<&str> = info.files.iter().map(|f| f.path.as_str()).collect();
    for existing in collect_save_files(roots)? {
        if !incoming.contains(existing.entry.as_str()) {
            std::fs::remove_file(&existing.abs).map_err(|e| Error::io(&existing.abs, e))?;
            report.removed += 1;
        }
    }

    let mut archive = tar::Archive::new(decoder(bytes, max_content)?);
    for entry in archive
        .entries()
        .map_err(|e| Error::InvalidBundle(e.to_string()))?
    {
        let mut entry = entry.map_err(|e| Error::InvalidBundle(e.to_string()))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let name = entry
            .path()
            .map_err(|e| Error::InvalidBundle(e.to_string()))?
            .to_string_lossy()
            .to_string();
        let name = normalize_rel_path(&name)?;
        let (alias, rel) = name.split_once('/').expect("validated above");
        let Some(root) = by_alias.get(alias) else {
            report.skipped.push(name.clone());
            continue;
        };
        let dest = safe_join(&root.base, rel)?;
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
        }
        let tmp = dest.with_extension("plume-tmp");
        {
            let mut out = std::fs::File::create(&tmp).map_err(|e| Error::io(&tmp, e))?;
            std::io::copy(&mut entry, &mut out).map_err(|e| Error::io(&tmp, e))?;
            out.sync_all().map_err(|e| Error::io(&tmp, e))?;
        }
        std::fs::rename(&tmp, &dest).map_err(|e| Error::io(&dest, e))?;
        report.written += 1;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(dir: &Path, alias: &str) -> SaveRoot {
        SaveRoot {
            alias: alias.into(),
            base: dir.to_path_buf(),
            patterns: vec![],
        }
    }

    #[test]
    fn alias_is_stable_and_safe() {
        assert_eq!(
            alias_for("<winAppData>/Foo Bar/Saves"),
            "winAppData_Foo_Bar_Saves"
        );
        assert_eq!(alias_for("<base>/saves/*.sav"), "base_saves_.sav");
        assert_eq!(alias_for("<>"), "root");
    }

    #[test]
    fn logs_are_left_out_of_save_folders() {
        assert!(is_log_file("Player.log"));
        assert!(is_log_file("logs/Game.LOG"));
        assert!(is_log_file("output.log.1"));
        assert!(!is_log_file("save.json"));
        assert!(!is_log_file("catalog.json"));
        assert!(!is_log_file("log.sav"));
        assert!(!is_log_file("changelog.txt"));

        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("save.json"), b"rank 3").unwrap();
        std::fs::write(d.path().join("Player.log"), b"launch 1").unwrap();
        std::fs::write(d.path().join("Player-prev.log"), b"launch 0").unwrap();
        let roots = [root(d.path(), "saves")];
        let before = local_revision(&roots).unwrap();
        assert_eq!(collect_save_files(&roots).unwrap().len(), 1);
        // A new launch rewrites the logs only: the revision stays the same.
        std::fs::write(d.path().join("Player.log"), b"launch 2").unwrap();
        assert_eq!(local_revision(&roots).unwrap(), before);
        // Applying a bundle neither uploads nor deletes them.
        let b = create_bundle(&roots).unwrap();
        apply_bundle(&b.bytes, &roots, 1 << 30).unwrap();
        assert!(d.path().join("Player.log").exists());

        // A template naming the log file itself still syncs it.
        let named = [SaveRoot {
            alias: "named".into(),
            base: d.path().to_path_buf(),
            patterns: vec!["Player.log".into()],
        }];
        assert_eq!(collect_save_files(&named).unwrap().len(), 1);
    }

    #[test]
    fn empty_revision_constant() {
        assert_eq!(revision_of(&[]), EMPTY_REV);
        let d = tempfile::tempdir().unwrap();
        assert_eq!(
            local_revision(&[root(&d.path().join("missing"), "a")]).unwrap(),
            EMPTY_REV
        );
    }

    #[test]
    fn roundtrip_and_determinism() {
        let src = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(src.path().join("slot1")).unwrap();
        std::fs::write(src.path().join("slot1/save.dat"), b"level 3").unwrap();
        std::fs::write(src.path().join("settings.ini"), b"vol=5").unwrap();
        let roots = [root(src.path(), "saves")];

        let b1 = create_bundle(&roots).unwrap();
        let b2 = create_bundle(&roots).unwrap();
        assert_eq!(b1.bytes, b2.bytes, "archives must be byte-identical");
        assert_eq!(b1.revision, local_revision(&roots).unwrap());
        assert_eq!(b1.file_count, 2);

        let info = inspect_bundle(&b1.bytes, 1 << 30).unwrap();
        assert_eq!(info.revision, b1.revision);

        // Apply to a different machine with a stale extra file.
        let dst = tempfile::tempdir().unwrap();
        std::fs::write(dst.path().join("stale.tmp"), b"old").unwrap();
        let droots = [root(dst.path(), "saves")];
        let rep = apply_bundle(&b1.bytes, &droots, 1 << 30).unwrap();
        assert_eq!(rep.written, 2);
        assert_eq!(rep.removed, 1);
        assert_eq!(local_revision(&droots).unwrap(), b1.revision);
        assert_eq!(
            std::fs::read(dst.path().join("slot1/save.dat")).unwrap(),
            b"level 3"
        );
    }

    #[test]
    fn patterns_filter_files() {
        let src = tempfile::tempdir().unwrap();
        std::fs::write(src.path().join("a.sav"), b"1").unwrap();
        std::fs::write(src.path().join("log.txt"), b"2").unwrap();
        let roots = [SaveRoot {
            alias: "r".into(),
            base: src.path().into(),
            patterns: vec!["*.sav".into()],
        }];
        let files = collect_save_files(&roots).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].entry, "r/a.sav");
    }

    #[test]
    fn rejects_traversal_entries() {
        let mut tar_buf = Vec::new();
        {
            let mut b = tar::Builder::new(&mut tar_buf);
            let mut h = tar::Header::new_gnu();
            let data = b"evil";
            h.set_size(data.len() as u64);
            h.set_entry_type(tar::EntryType::Regular);
            // Bypass tar's own path checks by writing the name bytes directly.
            h.as_gnu_mut().unwrap().name[..12].copy_from_slice(b"a/../../evil");
            h.set_cksum();
            b.append(&h, &data[..]).unwrap();
            b.finish().unwrap();
        }
        let bytes = zstd::encode_all(Cursor::new(tar_buf), 3).unwrap();
        assert!(inspect_bundle(&bytes, 1 << 20).is_err());
    }
}
