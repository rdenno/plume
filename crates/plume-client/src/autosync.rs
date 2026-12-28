//! Background save sync (`auto_sync_saves`): what a launcher running in the tray does every
//! minute or so, so the saves of games played without Plume's own launcher, such as a Steam
//! copy of a save-only game, reach the server and the other devices without anyone pressing
//! "Sync saves".
//!
//! It runs the same decision as the pre-launch sync ([`plume_core::sync::decide`]) but acts on
//! less of it, because no one is there to answer a question:
//!
//! - **Upload** once this device's save files have stopped changing (the same files two passes
//!   in a row) and the game is not running, when that can be told. An upload never loses
//!   anything: it is what "Sync saves" does after playing.
//! - **Download** only for save-only games (Plume launches its own games, and syncs them then),
//!   only when local saves are unchanged since the last sync (or empty), and only when the game
//!   is known not to be running: its install folder is known and no process runs from it. The
//!   local saves are backed up first, as always.
//! - **Conflicts** (both sides changed) are never resolved here: they are reported once, for a
//!   notification, and left to the user's next "Sync saves" or launch.
//!
//! Games another sync, install or launch is using (in this process or another, such as a
//! `--play` session started from Steam) are skipped until they are free.
//!
//! **Right after a game closes.** A game Plume launched is synced by the process that launched
//! it, as soon as it exits. When that process is gone (Plume quit or updated mid-game) or the
//! game was started elsewhere, the full passes alone would upload a minute or two after it
//! closes. So each pass notes which games are running, and [`Plume::auto_sync_exited`], a
//! cheap look at the process list and nothing else, is run every few seconds while any are:
//! a game seen to stop has its saves synced at once, without the second look (its files are
//! final once it has exited).
//!
//! **Games open for a long time.** A game keeps the progress it loaded when it started. Left
//! open (a laptop asleep for days) while other devices play on, it carries on from older saves
//! than the cloud has. So while a game runs:
//!
//! - its "now playing" heartbeat is sent from here when no Plume launch is tracking it (Plume
//!   quit or updated mid-game, or the game was started elsewhere), so other devices can warn
//!   before starting it too;
//! - a newer cloud save from another device is reported once ([`AutoSyncEvent::NewerElsewhere`]),
//!   so the user can close the game before playing on from the old progress.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use plume_core::api::GameInfo;
use plume_core::bundle::EMPTY_REV;
use plume_core::sync::{decide, RemoteState, SyncDecision, SyncInput};
use serde::Serialize;

use crate::error::{Error, Result};
use crate::savesync::PushResult;
use crate::{now_secs, steam, BusyGuard, Inner, Plume};
use plume_core::playtime::{NowPlaying, PlayPlatform};
use std::sync::Arc;

/// The platform a game seen running here counts as (which build runs is not known).
fn running_platform() -> PlayPlatform {
    if cfg!(windows) {
        PlayPlatform::Windows
    } else if cfg!(target_os = "macos") {
        PlayPlatform::Macos
    } else {
        PlayPlatform::Linux
    }
}

/// What a background pass did that someone may want to know about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AutoSyncEvent {
    /// This device's saves went up.
    Uploaded {
        game_id: String,
        title: String,
        revision: String,
    },
    /// Newer saves came down (the local ones were backed up first).
    Downloaded {
        game_id: String,
        title: String,
        revision: String,
    },
    /// Both sides changed since the last sync: the user has to choose (Sync saves). Reported
    /// once per pair of revisions.
    Conflict { game_id: String, title: String },
    /// The game is running here, and another device saved after this one last synced: the
    /// running game started from older progress. Reported once per cloud save.
    NewerElsewhere {
        game_id: String,
        title: String,
        device_name: Option<String>,
        /// Unix seconds of that cloud save.
        saved_at: i64,
    },
    /// Syncing this game failed; reported once per message.
    Failed {
        game_id: String,
        title: String,
        message: String,
    },
}

/// What background passes remember between runs.
#[derive(Default)]
pub(crate) struct AutoSyncMemo {
    /// Local save revision each game had at the previous pass: a change is uploaded once the
    /// files are the same two passes in a row.
    seen: HashMap<String, String>,
    /// The conflict (local, cloud) or failure last reported per game, so each is said once.
    reported: HashMap<String, String>,
    /// Games the last look saw running: watched until they stop.
    running: HashMap<String, Running>,
}

/// A game seen running.
#[derive(Debug, Clone)]
struct Running {
    /// The folder it runs from.
    dir: PathBuf,
    /// Its "now playing" heartbeat, when this sends one (no Plume launch tracks it).
    session_id: String,
    /// Unix seconds when it was first seen running.
    since: i64,
    /// Whether a heartbeat was sent for it, so it is cleared once the game stops.
    beating: bool,
}

/// The processes running now, for "is this game running?". `None` when they cannot be listed:
/// then nobody knows, and nothing that needs "not running" happens.
struct Processes(Option<Vec<String>>);

impl Processes {
    #[cfg(not(target_os = "android"))]
    fn take() -> Self {
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
        let Ok(mut sys) = System::new() else {
            return Processes(None);
        };
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_exe(UpdateKind::OnlyIfNotSet)
                .with_cmd(UpdateKind::OnlyIfNotSet),
        );
        let mut out = Vec::new();
        for p in sys.processes().values() {
            if let Some(exe) = p.exe() {
                out.push(norm(&exe.to_string_lossy()));
            }
            // Wine/Proton: the game's own path is an argument of the loader.
            out.extend(p.cmd().iter().map(|a| norm(&a.to_string_lossy())));
        }
        Processes(Some(out))
    }

    #[cfg(target_os = "android")]
    fn take() -> Self {
        Processes(None)
    }

    /// Whether something runs from `dir` (its executable, or a path among its arguments);
    /// `None` when that cannot be told.
    fn any_under(&self, dir: &Path) -> Option<bool> {
        let list = self.0.as_ref()?;
        // Also the folder's real path: processes show resolved paths (on SteamOS
        // `~/.steam/steam` is a link to `~/.local/share/Steam`).
        let mut dirs = vec![norm(&dir.to_string_lossy())];
        if let Ok(real) = std::fs::canonicalize(dir) {
            let real = real.to_string_lossy();
            dirs.push(norm(real.strip_prefix(r"\\?\").unwrap_or(&real)));
        }
        let mut known = false;
        for d in &dirs {
            let d = d.trim_end_matches('/');
            if d.len() < 4 {
                continue;
            }
            known = true;
            let prefix = format!("{d}/");
            if list.iter().any(|p| p.contains(&prefix) || p == d) {
                return Some(true);
            }
        }
        known.then_some(false)
    }
}

/// Compare paths loosely: forward slashes, Wine's `Z:` drive as `/`, and case-insensitive on
/// Windows.
fn norm(p: &str) -> String {
    let mut s = p.replace('\\', "/");
    let b = s.as_bytes();
    if b.len() > 2 && b[0].eq_ignore_ascii_case(&b'z') && b[1] == b':' && b[2] == b'/' {
        s = s[2..].to_string();
    }
    if cfg!(windows) {
        s = s.to_lowercase();
    }
    s
}

/// One candidate of a pass.
struct Candidate {
    id: String,
    title: String,
    save_only: bool,
    /// Where it is installed, when known: what "is it running?" looks for.
    install_dir: Option<PathBuf>,
}

impl Plume {
    /// One background save-sync pass over the games this device syncs: installed ones and
    /// save-only ones it has synced before. See the module docs for what it does and does not
    /// do. Returns what changed. Offline, it does nothing.
    pub async fn auto_sync_pass(&self) -> Result<Vec<AutoSyncEvent>> {
        self.auto_sync_pass_now(false).await
    }

    /// [`Plume::auto_sync_pass`]; with `now` (someone asked: "Sync saves now"), changed saves
    /// go up without waiting for a second look. Everything else is as careful as ever.
    pub async fn auto_sync_pass_now(&self, now: bool) -> Result<Vec<AutoSyncEvent>> {
        let Some(infos) = self.listing().await? else {
            return Ok(Vec::new());
        };
        let candidates = self.candidates(&infos);
        let stopped = self.inner.note_running(&candidates, &Processes::take());
        self.inner.clear_heartbeats(stopped).await;
        self.inner.heartbeat_running().await;
        self.sync_candidates(candidates, &infos, now).await
    }

    /// Whether a game the last look saw running is still being watched: while one is, the
    /// launcher runs [`Plume::auto_sync_exited`] every few seconds.
    pub fn auto_sync_watching(&self) -> bool {
        let m = self.inner.auto.lock().unwrap_or_else(|e| e.into_inner());
        !m.running.is_empty()
    }

    /// The quick look between passes: which of the games seen running have stopped. Those
    /// are synced now, without waiting for a second look at their files. When none stopped
    /// it costs one process listing: no save files are read and the server is not asked.
    pub async fn auto_sync_exited(&self) -> Result<Vec<AutoSyncEvent>> {
        let exited = self.inner.take_exited(&Processes::take());
        if exited.is_empty() {
            return Ok(Vec::new());
        }
        let exited: HashSet<String> = {
            let ids = exited.iter().map(|(id, _)| id.clone()).collect();
            self.inner.clear_heartbeats(exited).await;
            ids
        };
        // Offline: the next full pass uploads them, the slower way.
        let Some(infos) = self.listing().await? else {
            return Ok(Vec::new());
        };
        let candidates = self
            .candidates(&infos)
            .into_iter()
            .filter(|c| exited.contains(&c.id))
            .collect();
        self.sync_candidates(candidates, &infos, true).await
    }

    /// The server's games, or `None` when it cannot be reached.
    async fn listing(&self) -> Result<Option<Vec<GameInfo>>> {
        let infos = match self.inner.api().games().await {
            Ok(v) => v,
            Err(Error::Unreachable(_)) => return Ok(None),
            Err(e) => return Err(e),
        };
        self.inner.follow_adopted(&infos)?;
        Ok(Some(infos))
    }

    /// The games this device syncs in the background, with where each runs from when known:
    /// installed games, and save-only ones synced here before that are on the server.
    fn candidates(&self, infos: &[GameInfo]) -> Vec<Candidate> {
        let by_id: HashMap<&str, &GameInfo> = infos.iter().map(|i| (i.id.as_str(), i)).collect();
        let home = self.inner.cfg().home_dir();
        let all: Vec<Candidate> = self.inner.read_state(|s| {
            let installed = s.games.values().map(|r| Candidate {
                id: r.game_id.clone(),
                title: r.title.clone(),
                save_only: false,
                install_dir: Some(r.install_dir.clone()),
            });
            let save_only = s
                .save_only
                .values()
                .filter(|r| !s.games.contains_key(&r.game_id))
                .map(|r| Candidate {
                    id: r.game_id.clone(),
                    title: r.title.clone(),
                    save_only: true,
                    install_dir: None,
                });
            installed.chain(save_only).collect()
        });
        all.into_iter()
            .filter_map(|mut c| {
                let info = by_id.get(c.id.as_str())?;
                if c.save_only {
                    c.install_dir = info
                        .meta
                        .steam_appid
                        .and_then(|appid| steam::steam_app(&home, appid))
                        .and_then(|app| app.install_dir);
                }
                Some(c)
            })
            .collect()
    }

    async fn sync_candidates(
        &self,
        candidates: Vec<Candidate>,
        infos: &[GameInfo],
        now: bool,
    ) -> Result<Vec<AutoSyncEvent>> {
        let by_id: HashMap<&str, &GameInfo> = infos.iter().map(|i| (i.id.as_str(), i)).collect();
        let mut events = Vec::new();
        for c in candidates {
            let Some(info) = by_id.get(c.id.as_str()) else {
                continue;
            };
            // Running: nothing is synced until it closes, but newer saves elsewhere are said.
            if self.inner.is_running(&c.id) {
                if let Some(ev) = self.inner.newer_elsewhere(&c, info) {
                    events.push(ev);
                }
                // Still note its files: once it closes, unchanged ones count as settled.
                if let Err(e) = self.note_local(&c, info).await {
                    tracing::debug!("reading the saves of running {}: {e}", c.id);
                }
                continue;
            }
            match self.auto_sync_one(&c, info, now).await {
                Ok(Some(ev)) => events.push(ev),
                Ok(None) => {}
                Err(Error::Unreachable(_)) => break,
                Err(e) => {
                    let message = e.to_string();
                    if self.inner.report_once(&c.id, &format!("failed:{message}")) {
                        events.push(AutoSyncEvent::Failed {
                            game_id: c.id.clone(),
                            title: c.title.clone(),
                            message,
                        });
                    }
                }
            }
        }
        Ok(events)
    }

    /// Remember the local save revision of `c` (see [`Inner::remember_local`]).
    async fn note_local(&self, c: &Candidate, info: &GameInfo) -> Result<()> {
        let Ok(_guard) = BusyGuard::acquire(&self.inner, &c.id) else {
            return Ok(());
        };
        let ctx = self
            .inner
            .sync_ctx(&c.id, &info.meta, &info.save_paths)
            .await?;
        if !ctx.roots.is_empty() {
            let local = self.inner.local_saves(&ctx).await?.revision;
            self.inner.remember_local(&c.id, &local);
        }
        Ok(())
    }

    async fn auto_sync_one(
        &self,
        c: &Candidate,
        info: &GameInfo,
        now: bool,
    ) -> Result<Option<AutoSyncEvent>> {
        // Running from Plume, being installed or synced (here or in another Plume process).
        let Ok(_guard) = BusyGuard::acquire(&self.inner, &c.id) else {
            return Ok(None);
        };
        let ctx = self
            .inner
            .sync_ctx(&c.id, &info.meta, &info.save_paths)
            .await?;
        if ctx.roots.is_empty() {
            return Ok(None);
        }
        let local = self.inner.local_saves(&ctx).await?.revision;
        let stable = self.inner.remember_local(&c.id, &local) || now;
        let last = self.inner.read_state(|s| s.last_synced_rev(&c.id));
        let remote = match &info.latest_save {
            None => RemoteState::NoSaves,
            Some(r) => RemoteState::Head {
                revision: r.revision_id.clone(),
            },
        };
        let decision = decide(&SyncInput {
            local_rev: local.clone(),
            last_synced_rev: last.clone(),
            remote,
        });
        // A fresh look each time: right before acting is what counts.
        let running = |dir: &Option<PathBuf>| -> Option<bool> {
            Processes::take().any_under(dir.as_deref()?)
        };
        let conflict = |local: &str, remote: &str| {
            self.inner
                .report_once(&c.id, &format!("conflict:{local}:{remote}"))
                .then(|| AutoSyncEvent::Conflict {
                    game_id: c.id.clone(),
                    title: c.title.clone(),
                })
        };
        // Act on exactly what was decided: the files are read again right before anything is
        // written, and anything that changed waits for the next pass.
        match decision {
            SyncDecision::UpToDate { .. } | SyncDecision::OfflineWarning => {
                self.inner.forget_report(&c.id);
                Ok(None)
            }
            SyncDecision::Conflict {
                local_rev,
                remote_rev,
            } => Ok(conflict(&local_rev, &remote_rev)),
            SyncDecision::Push { local_rev, parent } => {
                if !stable || running(&c.install_dir) == Some(true) {
                    return Ok(None);
                }
                if self.inner.local_saves(&ctx).await?.revision != local_rev {
                    return Ok(None);
                }
                match self.inner.push(&ctx, parent.as_deref(), false).await? {
                    PushResult::Done(resp) => {
                        let revision = resp.revision.revision_id;
                        self.inner.record_synced(&c.id, &revision)?;
                        self.inner.remember_local(&c.id, &revision);
                        Ok(Some(AutoSyncEvent::Uploaded {
                            game_id: c.id.clone(),
                            title: c.title.clone(),
                            revision,
                        }))
                    }
                    // The cloud moved on since the listing: both sides changed.
                    PushResult::Conflict(head) => {
                        let head = head.map(|h| h.revision_id).unwrap_or_default();
                        Ok(conflict(&local_rev, &head))
                    }
                    PushResult::Unreachable => {
                        Err(Error::Unreachable("lost the server while uploading".into()))
                    }
                }
            }
            SyncDecision::Pull { remote_rev } => {
                if !c.save_only || !stable || running(&c.install_dir) != Some(false) {
                    return Ok(None);
                }
                let bytes = self.inner.api().get_bundle(&c.id, &remote_rev).await?;
                // The download took a while: nothing may have started or written meanwhile.
                if running(&c.install_dir) != Some(false)
                    || self.inner.local_saves(&ctx).await?.revision != local
                {
                    return Ok(None);
                }
                if local != EMPTY_REV {
                    self.inner.backup_local(&ctx).await?;
                }
                self.inner
                    .apply_downloaded(&ctx, &remote_rev, bytes)
                    .await?;
                self.inner.record_synced(&c.id, &remote_rev)?;
                // The files just changed on purpose: not a local change to upload.
                self.inner.remember_local(&c.id, &remote_rev);
                Ok(Some(AutoSyncEvent::Downloaded {
                    game_id: c.id.clone(),
                    title: c.title.clone(),
                    revision: remote_rev,
                }))
            }
        }
    }
}

impl Inner {
    /// Note the local save revision seen now; true if it is the one seen last time.
    fn remember_local(&self, id: &str, revision: &str) -> bool {
        let mut m = self.auto.lock().unwrap_or_else(|e| e.into_inner());
        m.seen
            .insert(id.to_string(), revision.to_string())
            .as_deref()
            == Some(revision)
    }

    /// True the first time `what` is reported for `id` (until something else is).
    fn report_once(&self, id: &str, what: &str) -> bool {
        let mut m = self.auto.lock().unwrap_or_else(|e| e.into_inner());
        m.reported
            .insert(id.to_string(), what.to_string())
            .as_deref()
            != Some(what)
    }

    /// Note which candidates are running now; they are watched until they stop. Unknown
    /// (no process list) counts as not running here: the full passes still look every minute.
    /// Returns the games no longer running.
    fn note_running(&self, candidates: &[Candidate], ps: &Processes) -> Vec<(String, Running)> {
        let mut m = self.auto.lock().unwrap_or_else(|e| e.into_inner());
        let mut before = std::mem::take(&mut m.running);
        for c in candidates {
            let Some(dir) = c.install_dir.as_ref() else {
                continue;
            };
            if ps.any_under(dir) != Some(true) {
                continue;
            }
            let r = before.remove(&c.id).unwrap_or_else(|| Running {
                dir: dir.clone(),
                session_id: uuid::Uuid::new_v4().to_string(),
                since: now_secs(),
                beating: false,
            });
            m.running.insert(c.id.clone(), r);
        }
        before.into_iter().collect()
    }

    /// The watched games that are no longer running, which stop being watched. One that
    /// cannot be told about stays watched.
    fn take_exited(&self, ps: &Processes) -> Vec<(String, Running)> {
        let mut m = self.auto.lock().unwrap_or_else(|e| e.into_inner());
        let exited: Vec<String> = m
            .running
            .iter()
            .filter(|(_, r)| ps.any_under(&r.dir) == Some(false))
            .map(|(id, _)| id.clone())
            .collect();
        exited
            .into_iter()
            .filter_map(|id| m.running.remove(&id).map(|r| (id, r)))
            .collect()
    }

    fn is_running(&self, id: &str) -> bool {
        let m = self.auto.lock().unwrap_or_else(|e| e.into_inner());
        m.running.contains_key(id)
    }

    /// Send "now playing" for the running games no Plume launch tracks (one that does holds
    /// the game busy and sends its own). Best effort.
    async fn heartbeat_running(self: &Arc<Self>) {
        let running: Vec<(String, Running)> = {
            let m = self.auto.lock().unwrap_or_else(|e| e.into_inner());
            m.running
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        };
        let cfg = self.cfg();
        for (id, r) in running {
            // Tracked by a launch, here or in another Plume process: it sends its own.
            if BusyGuard::acquire(self, &id).is_err() {
                continue;
            }
            let np = NowPlaying {
                session_id: r.session_id.clone(),
                device_id: cfg.device_id.clone(),
                device_name: Some(cfg.device_name.clone()).filter(|n| !n.is_empty()),
                platform: running_platform(),
                started_at: r.since,
                secs: (now_secs() - r.since).max(0) as u64,
                heartbeat_at: 0,
            };
            match self.api().put_now_playing(&id, &np).await {
                Ok(()) => {
                    let mut m = self.auto.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(x) = m.running.get_mut(&id) {
                        x.beating = true;
                    }
                }
                Err(e) => tracing::debug!("now-playing heartbeat for {id}: {e}"),
            }
        }
    }

    /// Clear the heartbeats this sent for games that stopped. Best effort: one left behind
    /// goes stale on the server within minutes anyway.
    async fn clear_heartbeats(&self, stopped: Vec<(String, Running)>) {
        for (id, r) in stopped {
            if r.beating {
                let _ = self.api().delete_now_playing(&id).await;
            }
        }
    }

    /// For a game running here: the cloud save another device made after this one last
    /// synced, said once per save.
    fn newer_elsewhere(&self, c: &Candidate, info: &GameInfo) -> Option<AutoSyncEvent> {
        let head = info.latest_save.as_ref()?;
        let last = self.read_state(|s| s.last_synced_rev(&c.id))?;
        if head.revision_id == last || head.device_id == self.cfg().device_id {
            return None;
        }
        self.report_once(&c.id, &format!("newer:{}", head.revision_id))
            .then(|| AutoSyncEvent::NewerElsewhere {
                game_id: c.id.clone(),
                title: c.title.clone(),
                device_name: head.device_name.clone(),
                saved_at: head.created_at,
            })
    }

    fn forget_report(&self, id: &str) {
        let mut m = self.auto.lock().unwrap_or_else(|e| e.into_inner());
        m.reported.remove(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_compare_loosely() {
        let ps = Processes(Some(vec![
            norm(r"C:\SteamLibrary\steamapps\common\Hades II\Ship\Hades2.exe"),
            norm(r"Z:\home\deck\.local\share\Steam\steamapps\common\Celeste\Celeste.exe"),
        ]));
        let hades = Path::new(r"C:\SteamLibrary\steamapps\common\Hades II");
        let celeste = Path::new("/home/deck/.local/share/Steam/steamapps/common/Celeste");
        assert_eq!(ps.any_under(hades), Some(true));
        assert_eq!(ps.any_under(celeste), Some(true));
        // A folder whose name starts the same is another folder.
        assert_eq!(
            ps.any_under(Path::new(r"C:\SteamLibrary\steamapps\common\Hades")),
            Some(false)
        );
        // Too short to mean anything, or no process list: unknown, never "not running".
        assert_eq!(ps.any_under(Path::new("/")), None);
        assert_eq!(Processes(None).any_under(hades), None);
        // Any argument, in any script, is safe to compare.
        for arg in ["日本語", "🎮x", "z", "Z:", "é/"] {
            let _ = norm(arg);
        }
    }
}
