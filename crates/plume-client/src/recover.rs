//! Getting a device back after its app data was lost: on Android a reinstall wipes the config
//! and the install records, while the games stay in shared storage.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use plume_core::api::UnpackStatus;
use plume_core::manifest::{manifest_hash, safe_join, GameManifest};

use crate::error::{Error, Result};
use crate::state::FileStamp;
use crate::types::InstallRecord;
use crate::{install, now_secs, BusyGuard, Plume};

/// Hash the game in `dir` against `manifest`. `None` when any file is missing, else the hash
/// of the build that is really there and its files.
fn inspect(
    dir: &Path,
    manifest: &GameManifest,
) -> Result<Option<(String, BTreeMap<String, FileStamp>)>> {
    for f in &manifest.files {
        if !safe_join(dir, &f.path)?.is_file() {
            return Ok(None);
        }
    }
    let wanted: HashSet<&str> = manifest.files.iter().map(|f| f.path.as_str()).collect();
    let files = install::hash_local(dir, &wanted, &BTreeMap::new(), true, |_, _| {})?;
    let mut found = manifest.files.clone();
    for f in &mut found {
        let Some(stamp) = files.get(&f.path) else {
            return Ok(None);
        };
        f.size = stamp.size;
        f.sha256 = stamp.sha256.clone();
    }
    Ok(Some((manifest_hash(&found), files)))
}

impl Plume {
    /// Record games that are complete in the library folder but unknown to this install of
    /// Plume. Returns the ids of the games found.
    ///
    /// Every file is hashed. A folder with files missing is left alone (installing the game
    /// resumes it); one whose files differ from the server's build is recorded as what it is,
    /// so it shows an update that repairs it. Folders that turned out not to be a complete
    /// game are not looked at again until restart.
    ///
    /// Only for a library folder that belongs to Plume alone: a game recorded here can be
    /// uninstalled, which deletes its folder.
    pub async fn recover_installs(&self) -> Result<Vec<String>> {
        self.inner.reload_state();
        let library = self.inner.cfg().library_dir;
        // Unreadable until file access is granted: nothing to find yet.
        let Ok(entries) = std::fs::read_dir(&library) else {
            return Ok(Vec::new());
        };
        let known: HashSet<String> = self.inner.read_state(|s| s.games.keys().cloned().collect());
        let candidates: Vec<String> = {
            let rejected = self
                .inner
                .not_games
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            entries
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| !n.starts_with('.') && !known.contains(n) && !rejected.contains(n))
                .collect()
        };
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        let api = self.inner.api();
        let games = api.games().await?;
        let mut recovered = Vec::new();
        for id in candidates {
            let reject = |id: String| {
                let mut set = self
                    .inner
                    .not_games
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                set.insert(id);
            };
            let Some(info) = games.iter().find(|g| g.id == id) else {
                reject(id);
                continue;
            };
            if info.source.status != UnpackStatus::Ready {
                continue;
            }
            // Busy: it is being installed right now.
            let Ok(_guard) = BusyGuard::acquire(&self.inner, &id) else {
                continue;
            };
            if self.inner.read_state(|s| s.games.contains_key(&id)) {
                continue;
            }
            let manifest = api.manifest(&id).await?;
            let install_dir = library.join(&id);
            let (dir, m) = (install_dir.clone(), manifest.clone());
            let found = tokio::task::spawn_blocking(move || inspect(&dir, &m))
                .await
                .map_err(|e| Error::Other(format!("hash task failed: {e}")))?;
            let (hash, files) = match found {
                Ok(Some(found)) if !manifest.files.is_empty() => found,
                Ok(_) => {
                    tracing::info!("{} is not a complete game", install_dir.display());
                    reject(id);
                    continue;
                }
                Err(e) => {
                    tracing::warn!("cannot check {}: {e}", install_dir.display());
                    reject(id);
                    continue;
                }
            };
            self.inner.with_state(|s| {
                s.games.insert(
                    id.clone(),
                    InstallRecord {
                        game_id: id.clone(),
                        title: info.title.clone(),
                        install_dir,
                        version: manifest.version.clone(),
                        manifest_hash: hash,
                        installed_at: now_secs(),
                        size_bytes: files.values().map(|f| f.size).sum(),
                        last_synced_rev: None,
                        last_synced_at: None,
                        pending_upload: false,
                        last_played_at: None,
                        playtime_secs: 0,
                    },
                );
                s.files.insert(id.clone(), files);
                s.meta.insert(id.clone(), info.meta.clone());
            })?;
            recovered.push(id);
        }
        Ok(recovered)
    }

    /// Use `id` as this device's id from now on and take the entry of the previous id off the
    /// server. Returns whether the id changed: not while the server cannot be reached, nor
    /// while commands for the previous id are unfinished (try again later).
    pub async fn change_device_id(&self, id: &str) -> Result<bool> {
        let _pass = self.inner.device_sync.lock().await;
        let old = self.inner.cfg().device_id;
        if old == id {
            return Ok(false);
        }
        let api = self.inner.api();
        let devices = api.devices().await?;
        let previous = devices.iter().find(|d| d.id == old);
        if previous.is_some_and(|d| d.commands.iter().any(|c| !c.status.is_finished())) {
            return Ok(false);
        }
        let mut config = self.inner.cfg();
        config.device_id = id.to_string();
        self.set_config(config)?;
        if previous.is_some() {
            if let Err(e) = self.inner.api().delete_device(&old).await {
                tracing::warn!("cannot remove the previous entry of this device: {e}");
            }
        }
        Ok(true)
    }
}
