//! Managing installs across devices: listing devices, queueing commands for them, and (when
//! this device opted in with `remote_manage`) executing the commands queued for it.
//!
//! A remote uninstall is deliberately weaker than a local one. It never touches Wine
//! prefixes or save backups, refuses while saves are not uploaded, and removes only files
//! that Plume downloaded and that are still unchanged, so nothing the game or the player
//! wrote into the install folder is lost.

use std::collections::BTreeMap;
use std::path::{Component, Path};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use plume_core::api::{
    CommandAction, CommandStatus, Device, DeviceCommand, DeviceCommandPatch, DevicePlatform,
    DeviceReport, InstalledGame, NewDeviceCommand,
};
use plume_core::manifest::{mtime_ns, safe_join, PARTIAL_SUFFIX};

use crate::android;
use crate::error::{Error, Result};
use crate::fmt::human_bytes;
use crate::saves;
use crate::state::FileStamp;
use crate::types::{DeviceSyncReport, InstallPhase, InstallProgress, ProgressSink, SyncOutcome};
use crate::{BusyGuard, Plume};

/// How often a running command's progress is reported.
const REPORT_EVERY: Duration = Duration::from_secs(1);
/// Heartbeat interval while a command runs (the server's online window is 90 s).
const HEARTBEAT_EVERY: Duration = Duration::from_secs(20);

impl Plume {
    /// Every device the server knows, including this one, with its commands.
    pub async fn devices(&self) -> Result<Vec<Device>> {
        self.inner.api().devices().await
    }

    /// Queue an install or uninstall on a device (also while it is offline).
    pub async fn send_device_command(
        &self,
        device_id: &str,
        action: CommandAction,
        game_id: &str,
    ) -> Result<DeviceCommand> {
        let new = NewDeviceCommand {
            action,
            game_id: game_id.to_string(),
        };
        self.inner.api().create_command(device_id, &new).await
    }

    /// Cancel a command the device has not started yet.
    pub async fn cancel_device_command(&self, device_id: &str, cmd_id: i64) -> Result<()> {
        self.inner.api().delete_command(device_id, cmd_id).await
    }

    /// Remove a device and its commands from the server. A device that is still in use
    /// reappears with its next heartbeat.
    pub async fn forget_device(&self, id: &str) -> Result<()> {
        self.inner.api().delete_device(id).await
    }

    /// What this device tells the server about itself.
    pub fn device_report(&self) -> DeviceReport {
        let cfg = self.inner.cfg();
        let installed = self.inner.read_state(|s| {
            s.games
                .values()
                .map(|r| InstalledGame {
                    game_id: r.game_id.clone(),
                    manifest_hash: r.manifest_hash.clone(),
                    size_bytes: r.size_bytes,
                })
                .collect()
        });
        let name: String = cfg
            .device_name
            .chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect();
        DeviceReport {
            name: if name.trim().is_empty() {
                "unnamed device".into()
            } else {
                name
            },
            platform: DevicePlatform::current(),
            accepts_commands: cfg.remote_manage,
            installed,
            free_bytes: cfg
                .library_dir
                .ancestors()
                .find(|p| p.exists())
                .and_then(|p| fs4::available_space(p).ok()),
        }
    }

    async fn heartbeat(&self) -> Result<Device> {
        let id = self.inner.cfg().device_id;
        self.inner
            .api()
            .put_device(&id, &self.device_report())
            .await
    }

    /// One pass of remote management: send a heartbeat, then (only with `remote_manage`)
    /// execute the queued commands, reporting progress and results. Call it periodically.
    /// A pass that is already running makes this a no-op.
    pub async fn device_sync(&self, progress: Arc<dyn ProgressSink>) -> Result<DeviceSyncReport> {
        let mut report = DeviceSyncReport {
            accepts_commands: self.inner.cfg().remote_manage,
            ..Default::default()
        };
        let Ok(_running) = self.inner.device_sync.try_lock() else {
            return Ok(report);
        };
        self.inner.reload_state();
        let mut queued = self.heartbeat().await?.commands;
        queued.retain(|c| !c.status.is_finished());
        for cmd in queued {
            // Read the opt-in before every command: it can be switched off meanwhile.
            if !self.inner.cfg().remote_manage {
                if cmd.status == CommandStatus::Running {
                    self.abandon(&cmd).await;
                }
                continue;
            }
            match self.run_command(cmd, &progress).await {
                Ok(Some(done)) => report.executed.push(done),
                Ok(None) => {}
                Err(Error::Busy(_)) => report.deferred += 1,
                Err(e) => return Err(e),
            }
        }
        Ok(report)
    }

    /// Close a command left `running` by a session that was interrupted before the owner
    /// opted out.
    async fn abandon(&self, cmd: &DeviceCommand) {
        // Holding the lock proves that no other process is executing it.
        let Ok(_guard) = BusyGuard::acquire(&self.inner, &cmd.game_id) else {
            return;
        };
        let patch = DeviceCommandPatch {
            status: CommandStatus::Cancelled,
            message: Some("remote management was turned off".into()),
            progress: None,
        };
        let id = self.inner.cfg().device_id;
        if let Err(e) = self.inner.api().patch_command(&id, cmd.id, &patch).await {
            tracing::warn!("cannot close command {}: {e}", cmd.id);
        }
    }

    /// Claim, execute and report one command. `None` when it was cancelled in the meantime.
    async fn run_command(
        &self,
        cmd: DeviceCommand,
        progress: &Arc<dyn ProgressSink>,
    ) -> Result<Option<DeviceCommand>> {
        let device = self.inner.cfg().device_id;
        let api = self.inner.api();
        // Taken before claiming, so a busy game's command simply stays queued.
        let _guard = BusyGuard::acquire(&self.inner, &cmd.game_id)?;
        let claim = DeviceCommandPatch {
            status: CommandStatus::Running,
            message: None,
            progress: Some(0.0),
        };
        let mut current = match api.patch_command(&device, cmd.id, &claim).await {
            Ok(c) => c,
            Err(Error::NotFound(_) | Error::Api { status: 409, .. }) => return Ok(None),
            Err(e) => return Err(e),
        };
        progress.on_command(&current);
        let patch = match self.execute_reporting(&current, progress.clone()).await {
            Ok(message) => DeviceCommandPatch {
                status: CommandStatus::Done,
                message: Some(message),
                progress: Some(1.0),
            },
            // Leave it `running`: the next pass resumes the download.
            Err(e) if e.is_unreachable() => {
                current.status = CommandStatus::Pending;
                progress.on_command(&current);
                return Err(e);
            }
            Err(e) => DeviceCommandPatch {
                status: CommandStatus::Failed,
                message: Some(e.to_string()),
                progress: None,
            },
        };
        // New install list first, so `done` is never visible next to the old one.
        if let Err(e) = self.heartbeat().await {
            tracing::warn!("heartbeat after command {} failed: {e}", cmd.id);
        }
        match api.patch_command(&device, cmd.id, &patch).await {
            Ok(c) => current = c,
            Err(e) => {
                // Still `running` on the server; both actions are safe to repeat.
                tracing::warn!("cannot report the result of command {}: {e}", cmd.id);
                current.status = patch.status;
                current.message = patch.message;
            }
        }
        progress.on_command(&current);
        Ok(Some(current))
    }

    /// Execute a command while reporting progress and keeping the device online.
    async fn execute_reporting(
        &self,
        cmd: &DeviceCommand,
        sink: Arc<dyn ProgressSink>,
    ) -> Result<String> {
        let tee = Arc::new(Tee {
            sink,
            fraction: Mutex::new(0.0),
        });
        let work = async {
            // The id becomes a folder name; it arrived unprompted, so check it.
            let id = cmd.game_id.as_str();
            if id.is_empty() || id == "." || id == ".." || id.contains(['/', '\\']) {
                return Err(Error::Other(format!("invalid game id '{id}'")));
            }
            match cmd.action {
                CommandAction::Install => self.remote_install(id, tee.clone()).await,
                CommandAction::Uninstall => self.remote_uninstall(id).await,
            }
        };
        let reporter = async {
            let device = self.inner.cfg().device_id;
            let mut sent = 0.0;
            let mut beat = Instant::now();
            loop {
                tokio::time::sleep(REPORT_EVERY).await;
                let fraction = *tee.fraction.lock().unwrap_or_else(|e| e.into_inner());
                if fraction - sent >= 0.01 {
                    let patch = DeviceCommandPatch {
                        status: CommandStatus::Running,
                        message: None,
                        progress: Some(fraction),
                    };
                    if self
                        .inner
                        .api()
                        .patch_command(&device, cmd.id, &patch)
                        .await
                        .is_ok()
                    {
                        sent = fraction;
                    }
                }
                if beat.elapsed() >= HEARTBEAT_EVERY {
                    if let Err(e) = self.heartbeat().await {
                        tracing::debug!("heartbeat failed: {e}");
                    }
                    beat = Instant::now();
                }
            }
        };
        // The reporter never finishes; it is dropped when the work does.
        tokio::select! {
            result = work => result,
            () = reporter => Err(Error::Other("progress reporter stopped".into())),
        }
    }

    /// Install or update. An up-to-date game is left alone: repairing it would overwrite
    /// files the game changed since (settings, or saves kept in the install folder). The
    /// caller holds the game's [`BusyGuard`].
    async fn remote_install(&self, id: &str, sink: Arc<dyn ProgressSink>) -> Result<String> {
        if let Some(rec) = self.inner.read_state(|s| s.games.get(id).cloned()) {
            let info = self.inner.api().game(id).await?;
            if rec.manifest_hash == info.manifest_hash && rec.install_dir.is_dir() {
                return Ok("already installed and up to date".into());
            }
            // Saves written while the game ran in another app are only uploaded when Plume
            // syncs, so they go up before an update touches the folder.
            if self.inner.sandboxed() {
                self.require_saves_uploaded(id, &rec.title, &rec.install_dir, "updated")
                    .await?;
            }
        }
        let r = match self.install_locked(id, sink, false).await {
            Ok(r) => r,
            Err(Error::Io { source, .. })
                if self.inner.sandboxed()
                    && source.kind() == std::io::ErrorKind::PermissionDenied =>
            {
                return Err(Error::Other(
                    "Plume has no file access on that device; allow it in its Settings".into(),
                ))
            }
            Err(e) => return Err(e),
        };
        // The whole game, not just what this run fetched: after an interruption the two differ,
        // and the smaller number reads like an incomplete install.
        let size = self
            .inner
            .read_state(|s| s.games.get(id).map_or(0, |g| g.size_bytes));
        let mut message = format!(
            "installed and checked ({} files, {})",
            r.downloaded_files + r.up_to_date_files,
            human_bytes(size)
        );
        if self.inner.sandboxed() && self.has_apk(id) {
            // Android only installs an app after someone confirms it on the device.
            message.push_str("; press Play on that device to install the app");
        }
        Ok(message)
    }

    fn has_apk(&self, id: &str) -> bool {
        self.inner
            .read_state(|s| s.games.get(id).map(|r| r.install_dir.clone()))
            .is_some_and(|dir| !android::find_files(&dir, "apk").is_empty())
    }

    /// Upload changed saves before `dir` is modified, or fail without touching anything.
    async fn require_saves_uploaded(
        &self,
        id: &str,
        title: &str,
        dir: &Path,
        action: &str,
    ) -> Result<()> {
        let checked = self.upload_saves(id, title, dir).await?;
        let pending = self
            .inner
            .read_state(|s| s.games.get(id).is_some_and(|r| r.pending_upload));
        if checked == Some(SyncOutcome::PendingUpload) || (checked.is_none() && pending) {
            return Err(Error::Other(format!(
                "not {action}: saves of {id} are not uploaded (conflict or server error); \
                 run `plume sync {id}` or use Sync saves on that device first"
            )));
        }
        Ok(())
    }

    /// The careful uninstall used for remote commands (see the module docs). The caller
    /// holds the game's [`BusyGuard`].
    async fn remote_uninstall(&self, id: &str) -> Result<String> {
        let Some(rec) = self.inner.read_state(|s| s.games.get(id).cloned()) else {
            return Ok("was not installed".into());
        };
        self.require_saves_uploaded(id, &rec.title, &rec.install_dir, "uninstalled")
            .await?;
        let files = self
            .inner
            .read_state(|s| s.files.get(id).cloned())
            .ok_or_else(|| {
                Error::Other(format!(
                    "not uninstalled: no list of installed files for {id}; uninstall on the device"
                ))
            })?;
        let dir = rec.install_dir.clone();
        let mut note = "";
        if self.inner.sandboxed() {
            if self.has_apk(id) {
                note = "; an installed Android app stays until removed on that device";
            }
            // Plume's own launcher files, so they do not keep the folder alive.
            android::remove_handoff_files(&dir, id);
        }
        let removal = tokio::task::spawn_blocking(move || remove_pristine(&dir, &files))
            .await
            .map_err(|e| Error::Other(format!("uninstall task failed: {e}")))??;
        self.inner.with_state(|s| {
            s.games.remove(id);
            s.files.remove(id);
        })?;
        Ok(if removal.kept {
            format!(
                "uninstalled ({} freed); files changed or created on the device are still in {}{note}",
                human_bytes(removal.freed),
                rec.install_dir.display()
            )
        } else {
            format!("uninstalled ({} freed){note}", human_bytes(removal.freed))
        })
    }

    /// Upload saves that changed since the last sync. `None` when the game has no known
    /// save location on this device.
    pub(crate) async fn upload_saves(
        &self,
        id: &str,
        title: &str,
        install_dir: &Path,
    ) -> Result<Option<SyncOutcome>> {
        let (meta, set) = match self.inner.game_data(id).await {
            Ok(data) => data,
            // Gone from the library: the cached answer still says where saves are.
            Err(Error::NotFound(_)) => {
                let (meta, set, detected) = self.inner.read_state(|s| {
                    (
                        s.meta.get(id).cloned().unwrap_or_default(),
                        s.save_paths.get(id).cloned(),
                        s.detected.get(id).cloned().unwrap_or_default(),
                    )
                });
                (meta, saves::merged_server_set(set.as_ref(), &detected))
            }
            Err(e) => return Err(e),
        };
        if meta.saves.disabled {
            return Ok(None);
        }
        let mode = self.inner.mode_for(&meta);
        let ctx = self
            .inner
            .game_ctx(id, title, install_dir, &meta, &set, mode)
            .await;
        if ctx.roots.is_empty() {
            return Ok(None);
        }
        Ok(Some(self.inner.post_sync(&ctx).await?))
    }
}

struct Removal {
    freed: u64,
    /// Something is left in the install folder.
    kept: bool,
}

/// Delete the files of `files` that are unchanged since Plume wrote them (and partial
/// downloads), then any directory that became empty. Everything else stays.
fn remove_pristine(dir: &Path, files: &BTreeMap<String, FileStamp>) -> Result<Removal> {
    let mut freed = 0;
    for (rel, stamp) in files {
        let path = safe_join(dir, rel)?;
        let mut partial = path.clone().into_os_string();
        partial.push(PARTIAL_SUFFIX);
        let _ = std::fs::remove_file(partial);
        let pristine = std::fs::symlink_metadata(&path)
            .is_ok_and(|m| m.is_file() && m.len() == stamp.size && mtime_ns(&m) == stamp.mtime_ns);
        if pristine {
            std::fs::remove_file(&path).map_err(|e| Error::io(&path, e))?;
            freed += stamp.size;
        }
        // `remove_dir` only removes empty directories.
        for parent in Path::new(rel).ancestors().skip(1) {
            if parent
                .components()
                .any(|c| matches!(c, Component::Normal(_)))
            {
                let _ = std::fs::remove_dir(dir.join(parent));
            }
        }
    }
    let _ = std::fs::remove_dir(dir);
    Ok(Removal {
        freed,
        kept: dir.exists(),
    })
}

/// Forwards progress to the caller and remembers the downloaded fraction for the server.
struct Tee {
    sink: Arc<dyn ProgressSink>,
    fraction: Mutex<f64>,
}

impl ProgressSink for Tee {
    fn on_progress(&self, p: &InstallProgress) {
        let fraction = match p.phase {
            InstallPhase::Planning => None,
            InstallPhase::Done => Some(1.0),
            _ => (p.bytes_total > 0).then_some(p.bytes_done as f64 / p.bytes_total as f64),
        };
        if let Some(f) = fraction {
            *self.fraction.lock().unwrap_or_else(|e| e.into_inner()) = f.clamp(0.0, 1.0);
        }
        self.sink.on_progress(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp(path: &Path) -> FileStamp {
        let md = std::fs::metadata(path).unwrap();
        FileStamp {
            size: md.len(),
            mtime_ns: mtime_ns(&md),
            sha256: String::new(),
        }
    }

    #[test]
    fn a_busy_game_is_busy_for_every_client_sharing_the_data_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let client = || {
            Plume::new(crate::Config {
                data_dir: tmp.path().to_path_buf(),
                ..crate::Config::default()
            })
            .unwrap()
        };
        let (app, agent) = (client(), client());
        let held = BusyGuard::acquire(&app.inner, "game").unwrap();
        assert!(matches!(
            BusyGuard::acquire(&agent.inner, "game"),
            Err(Error::Busy(_))
        ));
        assert!(BusyGuard::acquire(&agent.inner, "other").is_ok());
        drop(held);
        assert!(BusyGuard::acquire(&agent.inner, "game").is_ok());
    }

    #[test]
    fn removes_only_unchanged_installed_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("game");
        std::fs::create_dir_all(dir.join("data/deep")).unwrap();
        std::fs::write(dir.join("game.bin"), b"program").unwrap();
        std::fs::write(dir.join("data/deep/a.pak"), b"asset").unwrap();
        std::fs::write(dir.join("data/config.ini"), b"default").unwrap();
        let files: BTreeMap<String, FileStamp> = ["game.bin", "data/deep/a.pak", "data/config.ini"]
            .into_iter()
            .map(|rel| (rel.to_string(), stamp(&dir.join(rel))))
            .collect();
        std::fs::write(dir.join("data/config.ini"), b"edited by the player").unwrap();
        std::fs::write(dir.join("data/slot1.sav"), b"progress").unwrap();

        let r = remove_pristine(&dir, &files).unwrap();
        assert!(r.kept);
        assert_eq!(r.freed, 12);
        assert!(!dir.join("game.bin").exists());
        assert!(!dir.join("data/deep").exists());
        assert!(dir.join("data/config.ini").exists());
        assert!(dir.join("data/slot1.sav").exists());
    }

    #[test]
    fn removes_the_folder_when_nothing_else_is_left() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("game");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a"), b"x").unwrap();
        let files = BTreeMap::from([("a".to_string(), stamp(&dir.join("a")))]);
        assert!(!remove_pristine(&dir, &files).unwrap().kept);
        assert!(!dir.exists());
        assert!(tmp.path().exists());
    }
}
