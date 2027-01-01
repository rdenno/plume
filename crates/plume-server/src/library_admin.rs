//! Changes Plume makes to the library itself, all behind `manage_library` (the library must then
//! be mounted writable): deleting a game from the dashboard, and removing a folder an import or
//! a delete left behind with no game files in it (an empty folder, or only `codex.nfo`).

use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use plume_core::api::ScanReport;

use crate::error::{AppError, AppResult};
use crate::AppState;

/// A folder without game files is removed only once nothing in it changed for this long, so a
/// folder an import is still filling is never touched.
pub const LEFTOVER_QUIET: Duration = Duration::from_secs(3600);

/// `path` lies strictly inside `library` (never the library itself), with no `..` and no
/// symlink on the way.
fn inside(library: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(library) else {
        return false;
    };
    if rel.as_os_str().is_empty() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return false;
    }
    let mut cur = library.to_path_buf();
    for c in rel.components() {
        cur.push(c);
        match std::fs::symlink_metadata(&cur) {
            Ok(m) if m.file_type().is_symlink() => return false,
            Ok(_) => {}
            // Gone already: nothing below it to follow.
            Err(_) => return true,
        }
    }
    true
}

fn remove_path(library: &Path, path: &Path) -> std::io::Result<bool> {
    if !inside(library, path) {
        return Err(std::io::Error::other(format!(
            "refusing to delete {} (outside {})",
            path.display(),
            library.display()
        )));
    }
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path).map(|_| true),
        Ok(_) => std::fs::remove_file(path).map(|_| true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Removes now-empty folders from `dir` up to (not including) the library root.
fn prune_empty_parents(library: &Path, mut dir: PathBuf) {
    while inside(library, &dir) && std::fs::remove_dir(&dir).is_ok() {
        if !dir.pop() {
            break;
        }
    }
}

fn read_only(e: &std::io::Error) -> bool {
    // EROFS (30 on Linux) or a permission refusal: the library is mounted read-only.
    e.raw_os_error() == Some(30) || e.kind() == std::io::ErrorKind::PermissionDenied
}

/// `DELETE /games/{id}`: the game's folder and any archive or installer files it was unpacked
/// from leave the library; the rescan that follows drops its unpacked copy, its records and the
/// wishlist items it fulfilled. Installed copies on devices stay until they are uninstalled there.
pub async fn delete_game(state: &AppState, id: &str) -> AppResult<ScanReport> {
    if !state.config().manage_library {
        return Err(AppError::InvalidState(
            "Deleting games is off: set manage_library = true in the server config and mount \
             the library writable"
                .into(),
        ));
    }
    if state.updates().running(id) {
        return Err(AppError::InvalidState(
            "this game's files are being updated: wait for that to finish".into(),
        ));
    }
    let listed: Option<(String,)> = sqlx::query_as("SELECT title FROM games WHERE id = ?")
        .bind(id)
        .fetch_optional(state.db())
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    let job = crate::unpack::get_job(state.db(), id)
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    if listed.is_none() && job.is_none() {
        return Err(AppError::not_found(format!("game {id} not found")));
    }

    let library = state.config().library_dir.clone();
    let unpacked = state.config().unpack_dir();
    // (root the path must lie inside, path)
    let mut targets: Vec<(PathBuf, PathBuf)> = Vec::new();
    if let Some(job) = &job {
        for f in serde_json::from_str::<Vec<String>>(&job.files_json).unwrap_or_default() {
            targets.push((library.clone(), library.join(f.trim_end_matches('/'))));
        }
        // Its unpacked copy. Normally the rescan drops it with its sources, but once the sources
        // were deleted after unpacking (`delete_source_after`) the copy is all there is.
        targets.push((unpacked.clone(), unpacked.join(id)));
    }
    let dir = state.library_game_dir(id);
    if dir.is_dir() {
        targets.push((library.clone(), dir));
    }
    // The top-level library entries going away, as an acquisition tool knows them.
    let mut entries: Vec<String> = targets
        .iter()
        .filter(|(root, _)| root == &library)
        .filter_map(|(_, t)| {
            let rel = t.strip_prefix(&library).ok()?;
            Some(
                rel.components()
                    .next()?
                    .as_os_str()
                    .to_string_lossy()
                    .into_owned(),
            )
        })
        .collect();
    entries.sort();
    entries.dedup();
    let title = listed.map(|(t,)| t).unwrap_or_else(|| id.to_string());
    let removed = {
        tokio::task::spawn_blocking(move || -> std::io::Result<usize> {
            let mut n = 0;
            for (root, t) in &targets {
                if remove_path(root, t)? {
                    n += 1;
                }
                if root == &library {
                    if let Some(parent) = t.parent() {
                        prune_empty_parents(&library, parent.to_path_buf());
                    }
                }
            }
            Ok(n)
        })
        .await
        .map_err(|e| AppError::Internal(e.into()))?
    };
    match removed {
        Ok(n) => tracing::info!(game = %id, paths = n, "game deleted from the library"),
        Err(e) if read_only(&e) => {
            return Err(AppError::InvalidState(format!(
                "The library is read-only for Plume ({e}): mount it writable to delete games"
            )))
        }
        Err(e) => return Err(AppError::Internal(e.into())),
    }
    state.settle().mark_deleted(id, title, entries);
    let report = state.scan().await?;
    let still: Option<(String,)> = sqlx::query_as("SELECT id FROM games WHERE id = ?")
        .bind(id)
        .fetch_optional(state.db())
        .await
        .map_err(|e| AppError::Internal(e.into()))?;
    if still.is_some() {
        return Err(AppError::Internal(anyhow::anyhow!(
            "{id} is still in the library after deleting its files; see the server log"
        )));
    }
    Ok(report)
}

/// When `m` last changed. On Unix its inode change time, which the kernel sets on every write,
/// rename or metadata change and no copy or extractor can set (to an old or a future time);
/// elsewhere its modification time, a future one ignored.
fn changed_at(m: &std::fs::Metadata) -> Option<SystemTime> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        u64::try_from(m.ctime()).ok().map(|s| {
            SystemTime::UNIX_EPOCH + Duration::new(s, m.ctime_nsec().clamp(0, 999_999_999) as u32)
        })
    }
    #[cfg(not(unix))]
    {
        m.modified().ok().filter(|t| *t <= SystemTime::now())
    }
}

/// Newest change in `dir` (itself and everything below it, symlinks not followed).
pub(crate) fn newest_change(dir: &Path) -> Option<SystemTime> {
    let mut newest = changed_at(&std::fs::symlink_metadata(dir).ok()?)?;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).ok()?.flatten() {
            let Ok(m) = e.metadata() else {
                // Deleted while we looked: something is still changing here.
                return Some(SystemTime::now());
            };
            if let Some(t) = changed_at(&m) {
                newest = newest.max(t);
            }
            if m.is_dir() && !m.file_type().is_symlink() {
                stack.push(e.path());
            }
        }
    }
    Some(newest)
}

/// Removes `dir`, a library folder with no game files, once nothing in it changed for
/// [`LEFTOVER_QUIET`]. Returns whether it was removed.
pub fn remove_leftover(library: &Path, dir: &Path, now: SystemTime) -> std::io::Result<bool> {
    let quiet = newest_change(dir)
        .and_then(|t| now.duration_since(t).ok())
        .is_some_and(|age| age >= LEFTOVER_QUIET);
    if !quiet {
        return Ok(false);
    }
    remove_path(library, dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_paths_strictly_inside_the_library() {
        let lib = tempfile::tempdir().unwrap();
        let l = lib.path();
        std::fs::create_dir_all(l.join("game/sub")).unwrap();
        assert!(inside(l, &l.join("game")));
        assert!(inside(l, &l.join("game/sub")));
        assert!(!inside(l, l));
        assert!(!inside(l, &l.join("game/../..")));
        assert!(!inside(l, Path::new("/etc")));
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(outside.path(), l.join("link")).unwrap();
            assert!(!inside(l, &l.join("link")));
            assert!(!inside(l, &l.join("link/x")));
        }
    }

    #[test]
    fn leftovers_go_only_after_a_quiet_hour() {
        let lib = tempfile::tempdir().unwrap();
        let dir = lib.path().join("BioShock Remastered");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("codex.nfo"), b"x").unwrap();
        let now = SystemTime::now();
        assert!(!remove_leftover(lib.path(), &dir, now).unwrap());
        assert!(dir.exists());
        assert!(remove_leftover(
            lib.path(),
            &dir,
            now + LEFTOVER_QUIET + Duration::from_secs(1)
        )
        .unwrap());
        assert!(!dir.exists());
    }
}
