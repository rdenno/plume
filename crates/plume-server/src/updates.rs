//! Updating a game's files from the dashboard, with the previous files kept for a while.
//!
//! The new files come from a folder or an archive/installer on the server (in the library or
//! the imports folder) or from an upload. They are prepared in a work folder first; the game
//! changes only once that succeeded, with the scanner held off, so devices never see half an
//! update. Then:
//!
//! - **Full version** (`Mode::Full`): the game becomes exactly the new files. The previous
//!   folder is moved aside whole (a rename: no copy, no extra disk).
//! - **Patch** (`Mode::Patch`): the new files are copied over the old ones. Only the files it
//!   replaces are moved aside, and the ones it adds are noted.
//!
//! A game that came from archives or installers becomes a plain folder in the library; its
//! source files and unpacked copy are what is kept aside, with its unpack job, so restoring
//! puts all of it back as it was without unpacking again.
//!
//! The previous files live in `<library>/.plume-updates/backups/<id>/<n>` for
//! `[updates] backup_days` (3 by default). Meanwhile the update is *on trial*: devices see it
//! ([`FileUpdate::trial`]) and install it only when asked, never on their own, unless it is
//! marked as tested. "Restore previous version" puts the kept files back.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use plume_core::api::FileUpdate;
use plume_core::meta::{META_DIR, META_FILE};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool};

use crate::error::{AppError, AppResult};
use crate::unpack::extract::Format;
use crate::AppState;

const WORK: &str = "work";
const BACKUPS: &str = "backups";
const UPLOADS: &str = "uploads";
/// How long a finished update is still shown to devices once its kept files are gone.
const SHOW_DONE_FOR: i64 = 14 * 86400;
/// A picked folder or file must have been left alone this long (not still being copied in),
/// at most: `settle_secs` when shorter (0 turns the check off, as it does for scans).
const COPY_QUIET_MAX: u64 = 60;
/// Uploads nobody used are deleted after this long.
const UPLOAD_KEEP_SECS: u64 = 86400;

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn other(e: impl std::fmt::Display) -> std::io::Error {
    std::io::Error::other(e.to_string())
}

// ---- requests -------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// The game becomes exactly the new files.
    #[default]
    Full,
    /// The new files are copied over the old ones.
    Patch,
}

impl Mode {
    fn as_str(self) -> &'static str {
        match self {
            Mode::Full => "full",
            Mode::Patch => "patch",
        }
    }
}

/// Where the new files are.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceRequest {
    /// A folder, archive or installer under one of the browsable roots.
    Path { root: String, path: String },
    /// What was uploaded as `POST /updates/uploads`.
    Upload { id: String },
}

/// `POST /games/{id}/update`.
#[derive(Debug, Clone, Deserialize)]
pub struct StartRequest {
    pub source: SourceRequest,
    #[serde(default)]
    pub mode: Mode,
    /// Version label for the new files ("1.0.5"), written to the game's plume.toml.
    #[serde(default)]
    pub version: Option<String>,
    /// Remove the source once the update is done. Sources in the library and uploads are
    /// always used up (moved in), so this is about the imports folder.
    #[serde(default)]
    pub delete_source: bool,
}

// ---- state of running updates ---------------------------------------------------------------

/// One update, running or just finished (kept until the next one starts for the game).
#[derive(Default)]
struct Job {
    phase: Mutex<String>,
    done: AtomicU64,
    total: AtomicU64,
    started_at: i64,
    finished: AtomicBool,
    error: Mutex<Option<String>>,
}

impl Job {
    fn phase(&self, p: &str) {
        *self.phase.lock().unwrap_or_else(|e| e.into_inner()) = p.to_string();
        self.done.store(0, Ordering::Relaxed);
        self.total.store(0, Ordering::Relaxed);
    }
}

/// What the dashboard shows of a running (or just finished) update.
#[derive(Debug, Clone, Serialize)]
pub struct Progress {
    pub phase: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub started_at: i64,
    pub finished: bool,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct Shared {
    jobs: Mutex<HashMap<String, Arc<Job>>>,
}

impl Shared {
    fn progress_of(job: &Job) -> Progress {
        Progress {
            phase: job.phase.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            done_bytes: job.done.load(Ordering::Relaxed),
            total_bytes: job.total.load(Ordering::Relaxed),
            started_at: job.started_at,
            finished: job.finished.load(Ordering::Relaxed),
            error: job.error.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        }
    }

    pub fn progress(&self, id: &str) -> Option<Progress> {
        let jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.get(id).map(|j| Self::progress_of(j))
    }

    pub fn all(&self) -> HashMap<String, Progress> {
        let jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.iter()
            .map(|(k, j)| (k.clone(), Self::progress_of(j)))
            .collect()
    }

    /// Whether an update of `id` is running now.
    pub fn running(&self, id: &str) -> bool {
        let jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.get(id)
            .is_some_and(|j| !j.finished.load(Ordering::Relaxed))
    }

    /// A new job for `id`, unless one is running.
    fn begin(&self, id: &str) -> Option<Arc<Job>> {
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if jobs
            .get(id)
            .is_some_and(|j| !j.finished.load(Ordering::Relaxed))
        {
            return None;
        }
        let job = Arc::new(Job {
            started_at: now(),
            ..Job::default()
        });
        job.phase("Starting");
        jobs.insert(id.to_string(), job.clone());
        Some(job)
    }

    /// Forget a finished job (the dashboard dismissed its result).
    pub fn dismiss(&self, id: &str) {
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if jobs
            .get(id)
            .is_some_and(|j| j.finished.load(Ordering::Relaxed))
        {
            jobs.remove(id);
        }
    }
}

// ---- kept updates (the database) ------------------------------------------------------------

/// How to put the previous files back.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Record {
    /// The game's folder, relative to the library.
    target: String,
    /// The whole previous folder is kept as `<backup>/game`.
    #[serde(default)]
    folder: bool,
    /// Patched in place: files replaced (kept under `<backup>/files`) and files added.
    #[serde(default)]
    replaced: Vec<String>,
    #[serde(default)]
    added: Vec<String>,
    /// A game from archives/installers: its source files (library-relative, kept under
    /// `<backup>/sources`), its unpacked copy (`<backup>/unpacked`), a folder it had in the
    /// library for its settings only (`<backup>/meta`), and its unpack job.
    #[serde(default)]
    sources: Vec<String>,
    #[serde(default)]
    unpacked: bool,
    #[serde(default)]
    meta: bool,
    #[serde(default)]
    job: Option<SavedJob>,
    /// The new files are in the game's folder.
    #[serde(default)]
    swapped: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedJob {
    kind: String,
    files_json: String,
    primaries_json: String,
    fingerprint: String,
    unpacked_fingerprint: Option<String>,
    source_deleted: i64,
}

/// One row of `game_updates`, as the dashboard lists it.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct UpdateRow {
    pub id: i64,
    pub game_id: String,
    pub created_at: i64,
    pub mode: String,
    pub source: String,
    pub version_from: Option<String>,
    pub version_to: Option<String>,
    #[serde(skip)]
    pub backup_dir: Option<String>,
    pub backup_bytes: i64,
    pub expires_at: i64,
    pub tested_at: Option<i64>,
    pub status: String,
    #[serde(skip)]
    pub record_json: String,
}

impl UpdateRow {
    fn kept(&self) -> bool {
        self.status == "kept" && self.backup_dir.is_some()
    }

    /// What devices are told (see [`FileUpdate`]).
    pub fn to_file_update(&self, now: i64) -> Option<FileUpdate> {
        let kept = self.kept();
        if !kept && (self.status != "done" || now - self.created_at > SHOW_DONE_FOR) {
            return None;
        }
        Some(FileUpdate {
            at: self.created_at,
            version_from: self.version_from.clone(),
            version_to: self.version_to.clone(),
            trial: kept && self.tested_at.is_none(),
            backup_until: kept.then_some(self.expires_at),
        })
    }
}

const ROW_COLS: &str = "id, game_id, created_at, mode, source, version_from, version_to, \
                        backup_dir, backup_bytes, expires_at, tested_at, status, record_json";

/// Updates of a game, newest first.
pub async fn history(pool: &SqlitePool, id: &str) -> sqlx::Result<Vec<UpdateRow>> {
    sqlx::query_as(&format!(
        "SELECT {ROW_COLS} FROM game_updates WHERE game_id = ? ORDER BY id DESC LIMIT 20"
    ))
    .bind(id)
    .fetch_all(pool)
    .await
}

/// The update that decides what devices are told: the newest one not undone.
async fn current(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<UpdateRow>> {
    sqlx::query_as(&format!(
        "SELECT {ROW_COLS} FROM game_updates WHERE game_id = ? AND status != 'restored' \
         ORDER BY id DESC LIMIT 1"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn file_update(
    pool: &SqlitePool,
    id: &str,
    now: i64,
) -> sqlx::Result<Option<FileUpdate>> {
    Ok(current(pool, id).await?.and_then(|r| r.to_file_update(now)))
}

/// [`file_update`] of every game that has one.
pub async fn all_file_updates(
    pool: &SqlitePool,
    now: i64,
) -> sqlx::Result<HashMap<String, FileUpdate>> {
    let rows: Vec<UpdateRow> = sqlx::query_as(&format!(
        "SELECT {ROW_COLS} FROM game_updates u WHERE status != 'restored' AND id = \
         (SELECT MAX(id) FROM game_updates v WHERE v.game_id = u.game_id AND v.status != 'restored')"
    ))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| Some((r.game_id.clone(), r.to_file_update(now)?)))
        .collect())
}

// ---- paths ----------------------------------------------------------------------------------

/// `rel` as a path of plain components, not hidden at any level (no `..`, no `.plume-updates`).
fn clean_rel(rel: &str) -> AppResult<PathBuf> {
    let rel = rel.trim_matches('/');
    let mut out = PathBuf::new();
    for c in Path::new(rel).components() {
        match c {
            Component::Normal(n) if !n.to_string_lossy().starts_with('.') => out.push(n),
            Component::CurDir => {}
            _ => {
                return Err(AppError::bad_request(format!(
                    "not a path inside the folder: {rel}"
                )))
            }
        }
    }
    Ok(out)
}

/// No symlink between `base` and `base/rel` (a link could lead anywhere on the server).
fn no_links(base: &Path, rel: &Path) -> bool {
    let mut cur = base.to_path_buf();
    for c in rel.components() {
        cur.push(c);
        match std::fs::symlink_metadata(&cur) {
            Ok(m) if m.file_type().is_symlink() => return false,
            _ => {}
        }
    }
    true
}

/// The folders the dashboard may pick update files from.
pub fn roots(state: &AppState) -> Vec<(&'static str, PathBuf)> {
    let mut out = vec![("library", state.config().library_dir.clone())];
    if let Some(i) = &state.config().imports_dir {
        out.push(("imports", i.clone()));
    }
    out
}

fn root_dir(state: &AppState, name: &str) -> AppResult<PathBuf> {
    roots(state)
        .into_iter()
        .find(|(n, _)| *n == name)
        .map(|(_, p)| p)
        .ok_or_else(|| AppError::bad_request(format!("no folder called {name} to pick from")))
}

/// One entry of a browsed folder.
#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub name: String,
    /// `dir`, `archive`, `installer` or `file`.
    pub kind: &'static str,
    pub size: u64,
    pub modified: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Listing {
    pub roots: Vec<&'static str>,
    pub root: String,
    pub path: String,
    pub entries: Vec<Entry>,
}

fn kind_of(name: &str) -> &'static str {
    match Format::from_name(name) {
        Some(f) if f.is_archive() => "archive",
        Some(_) => "installer",
        None => "file",
    }
}

/// `GET /updates/browse`.
pub async fn browse(state: &AppState, root: &str, path: &str) -> AppResult<Listing> {
    let base = root_dir(state, root)?;
    let rel = clean_rel(path)?;
    if !no_links(&base, &rel) {
        return Err(AppError::bad_request("that folder is a link"));
    }
    let dir = base.join(&rel);
    let entries = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<Entry>> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(&dir)? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Ok(m) = std::fs::symlink_metadata(e.path()) else {
                continue;
            };
            if m.file_type().is_symlink() {
                continue;
            }
            let modified = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64);
            out.push(Entry {
                kind: if m.is_dir() { "dir" } else { kind_of(&name) },
                size: if m.is_dir() { 0 } else { m.len() },
                name,
                modified,
            });
        }
        out.sort_by(|a, b| {
            (a.kind != "dir", a.name.to_lowercase()).cmp(&(b.kind != "dir", b.name.to_lowercase()))
        });
        Ok(out)
    })
    .await
    .map_err(|e| AppError::Internal(e.into()))?
    .map_err(|e| AppError::bad_request(format!("cannot open {path}: {e}")))?;
    Ok(Listing {
        roots: roots(state).into_iter().map(|(n, _)| n).collect(),
        root: root.to_string(),
        path: rel.to_string_lossy().replace('\\', "/"),
        entries,
    })
}

// ---- uploads --------------------------------------------------------------------------------

fn upload_dir(state: &AppState, id: &str) -> AppResult<PathBuf> {
    if id.is_empty() || id.len() > 64 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err(AppError::bad_request("bad upload id"));
    }
    Ok(state.config().updates_dir().join(UPLOADS).join(id))
}

/// `POST /updates/uploads`: a new, empty upload.
pub async fn new_upload(state: &AppState) -> AppResult<String> {
    require_manage(state)?;
    let id = uuid::Uuid::new_v4().to_string();
    let dir = upload_dir(state, &id)?;
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    Ok(id)
}

/// `PUT /updates/uploads/{id}/{*path}`: one file of an upload, streamed to disk.
pub async fn upload_file(
    state: &AppState,
    id: &str,
    path: &str,
    body: axum::body::Body,
) -> AppResult<u64> {
    use futures::StreamExt;
    use tokio::io::AsyncWriteExt;
    let dir = upload_dir(state, id)?;
    if !dir.is_dir() {
        return Err(AppError::not_found(format!("upload {id} not found")));
    }
    let rel = clean_rel(path)?;
    if rel.as_os_str().is_empty() {
        return Err(AppError::bad_request("a file needs a name"));
    }
    let dest = dir.join(&rel);
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
    }
    let part = dest.with_extension("plume-part");
    let mut file = tokio::fs::File::create(&part)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    let mut stream = body.into_data_stream();
    let mut written = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(c) => c,
            Err(e) => {
                drop(file);
                let _ = tokio::fs::remove_file(&part).await;
                return Err(AppError::bad_request(format!("upload interrupted: {e}")));
            }
        };
        written += chunk.len() as u64;
        file.write_all(&chunk)
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
    }
    file.flush()
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    drop(file);
    tokio::fs::rename(&part, &dest)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    Ok(written)
}

/// `DELETE /updates/uploads/{id}`.
pub async fn delete_upload(state: &AppState, id: &str) -> AppResult<()> {
    let dir = upload_dir(state, id)?;
    match tokio::fs::remove_dir_all(&dir).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(AppError::Internal(e.into())),
    }
}

// ---- file helpers (blocking) ----------------------------------------------------------------

fn cross_device(e: &std::io::Error) -> bool {
    // EXDEV (Linux, macOS) / ERROR_NOT_SAME_DEVICE (Windows).
    let code = if cfg!(windows) { 17 } else { 18 };
    e.raw_os_error() == Some(code)
}

fn size_of(p: &Path) -> u64 {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => std::fs::read_dir(p)
            .map(|rd| rd.flatten().map(|e| size_of(&e.path())).sum())
            .unwrap_or(0),
        Ok(m) if m.is_file() => m.len(),
        _ => 0,
    }
}

/// Copy `from` (file or folder) to `to`, counting bytes into `job`. Links are skipped.
fn copy_all(from: &Path, to: &Path, job: &Job) -> std::io::Result<()> {
    let m = std::fs::symlink_metadata(from)?;
    if m.file_type().is_symlink() {
        return Ok(());
    }
    if m.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_all(&e.path(), &to.join(e.file_name()), job)?;
        }
        return Ok(());
    }
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p)?;
    }
    let mut src = std::fs::File::open(from)?;
    let mut dst = std::fs::File::create(to)?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = std::io::Read::read(&mut src, &mut buf)?;
        if n == 0 {
            break;
        }
        std::io::Write::write_all(&mut dst, &buf[..n])?;
        job.done.fetch_add(n as u64, Ordering::Relaxed);
    }
    Ok(())
}

/// How long a move waits for another program to let go of the files.
const MOVE_PATIENCE: std::time::Duration = std::time::Duration::from_secs(60);

/// `fs::rename`, patient: on a Windows host (Docker Desktop) a folder cannot be moved while a
/// program has a file in it open, which shows here as "permission denied", and files just
/// copied in are often being looked at by an antivirus or the search indexer for a while.
/// Other errors come back at once, as they are.
fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> std::io::Result<()> {
    let (from, to) = (from.as_ref(), to.as_ref());
    let mut wait = std::time::Duration::from_millis(250);
    let mut waited = std::time::Duration::ZERO;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ResourceBusy
                ) =>
            {
                if waited >= MOVE_PATIENCE {
                    return Err(std::io::Error::new(
                        e.kind(),
                        format!(
                            "moving {} to {}: {e} (another program kept a file in it open, such \
                             as an antivirus scanning files just copied in, or the folder is \
                             not writable)",
                            from.display(),
                            to.display()
                        ),
                    ));
                }
                std::thread::sleep(wait);
                waited += wait;
                wait = (wait * 2).min(std::time::Duration::from_secs(4));
            }
            Err(e) => return Err(e),
        }
    }
}

/// Move `from` to `to`: a rename, or a copy and delete between filesystems.
fn move_any(from: &Path, to: &Path, job: &Job) -> std::io::Result<()> {
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p)?;
    }
    match rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if cross_device(&e) => {
            job.total.fetch_add(size_of(from), Ordering::Relaxed);
            if let Err(e) = copy_all(from, to, job) {
                let _ = remove_any(to);
                return Err(e);
            }
            remove_any(from)
        }
        Err(e) => Err(other(format!(
            "moving {} to {}: {e}",
            from.display(),
            to.display()
        ))),
    }
}

fn remove_any(p: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(p),
        Ok(_) => std::fs::remove_file(p),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Files under `dir` (relative, `/`-separated), links skipped.
fn files_under(dir: &Path) -> std::io::Result<Vec<String>> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) -> std::io::Result<()> {
        for e in std::fs::read_dir(dir)? {
            let e = e?;
            let t = e.file_type()?;
            if t.is_symlink() {
                continue;
            }
            if t.is_dir() {
                walk(base, &e.path(), out)?;
            } else {
                let rel = e.path().strip_prefix(base).map_err(other)?.to_path_buf();
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out)?;
    out.sort();
    Ok(out)
}

/// Archives often hold one folder with the game in it: use what is inside, unless the game
/// itself is one folder of that name.
fn unwrap_single_dir(new: &Path, current: Option<&Path>) -> std::io::Result<()> {
    let entries: Vec<_> = std::fs::read_dir(new)?.flatten().collect();
    let [only] = entries.as_slice() else {
        return Ok(());
    };
    if !only.file_type()?.is_dir() {
        return Ok(());
    }
    let name = only.file_name();
    if current.is_some_and(|c| c.join(&name).is_dir()) {
        return Ok(());
    }
    let tmp = new.with_extension("unwrap");
    rename(new, &tmp)?;
    rename(tmp.join(&name), new)?;
    std::fs::remove_dir_all(&tmp)
}

/// Where in the game a patch belongs: the folder (relative to `root`, `""` for `root` itself)
/// where most of its files already exist, else where most of its top-level folders do, else
/// the top. A patch made for `Game/` applies to a game kept as `Release/Game/` and the other
/// way round. Shallower folders win ties; `.plume` and folders deeper than three are not
/// looked in.
fn patch_base(root: &Path, patch: &Path) -> std::io::Result<PathBuf> {
    let files = files_under(patch)?;
    let tops: Vec<String> = std::fs::read_dir(patch)?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let mut candidates = vec![PathBuf::new()];
    let mut i = 0;
    while i < candidates.len() && candidates.len() < 500 {
        let rel = candidates[i].clone();
        i += 1;
        if rel.components().count() >= 3 {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(root.join(&rel)) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name();
            if name == META_DIR || !e.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            candidates.push(rel.join(name));
        }
    }
    let score = |rel: &PathBuf| {
        let base = root.join(rel);
        let hits = files.iter().filter(|f| base.join(f).is_file()).count();
        let dirs = tops.iter().filter(|d| base.join(d).is_dir()).count();
        (hits, dirs)
    };
    // Candidates are in breadth-first order, so the first best one is the shallowest.
    let mut best = (PathBuf::new(), score(&PathBuf::new()));
    for c in candidates.iter().skip(1) {
        let sc = score(c);
        if sc > best.1 {
            best = (c.clone(), sc);
        }
    }
    Ok(best.0)
}

/// Put everything in `dir` one level down, under `base` (a relative path).
fn nest(dir: &Path, base: &Path) -> std::io::Result<()> {
    if base.as_os_str().is_empty() {
        return Ok(());
    }
    let tmp = dir.with_extension("nest");
    rename(dir, &tmp)?;
    let to = dir.join(base);
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p)?;
    }
    rename(&tmp, &to)
}

/// Copy the game's own settings (plume.toml, `.plume/`) into `into` where it has none.
fn carry_meta(from: &[PathBuf], into: &Path, job: &Job) -> std::io::Result<()> {
    for name in [META_FILE, META_DIR] {
        if into.join(name).exists() {
            continue;
        }
        if let Some(src) = from.iter().map(|d| d.join(name)).find(|p| p.exists()) {
            copy_all(&src, &into.join(name), job)?;
        }
    }
    Ok(())
}

/// Set `version` in `dir/plume.toml`, keeping the rest of the file as it is.
fn write_version(dir: &Path, version: &str) -> std::io::Result<()> {
    let path = dir.join(META_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e| other(format!("the game's {META_FILE} is not valid: {e}")))?;
    doc["version"] = toml_edit::value(version);
    std::fs::write(path, doc.to_string())
}

// ---- starting an update ---------------------------------------------------------------------

fn require_manage(state: &AppState) -> AppResult<()> {
    if state.config().manage_library {
        Ok(())
    } else {
        Err(AppError::InvalidState(
            "Updating game files is off: set manage_library = true in the server config \
             (PLUME_MANAGE_LIBRARY=true) and mount the library writable"
                .into(),
        ))
    }
}

/// The new files, resolved.
struct Source {
    path: PathBuf,
    /// An archive or installer to unpack (otherwise a folder to take as it is).
    unpack: bool,
    /// Used up: moved in (from the library or an upload) or deleted afterwards.
    consume: bool,
    /// Moved rather than copied (it is on the library's filesystem and used up anyway).
    movable: bool,
    label: String,
    /// The upload it came from, removed once the update is done.
    upload: Option<PathBuf>,
    /// Where it is in the library (`/`-separated), when it is there.
    library_rel: Option<String>,
}

/// How the game is stored now.
enum Current {
    /// A plain folder in the library.
    Folder,
    /// Unpacked from archives/installers: the unpack job and its unpacked copy.
    Sources(Box<crate::unpack::JobRow>),
}

struct Plan {
    id: String,
    mode: Mode,
    version_to: Option<String>,
    version_from: Option<String>,
    source: Source,
    current: Current,
    library: PathBuf,
    unpack_dir: PathBuf,
    updates: PathBuf,
    /// The game's folder in the library (where it lives after the update).
    target: PathBuf,
    unpack_cfg: crate::config::UnpackConfig,
    backup_days: u64,
    /// The folder of the game a patch went into, when not its top (for the history).
    patched_into: Mutex<Option<String>>,
}

fn resolve_source(state: &AppState, req: &StartRequest) -> AppResult<Source> {
    match &req.source {
        SourceRequest::Path { root, path } => {
            let base = root_dir(state, root)?;
            let rel = clean_rel(path)?;
            if rel.as_os_str().is_empty() {
                return Err(AppError::bad_request("pick a folder or file inside it"));
            }
            if !no_links(&base, &rel) {
                return Err(AppError::bad_request("the source is a link"));
            }
            let full = base.join(&rel);
            let m = std::fs::metadata(&full)
                .map_err(|_| AppError::bad_request(format!("{root}/{path} does not exist")))?;
            let name = full
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let unpack = if m.is_dir() {
                false
            } else if Format::from_name(&name).is_some() {
                true
            } else {
                return Err(AppError::bad_request(
                    "pick a folder, an archive (.zip, .7z, .rar, …) or an installer (.exe)",
                ));
            };
            // Still being copied in: an update from half the files helps no one.
            let age = crate::library_admin::newest_change(&full)
                .and_then(|t| std::time::SystemTime::now().duration_since(t).ok());
            let quiet =
                std::time::Duration::from_secs(state.config().settle_secs.min(COPY_QUIET_MAX));
            if let Some(age) = age.filter(|a| *a < quiet) {
                return Err(AppError::InvalidState(format!(
                    "{root}/{path} changed {} s ago, so it may still be copying: try again once \
                     the copy is done (nothing changed for {} s)",
                    age.as_secs(),
                    quiet.as_secs()
                )));
            }
            let in_library = root == "library";
            Ok(Source {
                path: full,
                unpack,
                consume: in_library || req.delete_source,
                movable: in_library,
                label: format!("{root}/{}", rel.to_string_lossy().replace('\\', "/")),
                upload: None,
                library_rel: in_library.then(|| rel.to_string_lossy().replace('\\', "/")),
            })
        }
        SourceRequest::Upload { id } => {
            let dir = upload_dir(state, id)?;
            let entries: Vec<_> = std::fs::read_dir(&dir)
                .map_err(|_| AppError::bad_request("that upload does not exist (any more)"))?
                .flatten()
                .collect();
            if entries.is_empty() {
                return Err(AppError::bad_request("nothing was uploaded"));
            }
            // A single archive or installer is unpacked; anything else is the game's files.
            let single = match entries.as_slice() {
                [only] if only.file_type().is_ok_and(|t| t.is_file()) => {
                    let n = only.file_name().to_string_lossy().into_owned();
                    Format::from_name(&n).map(|_| (only.path(), n))
                }
                _ => None,
            };
            Ok(match single {
                Some((path, name)) => Source {
                    path,
                    unpack: true,
                    consume: true,
                    movable: true,
                    label: format!("upload: {name}"),
                    upload: Some(dir),
                    library_rel: None,
                },
                None => Source {
                    path: dir.clone(),
                    unpack: false,
                    consume: true,
                    movable: true,
                    label: "upload".into(),
                    upload: Some(dir),
                    library_rel: None,
                },
            })
        }
    }
}

/// Games made from library entry `rel`: the game of its top-level folder, and games unpacked
/// from it.
async fn games_using(state: &AppState, rel: &str) -> Vec<String> {
    let top = rel.split('/').next().unwrap_or(rel);
    let mut out: Vec<String> = state.game_of_dir(top).into_iter().collect();
    if let Ok(jobs) = crate::unpack::all_jobs(state.db()).await {
        for j in jobs {
            let files: Vec<String> = serde_json::from_str(&j.files_json).unwrap_or_default();
            let hit = files.iter().any(|f| {
                let f = f.trim_end_matches('/');
                f == rel || f.starts_with(&format!("{rel}/")) || rel.starts_with(&format!("{f}/"))
            });
            if hit {
                out.push(j.slug);
            }
        }
    }
    out
}

fn within(a: &Path, b: &Path) -> bool {
    a == b || a.starts_with(b)
}

/// `POST /games/{id}/update`: checks, then runs in the background. Progress:
/// [`Shared::progress`].
pub async fn start(state: &AppState, id: &str, req: StartRequest) -> AppResult<()> {
    require_manage(state)?;
    let source = resolve_source(state, &req)?;
    let row: Option<(bool, Option<String>)> =
        sqlx::query_as("SELECT save_only, version FROM games WHERE id = ?")
            .bind(id)
            .fetch_optional(state.db())
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
    let Some((save_only, version_from)) = row else {
        return Err(AppError::not_found(format!("game {id} not found")));
    };
    if save_only {
        return Err(AppError::bad_request(
            "this game has no files on the server to update",
        ));
    }
    if let Some(v) = &req.version {
        if v.len() > 64 || v.contains(['\n', '\r']) {
            return Err(AppError::bad_request("the version label is too long"));
        }
    }
    let job = crate::unpack::get_job(state.db(), id)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    let target = state.library_game_dir(id);
    let current = match job {
        Some(j) => {
            if j.status() != plume_core::api::UnpackStatus::Ready {
                return Err(AppError::InvalidState(
                    "this game is still being unpacked (or failed to): wait for it, or delete it \
                     and add the new files as a new game"
                        .into(),
                ));
            }
            Current::Sources(Box::new(j))
        }
        None if target.is_dir() => Current::Folder,
        None => {
            return Err(AppError::InvalidState(
                "cannot find this game's files in the library".into(),
            ))
        }
    };
    if within(&source.path, &target) || within(&target, &source.path) {
        return Err(AppError::bad_request(
            "the new files cannot be the game's own folder (or hold it)",
        ));
    }
    if let Current::Sources(j) = &current {
        let library = &state.config().library_dir;
        for f in serde_json::from_str::<Vec<String>>(&j.files_json).unwrap_or_default() {
            let f = library.join(f.trim_end_matches('/'));
            if within(&source.path, &f) || within(&f, &source.path) {
                return Err(AppError::bad_request(
                    "the new files cannot be the archive or installer this game came from",
                ));
            }
        }
    }
    let Some(progress) = state.updates().begin(id) else {
        return Err(AppError::InvalidState(
            "an update of this game is already running".into(),
        ));
    };
    let cfg = state.config();
    let plan = Plan {
        id: id.to_string(),
        mode: req.mode,
        version_to: req
            .version
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty()),
        version_from,
        source,
        current,
        library: cfg.library_dir.clone(),
        unpack_dir: cfg.unpack_dir(),
        updates: cfg.updates_dir(),
        target,
        unpack_cfg: cfg.unpack.clone(),
        backup_days: cfg.updates.backup_days,
        patched_into: Mutex::new(None),
    };
    let state = state.clone();
    let id = id.to_string();
    tokio::spawn(async move {
        let result = run(&state, plan, &progress).await;
        if let Err(e) = &result {
            tracing::warn!(game = %id, "updating game files failed: {e:#}");
            *progress.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("{e:#}"));
        }
        progress.phase(if result.is_ok() { "Done" } else { "Failed" });
        progress.finished.store(true, Ordering::Relaxed);
    });
    Ok(())
}

async fn run(state: &AppState, plan: Plan, job: &Arc<Job>) -> anyhow::Result<()> {
    let plan = Arc::new(plan);
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();
    let work = plan.updates.join(WORK).join(format!("{}-{stamp}", plan.id));
    let backup_rel = format!("{BACKUPS}/{}/{stamp}", plan.id);
    let backup = plan.updates.join(&backup_rel);

    // 1. The new files, ready to go in (nothing about the game changes yet).
    let staged = {
        let (plan, job, work) = (plan.clone(), job.clone(), work.clone());
        tokio::task::spawn_blocking(move || prepare(&plan, &job, &work)).await?
    };
    let staged = match staged {
        Ok(s) => s,
        Err(e) => {
            give_back(&plan, &work);
            let _ = tokio::fs::remove_dir_all(&work).await;
            return Err(e.into());
        }
    };

    // 2. Swap, with scans held off so none sees half of it.
    job.phase("Switching to the new files");
    let record = {
        let _scan = state.scan_lock().lock().await;
        let swapped = {
            let (plan, job, backup, staged) = (plan.clone(), job.clone(), backup.clone(), staged);
            tokio::task::spawn_blocking(move || swap(&plan, &job, &staged, &backup)).await?
        };
        match swapped {
            Ok(record) => {
                if matches!(plan.current, Current::Sources(_)) {
                    sqlx::query("DELETE FROM unpack_jobs WHERE slug = ?")
                        .bind(&plan.id)
                        .execute(state.db())
                        .await?;
                }
                record
            }
            Err(e) => {
                give_back(&plan, &work);
                let _ = tokio::fs::remove_dir_all(&work).await;
                if !backup.join("record.json").exists()
                    || e.to_string()
                        .contains("putting the previous files back also failed")
                {
                    // Kept for a person to sort out when the previous files could not go back.
                } else {
                    let _ = tokio::fs::remove_dir_all(&backup).await;
                }
                return Err(e.into());
            }
        }
    };
    let _ = tokio::fs::remove_dir_all(&work).await;
    if plan.source.consume && plan.source.path.exists() {
        if let Err(e) = tokio::task::spawn_blocking({
            let p = plan.source.path.clone();
            move || remove_any(&p)
        })
        .await?
        {
            tracing::warn!(path = %plan.source.path.display(), "could not remove the update's source: {e}");
        }
    }
    if let Some(dir) = &plan.source.upload {
        let _ = tokio::fs::remove_dir_all(dir).await;
    }

    let bytes = {
        let b = backup.clone();
        tokio::task::spawn_blocking(move || size_of(&b)).await?
    };
    let created = now();
    let into = plan
        .patched_into
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let label = match into {
        Some(into) => format!("{} → {into}/", plan.source.label),
        None => plan.source.label.clone(),
    };
    sqlx::query(
        "INSERT INTO game_updates (game_id, created_at, mode, source, version_from, version_to, \
         backup_dir, backup_bytes, expires_at, status, record_json) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'kept', ?)",
    )
    .bind(&plan.id)
    .bind(created)
    .bind(plan.mode.as_str())
    .bind(&label)
    .bind(&plan.version_from)
    .bind(&plan.version_to)
    .bind(&backup_rel)
    .bind(bytes as i64)
    .bind(created + plan.backup_days as i64 * 86400)
    .bind(serde_json::to_string(&record)?)
    .execute(state.db())
    .await?;
    tracing::info!(game = %plan.id, mode = plan.mode.as_str(), source = %plan.source.label, "game files updated");

    // The new files were a game of their own in the library (a new version dropped there):
    // it is gone now, so it leaves at once instead of after the usual wait.
    if let Some(rel) = plan.source.library_rel.as_deref() {
        for other in games_using(state, rel).await {
            if other != plan.id {
                state.settle().mark_used_up(&other);
            }
        }
    }
    job.phase("Rescanning");
    state.settle().mark_fresh(&plan.id);
    state.scan().await?;
    Ok(())
}

/// Whether the source folder is moved in rather than copied: it is used up anyway and on the
/// library's filesystem. Only for a full version, where a failed update can hand it back
/// whole; a patch goes over the game file by file, so it works on a copy.
fn moves_source(plan: &Plan) -> bool {
    plan.source.movable && !plan.source.unpack && plan.mode == Mode::Full
}

/// After a failed update: a source folder that was moved in goes back where it was.
fn give_back(plan: &Plan, work: &Path) {
    let new = work.join("new");
    if moves_source(plan) && new.is_dir() && !plan.source.path.exists() {
        if let Err(e) = rename(&new, &plan.source.path) {
            tracing::warn!(from = %new.display(), to = %plan.source.path.display(), "could not put the update's files back: {e}");
        }
    }
}

/// Stage the new files under `work` and return the tree to swap in: the complete new game
/// folder, or (patching a plain folder in place) just the files to copy over it.
fn prepare(plan: &Plan, job: &Job, work: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(work)?;
    let new = work.join("new");
    let current_root = match &plan.current {
        Current::Folder => plan.target.clone(),
        Current::Sources(_) => plan.unpack_dir.join(&plan.id),
    };
    let src = &plan.source;
    if src.unpack {
        job.phase("Unpacking the new files");
        let watch = crate::unpack::progress::Watch::default();
        crate::unpack::extract::unpack_game(
            &plan.unpack_cfg,
            "new",
            std::slice::from_ref(&src.path),
            work,
            &watch,
        )
        .map_err(|e| match e {
            crate::unpack::extract::UnpackError::Unsupported(m)
            | crate::unpack::extract::UnpackError::Failed(m) => other(m),
        })?;
    } else if moves_source(plan) {
        job.phase("Moving the new files in");
        if let Err(e) = move_any(&src.path, &new, job) {
            if e.kind() != std::io::ErrorKind::PermissionDenied || !src.path.exists() {
                return Err(e);
            }
            // Still held open: copy instead (the source goes once the update is done).
            tracing::info!(path = %src.path.display(), "cannot move the update's files ({e}); copying them");
            job.phase("Copying the new files");
            let _ = remove_any(&new);
            job.total.store(size_of(&src.path), Ordering::Relaxed);
            copy_all(&src.path, &new, job)?;
        }
    } else {
        job.phase("Copying the new files");
        job.total.store(size_of(&src.path), Ordering::Relaxed);
        copy_all(&src.path, &new, job)?;
    }
    if !src.unpack {
        unwrap_single_dir(&new, Some(&current_root))?;
    }
    if files_under(&new)?.is_empty() {
        return Err(other("the new files are empty"));
    }
    if plan.mode == Mode::Patch {
        let base = patch_base(&current_root, &new)?;
        if !base.as_os_str().is_empty() {
            let shown = base.to_string_lossy().replace('\\', "/");
            tracing::info!(game = %plan.id, into = %shown, "the patch fits inside a folder of the game");
            nest(&new, &base)?;
            *plan.patched_into.lock().unwrap_or_else(|e| e.into_inner()) = Some(shown);
        }
    }
    let meta_from = vec![plan.target.clone(), current_root.clone()];
    let in_place = plan.mode == Mode::Patch && matches!(plan.current, Current::Folder);
    let tree = if plan.mode == Mode::Patch && !in_place {
        // From archives: the patched game is a copy of the unpacked one with the new files.
        job.phase("Copying the current files");
        job.total.store(size_of(&current_root), Ordering::Relaxed);
        let full = work.join("full");
        copy_all(&current_root, &full, job)?;
        for rel in files_under(&new)? {
            let to = full.join(&rel);
            if let Some(p) = to.parent() {
                std::fs::create_dir_all(p)?;
            }
            if to.is_dir() {
                std::fs::remove_dir_all(&to)?;
            }
            rename(new.join(&rel), &to)?;
        }
        full
    } else {
        new
    };
    if in_place {
        // Only a new version label touches plume.toml: it goes over like any patched file.
        if let Some(v) = &plan.version_to {
            if !tree.join(META_FILE).exists() && plan.target.join(META_FILE).exists() {
                std::fs::copy(plan.target.join(META_FILE), tree.join(META_FILE))?;
            }
            write_version(&tree, v)?;
        }
    } else {
        carry_meta(&meta_from, &tree, job)?;
        if let Some(v) = &plan.version_to {
            write_version(&tree, v)?;
        }
    }
    Ok(tree)
}

/// Put `tree` in place and the previous files under `backup`. On failure everything is put
/// back as it was.
fn swap(plan: &Plan, job: &Job, tree: &Path, backup: &Path) -> std::io::Result<Record> {
    std::fs::create_dir_all(backup)?;
    let target_rel = plan
        .target
        .strip_prefix(&plan.library)
        .map_err(other)?
        .to_string_lossy()
        .replace('\\', "/");
    let mut rec = Record {
        target: target_rel,
        ..Record::default()
    };
    let res = match (&plan.current, plan.mode) {
        (Current::Folder, Mode::Patch) => patch_in_place(&plan.target, tree, backup, &mut rec),
        (Current::Folder, Mode::Full) => swap_folder(plan, tree, backup, &mut rec),
        (Current::Sources(j), _) => swap_sources(plan, j, job, tree, backup, &mut rec),
    };
    std::fs::write(backup.join("record.json"), serde_json::to_vec_pretty(&rec)?)?;
    match res {
        Ok(()) => Ok(rec),
        Err(e) => {
            let undo = put_back(plan, &rec, backup, job);
            if let Err(u) = undo {
                tracing::error!(game = %plan.id, "could not put the previous files back after a failed update: {u} (they are in {})", backup.display());
                return Err(other(format!(
                    "{e}; putting the previous files back also failed: {u} (they are in {})",
                    backup.display()
                )));
            }
            Err(e)
        }
    }
}

fn swap_folder(plan: &Plan, tree: &Path, backup: &Path, rec: &mut Record) -> std::io::Result<()> {
    rename(&plan.target, backup.join("game"))?;
    rec.folder = true;
    rename(tree, &plan.target)?;
    rec.swapped = true;
    Ok(())
}

fn swap_sources(
    plan: &Plan,
    j: &crate::unpack::JobRow,
    job: &Job,
    tree: &Path,
    backup: &Path,
    rec: &mut Record,
) -> std::io::Result<()> {
    rec.job = Some(SavedJob {
        kind: j.kind.clone(),
        files_json: j.files_json.clone(),
        primaries_json: j.primaries_json.clone(),
        fingerprint: j.fingerprint.clone(),
        unpacked_fingerprint: j.unpacked_fingerprint.clone(),
        source_deleted: j.source_deleted,
    });
    for f in serde_json::from_str::<Vec<String>>(&j.files_json).unwrap_or_default() {
        let f = f.trim_end_matches('/').to_string();
        let from = plan.library.join(&f);
        if from.exists() {
            let to = backup.join("sources").join(&f);
            if let Some(p) = to.parent() {
                std::fs::create_dir_all(p)?;
            }
            rename(&from, &to)?;
            rec.sources.push(f);
        }
    }
    let unpacked = plan.unpack_dir.join(&plan.id);
    if unpacked.exists() {
        move_any(&unpacked, &backup.join("unpacked"), job)?;
        rec.unpacked = true;
    }
    if plan.target.exists() {
        rename(&plan.target, backup.join("meta"))?;
        rec.meta = true;
    }
    rename(tree, &plan.target)?;
    rec.swapped = true;
    Ok(())
}

fn patch_in_place(
    target: &Path,
    tree: &Path,
    backup: &Path,
    rec: &mut Record,
) -> std::io::Result<()> {
    // Nothing of the game's folder itself moves: `added` / `replaced` say what to undo.
    for rel in files_under(tree)? {
        let dest = target.join(&rel);
        if dest.is_dir() {
            return Err(other(format!(
                "{rel} is a folder in the game but a file in the update"
            )));
        }
        if dest.exists() {
            let keep = backup.join("files").join(&rel);
            if let Some(p) = keep.parent() {
                std::fs::create_dir_all(p)?;
            }
            rename(&dest, &keep)?;
            rec.replaced.push(rel.clone());
        } else {
            rec.added.push(rel.clone());
        }
        if let Some(p) = dest.parent() {
            std::fs::create_dir_all(p)?;
        }
        rename(tree.join(&rel), &dest)?;
    }
    Ok(())
}

/// Undo what `rec` says was done: the game's current files go, the kept ones come back.
fn put_back(plan: &Plan, rec: &Record, backup: &Path, job: &Job) -> std::io::Result<()> {
    put_back_at(&plan.library, &plan.unpack_dir, &plan.id, rec, backup, job)
}

fn put_back_at(
    library: &Path,
    unpack_dir: &Path,
    id: &str,
    rec: &Record,
    backup: &Path,
    job: &Job,
) -> std::io::Result<()> {
    let target = library.join(&rec.target);
    let trash = backup.join("trash");
    // The new files came in as the game's folder: out of the way first.
    if rec.swapped && (rec.folder || rec.job.is_some()) && target.exists() {
        rename(&target, &trash)?;
    }
    if rec.folder {
        rename(backup.join("game"), &target)?;
    }
    for rel in &rec.added {
        match std::fs::remove_file(target.join(rel)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    for rel in &rec.replaced {
        let dest = target.join(rel);
        remove_any(&dest)?;
        if let Some(p) = dest.parent() {
            std::fs::create_dir_all(p)?;
        }
        rename(backup.join("files").join(rel), &dest)?;
    }
    for f in &rec.sources {
        let to = library.join(f);
        if let Some(p) = to.parent() {
            std::fs::create_dir_all(p)?;
        }
        rename(backup.join("sources").join(f), &to)?;
    }
    if rec.unpacked {
        let to = unpack_dir.join(id);
        remove_any(&to)?;
        move_any(&backup.join("unpacked"), &to, job)?;
    }
    if rec.meta && !target.exists() {
        rename(backup.join("meta"), &target)?;
    }
    remove_any(&trash)
}

// ---- after an update ------------------------------------------------------------------------

async fn latest_kept(state: &AppState, id: &str) -> AppResult<UpdateRow> {
    let row = current(state.db(), id)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    match row {
        Some(r) if r.kept() => Ok(r),
        _ => Err(AppError::InvalidState(
            "this game has no previous files kept from an update".into(),
        )),
    }
}

/// `POST /games/{id}/update/restore`: the previous files come back, and the update is undone.
pub async fn restore(state: &AppState, id: &str) -> AppResult<()> {
    require_manage(state)?;
    let row = latest_kept(state, id).await?;
    let Some(job) = state.updates().begin(id) else {
        return Err(AppError::InvalidState(
            "an update of this game is running".into(),
        ));
    };
    job.phase("Restoring the previous files");
    let result = restore_inner(state, id, &row, &job).await;
    if let Err(e) = &result {
        *job.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.to_string());
    }
    job.phase(if result.is_ok() { "Restored" } else { "Failed" });
    job.finished.store(true, Ordering::Relaxed);
    result
}

async fn restore_inner(
    state: &AppState,
    id: &str,
    row: &UpdateRow,
    job: &Arc<Job>,
) -> AppResult<()> {
    let rec: Record =
        serde_json::from_str(&row.record_json).map_err(|e| AppError::Internal(e.into()))?;
    let backup = state
        .config()
        .updates_dir()
        .join(row.backup_dir.as_deref().unwrap_or_default());
    if !backup.is_dir() {
        return Err(AppError::InvalidState("the kept files are gone".into()));
    }
    {
        let _scan = state.scan_lock().lock().await;
        let (library, unpack_dir) = (
            state.config().library_dir.clone(),
            state.config().unpack_dir(),
        );
        let (id2, rec2, backup2, job2) = (id.to_string(), rec.clone(), backup.clone(), job.clone());
        tokio::task::spawn_blocking(move || {
            put_back_at(&library, &unpack_dir, &id2, &rec2, &backup2, &job2)
        })
        .await
        .map_err(|e| AppError::Internal(e.into()))?
        .map_err(|e| AppError::Internal(anyhow::anyhow!("restoring failed: {e}")))?;
        if let Some(j) = &rec.job {
            sqlx::query(
                "INSERT OR REPLACE INTO unpack_jobs (slug, kind, files_json, primaries_json, \
                 fingerprint, status, message, unpacked_fingerprint, source_deleted, updated_at) \
                 VALUES (?, ?, ?, ?, ?, 'ready', NULL, ?, ?, ?)",
            )
            .bind(id)
            .bind(&j.kind)
            .bind(&j.files_json)
            .bind(&j.primaries_json)
            .bind(&j.fingerprint)
            .bind(&j.unpacked_fingerprint)
            .bind(j.source_deleted)
            .bind(now())
            .execute(state.db())
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
        }
        sqlx::query("UPDATE game_updates SET status = 'restored', backup_dir = NULL WHERE id = ?")
            .bind(row.id)
            .execute(state.db())
            .await
            .map_err(|e| AppError::Internal(e.into()))?;
    }
    let _ = tokio::fs::remove_dir_all(&backup).await;
    tracing::info!(game = %id, "previous game files restored");
    state.settle().mark_fresh(id);
    state.scan().await.map_err(AppError::Internal)?;
    Ok(())
}

/// `POST /games/{id}/update/tested`: devices may install it on their own now.
pub async fn mark_tested(state: &AppState, id: &str) -> AppResult<()> {
    let row = latest_kept(state, id).await?;
    sqlx::query("UPDATE game_updates SET tested_at = ? WHERE id = ?")
        .bind(now())
        .bind(row.id)
        .execute(state.db())
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    Ok(())
}

/// `POST /games/{id}/update/keep`: keep the previous files `backup_days` longer.
pub async fn keep_longer(state: &AppState, id: &str) -> AppResult<()> {
    let row = latest_kept(state, id).await?;
    let days = state.config().updates.backup_days.max(1) as i64;
    sqlx::query("UPDATE game_updates SET expires_at = ? WHERE id = ?")
        .bind(row.expires_at.max(now()) + days * 86400)
        .bind(row.id)
        .execute(state.db())
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    Ok(())
}

/// `DELETE /games/{id}/update/backup`: delete the kept files now (the update stays).
pub async fn drop_backup(state: &AppState, id: &str) -> AppResult<()> {
    require_manage(state)?;
    let row = latest_kept(state, id).await?;
    expire(state, &row).await.map_err(AppError::Internal)
}

async fn expire(state: &AppState, row: &UpdateRow) -> anyhow::Result<()> {
    if let Some(rel) = &row.backup_dir {
        let dir = state.config().updates_dir().join(rel);
        tokio::task::spawn_blocking(move || remove_any(&dir)).await??;
    }
    sqlx::query("UPDATE game_updates SET status = 'done', backup_dir = NULL WHERE id = ?")
        .bind(row.id)
        .execute(state.db())
        .await?;
    Ok(())
}

/// Delete kept files whose time is up, work folders of updates that never finished (only at
/// start, when none runs) and uploads nobody used.
pub async fn sweep(state: &AppState, at_start: bool) -> anyhow::Result<()> {
    let rows: Vec<UpdateRow> = sqlx::query_as(&format!(
        "SELECT {ROW_COLS} FROM game_updates WHERE status = 'kept' AND expires_at <= ?"
    ))
    .bind(now())
    .fetch_all(state.db())
    .await?;
    for row in rows {
        tracing::info!(game = %row.game_id, "deleting the files kept from an update");
        expire(state, &row).await?;
    }
    let updates = state.config().updates_dir();
    tokio::task::spawn_blocking(move || {
        if at_start {
            let _ = std::fs::remove_dir_all(updates.join(WORK));
        }
        if let Ok(rd) = std::fs::read_dir(updates.join(UPLOADS)) {
            for e in rd.flatten() {
                let old = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age.as_secs() > UPLOAD_KEEP_SECS);
                if old {
                    let _ = remove_any(&e.path());
                }
            }
        }
    })
    .await?;
    Ok(())
}

/// Sweep at start and then every hour.
pub fn spawn_sweeper(state: AppState) {
    tokio::spawn(async move {
        let mut first = true;
        loop {
            if let Err(e) = sweep(&state, first).await {
                tracing::warn!("cleaning up game updates: {e:#}");
            }
            first = false;
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside() {
        assert_eq!(clean_rel("a/b").unwrap(), PathBuf::from("a/b"));
        assert_eq!(clean_rel("/a/./b/").unwrap(), PathBuf::from("a/b"));
        assert!(clean_rel("../x").is_err());
        assert!(clean_rel("a/../../x").is_err());
        assert!(clean_rel(".plume-updates/backups").is_err());
        assert_eq!(clean_rel("").unwrap(), PathBuf::new());
    }

    #[test]
    fn version_is_written_keeping_the_rest() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join(META_FILE),
            "# mine\ntitle = \"X\"\nversion = \"1.0\"\n",
        )
        .unwrap();
        write_version(d.path(), "1.1").unwrap();
        let t = std::fs::read_to_string(d.path().join(META_FILE)).unwrap();
        assert!(
            t.contains("# mine") && t.contains("title = \"X\"") && t.contains("version = \"1.1\""),
            "{t}"
        );
        let e = tempfile::tempdir().unwrap();
        write_version(e.path(), "2").unwrap();
        assert_eq!(
            std::fs::read_to_string(e.path().join(META_FILE))
                .unwrap()
                .trim(),
            "version = \"2\""
        );
    }

    #[test]
    fn a_patch_goes_where_its_files_are() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("root");
        for f in [
            "README.txt",
            "site.url",
            "game/Tower.exe",
            "game/Tower_Data/level0",
            "game/Tower_Data/Managed/a.dll",
        ] {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
        let patch = d.path().join("patch");
        for f in [
            "Tower.exe",
            "Tower_Data/Managed/a.dll",
            "Tower_Data/new.bin",
        ] {
            let p = patch.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "y").unwrap();
        }
        assert_eq!(patch_base(&root, &patch).unwrap(), PathBuf::from("game"));
        nest(&patch, Path::new("game")).unwrap();
        assert!(patch.join("game/Tower_Data/new.bin").is_file());
        // Already laid out like the game: stays at the top.
        assert_eq!(patch_base(&root, &patch).unwrap(), PathBuf::new());
        // Nothing matches: the top.
        let other = d.path().join("other");
        std::fs::create_dir_all(other.join("Stuff")).unwrap();
        std::fs::write(other.join("Stuff/x"), "z").unwrap();
        assert_eq!(patch_base(&root, &other).unwrap(), PathBuf::new());
        // Only new files, in a folder the game has: matched by the folder.
        let dlc = d.path().join("dlc");
        std::fs::create_dir_all(dlc.join("Tower_Data")).unwrap();
        std::fs::write(dlc.join("Tower_Data/dlc1.bin"), "z").unwrap();
        assert_eq!(patch_base(&root, &dlc).unwrap(), PathBuf::from("game"));
    }

    #[test]
    fn a_single_wrapping_folder_is_unwrapped() {
        let d = tempfile::tempdir().unwrap();
        let new = d.path().join("new");
        std::fs::create_dir_all(new.join("Game v2/bin")).unwrap();
        std::fs::write(new.join("Game v2/bin/game.exe"), "x").unwrap();
        unwrap_single_dir(&new, None).unwrap();
        assert!(new.join("bin/game.exe").is_file());
        // A game that is one folder itself keeps it.
        let cur = d.path().join("cur");
        std::fs::create_dir_all(cur.join("bin")).unwrap();
        unwrap_single_dir(&new, Some(&cur)).unwrap();
        assert!(new.join("bin/game.exe").is_file());
    }
}
