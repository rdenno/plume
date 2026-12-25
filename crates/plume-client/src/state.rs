//! Persistent client state (`<data_dir>/state.json`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use plume_core::api::{DetectedSavePaths, SavePathSet};
use plume_core::meta::GameMeta;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::types::{InstallRecord, SaveSyncRecord};

/// Cached facts about an installed file, so re-verification can skip hashing unchanged files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileStamp {
    pub size: u64,
    pub mtime_ns: i64,
    pub sha256: String,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub(crate) struct State {
    #[serde(default)]
    pub version: u32,
    /// Install records by game id.
    #[serde(default)]
    pub games: BTreeMap<String, InstallRecord>,
    /// Per-game file cache: relative path -> stamp. Keys are also the set of files Plume
    /// installed (used to remove files that disappear from a newer build).
    #[serde(default)]
    pub files: BTreeMap<String, BTreeMap<String, FileStamp>>,
    /// Last known `plume.toml` per game, so launching works while the server is offline.
    #[serde(default)]
    pub meta: BTreeMap<String, GameMeta>,
    /// Last server-resolved save path set per game (offline launches still find saves).
    #[serde(default)]
    pub save_paths: BTreeMap<String, SavePathSet>,
    /// Templates this device detected itself, per game (kept until the server reports them
    /// back in `save_paths`).
    #[serde(default)]
    pub detected: BTreeMap<String, Vec<DetectedSavePaths>>,
    /// Finished play sessions not uploaded yet, per game id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pending_sessions: BTreeMap<String, Vec<plume_core::playtime::PlaySession>>,
    /// Installs started and not finished, by game id: the app was closed or lost the server
    /// part-way. They are resumed with what is already on disk.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub installing: BTreeMap<String, PendingInstall>,
    /// Sync state of save-only games (installed some other way) by game id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub save_only: BTreeMap<String, SaveSyncRecord>,
}

impl State {
    /// Save revision this device last synced for a game, installed or save-only.
    pub fn last_synced_rev(&self, id: &str) -> Option<String> {
        match self.games.get(id) {
            Some(r) => r.last_synced_rev.clone(),
            None => self
                .save_only
                .get(id)
                .and_then(|r| r.last_synced_rev.clone()),
        }
    }
}

/// An install or verify under way.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct PendingInstall {
    #[serde(default)]
    pub verify: bool,
    pub started_at: i64,
}

/// `State` plus its file location.
pub(crate) struct StateStore {
    path: PathBuf,
    pub state: State,
}

impl StateStore {
    /// Load `state.json` from `data_dir` (empty state when absent). A corrupt file is moved
    /// aside to `state.json.corrupt` rather than blocking startup.
    pub fn open(data_dir: &Path) -> Result<Self> {
        let path = data_dir.join("state.json");
        let state = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<State>(&bytes) {
                Ok(s) => s,
                Err(e) => {
                    let aside = path.with_extension("json.corrupt");
                    tracing::warn!(
                        "state file {} is corrupt ({e}); moving it to {}",
                        path.display(),
                        aside.display()
                    );
                    let _ = std::fs::rename(&path, &aside);
                    State::default()
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::default(),
            Err(e) => return Err(Error::io(&path, e)),
        };
        Ok(StateStore { path, state })
    }

    /// Re-read the file, picking up what another Plume process (app, CLI, agent) wrote.
    /// A missing or unreadable file leaves the in-memory state as it is.
    pub fn reload(&mut self) {
        if let Ok(bytes) = std::fs::read(&self.path) {
            if let Ok(state) = serde_json::from_slice(&bytes) {
                self.state = state;
            }
        }
    }

    /// Write atomically: temp file in the same directory, fsync, rename.
    pub fn save(&self) -> Result<()> {
        use std::io::Write;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
        }
        let tmp = self.path.with_extension("json.tmp");
        let json = serde_json::to_vec_pretty(&self.state)
            .map_err(|e| Error::Other(format!("serializing state: {e}")))?;
        {
            let mut f = std::fs::File::create(&tmp).map_err(|e| Error::io(&tmp, e))?;
            f.write_all(&json).map_err(|e| Error::io(&tmp, e))?;
            f.sync_all().map_err(|e| Error::io(&tmp, e))?;
        }
        std::fs::rename(&tmp, &self.path).map_err(|e| Error::io(&self.path, e))
    }

    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str) -> InstallRecord {
        InstallRecord {
            game_id: id.into(),
            title: "T".into(),
            install_dir: "/x".into(),
            version: None,
            manifest_hash: "h".into(),
            installed_at: 1,
            size_bytes: 2,
            last_synced_rev: Some("r".into()),
            last_synced_at: None,
            pending_upload: true,
            last_played_at: None,
            playtime_secs: 3,
        }
    }

    #[test]
    fn roundtrip_and_atomic_write() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = StateStore::open(dir.path()).unwrap();
        assert!(s.state.games.is_empty());
        s.state.games.insert("a".into(), record("a"));
        s.state.files.entry("a".into()).or_default().insert(
            "f.bin".into(),
            FileStamp {
                size: 1,
                mtime_ns: 2,
                sha256: "x".into(),
            },
        );
        s.save().unwrap();
        assert!(!dir.path().join("state.json.tmp").exists());
        let again = StateStore::open(dir.path()).unwrap();
        assert_eq!(again.state.games["a"], record("a"));
        assert_eq!(again.state.files["a"]["f.bin"].sha256, "x");
        assert_eq!(again.path(), dir.path().join("state.json"));
    }

    #[test]
    fn corrupt_state_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("state.json"), b"{not json").unwrap();
        let s = StateStore::open(dir.path()).unwrap();
        assert!(s.state.games.is_empty());
        assert!(dir.path().join("state.json.corrupt").exists());
    }
}
