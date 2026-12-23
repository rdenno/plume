//! Install / verify / update: manifest diffing, resumable parallel downloads.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::StreamExt;
use plume_core::hash::{is_sha256_hex, sha256_file};
use plume_core::manifest::{
    mtime_ns, normalize_rel_path, plan_install, safe_join, scan_dir, FileEntry, GameManifest,
    PARTIAL_SUFFIX,
};
use tokio::io::AsyncWriteExt;

use crate::api::ApiClient;
use crate::error::{Error, Result};
use crate::state::FileStamp;
use crate::types::{InstallPhase, InstallProgress, InstallReport, ProgressSink};

const MAX_ATTEMPTS: u32 = 3;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Inputs of one install / verify run.
pub(crate) struct InstallJob {
    pub api: Arc<ApiClient>,
    pub concurrency: usize,
    pub install_dir: PathBuf,
    pub manifest: GameManifest,
    /// File cache from the previous install (also the list of previously installed files).
    pub previous: BTreeMap<String, FileStamp>,
    /// Ignore cached hashes and re-hash every file (verify).
    pub force_rehash: bool,
    pub progress: Arc<dyn ProgressSink>,
}

pub(crate) struct InstallOutcome {
    pub report: InstallReport,
    /// New file cache: exactly the files of the manifest.
    pub files: BTreeMap<String, FileStamp>,
}

/// Throttled progress emitter shared by all download tasks.
struct Tracker {
    game_id: String,
    sink: Arc<dyn ProgressSink>,
    bytes_total: u64,
    files_total: usize,
    bytes_done: AtomicU64,
    files_done: AtomicUsize,
    last_emit: Mutex<Instant>,
    current: Mutex<Option<String>>,
}

impl Tracker {
    fn emit(&self, phase: InstallPhase, force: bool) {
        if !force {
            let mut last = self.last_emit.lock().unwrap_or_else(|e| e.into_inner());
            if last.elapsed() < PROGRESS_INTERVAL {
                return;
            }
            *last = Instant::now();
        }
        let current_file = self
            .current
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        self.sink.on_progress(&InstallProgress {
            game_id: self.game_id.clone(),
            phase,
            current_file,
            bytes_done: self
                .bytes_done
                .load(Ordering::Relaxed)
                .min(self.bytes_total),
            bytes_total: self.bytes_total,
            files_done: self.files_done.load(Ordering::Relaxed),
            files_total: self.files_total,
        });
    }

    fn add_bytes(&self, n: u64) {
        self.bytes_done.fetch_add(n, Ordering::Relaxed);
        self.emit(InstallPhase::Downloading, false);
    }

    fn sub_bytes(&self, n: u64) {
        // A compare-exchange loop rather than `fetch_update`, which newer
        // toolchains deprecate and the MSRV predates the replacement of.
        let mut cur = self.bytes_done.load(Ordering::Relaxed);
        while let Err(actual) = self.bytes_done.compare_exchange_weak(
            cur,
            cur.saturating_sub(n),
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            cur = actual;
        }
    }
}

fn part_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_owned();
    s.push(PARTIAL_SUFFIX);
    PathBuf::from(s)
}

fn stamp_of(path: &Path, sha256: String) -> Result<FileStamp> {
    let md = std::fs::metadata(path).map_err(|e| Error::io(path, e))?;
    Ok(FileStamp {
        size: md.len(),
        mtime_ns: mtime_ns(&md),
        sha256,
    })
}

/// Hash (or reuse cached hashes for) the local files that the manifest cares about.
pub(crate) fn hash_local(
    dir: &Path,
    wanted: &HashSet<&str>,
    previous: &BTreeMap<String, FileStamp>,
    force: bool,
    mut on_file: impl FnMut(usize, usize),
) -> Result<BTreeMap<String, FileStamp>> {
    let mut out = BTreeMap::new();
    if !dir.is_dir() {
        return Ok(out);
    }
    let scanned: Vec<_> = scan_dir(dir)?
        .into_iter()
        .filter(|f| wanted.contains(f.path.as_str()))
        .collect();
    let total = scanned.len();
    for (i, f) in scanned.into_iter().enumerate() {
        let stamp = match previous.get(&f.path) {
            Some(p) if !force && p.size == f.size && p.mtime_ns == f.mtime_ns => p.clone(),
            _ => FileStamp {
                size: f.size,
                mtime_ns: f.mtime_ns,
                sha256: sha256_file(&safe_join(dir, &f.path)?)?,
            },
        };
        out.insert(f.path, stamp);
        on_file(i + 1, total);
    }
    Ok(out)
}

#[cfg(unix)]
fn set_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let md = std::fs::metadata(path).map_err(|e| Error::io(path, e))?;
    let mut perm = md.permissions();
    if perm.mode() & 0o111 != 0o111 {
        perm.set_mode(perm.mode() | 0o755);
        std::fs::set_permissions(path, perm).map_err(|e| Error::io(path, e))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) -> Result<()> {
    Ok(())
}

/// Run an install (fresh, update or repair) to completion.
pub(crate) async fn run(job: InstallJob) -> Result<InstallOutcome> {
    let InstallJob {
        api,
        concurrency,
        install_dir,
        manifest,
        previous,
        force_rehash,
        progress,
    } = job;
    let game_id = manifest.game_id.clone();

    // Validate the manifest before touching the disk.
    for f in &manifest.files {
        normalize_rel_path(&f.path)?;
        if !is_sha256_hex(&f.sha256) {
            return Err(Error::Other(format!(
                "server manifest has an invalid hash for {}",
                f.path
            )));
        }
    }

    let tracker = Arc::new(Tracker {
        game_id: game_id.clone(),
        sink: progress,
        bytes_total: 0,
        files_total: 0,
        bytes_done: AtomicU64::new(0),
        files_done: AtomicUsize::new(0),
        last_emit: Mutex::new(Instant::now() - PROGRESS_INTERVAL),
        current: Mutex::new(None),
    });

    // 1. Planning: hash local files (cached where possible) and diff.
    tokio::fs::create_dir_all(&install_dir)
        .await
        .map_err(|e| Error::io(&install_dir, e))?;
    let local = {
        let dir = install_dir.clone();
        let prev = previous.clone();
        let m = manifest.clone();
        let t = tracker.clone();
        tokio::task::spawn_blocking(move || {
            let wanted: HashSet<&str> = m.files.iter().map(|f| f.path.as_str()).collect();
            hash_local(&dir, &wanted, &prev, force_rehash, |done, total| {
                t.files_done.store(done, Ordering::Relaxed);
                // Planning progress reuses bytes_total as "files" is the meaningful axis.
                t.sink.on_progress(&InstallProgress {
                    game_id: t.game_id.clone(),
                    phase: InstallPhase::Planning,
                    current_file: None,
                    bytes_done: 0,
                    bytes_total: 0,
                    files_done: done,
                    files_total: total,
                });
            })
        })
        .await
        .map_err(|e| Error::Other(format!("hash task failed: {e}")))??
    };
    let local_hashes: BTreeMap<String, String> = local
        .iter()
        .map(|(k, v)| (k.clone(), v.sha256.clone()))
        .collect();
    let previously: Vec<String> = previous.keys().cloned().collect();
    let plan = plan_install(&manifest, &local_hashes, &previously);

    let tracker = Arc::new(Tracker {
        game_id: game_id.clone(),
        sink: tracker.sink.clone(),
        bytes_total: plan.download_bytes,
        files_total: plan.download.len(),
        bytes_done: AtomicU64::new(0),
        files_done: AtomicUsize::new(0),
        last_emit: Mutex::new(Instant::now() - PROGRESS_INTERVAL),
        current: Mutex::new(None),
    });
    tracker.emit(InstallPhase::Planning, true);

    // 2. Download changed files in parallel.
    let mut files: BTreeMap<String, FileStamp> = BTreeMap::new();
    for f in &manifest.files {
        if let Some(s) = local.get(&f.path) {
            if s.sha256 == f.sha256 {
                files.insert(f.path.clone(), s.clone());
            }
        }
    }
    let downloaded_files = plan.download.len();
    let downloaded_bytes = plan.download_bytes;
    tracker.emit(InstallPhase::Downloading, true);
    {
        let ctx = Arc::new(DownloadCtx {
            api: api.clone(),
            game_id: game_id.clone(),
            dir: install_dir.clone(),
            tracker: tracker.clone(),
        });
        let mut stream = futures::stream::iter(plan.download.clone())
            .map(|entry| {
                let ctx = ctx.clone();
                async move { download_one(&ctx, entry).await }
            })
            .buffer_unordered(concurrency.max(1));
        while let Some(res) = stream.next().await {
            let (path, stamp) = res?;
            files.insert(path, stamp);
        }
    }

    // 3. Finalize: executable bits, stale file removal.
    tracker.emit(InstallPhase::Finalizing, true);
    for f in manifest.files.iter().filter(|f| f.executable) {
        set_executable(&safe_join(&install_dir, &f.path)?)?;
    }
    let mut removed_files = 0;
    for rel in &plan.remove {
        let path = safe_join(&install_dir, rel)?;
        match std::fs::remove_file(&path) {
            Ok(()) => removed_files += 1,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io(&path, e)),
        }
        prune_empty_dirs(&install_dir, &path);
    }

    tracker
        .files_done
        .store(downloaded_files, Ordering::Relaxed);
    tracker
        .bytes_done
        .store(downloaded_bytes, Ordering::Relaxed);
    tracker.emit(InstallPhase::Done, true);
    Ok(InstallOutcome {
        report: InstallReport {
            game_id,
            downloaded_files,
            downloaded_bytes,
            removed_files,
            up_to_date_files: plan.up_to_date,
        },
        files,
    })
}

fn prune_empty_dirs(root: &Path, removed_file: &Path) {
    let mut cur = removed_file.parent();
    while let Some(dir) = cur {
        if dir == root || !dir.starts_with(root) {
            break;
        }
        if std::fs::remove_dir(dir).is_err() {
            break;
        }
        cur = dir.parent();
    }
}

struct DownloadCtx {
    api: Arc<ApiClient>,
    game_id: String,
    dir: PathBuf,
    tracker: Arc<Tracker>,
}

fn retryable(e: &Error) -> bool {
    matches!(
        e,
        Error::Http(_)
            | Error::Unreachable(_)
            | Error::Core(plume_core::Error::HashMismatch { .. })
    )
}

async fn download_one(ctx: &DownloadCtx, entry: FileEntry) -> Result<(String, FileStamp)> {
    let dest = safe_join(&ctx.dir, &entry.path)?;
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| Error::io(parent, e))?;
    }
    let part = part_path(&dest);
    *ctx.tracker
        .current
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(entry.path.clone());
    let mut attempt = 0;
    loop {
        attempt += 1;
        let mut counted = 0u64;
        match try_download(ctx, &entry, &dest, &part, &mut counted).await {
            Ok(stamp) => {
                ctx.tracker.files_done.fetch_add(1, Ordering::Relaxed);
                ctx.tracker.emit(InstallPhase::Downloading, false);
                return Ok((entry.path, stamp));
            }
            Err(e) => {
                ctx.tracker.sub_bytes(counted);
                if attempt < MAX_ATTEMPTS && retryable(&e) {
                    tracing::warn!("download of {} failed (attempt {attempt}): {e}", entry.path);
                    tokio::time::sleep(Duration::from_millis(300 * u64::from(attempt))).await;
                    continue;
                }
                return Err(e);
            }
        }
    }
}

async fn try_download(
    ctx: &DownloadCtx,
    entry: &FileEntry,
    dest: &Path,
    part: &Path,
    counted: &mut u64,
) -> Result<FileStamp> {
    let mut start = match tokio::fs::metadata(part).await {
        Ok(md) => md.len(),
        Err(_) => 0,
    };
    if start > entry.size {
        let _ = tokio::fs::remove_file(part).await;
        start = 0;
    }

    if start < entry.size || entry.size == 0 {
        let mut resp = if start > 0 {
            match ctx
                .api
                .download(&ctx.game_id, &entry.path, Some(start))
                .await
            {
                Err(Error::Api { status: 416, .. }) => {
                    let _ = tokio::fs::remove_file(part).await;
                    start = 0;
                    ctx.api.download(&ctx.game_id, &entry.path, None).await?
                }
                other => other?,
            }
        } else {
            ctx.api.download(&ctx.game_id, &entry.path, None).await?
        };
        let mut file = if start > 0 && resp.status() == reqwest::StatusCode::PARTIAL_CONTENT {
            tokio::fs::OpenOptions::new()
                .append(true)
                .open(part)
                .await
                .map_err(|e| Error::io(part, e))?
        } else {
            // Fresh download, or the server ignored the Range header.
            start = 0;
            tokio::fs::File::create(part)
                .await
                .map_err(|e| Error::io(part, e))?
        };
        *counted += start;
        ctx.tracker.add_bytes(start);
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| Error::Http(crate::error::error_chain(&e)))?
        {
            file.write_all(&chunk)
                .await
                .map_err(|e| Error::io(part, e))?;
            *counted += chunk.len() as u64;
            ctx.tracker.add_bytes(chunk.len() as u64);
        }
        file.flush().await.map_err(|e| Error::io(part, e))?;
        file.sync_data().await.map_err(|e| Error::io(part, e))?;
    } else {
        // Whole file already present from an earlier attempt: just verify it.
        *counted += start;
        ctx.tracker.add_bytes(start);
    }

    let len = tokio::fs::metadata(part)
        .await
        .map_err(|e| Error::io(part, e))?
        .len();
    if len != entry.size {
        // Truncated body: keep the partial file so the retry resumes from here.
        return Err(Error::Http(format!(
            "download of {} ended early ({len} of {} bytes)",
            entry.path, entry.size
        )));
    }
    let hash_target = part.to_path_buf();
    let actual = tokio::task::spawn_blocking(move || sha256_file(&hash_target))
        .await
        .map_err(|e| Error::Other(format!("hash task failed: {e}")))??;
    if actual != entry.sha256 {
        let _ = tokio::fs::remove_file(part).await;
        return Err(plume_core::Error::HashMismatch {
            path: entry.path.clone(),
            expected: entry.sha256.clone(),
            actual,
        }
        .into());
    }
    if entry.executable {
        set_executable(part)?;
    }
    tokio::fs::rename(part, dest)
        .await
        .map_err(|e| Error::io(dest, e))?;
    stamp_of(dest, actual)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn part_path_appends_suffix() {
        assert_eq!(
            part_path(Path::new("/a/b/game.exe")),
            PathBuf::from("/a/b/game.exe.plume-part")
        );
    }

    #[test]
    fn hash_cache_is_reused_and_force_rehashes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.bin"), b"hello").unwrap();
        std::fs::write(dir.path().join("ignored.bin"), b"x").unwrap();
        let wanted: HashSet<&str> = ["a.bin"].into_iter().collect();
        let first = hash_local(dir.path(), &wanted, &BTreeMap::new(), false, |_, _| {}).unwrap();
        assert_eq!(first.len(), 1);
        // Poison the cache: with matching size+mtime the cached hash is trusted...
        let mut poisoned = first.clone();
        poisoned.get_mut("a.bin").unwrap().sha256 = "cached".into();
        let reused = hash_local(dir.path(), &wanted, &poisoned, false, |_, _| {}).unwrap();
        assert_eq!(reused["a.bin"].sha256, "cached");
        // ...but a forced re-hash is not fooled.
        let forced = hash_local(dir.path(), &wanted, &poisoned, true, |_, _| {}).unwrap();
        assert_eq!(forced["a.bin"].sha256, first["a.bin"].sha256);
    }

    #[test]
    fn prunes_only_empty_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("a/b");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(dir.path().join("a/keep.txt"), b"k").unwrap();
        prune_empty_dirs(dir.path(), &nested.join("gone.bin"));
        assert!(!nested.exists());
        assert!(dir.path().join("a").exists());
    }
}
