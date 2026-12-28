//! Cloud save synchronisation: the pre-launch state machine and the post-exit upload.

use plume_core::api::{SavePathSource, SaveRevision, SaveUploadResponse};
use plume_core::bundle::{
    apply_bundle, collect_save_files, create_bundle, inspect_bundle, revision_of, SaveRoot,
    EMPTY_REV,
};
use plume_core::meta::Platform;
use plume_core::savepath::PathContext;
use plume_core::sync::{
    decide, post_exit_upload, ConflictChoice, RemoteState, SyncDecision, SyncInput,
};

use crate::error::{Error, Result};
use crate::saves;
use crate::types::{ConflictInfo, SaveSide, SyncOutcome, SyncUi};
use crate::Inner;

/// Upper bound for the uncompressed size of a save bundle we are willing to apply.
const MAX_SAVE_CONTENT: u64 = 4 << 30;

/// A game plus its resolved save roots.
pub(crate) struct GameCtx {
    pub id: String,
    pub title: String,
    pub roots: Vec<SaveRoot>,
    /// Effective templates `roots` were resolved from.
    pub templates: Vec<String>,
    pub source: SavePathSource,
    /// Platform whose templates apply (`Windows` under Proton).
    pub platform: Platform,
    pub pctx: PathContext,
    /// Save paths exist but this device cannot read them (a sandbox): "no roots" then does
    /// not mean "nothing to upload".
    pub hidden: bool,
}

/// Snapshot of the save files currently on disk.
pub(crate) struct LocalSaves {
    pub(crate) revision: String,
    file_count: u64,
    size: u64,
    newest_mtime: Option<i64>,
}

pub(crate) enum PushResult {
    Done(SaveUploadResponse),
    Conflict(Option<Box<SaveRevision>>),
    Unreachable,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

impl Inner {
    pub(crate) async fn local_saves(&self, g: &GameCtx) -> Result<LocalSaves> {
        let roots = g.roots.clone();
        blocking(move || {
            let files = collect_save_files(&roots)?;
            let newest = files
                .iter()
                .filter_map(|f| std::fs::metadata(&f.abs).ok())
                .filter_map(|m| m.modified().ok())
                .filter_map(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .max();
            Ok(LocalSaves {
                revision: revision_of(&files),
                file_count: files.len() as u64,
                size: files.iter().map(|f| f.size).sum(),
                newest_mtime: newest,
            })
        })
        .await
    }

    pub(crate) fn record_synced(&self, id: &str, revision: &str) -> Result<()> {
        self.with_state(|s| {
            // "Nothing synced yet" is represented as None, never as the empty revision:
            // the server has no such parent.
            let rev = (revision != EMPTY_REV).then(|| revision.to_string());
            if let Some(r) = s.games.get_mut(id) {
                r.last_synced_rev = rev;
                r.last_synced_at = Some(now());
                r.pending_upload = false;
            } else if let Some(r) = s.save_only.get_mut(id) {
                r.last_synced_rev = rev;
                r.last_synced_at = Some(now());
                r.pending_upload = false;
            }
        })
    }

    pub(crate) fn set_pending_upload(&self, id: &str, pending: bool) -> Result<()> {
        self.with_state(|s| {
            if let Some(r) = s.games.get_mut(id) {
                r.pending_upload = pending;
            } else if let Some(r) = s.save_only.get_mut(id) {
                r.pending_upload = pending;
            }
        })
    }

    /// Back up the current local saves to `save-backups/<id>/`.
    pub(crate) async fn backup_local(&self, g: &GameCtx) -> Result<()> {
        let cfg = self.cfg();
        let roots = g.roots.clone();
        let id = g.id.clone();
        blocking(move || {
            let bundle = create_bundle(&roots)?;
            if bundle.file_count == 0 {
                return Ok(());
            }
            let path = saves::write_backup(&cfg, &id, &bundle.revision, &bundle.bytes)?;
            tracing::info!("backed up local saves of {id} to {}", path.display());
            saves::prune_backups(&saves::backup_dir(&cfg, &id), saves::BACKUP_RETENTION);
            Ok(())
        })
        .await
    }

    async fn backup_bytes(&self, g: &GameCtx, revision: &str, bytes: Vec<u8>) -> Result<()> {
        let cfg = self.cfg();
        let id = g.id.clone();
        let rev = revision.to_string();
        blocking(move || {
            saves::write_backup(&cfg, &id, &rev, &bytes)?;
            saves::prune_backups(&saves::backup_dir(&cfg, &id), saves::BACKUP_RETENTION);
            Ok(())
        })
        .await
    }

    /// Download revision `remote_rev` and replace the local saves with it.
    async fn pull(&self, g: &GameCtx, remote_rev: &str) -> Result<()> {
        let bytes = self.api().get_bundle(&g.id, remote_rev).await?;
        self.apply_downloaded(g, remote_rev, bytes).await
    }

    /// Replace the local saves with a downloaded bundle of revision `remote_rev`.
    pub(crate) async fn apply_downloaded(
        &self,
        g: &GameCtx,
        remote_rev: &str,
        bytes: Vec<u8>,
    ) -> Result<()> {
        let roots = g.roots.clone();
        let expected = remote_rev.to_string();
        blocking(move || {
            let info = inspect_bundle(&bytes, MAX_SAVE_CONTENT)?;
            if info.revision != expected {
                return Err(Error::Other(format!(
                    "downloaded save bundle has revision {} but {expected} was requested",
                    info.revision
                )));
            }
            let report = apply_bundle(&bytes, &roots, MAX_SAVE_CONTENT)?;
            if !report.skipped.is_empty() {
                tracing::warn!(
                    "skipped save entries without a local root: {:?}",
                    report.skipped
                );
            }
            Ok(())
        })
        .await
    }

    pub(crate) async fn push(
        &self,
        g: &GameCtx,
        parent: Option<&str>,
        force: bool,
    ) -> Result<PushResult> {
        let roots = g.roots.clone();
        let bundle = blocking(move || Ok(create_bundle(&roots)?)).await?;
        let revision = bundle.revision.clone();
        match self
            .api()
            .put_save(&g.id, bundle.bytes, &revision, parent, force)
            .await
        {
            Ok(resp) => Ok(PushResult::Done(resp)),
            Err(Error::Conflict { head }) => Ok(PushResult::Conflict(head)),
            Err(Error::Unreachable(_)) => Ok(PushResult::Unreachable),
            Err(e) => Err(e),
        }
    }

    /// Pre-launch sync (also used by `sync_saves`). See `plume_core::sync::decide`.
    pub(crate) async fn pre_sync(&self, g: &GameCtx, ui: &dyn SyncUi) -> Result<SyncOutcome> {
        if g.roots.is_empty() {
            // Nothing can be uploaded, so nothing is pending (an earlier, wrong save path may
            // have left the flag set), unless the paths are only out of reach right now.
            if !g.hidden {
                self.set_pending_upload(&g.id, false)?;
            }
            return Ok(SyncOutcome::NoSavePaths);
        }
        ui.on_status(&g.id, "Checking cloud saves...");
        let local = self.local_saves(g).await?;
        let last = self.read_state(|s| s.last_synced_rev(&g.id));
        let remote: Option<Option<SaveRevision>> = match self.api().latest_save(&g.id).await {
            Ok(r) => Some(r),
            Err(Error::Unreachable(msg)) => {
                tracing::warn!("server unreachable during pre-launch sync: {msg}");
                None
            }
            Err(e) => return Err(e),
        };
        let remote_state = match &remote {
            None => RemoteState::Unreachable,
            Some(None) => RemoteState::NoSaves,
            Some(Some(r)) => RemoteState::Head {
                revision: r.revision_id.clone(),
            },
        };
        let remote_rev = remote.flatten();
        let decision = decide(&SyncInput {
            local_rev: local.revision.clone(),
            last_synced_rev: last,
            remote: remote_state,
        });
        tracing::debug!("sync decision for {}: {decision:?}", g.id);
        match decision {
            SyncDecision::OfflineWarning => self.offline(g, ui).await,
            SyncDecision::UpToDate { revision } => {
                self.record_synced(&g.id, &revision)?;
                Ok(SyncOutcome::UpToDate)
            }
            SyncDecision::Pull { remote_rev } => {
                ui.on_status(&g.id, "Downloading cloud save...");
                if local.revision != EMPTY_REV {
                    self.backup_local(g).await?;
                }
                self.pull(g, &remote_rev).await?;
                self.record_synced(&g.id, &remote_rev)?;
                Ok(SyncOutcome::Pulled {
                    revision: remote_rev,
                })
            }
            SyncDecision::Push { parent, .. } => {
                ui.on_status(&g.id, "Uploading local save...");
                match self.push(g, parent.as_deref(), false).await? {
                    PushResult::Done(resp) => {
                        let rev = resp.revision.revision_id;
                        self.record_synced(&g.id, &rev)?;
                        Ok(SyncOutcome::Pushed { revision: rev })
                    }
                    PushResult::Unreachable => self.offline(g, ui).await,
                    PushResult::Conflict(head) => {
                        let head = match head {
                            Some(h) => *h,
                            None => self.api().latest_save(&g.id).await?.ok_or_else(|| {
                                Error::Other("server reported a conflict but has no saves".into())
                            })?,
                        };
                        self.conflict(g, ui, &local, head).await
                    }
                }
            }
            SyncDecision::Conflict { remote_rev: rr, .. } => {
                let head =
                    match remote_rev {
                        Some(h) if h.revision_id == rr => h,
                        _ => self.api().latest_save(&g.id).await?.ok_or_else(|| {
                            Error::Other("cloud save disappeared during sync".into())
                        })?,
                    };
                self.conflict(g, ui, &local, head).await
            }
        }
    }

    async fn offline(&self, g: &GameCtx, ui: &dyn SyncUi) -> Result<SyncOutcome> {
        if ui.confirm_offline(&g.id, &g.title).await {
            Ok(SyncOutcome::Offline)
        } else {
            Ok(SyncOutcome::Cancelled)
        }
    }

    /// When this device last synced and the cloud saves made since (newest first); see
    /// [`ConflictInfo::since_sync`]. Best effort: nothing when the history cannot be read.
    async fn since_last_sync(&self, id: &str) -> (Option<i64>, Vec<SaveRevision>) {
        let Some(last) = self.read_state(|s| s.last_synced_rev(id)) else {
            return (None, Vec::new());
        };
        let history = match self.api().saves(id).await {
            Ok(h) => h,
            Err(e) => {
                tracing::debug!("save history of {id}: {e}");
                return (None, Vec::new());
            }
        };
        since_revision(history, &last)
    }

    async fn conflict(
        &self,
        g: &GameCtx,
        ui: &dyn SyncUi,
        local: &LocalSaves,
        head: SaveRevision,
    ) -> Result<SyncOutcome> {
        let mut info = ConflictInfo {
            game_id: g.id.clone(),
            title: g.title.clone(),
            local: SaveSide {
                revision: local.revision.clone(),
                device_name: Some(self.cfg().device_name),
                modified_at: local.newest_mtime,
                size_bytes: local.size,
                file_count: local.file_count,
            },
            cloud: SaveSide {
                revision: head.revision_id.clone(),
                device_name: head.device_name.clone(),
                modified_at: Some(head.created_at),
                size_bytes: head.content_size,
                file_count: head.file_count,
            },
            last_synced_at: None,
            since_sync: Vec::new(),
        };
        (info.last_synced_at, info.since_sync) = self.since_last_sync(&g.id).await;
        match ui.resolve_conflict(&info).await {
            ConflictChoice::Cancel => Ok(SyncOutcome::Cancelled),
            ConflictChoice::UseCloud => {
                ui.on_status(&g.id, "Backing up local save and downloading cloud save...");
                if local.revision != EMPTY_REV {
                    self.backup_local(g).await?;
                }
                self.pull(g, &head.revision_id).await?;
                self.record_synced(&g.id, &head.revision_id)?;
                Ok(SyncOutcome::UsedCloud {
                    revision: head.revision_id,
                })
            }
            ConflictChoice::KeepLocal => {
                ui.on_status(&g.id, "Backing up cloud save and uploading local save...");
                let bytes = self.api().get_bundle(&g.id, &head.revision_id).await?;
                self.backup_bytes(g, &head.revision_id, bytes).await?;
                match self.push(g, Some(&head.revision_id), true).await? {
                    PushResult::Done(resp) => {
                        let rev = resp.revision.revision_id;
                        self.record_synced(&g.id, &rev)?;
                        Ok(SyncOutcome::KeptLocal { revision: rev })
                    }
                    PushResult::Unreachable => Err(Error::Unreachable(
                        "lost connection while uploading the local save".into(),
                    )),
                    PushResult::Conflict(_) => Err(Error::Other(
                        "server rejected a forced upload with a conflict".into(),
                    )),
                }
            }
        }
    }

    /// Post-exit: upload if the saves changed since the last sync.
    pub(crate) async fn post_sync(&self, g: &GameCtx) -> Result<SyncOutcome> {
        if g.roots.is_empty() {
            if !g.hidden {
                self.set_pending_upload(&g.id, false)?;
            }
            return Ok(SyncOutcome::NoSavePaths);
        }
        let local = self.local_saves(g).await?;
        let last = self.read_state(|s| s.last_synced_rev(&g.id));
        let Some(parent) = post_exit_upload(&local.revision, last.as_deref()) else {
            // Unchanged since the last sync, or no saves at all: nothing left to upload.
            self.set_pending_upload(&g.id, false)?;
            return Ok(SyncOutcome::UpToDate);
        };
        match self.push(g, parent.as_deref(), false).await {
            Ok(PushResult::Done(resp)) => {
                let rev = resp.revision.revision_id;
                self.record_synced(&g.id, &rev)?;
                Ok(SyncOutcome::Pushed { revision: rev })
            }
            Ok(PushResult::Unreachable) => {
                self.set_pending_upload(&g.id, true)?;
                Ok(SyncOutcome::PendingUpload)
            }
            Ok(PushResult::Conflict(_)) => {
                // The next pre-launch sync resolves this with the user.
                self.set_pending_upload(&g.id, true)?;
                Ok(SyncOutcome::PendingUpload)
            }
            Err(e) => {
                tracing::warn!("post-exit upload of {} failed: {e}", g.id);
                self.set_pending_upload(&g.id, true)?;
                Ok(SyncOutcome::PendingUpload)
            }
        }
    }
}

/// Run blocking filesystem/CPU work off the async executor.
async fn blocking<T, F>(f: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| Error::Other(format!("background task failed: {e}")))?
}

/// Split a newest-first history at `last`: its upload time, and the saves after it. A `last`
/// no longer in the history (older than what the server keeps) gives the whole history.
fn since_revision(mut history: Vec<SaveRevision>, last: &str) -> (Option<i64>, Vec<SaveRevision>) {
    match history.iter().position(|r| r.revision_id == last) {
        Some(i) => {
            let at = history[i].created_at;
            history.truncate(i);
            (Some(at), history)
        }
        None => (None, history),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rev(id: &str, at: i64) -> SaveRevision {
        SaveRevision {
            game_id: "g".into(),
            revision_id: id.into(),
            parent_rev: None,
            device_id: "d".into(),
            device_name: None,
            created_at: at,
            size_bytes: 1,
            content_size: 1,
            file_count: 1,
        }
    }

    #[test]
    fn saves_since_the_last_sync() {
        let h = vec![rev("c", 30), rev("b", 20), rev("a", 10)];
        let (at, since) = since_revision(h.clone(), "a");
        assert_eq!(at, Some(10));
        assert_eq!(
            since
                .iter()
                .map(|r| r.revision_id.as_str())
                .collect::<Vec<_>>(),
            ["c", "b"]
        );
        assert_eq!(since_revision(h.clone(), "c"), (Some(30), Vec::new()));
        // Older than the history: everything in it came later.
        let (at, since) = since_revision(h, "gone");
        assert_eq!((at, since.len()), (None, 3));
    }
}
