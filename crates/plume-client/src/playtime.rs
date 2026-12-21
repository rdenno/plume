//! Client side of play time: a running-session checkpoint, the upload queue and heartbeats.
//!
//! * While a game runs, a checkpoint in `<data_dir>/playtime-active.json` is rewritten every
//!   [`TICK`]. If Plume is killed, the machine loses power or the game hangs the launcher, the
//!   next start turns the stale checkpoint into a session, so at most one tick is lost.
//! * Finished sessions go into `state.json` (`pending_sessions`) first and are uploaded from
//!   there, so offline play is uploaded later. Uploads are idempotent (session UUIDs).
//! * Each tick also sends a best-effort "now playing" heartbeat to the server.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use plume_core::playtime::{NowPlaying, PlayPlatform, PlaySession, NOW_PLAYING_STALE_SECS};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::launch::RunMode;
use crate::{now_secs, Inner};

/// Checkpoint / heartbeat interval.
pub(crate) const TICK: Duration = Duration::from_secs(60);

/// A session that is (or was, if Plume died) running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ActiveSession {
    pub id: String,
    pub game_id: String,
    pub platform: PlayPlatform,
    pub started_at: i64,
    pub last_seen_at: i64,
    pub secs: u64,
}

impl ActiveSession {
    fn into_session(self, device_id: &str, device_name: &str, ended_at: i64) -> PlaySession {
        PlaySession {
            id: self.id,
            device_id: device_id.to_string(),
            device_name: Some(device_name.to_string()).filter(|n| !n.is_empty()),
            platform: self.platform,
            started_at: self.started_at,
            ended_at,
            secs: self.secs,
        }
    }
}

pub(crate) fn play_platform(mode: RunMode) -> PlayPlatform {
    match mode {
        RunMode::Proton => PlayPlatform::Proton,
        RunMode::Native(plume_core::meta::Platform::Windows) => PlayPlatform::Windows,
        RunMode::Native(plume_core::meta::Platform::Linux) => PlayPlatform::Linux,
        RunMode::Native(plume_core::meta::Platform::Macos) => PlayPlatform::Macos,
    }
}

/// `<data_dir>/playtime-active.json`: small, rewritten every tick (unlike `state.json`).
pub(crate) struct ActiveFile {
    path: PathBuf,
    lock: Mutex<()>,
}

impl ActiveFile {
    pub fn new(data_dir: &Path) -> Self {
        ActiveFile {
            path: data_dir.join("playtime-active.json"),
            lock: Mutex::new(()),
        }
    }

    fn read_unlocked(&self) -> Vec<ActiveSession> {
        std::fs::read(&self.path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn write_unlocked(&self, list: &[ActiveSession]) -> Result<()> {
        if list.is_empty() {
            return match std::fs::remove_file(&self.path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Error::io(&self.path, e)),
                _ => Ok(()),
            };
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
        }
        let tmp = self.path.with_extension("json.tmp");
        let json = serde_json::to_vec(list).map_err(|e| Error::Other(e.to_string()))?;
        std::fs::write(&tmp, json).map_err(|e| Error::io(&tmp, e))?;
        std::fs::rename(&tmp, &self.path).map_err(|e| Error::io(&self.path, e))
    }

    /// Insert or replace a checkpoint.
    pub fn put(&self, s: &ActiveSession) -> Result<()> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut list = self.read_unlocked();
        list.retain(|x| x.id != s.id);
        list.push(s.clone());
        self.write_unlocked(&list)
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut list = self.read_unlocked();
        let before = list.len();
        list.retain(|x| x.id != id);
        if list.len() == before {
            return Ok(());
        }
        self.write_unlocked(&list)
    }

    /// Remove and return checkpoints not in `live` (sessions of a Plume that died).
    pub fn take_stale(&self, live: &HashSet<String>) -> Result<Vec<ActiveSession>> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let list = self.read_unlocked();
        let (stale, keep): (Vec<_>, Vec<_>) = list.into_iter().partition(|s| {
            // Another Plume process may own a fresh checkpoint: leave it alone.
            !live.contains(&s.id) && now_secs() - s.last_seen_at > NOW_PLAYING_STALE_SECS
        });
        if !stale.is_empty() {
            self.write_unlocked(&keep)?;
        }
        Ok(stale)
    }
}

/// A running session: owned by `Plume::play`, ticks in the background.
pub(crate) struct Tracker {
    inner: Arc<Inner>,
    session: Arc<Mutex<ActiveSession>>,
    clock: Arc<Mutex<Option<Instant>>>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Tracker {
    pub fn new(inner: Arc<Inner>, game_id: &str, mode: RunMode) -> Tracker {
        let now = now_secs();
        let s = ActiveSession {
            id: uuid::Uuid::new_v4().to_string(),
            game_id: game_id.to_string(),
            platform: play_platform(mode),
            started_at: now,
            last_seen_at: now,
            secs: 0,
        };
        Tracker {
            inner,
            session: Arc::new(Mutex::new(s)),
            clock: Arc::new(Mutex::new(None)),
            task: None,
        }
    }

    /// The game process was spawned: start the clock, checkpoint and heartbeat loop.
    pub fn started(&mut self) {
        *self.clock.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        let snapshot = {
            let mut s = self.session.lock().unwrap_or_else(|e| e.into_inner());
            s.started_at = now_secs();
            s.last_seen_at = s.started_at;
            s.clone()
        };
        self.inner
            .live_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(snapshot.id.clone());
        if let Err(e) = self.inner.active.put(&snapshot) {
            tracing::warn!("cannot write play time checkpoint: {e}");
        }
        let inner = self.inner.clone();
        let session = self.session.clone();
        let clock = self.clock.clone();
        self.task = Some(tokio::spawn(async move {
            let mut first = true;
            loop {
                if !first {
                    tokio::time::sleep(TICK).await;
                }
                first = false;
                let elapsed = clock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .map_or(0, |c| c.elapsed().as_secs());
                let snap = {
                    let mut s = session.lock().unwrap_or_else(|e| e.into_inner());
                    s.secs = elapsed;
                    s.last_seen_at = now_secs();
                    s.clone()
                };
                if let Err(e) = inner.active.put(&snap) {
                    tracing::debug!("play time checkpoint: {e}");
                }
                let cfg = inner.cfg();
                let np = NowPlaying {
                    session_id: snap.id.clone(),
                    device_id: cfg.device_id.clone(),
                    device_name: Some(cfg.device_name.clone()).filter(|n| !n.is_empty()),
                    platform: snap.platform,
                    started_at: snap.started_at,
                    secs: snap.secs,
                    heartbeat_at: 0,
                };
                if let Err(e) = inner.api().put_now_playing(&snap.game_id, &np).await {
                    tracing::debug!("now-playing heartbeat for {}: {e}", snap.game_id);
                }
            }
        }));
    }

    /// The game exited after `secs` seconds of play: queue the session and try to upload.
    /// Returns the session (`None` when the game never started).
    pub async fn finish(mut self, secs: u64) -> Option<PlaySession> {
        if let Some(t) = self.task.take() {
            t.abort();
        }
        let started = self
            .clock
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some();
        let s = self
            .session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        self.inner
            .live_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&s.id);
        if !started {
            return None;
        }
        let cfg = self.inner.cfg();
        let mut done = s.clone();
        done.secs = secs;
        let session = done.into_session(&cfg.device_id, &cfg.device_name, now_secs());
        let queued = session.clone();
        if let Err(e) = self.inner.with_state(|st| {
            st.pending_sessions
                .entry(s.game_id.clone())
                .or_default()
                .push(queued);
        }) {
            tracing::warn!("cannot queue play session: {e}");
        }
        if let Err(e) = self.inner.active.remove(&s.id) {
            tracing::debug!("removing play time checkpoint: {e}");
        }
        self.inner.flush_sessions(Some(&s.game_id)).await;
        let still_queued = self.inner.read_state(|st| {
            st.pending_sessions
                .get(&s.game_id)
                .is_some_and(|v| v.iter().any(|p| p.id == s.id))
        });
        if still_queued {
            // Uploading the session clears "now playing"; without it, say so explicitly.
            let _ = self.inner.api().delete_now_playing(&s.game_id).await;
        }
        Some(session)
    }
}

impl Drop for Tracker {
    fn drop(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}

impl Inner {
    /// Turn checkpoints of sessions that died with a previous Plume into queued sessions.
    pub(crate) fn recover_stale_sessions(&self) {
        let live = self
            .live_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let stale = match self.active.take_stale(&live) {
            Ok(s) => s,
            Err(e) => {
                tracing::debug!("reading play time checkpoints: {e}");
                return;
            }
        };
        if stale.is_empty() {
            return;
        }
        let cfg = self.cfg();
        let res = self.with_state(|st| {
            for s in stale {
                tracing::info!(
                    "recovering an interrupted play session of {} ({} s)",
                    s.game_id,
                    s.secs
                );
                let game = s.game_id.clone();
                let ended = s.last_seen_at;
                let session = s.into_session(&cfg.device_id, &cfg.device_name, ended);
                if let Some(r) = st.games.get_mut(&game) {
                    r.playtime_secs += session.secs;
                    r.last_played_at = r.last_played_at.max(Some(ended));
                }
                st.pending_sessions.entry(game).or_default().push(session);
            }
        });
        if let Err(e) = res {
            tracing::warn!("cannot queue recovered play sessions: {e}");
        }
    }

    /// Upload queued sessions (of one game, or all). Failures keep them queued, except when
    /// the server no longer knows the game.
    pub(crate) async fn flush_sessions(&self, only: Option<&str>) {
        let queued: BTreeMap<String, Vec<PlaySession>> = self.read_state(|s| {
            s.pending_sessions
                .iter()
                .filter(|(g, v)| !v.is_empty() && only.map_or(true, |o| o == g.as_str()))
                .map(|(g, v)| (g.clone(), v.clone()))
                .collect()
        });
        for (game, sessions) in queued {
            let drop_all = match self.api().post_sessions(&game, &sessions).await {
                Ok(_) => true,
                Err(Error::NotFound(msg)) if msg != "no such route" => {
                    tracing::info!("dropping play sessions of {game}: the server has no such game");
                    true
                }
                Err(Error::Unreachable(e)) => {
                    tracing::debug!("server unreachable, play sessions stay queued: {e}");
                    break;
                }
                Err(e) => {
                    tracing::debug!("uploading play sessions of {game}: {e}");
                    false
                }
            };
            if drop_all {
                let ids: HashSet<String> = sessions.into_iter().map(|s| s.id).collect();
                let _ = self.with_state(|st| {
                    if let Some(v) = st.pending_sessions.get_mut(&game) {
                        v.retain(|s| !ids.contains(&s.id));
                        if v.is_empty() {
                            st.pending_sessions.remove(&game);
                        }
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn active(id: &str, last_seen: i64) -> ActiveSession {
        ActiveSession {
            id: id.into(),
            game_id: "g".into(),
            platform: PlayPlatform::Linux,
            started_at: last_seen - 100,
            last_seen_at: last_seen,
            secs: 90,
        }
    }

    #[test]
    fn active_file_put_remove_and_stale() {
        let d = tempfile::tempdir().unwrap();
        let f = ActiveFile::new(d.path());
        let now = now_secs();
        f.put(&active("old", now - 3600)).unwrap();
        f.put(&active("fresh", now)).unwrap();
        f.put(&active("mine", now - 3600)).unwrap();
        let live: HashSet<String> = ["mine".to_string()].into();
        let stale = f.take_stale(&live).unwrap();
        assert_eq!(stale.len(), 1);
        assert_eq!(stale[0].id, "old");
        assert!(f.take_stale(&live).unwrap().is_empty());
        f.remove("fresh").unwrap();
        f.remove("mine").unwrap();
        assert!(!d.path().join("playtime-active.json").exists());
    }

    #[test]
    fn platform_mapping() {
        assert_eq!(play_platform(RunMode::Proton), PlayPlatform::Proton);
        assert_eq!(
            play_platform(RunMode::Native(plume_core::meta::Platform::Linux)),
            PlayPlatform::Linux
        );
    }
}
