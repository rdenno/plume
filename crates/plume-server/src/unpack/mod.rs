//! Archives and installers in the library become games (`docs/CONTRACTS.md` §5.3).
//!
//! * [`plan`] inspects the library root and finds loose archive/installer files and
//!   installer-only directories, deriving a slug for each.
//! * [`AppState::sync_unpack_sources`] reconciles that with the `unpack_jobs` table (new
//!   sources and changed fingerprints become `pending`).
//! * A single background worker ([`AppState::spawn_unpack_worker`]) unpacks one game at a
//!   time into `<unpack dir>/<slug>` via a staging directory and rescans when done.
//!
//! The scanner then treats the unpacked directory as the game's root.

pub mod extract;
pub mod progress;
pub mod slug;

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use plume_core::api::{GameSource, SourceKind, UnpackProgress, UnpackStatus};
use plume_core::meta::{META_DIR, META_FILE};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, SqlitePool};
use tokio::sync::Notify;

use crate::AppState;
use extract::{Format, UnpackError};

/// A game whose files come from archives / installers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceGroup {
    pub slug: String,
    pub kind: SourceKind,
    /// Files that are unpacked (overlaid in this order), relative to the library root.
    pub primaries: Vec<String>,
    /// Every file belonging to the source (primaries plus multi-part `.bin` files).
    pub files: Vec<String>,
    /// Hash over names, sizes and mtimes of `files`.
    pub fingerprint: String,
}

#[derive(Debug, Default)]
pub struct Plan {
    pub groups: Vec<SourceGroup>,
    /// Library directories that belong to a source group (not scanned as plain games).
    pub skip_dirs: HashSet<String>,
    pub warnings: Vec<String>,
}

/// Names ignored when deciding whether a directory only holds installers.
fn ignorable(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    if n.starts_with('.') || n == META_FILE || n == "thumbs.db" {
        return true;
    }
    const EXTS: &[&str] = &[
        "txt", "nfo", "md", "url", "sfv", "md5", "sha1", "sha256", "jpg", "jpeg", "png", "webp",
        "pdf", "diz",
    ];
    n.rsplit_once('.').is_some_and(|(_, e)| EXTS.contains(&e))
}

fn is_part_bin(name: &str) -> Option<String> {
    let n = name.to_ascii_lowercase();
    let stem = n.strip_suffix(".bin")?;
    let (base, num) = stem.rsplit_once('-')?;
    (!num.is_empty() && num.bytes().all(|b| b.is_ascii_digit())).then(|| base.to_string())
}

/// `setup.bin` next to `setup.exe`: an installer's data in one piece rather than `-N.bin` parts.
fn is_single_bin(name: &str, all: &[String]) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some(stem) = lower.strip_suffix(".bin") else {
        return false;
    };
    all.iter()
        .any(|n| n.to_ascii_lowercase() == format!("{stem}.exe") && is_primary(n, all))
}

/// An archive/installer we would unpack. A bare `game.exe` is a game, not an installer, so
/// `.exe` files only count when named like one or when they have `-N.bin` parts.
fn is_primary(name: &str, all: &[String]) -> bool {
    match Format::from_name(name) {
        None => false,
        Some(Format::Exe) => {
            let lower = name.to_ascii_lowercase();
            let stem = slug::strip_known_ext(&lower).to_string();
            lower.contains("setup")
                || lower.contains("install")
                || all
                    .iter()
                    .any(|n| is_part_bin(n).as_deref() == Some(stem.as_str()))
        }
        Some(_) => true,
    }
}

/// Primary files + `.bin` parts among `names`. `None` if some name is not recognised and not
/// ignorable (so the directory is a plain game directory).
fn classify_names(names: &[String]) -> Option<(Vec<String>, Vec<String>)> {
    let mut primaries = Vec::new();
    let mut parts = Vec::new();
    for n in names {
        if ignorable(n) {
            continue;
        }
        if is_primary(n, names) {
            primaries.push(n.clone());
        } else if is_part_bin(n).is_some() || is_single_bin(n, names) {
            parts.push(n.clone());
        } else {
            return None;
        }
    }
    if primaries.is_empty() {
        return None;
    }
    // Parts must belong to a primary installer.
    let stems: HashSet<String> = primaries
        .iter()
        .map(|p| slug::strip_known_ext(p).to_ascii_lowercase())
        .collect();
    let stem_of = |p: &String| {
        is_part_bin(p).unwrap_or_else(|| slug::strip_known_ext(p).to_ascii_lowercase())
    };
    if parts.iter().any(|p| !stems.contains(&stem_of(p))) {
        return None;
    }
    Some((primaries, parts))
}

/// Subfolders of a game folder that hold add-ons applied over the game, in this order: DLC
/// first, then updates, so the newest executable wins. Questarr files a DLC or an update for
/// a game it already has as `<game>/dlc/<release>` and `<game>/update/<release>`.
const ADDON_DIRS: &[(&str, u8)] = &[
    ("dlc", 0),
    ("dlcs", 0),
    ("update", 1),
    ("updates", 1),
    ("patch", 1),
    ("patches", 1),
];

fn addon_rank(dir_name: &str) -> Option<u8> {
    let n = dir_name.to_ascii_lowercase();
    ADDON_DIRS.iter().find(|(d, _)| *d == n).map(|(_, r)| *r)
}

/// Is `name` a top-level add-on folder of a game folder?
pub(crate) fn is_addon_dir(name: &str) -> bool {
    addon_rank(name).is_some()
}

/// Order names so that `v1.9` comes before `v1.10`: digit runs compare as numbers.
fn natural_key(s: &str) -> Vec<(u8, u64, String)> {
    let mut out = Vec::new();
    let mut chars = s.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_ascii_digit() {
            let mut n = String::new();
            while let Some(&d) = chars.peek().filter(|d| d.is_ascii_digit()) {
                n.push(d);
                chars.next();
            }
            out.push((0, n.parse().unwrap_or(u64::MAX), String::new()));
        } else {
            let mut t = String::new();
            while let Some(&d) = chars.peek().filter(|d| !d.is_ascii_digit()) {
                t.extend(d.to_lowercase());
                chars.next();
            }
            out.push((1, 0, t));
        }
    }
    out
}

/// Inside an add-on folder an update's installer is often named `patch.exe` or `update.exe`.
fn is_addon_primary(name: &str, all: &[String]) -> bool {
    let lower = name.to_ascii_lowercase();
    is_primary(name, all)
        || (matches!(Format::from_name(name), Some(Format::Exe))
            && (lower.contains("update") || lower.contains("patch")))
}

/// The layers of one add-on folder (`<game>/update`), relative to the library root, in the
/// order they apply, plus the `.bin` parts. A layer is an installer/archive file or, for files
/// that came unpacked, a directory (written with a trailing `/`). `plain` tells whether any
/// layer is such a directory.
struct AddonLayers {
    primaries: Vec<String>,
    parts: Vec<String>,
    plain: bool,
    /// Plain files directly in the add-on folder (no release folder around them).
    loose: bool,
}

fn addon_layers(library: &Path, rel: &str) -> Option<AddonLayers> {
    let mut entries = list_names(&library.join(rel)).ok()?;
    entries.retain(|(n, _)| !n.starts_with('.'));
    entries.sort_by_cached_key(|(n, _)| natural_key(n));
    let files: Vec<String> = entries
        .iter()
        .filter(|(_, d)| !d)
        .map(|(n, _)| n.clone())
        .collect();
    let mut out = AddonLayers {
        primaries: Vec::new(),
        parts: Vec::new(),
        plain: false,
        loose: false,
    };
    // Files directly in the folder: installers/archives, or else the folder is one plain layer.
    let loose: Vec<&String> = files.iter().filter(|n| !ignorable(n)).collect();
    if !loose.is_empty() {
        if loose
            .iter()
            .all(|n| is_addon_primary(n, &files) || is_part_bin(n).is_some())
        {
            for n in loose {
                let r = format!("{rel}/{n}");
                if is_part_bin(n).is_some() && !is_addon_primary(n, &files) {
                    out.parts.push(r);
                } else {
                    out.primaries.push(r);
                }
            }
        } else {
            return Some(AddonLayers {
                primaries: vec![format!("{rel}/")],
                parts: Vec::new(),
                plain: true,
                loose: true,
            });
        }
    }
    // Each release folder in it.
    for (name, _) in entries.iter().filter(|(_, d)| *d) {
        let sub = format!("{rel}/{name}");
        let inner = list_names(&library.join(&sub)).ok()?;
        let has_subdir = inner.iter().any(|(n, d)| *d && !n.starts_with('.'));
        let names: Vec<String> = inner
            .iter()
            .filter(|(_, d)| !d)
            .map(|(n, _)| n.clone())
            .collect();
        let installers = (!has_subdir)
            .then(|| {
                let mut p = Vec::new();
                let mut parts = Vec::new();
                for n in names.iter().filter(|n| !ignorable(n)) {
                    if is_addon_primary(n, &names) {
                        p.push(n.clone());
                    } else if is_part_bin(n).is_some() {
                        parts.push(n.clone());
                    } else {
                        return None;
                    }
                }
                (!p.is_empty()).then_some((p, parts))
            })
            .flatten();
        match installers {
            Some((mut p, parts)) => {
                p.sort_by_cached_key(|n| natural_key(n));
                out.primaries
                    .extend(p.into_iter().map(|n| format!("{sub}/{n}")));
                out.parts
                    .extend(parts.into_iter().map(|n| format!("{sub}/{n}")));
            }
            None if inner.iter().any(|(n, _)| !n.starts_with('.')) => {
                out.primaries.push(format!("{sub}/"));
                out.plain = true;
            }
            None => {}
        }
    }
    (!out.primaries.is_empty()).then_some(out)
}

/// Hash over names, sizes and mtimes; directories are walked.
fn hash_path(h: &mut Sha256, path: &Path, depth: usize) {
    match std::fs::metadata(path) {
        Ok(md) if md.is_dir() => {
            h.update(b"dir");
            if depth > 16 {
                return;
            }
            let mut names: Vec<_> = std::fs::read_dir(path)
                .map(|rd| rd.flatten().map(|e| e.file_name()).collect())
                .unwrap_or_default();
            names.sort();
            for n in names {
                h.update(n.to_string_lossy().as_bytes());
                hash_path(h, &path.join(&n), depth + 1);
            }
        }
        Ok(md) => {
            let mtime = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            h.update(md.len().to_le_bytes());
            h.update(mtime.to_le_bytes());
        }
        Err(_) => h.update(b"missing"),
    }
    h.update([0]);
}

fn fingerprint(library: &Path, files: &[String]) -> String {
    let mut h = Sha256::new();
    for f in files {
        h.update(f.as_bytes());
        if let Some(dir) = f.strip_suffix('/') {
            // A plain layer: what is inside counts, except the base folder's own add-on
            // folders, whose layers are listed separately.
            let root = library.join(dir);
            let mut names: Vec<_> = std::fs::read_dir(&root)
                .map(|rd| rd.flatten().map(|e| e.file_name()).collect())
                .unwrap_or_default();
            names.sort();
            for n in names {
                let name = n.to_string_lossy();
                if !dir.contains('/') && is_addon_dir(&name) {
                    continue;
                }
                h.update(name.as_bytes());
                hash_path(&mut h, &root.join(&n), 1);
            }
            h.update([0]);
            continue;
        }
        hash_path(&mut h, &library.join(f), 16);
    }
    hex::encode(h.finalize())
}

fn message_of<T>(result: &Result<T, UnpackError>) -> String {
    match result {
        Err(UnpackError::Unsupported(m) | UnpackError::Failed(m)) => m.clone(),
        Ok(_) => String::new(),
    }
}

fn kind_of(primaries: &[String]) -> SourceKind {
    let installer = primaries.iter().any(|p| {
        matches!(
            Format::from_name(p),
            Some(Format::Exe | Format::MojoSh | Format::Apple)
        )
    });
    if installer {
        SourceKind::Installer
    } else {
        SourceKind::Archive
    }
}

fn list_names(dir: &Path) -> std::io::Result<Vec<(String, bool)>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let is_dir = std::fs::metadata(e.path())
            .map(|m| m.is_dir())
            .unwrap_or(false);
        out.push((e.file_name().to_string_lossy().into_owned(), is_dir));
    }
    out.sort();
    Ok(out)
}

/// Inspect the library root (blocking).
pub fn plan(library: &Path) -> std::io::Result<Plan> {
    let mut plan = Plan::default();
    let entries = match list_names(library) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(plan),
        Err(e) => return Err(e),
    };
    // slug -> (primaries, parts) with names relative to the library root.
    let mut groups: BTreeMap<String, (Vec<String>, Vec<String>)> = BTreeMap::new();
    let mut add = |slug: String, p: Vec<String>, parts: Vec<String>| {
        let g = groups.entry(slug).or_default();
        g.0.extend(p);
        g.1.extend(parts);
    };

    // Loose files.
    let loose: Vec<String> = entries
        .iter()
        .filter(|(n, d)| !d && !n.starts_with('.'))
        .map(|(n, _)| n.clone())
        .collect();
    let primaries: Vec<&String> = loose.iter().filter(|n| is_primary(n, &loose)).collect();
    for p in &primaries {
        let Some(slug) = slug::slug_from_file_name(p) else {
            plan.warnings.push(format!(
                "{p}: cannot derive a game slug from this file name, skipped"
            ));
            continue;
        };
        let stem = slug::strip_known_ext(p).to_ascii_lowercase();
        let parts: Vec<String> = loose
            .iter()
            .filter(|n| is_part_bin(n).as_deref() == Some(stem.as_str()))
            .cloned()
            .collect();
        add(slug, vec![(*p).clone()], parts);
    }

    // Installer-only directories and directories that merely carry plume.toml/.plume.
    let mut dir_groups: BTreeMap<String, ()> = BTreeMap::new();
    let mut overlay_dirs: HashSet<String> = HashSet::new();
    let mut real_dirs: HashSet<String> = HashSet::new();
    // Groups whose primaries are already in the order they apply (base, then add-ons).
    let mut ordered: HashSet<String> = HashSet::new();
    // Same slugs as the scanner gives these directories (it reports the skipped ones).
    let (dir_slugs, _) = slug::assign_dir_slugs(
        entries
            .iter()
            .filter(|(_, is_dir)| *is_dir)
            .map(|(n, _)| n.as_str()),
    );
    for (slug, name) in &dir_slugs {
        let inner = match list_names(&library.join(name)) {
            Ok(i) => i,
            Err(_) => continue,
        };
        // `update/` and `dlc/` folders that hold add-ons for this game, in the order they apply.
        let mut addons: Vec<(u8, AddonLayers)> = inner
            .iter()
            .filter(|(n, d)| *d && !n.starts_with('.'))
            .filter_map(|(n, _)| {
                Some((
                    addon_rank(n)?,
                    addon_layers(library, &format!("{name}/{n}"))?,
                ))
            })
            .collect();
        addons.sort_by_key(|(rank, _)| *rank);
        let has_subdir = inner
            .iter()
            .any(|(n, d)| *d && n != META_DIR && !n.starts_with('.') && addon_rank(n).is_none());
        let names: Vec<String> = inner
            .iter()
            .filter(|(_, d)| !d)
            .map(|(n, _)| n.clone())
            .collect();
        let has_content = inner.iter().any(|(n, d)| {
            if *d {
                !n.starts_with('.') && addon_rank(n).is_none()
            } else {
                !ignorable(n)
            }
        });
        let rel = |v: Vec<String>| -> Vec<String> {
            v.into_iter().map(|f| format!("{name}/{f}")).collect()
        };
        // Over a plain game folder, plain add-on files apply only as an update in its own
        // release folder (`update/<release>/`, how Questarr files one). Loose files in
        // `update/`, and plain `dlc/` folders, are the game's own and are served as they are.
        let plain_applies = addons
            .iter()
            .all(|(rank, l)| !l.plain || (*rank == 1 && !l.loose));
        let (addon_p, addon_parts) =
            addons
                .into_iter()
                .fold((Vec::new(), Vec::new()), |(mut p, mut parts), (_, l)| {
                    p.extend(l.primaries);
                    parts.extend(l.parts);
                    (p, parts)
                });
        // A repack (setup.exe with its own .bin archives, an MD5 folder, ...): its installer
        // is the game's source, and every other file in the folder belongs to it.
        let subdirs: Vec<String> = inner
            .iter()
            .filter(|(n, d)| *d && !n.starts_with('.') && n != META_DIR && addon_rank(n).is_none())
            .map(|(n, _)| n.clone())
            .collect();
        if extract::is_repack_listing(&names, &subdirs) {
            if let Some(setup) = extract::repack_setup(&names).cloned() {
                let mut primaries = rel(vec![setup.clone()]);
                primaries.extend(addon_p);
                let mut parts = rel(names
                    .iter()
                    .filter(|n| **n != setup && !n.starts_with('.') && n.as_str() != META_FILE)
                    .cloned()
                    .collect());
                parts.extend(addon_parts);
                add(slug.clone(), primaries, parts);
                ordered.insert(slug.clone());
                dir_groups.insert(slug.clone(), ());
                continue;
            }
        }
        match (!has_subdir).then(|| classify_names(&names)).flatten() {
            Some((mut p, parts)) => {
                // Installers/archives, then the add-ons over them.
                p.sort();
                let mut primaries = rel(p);
                primaries.extend(addon_p);
                let mut all_parts = rel(parts);
                all_parts.extend(addon_parts);
                add(slug.clone(), primaries, all_parts);
                ordered.insert(slug.clone());
                dir_groups.insert(slug.clone(), ());
            }
            None if has_content && !addon_p.is_empty() && plain_applies => {
                // A plain game folder with add-on installers or updates: copy the game, apply
                // them.
                let mut primaries = vec![format!("{name}/")];
                primaries.extend(addon_p);
                add(slug.clone(), primaries, addon_parts);
                ordered.insert(slug.clone());
                dir_groups.insert(slug.clone(), ());
            }
            None if !has_content && addon_p.is_empty() => {
                overlay_dirs.insert(slug.clone());
            }
            None => {
                // Many games ship their own `DLC/` folder of plain files: not an add-on.
                real_dirs.insert(slug.clone());
            }
        }
    }

    for (slug, (mut p, mut parts)) in groups {
        if real_dirs.contains(&slug) {
            plan.warnings.push(format!(
                "{slug}: a game directory with this name already exists; {} ignored",
                p.join(", ")
            ));
            continue;
        }
        if !ordered.contains(&slug) {
            p.sort();
        }
        parts.sort();
        let mut files: Vec<String> = p.iter().chain(parts.iter()).cloned().collect();
        files.sort();
        files.dedup();
        let kind = kind_of(&p);
        let fp = fingerprint(library, &files);
        if dir_groups.contains_key(&slug) || overlay_dirs.contains(&slug) {
            plan.skip_dirs.insert(slug.clone());
        }
        plan.groups.push(SourceGroup {
            slug,
            kind,
            primaries: p,
            files,
            fingerprint: fp,
        });
    }
    Ok(plan)
}

// ---- persistence ---------------------------------------------------------------------------

#[derive(Debug, Clone, FromRow)]
pub struct JobRow {
    pub slug: String,
    pub kind: String,
    pub files_json: String,
    pub primaries_json: String,
    pub fingerprint: String,
    pub status: String,
    pub message: Option<String>,
    pub unpacked_fingerprint: Option<String>,
    pub source_deleted: i64,
    pub updated_at: i64,
}

const JOB_COLS: &str = "slug, kind, files_json, primaries_json, fingerprint, status, message, \
                        unpacked_fingerprint, source_deleted, updated_at";

fn status_str(s: UnpackStatus) -> &'static str {
    match s {
        UnpackStatus::Ready => "ready",
        UnpackStatus::Pending => "pending",
        UnpackStatus::Unpacking => "unpacking",
        UnpackStatus::Failed => "failed",
        UnpackStatus::Unsupported => "unsupported",
    }
}

fn parse_status(s: &str) -> UnpackStatus {
    match s {
        "ready" => UnpackStatus::Ready,
        "unpacking" => UnpackStatus::Unpacking,
        "failed" => UnpackStatus::Failed,
        "unsupported" => UnpackStatus::Unsupported,
        _ => UnpackStatus::Pending,
    }
}

impl JobRow {
    pub fn status(&self) -> UnpackStatus {
        parse_status(&self.status)
    }

    pub fn to_source(&self) -> GameSource {
        GameSource {
            kind: if self.kind == "installer" {
                SourceKind::Installer
            } else {
                SourceKind::Archive
            },
            files: serde_json::from_str(&self.files_json).unwrap_or_default(),
            status: self.status(),
            message: self.message.clone(),
            progress: None,
        }
    }
}

pub async fn all_jobs(pool: &SqlitePool) -> sqlx::Result<Vec<JobRow>> {
    sqlx::query_as(&format!("SELECT {JOB_COLS} FROM unpack_jobs ORDER BY slug"))
        .fetch_all(pool)
        .await
}

pub async fn get_job(pool: &SqlitePool, slug: &str) -> sqlx::Result<Option<JobRow>> {
    sqlx::query_as(&format!(
        "SELECT {JOB_COLS} FROM unpack_jobs WHERE slug = ?"
    ))
    .bind(slug)
    .fetch_optional(pool)
    .await
}

/// Worker wake-up handle; lives in `AppState`.
#[derive(Default)]
pub struct Shared {
    notify: Notify,
    busy: std::sync::atomic::AtomicBool,
    /// The game being unpacked and how far it is.
    progress: std::sync::Mutex<Option<(String, UnpackProgress)>>,
}

impl Shared {
    pub fn wake(&self) {
        self.notify.notify_one();
    }

    fn progress_slot(&self) -> std::sync::MutexGuard<'_, Option<(String, UnpackProgress)>> {
        self.progress.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_progress(&self, slug: &str, p: UnpackProgress) {
        *self.progress_slot() = Some((slug.to_string(), p));
    }

    /// How far the unpacking of `slug` is, while it runs.
    pub fn progress(&self, slug: &str) -> Option<UnpackProgress> {
        self.progress_slot()
            .as_ref()
            .filter(|(s, _)| s == slug)
            .map(|(_, p)| p.clone())
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// A game produced by an unpack source, as seen by the scanner.
#[derive(Debug, Clone)]
pub struct SourceEntry {
    pub slug: String,
    pub status: UnpackStatus,
}

impl AppState {
    /// Directory holding a game's files: the unpacked tree for archive/installer games, else
    /// `<library>/<id>`.
    pub async fn game_root(&self, id: &str) -> sqlx::Result<PathBuf> {
        if self.config().unpack.enabled && get_job(self.db(), id).await?.is_some() {
            return Ok(self.config().unpack_dir().join(id));
        }
        Ok(self.library_game_dir(id))
    }

    /// `Err(NotReady)` unless the game is a plain directory or fully unpacked.
    pub async fn ensure_ready(&self, id: &str) -> crate::AppResult<()> {
        if let Some(job) = get_job(self.db(), id).await? {
            if job.status() != UnpackStatus::Ready {
                let msg = job
                    .message
                    .clone()
                    .map(|m| format!(": {m}"))
                    .unwrap_or_default();
                return Err(crate::AppError::NotReady(format!(
                    "game {id} is not ready ({}){msg}",
                    job.status
                )));
            }
        }
        Ok(())
    }

    /// Reconcile the plan with the job table; returns the games sourced from archives.
    pub(crate) async fn sync_unpack_sources(
        &self,
        plan: &Plan,
    ) -> anyhow::Result<Vec<SourceEntry>> {
        let pool = self.db();
        let unpack_dir = self.config().unpack_dir();
        let existing: BTreeMap<String, JobRow> = all_jobs(pool)
            .await?
            .into_iter()
            .map(|j| (j.slug.clone(), j))
            .collect();
        let mut out = Vec::new();
        let mut wake = false;
        let seen: HashSet<&str> = plan.groups.iter().map(|g| g.slug.as_str()).collect();
        for g in &plan.groups {
            let files_json = serde_json::to_string(&g.files)?;
            let prim_json = serde_json::to_string(&g.primaries)?;
            let kind = if g.kind == SourceKind::Installer {
                "installer"
            } else {
                "archive"
            };
            let status = match existing.get(&g.slug) {
                None => {
                    sqlx::query(
                        "INSERT INTO unpack_jobs (slug, kind, files_json, primaries_json, \
                         fingerprint, status, updated_at) VALUES (?, ?, ?, ?, ?, 'pending', ?)",
                    )
                    .bind(&g.slug)
                    .bind(kind)
                    .bind(&files_json)
                    .bind(&prim_json)
                    .bind(&g.fingerprint)
                    .bind(now())
                    .execute(pool)
                    .await?;
                    wake = true;
                    UnpackStatus::Pending
                }
                Some(row) => {
                    let changed = row.fingerprint != g.fingerprint;
                    let dir_missing =
                        row.status() == UnpackStatus::Ready && !unpack_dir.join(&g.slug).is_dir();
                    if changed || dir_missing {
                        sqlx::query(
                            "UPDATE unpack_jobs SET kind = ?, files_json = ?, primaries_json = ?, \
                             fingerprint = ?, status = 'pending', message = NULL, \
                             source_deleted = 0, updated_at = ? WHERE slug = ?",
                        )
                        .bind(kind)
                        .bind(&files_json)
                        .bind(&prim_json)
                        .bind(&g.fingerprint)
                        .bind(now())
                        .bind(&g.slug)
                        .execute(pool)
                        .await?;
                        wake = true;
                        UnpackStatus::Pending
                    } else {
                        if row.files_json != files_json || row.kind != kind {
                            sqlx::query(
                                "UPDATE unpack_jobs SET kind = ?, files_json = ?, \
                                 primaries_json = ? WHERE slug = ?",
                            )
                            .bind(kind)
                            .bind(&files_json)
                            .bind(&prim_json)
                            .bind(&g.slug)
                            .execute(pool)
                            .await?;
                        }
                        if row.status() == UnpackStatus::Pending {
                            wake = true;
                        }
                        row.status()
                    }
                }
            };
            out.push(SourceEntry {
                slug: g.slug.clone(),
                status,
            });
        }
        for (slug, row) in &existing {
            if seen.contains(slug.as_str()) {
                continue;
            }
            let kept = row.source_deleted != 0
                && row.status() == UnpackStatus::Ready
                && unpack_dir.join(slug).is_dir();
            if kept {
                out.push(SourceEntry {
                    slug: slug.clone(),
                    status: UnpackStatus::Ready,
                });
            } else {
                sqlx::query("DELETE FROM unpack_jobs WHERE slug = ?")
                    .bind(slug)
                    .execute(pool)
                    .await?;
                let dir = unpack_dir.join(slug);
                let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(dir)).await;
            }
        }
        if wake {
            self.unpack().wake();
        }
        Ok(out)
    }

    /// Resolves once no unpack job is pending or running. Meant for tests and embedders.
    pub async fn wait_for_unpack_idle(&self) {
        loop {
            let pending: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM unpack_jobs WHERE status IN ('pending', 'unpacking')",
            )
            .fetch_one(self.db())
            .await
            .unwrap_or(0);
            let busy = self.unpack().busy.load(std::sync::atomic::Ordering::SeqCst);
            if pending == 0 && !busy {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    }

    /// Start the single background unpack worker.
    pub(crate) fn spawn_unpack_worker(&self) {
        let state = self.clone();
        tokio::spawn(async move {
            // Crash recovery: interrupted jobs, and failed/unsupported ones (tools may have
            // been installed since), run again after a restart.
            let _ = sqlx::query(
                "UPDATE unpack_jobs SET status = 'pending', message = NULL \
                 WHERE status IN ('unpacking', 'failed', 'unsupported')",
            )
            .execute(state.db())
            .await;
            let _ = tokio::fs::remove_dir_all(state.config().unpack_dir().join(".staging")).await;
            state.unpack().wake();
            loop {
                state.unpack().notify.notified().await;
                loop {
                    state
                        .unpack()
                        .busy
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                    let next: Option<JobRow> = sqlx::query_as(&format!(
                        "SELECT {JOB_COLS} FROM unpack_jobs WHERE status = 'pending' \
                         ORDER BY updated_at, slug LIMIT 1"
                    ))
                    .fetch_optional(state.db())
                    .await
                    .ok()
                    .flatten();
                    let Some(job) = next else {
                        state
                            .unpack()
                            .busy
                            .store(false, std::sync::atomic::Ordering::SeqCst);
                        break;
                    };
                    state.run_unpack_job(job).await;
                }
            }
        });
    }

    async fn set_job(
        &self,
        slug: &str,
        fingerprint: &str,
        status: UnpackStatus,
        message: Option<String>,
        done: bool,
    ) -> sqlx::Result<bool> {
        let r = sqlx::query(
            "UPDATE unpack_jobs SET status = ?, message = ?, updated_at = ?, \
             unpacked_fingerprint = CASE WHEN ? THEN fingerprint ELSE unpacked_fingerprint END \
             WHERE slug = ? AND fingerprint = ?",
        )
        .bind(status_str(status))
        .bind(message)
        .bind(now())
        .bind(done)
        .bind(slug)
        .bind(fingerprint)
        .execute(self.db())
        .await?;
        Ok(r.rows_affected() > 0)
    }

    async fn run_unpack_job(&self, job: JobRow) {
        let slug = job.slug.clone();
        let fp = job.fingerprint.clone();
        let started = std::time::Instant::now();
        let _ = self
            .set_job(
                &slug,
                &fp,
                UnpackStatus::Unpacking,
                Some("unpacking".into()),
                false,
            )
            .await;
        let primaries: Vec<String> = serde_json::from_str(&job.primaries_json).unwrap_or_default();
        let library = self.config().library_dir.clone();
        let sources: Vec<PathBuf> = primaries.iter().map(|p| library.join(p)).collect();
        let cfg = Arc::new(self.config().unpack.clone());
        let unpack_dir = self.config().unpack_dir();
        let slug2 = slug.clone();
        let watch = Arc::new(progress::Watch::default());
        let measuring = tokio::spawn(self.clone().watch_unpack(slug.clone(), watch.clone()));
        let result = tokio::task::spawn_blocking(move || {
            // A layer is a file, or a folder for files that came unpacked.
            if let Some(missing) = sources.iter().find(|s| !s.exists()) {
                return Err(UnpackError::failed(format!(
                    "source file {} is gone",
                    missing.display()
                )));
            }
            extract::unpack_game(&cfg, &slug2, &sources, &unpack_dir, &watch)
        })
        .await
        .unwrap_or_else(|e| Err(UnpackError::failed(format!("unpack task crashed: {e}"))));
        measuring.abort();
        let _ = measuring.await;
        *self.unpack().progress_slot() = None;
        let (status, message) = match &result {
            Ok(u) => {
                tracing::info!(game = %slug, files = u.files, ms = started.elapsed().as_millis() as u64, "unpacked");
                let note = (u.skipped_links > 0)
                    .then(|| format!("{} symlinks/hard links skipped", u.skipped_links));
                (UnpackStatus::Ready, note)
            }
            Err(UnpackError::Unsupported(m)) => {
                tracing::warn!(game = %slug, "unpacking unsupported: {m}");
                (UnpackStatus::Unsupported, Some(m.clone()))
            }
            Err(UnpackError::Failed(m)) => {
                tracing::warn!(game = %slug, "unpacking failed: {m}");
                (UnpackStatus::Failed, Some(m.clone()))
            }
        };
        let applied = self
            .set_job(&slug, &fp, status, message, status == UnpackStatus::Ready)
            .await
            .unwrap_or(false);
        if applied && status == UnpackStatus::Ready && self.config().unpack.delete_source_after {
            let files: Vec<PathBuf> = serde_json::from_str::<Vec<String>>(&job.files_json)
                .unwrap_or_default()
                .into_iter()
                // Folders (a plain game with add-ons) are never deleted.
                .filter(|f| !f.ends_with('/'))
                .map(|f| library.join(f))
                .collect();
            let mut all_ok = true;
            for f in files {
                if let Err(e) = tokio::fs::remove_file(&f).await {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        all_ok = false;
                        tracing::warn!(file = %f.display(), error = %e, "deleting unpacked source failed");
                    }
                }
            }
            if all_ok {
                let _ = sqlx::query("UPDATE unpack_jobs SET source_deleted = 1 WHERE slug = ?")
                    .bind(&slug)
                    .execute(self.db())
                    .await;
            }
        }
        // (Re)scan so the game's manifest / launch info appear (or the status change shows).
        if let Err(e) = self.scan().await {
            tracing::error!(error = %format!("{e:#}"), "rescan after unpack failed");
        }
        if applied && status != UnpackStatus::Ready {
            self.report_unpack_failure(&job, status, message_of(&result))
                .await;
        }
    }

    /// `library.unpack_failed`, after the rescan, so the game is listed (and can be deleted).
    async fn report_unpack_failure(&self, job: &JobRow, status: UnpackStatus, message: String) {
        let title: Option<String> = sqlx::query_scalar("SELECT title FROM games WHERE id = ?")
            .bind(&job.slug)
            .fetch_optional(self.db())
            .await
            .ok()
            .flatten();
        let mut library_paths: Vec<String> = serde_json::from_str::<Vec<String>>(&job.files_json)
            .unwrap_or_default()
            .iter()
            .filter_map(|f| f.split('/').find(|s| !s.is_empty()).map(str::to_string))
            .collect();
        library_paths.sort();
        library_paths.dedup();
        self.webhooks().fire(
            plume_core::api::events::LIBRARY_UNPACK_FAILED,
            serde_json::json!({
                "game_id": job.slug,
                "title": title.unwrap_or_else(|| job.slug.clone()),
                "status": status,
                "message": message,
                "library_paths": library_paths,
            }),
        );
    }
}
