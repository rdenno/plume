//! Client side of achievements: capture during play, offline queue, upload.
//!
//! * Goldberg-style setups ([`goldberg`]): before launch, unlocks from other devices are added
//!   to the emulator's progress file; while the game runs the file is polled for new unlocks;
//!   after exit its unlocks are uploaded together with the definitions found in the install.
//! * GOG Galaxy SDK builds ([`crate::galaxy`]): a local stand-in for the Galaxy service answers
//!   the SDK on `127.0.0.1:9977`, using the server's achievement definitions.
//!
//! Captured progress is merged into `<data_dir>/achievements/<id>.pending.json` first and
//! uploaded from there (merging is idempotent), so offline play is uploaded later. The last
//! server answer is cached in `<id>.json` for offline launches.

pub(crate) mod goldberg;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use plume_core::achievements::{
    merge_state, AchievementSchema, AchievementSdk, AchievementState, AchievementSync,
    GameAchievements,
};
use plume_core::savepath::PathContext;
use tokio::sync::mpsc;

use crate::error::{Error, Result};
use crate::galaxy;
use crate::launch::RunMode;
use crate::types::{AchievementNotice, SyncUi};
use crate::Inner;

/// How often the Goldberg progress file is checked while the game runs.
const POLL: Duration = Duration::from_secs(3);
/// Longest wait for the Galaxy peer download before launching without the stand-in.
const PEER_TIMEOUT: Duration = Duration::from_secs(90);

/// `<data_dir>/achievements/`.
pub(crate) struct Store {
    dir: PathBuf,
}

fn safe_name(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

impl Store {
    pub fn new(data_dir: &Path) -> Store {
        Store {
            dir: data_dir.join("achievements"),
        }
    }

    fn path(&self, id: &str, pending: bool) -> PathBuf {
        let name = safe_name(id);
        self.dir.join(if pending {
            format!("{name}.pending.json")
        } else {
            format!("{name}.json")
        })
    }

    fn read<T: serde::de::DeserializeOwned>(&self, p: &Path) -> Option<T> {
        std::fs::read(p)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
    }

    fn write<T: serde::Serialize>(&self, p: &Path, v: &T) -> Result<()> {
        std::fs::create_dir_all(&self.dir).map_err(|e| Error::io(&self.dir, e))?;
        let tmp = p.with_extension("tmp");
        let json = serde_json::to_vec(v).map_err(|e| Error::Other(e.to_string()))?;
        std::fs::write(&tmp, json).map_err(|e| Error::io(&tmp, e))?;
        std::fs::rename(&tmp, p).map_err(|e| Error::io(p, e))
    }

    pub fn cached(&self, id: &str) -> Option<GameAchievements> {
        self.read(&self.path(id, false))
    }

    pub fn put_cached(&self, id: &str, g: &GameAchievements) {
        if let Err(e) = self.write(&self.path(id, false), g) {
            tracing::debug!("caching achievements of {id}: {e}");
        }
    }

    pub fn pending(&self, id: &str) -> Option<AchievementSync> {
        self.read(&self.path(id, true))
    }

    /// Merge captured progress into the queue.
    pub fn add_pending(&self, id: &str, sync: AchievementSync) -> Result<()> {
        let merged = match self.pending(id) {
            Some(old) => {
                let schema = sync.schema.or(old.schema);
                AchievementSync {
                    source: sync.source,
                    state: merge_state(&old.state, &sync.state, schema.as_ref()),
                    schema,
                }
            }
            None => sync,
        };
        self.write(&self.path(id, true), &merged)
    }

    /// Drop the queue entry, unless it changed since `uploaded` was read.
    fn clear_pending(&self, id: &str, uploaded: &AchievementSync) {
        if self.pending(id).as_ref() == Some(uploaded) {
            let _ = std::fs::remove_file(self.path(id, true));
        }
    }

    fn pending_ids(&self) -> Vec<String> {
        let Ok(rd) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        rd.flatten()
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                n.strip_suffix(".pending.json").map(str::to_string)
            })
            .filter_map(|n| self.pending(&n).map(|_| n))
            .collect()
    }
}

/// The progress the client knows for a game: the server's (or cached) state plus the queue.
pub(crate) fn effective(
    server: Option<GameAchievements>,
    pending: Option<&AchievementSync>,
) -> GameAchievements {
    let mut g = server.unwrap_or_default();
    if let Some(p) = pending {
        if g.schema.is_none() {
            g.schema = p.schema.clone();
        }
        g.state = merge_state(&g.state, &p.state, g.schema.as_ref());
        if g.sdk == AchievementSdk::None || g.sdk == AchievementSdk::Steam {
            g.sdk = p.source;
        }
    }
    g
}

fn notice(
    game_id: &str,
    key: &str,
    schema: Option<&AchievementSchema>,
    state: &AchievementState,
) -> AchievementNotice {
    let def = schema.and_then(|s| s.achievement(key));
    AchievementNotice {
        game_id: game_id.to_string(),
        key: key.to_string(),
        name: def.map_or_else(
            || plume_core::achievements::prettify_key(key),
            |d| d.name.clone(),
        ),
        description: def.map(|d| d.description.clone()).unwrap_or_default(),
        unlocked_at: state
            .unlock(key)
            .map_or_else(|| chrono::Utc::now().timestamp(), |u| u.unlocked_at),
        unlocked: state.unlocks.len() as u32,
        total: schema.map_or(0, |s| s.achievements.len() as u32),
    }
}

enum Capture {
    Goldberg {
        sites: Arc<Vec<goldberg::Site>>,
        known: Arc<std::sync::Mutex<BTreeSet<String>>>,
        poll: tokio::task::JoinHandle<()>,
    },
    Galaxy {
        service: galaxy::Service,
        notifier: tokio::task::JoinHandle<()>,
    },
}

/// Achievement capture for one play session.
pub(crate) struct Session {
    game_id: String,
    /// `None` once finished.
    capture: Option<Capture>,
    /// Definitions used for notifications and uploads.
    schema: Option<AchievementSchema>,
    /// Progress before launch (to decide whether there is anything to upload).
    before: AchievementState,
    ui: Arc<dyn SyncUi>,
}

impl Drop for Session {
    fn drop(&mut self) {
        match &self.capture {
            Some(Capture::Goldberg { poll, .. }) => poll.abort(),
            Some(Capture::Galaxy { notifier, .. }) => notifier.abort(),
            None => {}
        }
    }
}

/// What `prepare` needs to know about the launch.
pub(crate) struct LaunchInfo<'a> {
    pub install_dir: &'a Path,
    pub pctx: &'a PathContext,
    pub mode: RunMode,
    /// Game-relative paths of the installed files (from the manifest).
    pub files: Vec<String>,
    /// Play time before this session (Galaxy reports it to the game).
    pub time_played_secs: u64,
}

fn has_galaxy_lib(files: &[String]) -> bool {
    plume_core::achievements::detect_sdk(files.iter().map(String::as_str))
        .found
        .contains(&AchievementSdk::Galaxy)
}

fn user_name() -> String {
    ["USER", "USERNAME", "LOGNAME"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()))
        .unwrap_or_else(|| "Player".into())
}

impl Inner {
    /// Server state (cached for offline use) merged with the local queue.
    pub(crate) async fn achievements_known(&self, id: &str) -> GameAchievements {
        let server = match self.api().achievements(id).await {
            Ok(g) => {
                self.ach.put_cached(id, &g);
                Some(g)
            }
            Err(e) => {
                tracing::debug!("achievements of {id} from cache: {e}");
                self.ach.cached(id)
            }
        };
        effective(server, self.ach.pending(id).as_ref())
    }

    /// Start capturing achievements for a launch. `None` when the game has nothing Plume can
    /// capture (or capture could not be set up; the game still runs).
    pub(crate) async fn achievements_prepare(
        &self,
        id: &str,
        launch: LaunchInfo<'_>,
        ui: Arc<dyn SyncUi>,
    ) -> Option<Session> {
        let known = self.achievements_known(id).await;

        // Goldberg: found on disk, so a setup added after install works too.
        let dir = launch.install_dir.to_path_buf();
        let pctx = launch.pctx.clone();
        let unlocks = known.state.unlocks.clone();
        let found = tokio::task::spawn_blocking(move || {
            let sites = goldberg::locate(&dir, &pctx);
            let written = goldberg::write_unlocks(&sites, &unlocks);
            let local = goldberg::read_unlocks(&sites);
            (sites, written, local)
        })
        .await;
        if let Ok((sites, written, local)) = found {
            if !sites.is_empty() {
                for w in &written {
                    tracing::info!("added unlocks from other devices to {}", w.display());
                }
                let schema = known.schema.clone().or_else(|| Some(sites[0].schema()));
                let known_keys: BTreeSet<String> = local
                    .iter()
                    .map(|u| u.key.clone())
                    .chain(known.state.unlocks.iter().map(|u| u.key.clone()))
                    .collect();
                let sites = Arc::new(sites);
                let known_set = Arc::new(std::sync::Mutex::new(known_keys));
                let poll = tokio::spawn(poll_goldberg(
                    id.to_string(),
                    sites.clone(),
                    known_set.clone(),
                    schema.clone(),
                    known.state.clone(),
                    ui.clone(),
                ));
                return Some(Session {
                    game_id: id.to_string(),
                    capture: Some(Capture::Goldberg {
                        sites,
                        known: known_set,
                        poll,
                    }),
                    schema,
                    before: known.state,
                    ui,
                });
            }
        }

        // GOG Galaxy SDK.
        let cfg = self.cfg();
        let galaxy = known.sdk == AchievementSdk::Galaxy || has_galaxy_lib(&launch.files);
        let platform = match launch.mode {
            RunMode::Proton | RunMode::Native(plume_core::meta::Platform::Windows) => {
                Some(galaxy::peer::PeerPlatform::Windows)
            }
            RunMode::Native(plume_core::meta::Platform::Macos) => {
                Some(galaxy::peer::PeerPlatform::Mac)
            }
            RunMode::Native(plume_core::meta::Platform::Linux) => None,
        };
        let (true, true, Some(platform)) = (cfg.galaxy_stand_in, galaxy, platform) else {
            return None;
        };
        let Some(schema) = known
            .schema
            .clone()
            .filter(|s| !s.achievements.is_empty() || !s.stats.is_empty())
        else {
            tracing::info!(
                "{id} uses the GOG Galaxy SDK but Plume has no achievement definitions for it; \
                 not starting the Galaxy stand-in"
            );
            return None;
        };
        let peer_dir = cfg.data_dir.join("galaxy");
        ui.on_status(id, "Preparing achievements...");
        let http = self.api().http().clone();
        let peer_ok = tokio::time::timeout(
            PEER_TIMEOUT,
            galaxy::peer::ensure(&http, &cfg.galaxy_peer_url, &peer_dir, platform),
        )
        .await;
        match peer_ok {
            Ok(Ok(true)) => {}
            Ok(Ok(false)) => return None,
            Ok(Err(e)) => {
                tracing::warn!("Galaxy peer unavailable, achievements of {id} not captured: {e}");
                return None;
            }
            Err(_) => {
                tracing::warn!("Galaxy peer download timed out; launching without it");
                return None;
            }
        }
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let setup = galaxy::Setup {
            schema: schema.clone(),
            state: known.state.clone(),
            time_played_secs: launch.time_played_secs,
            peer_dir,
            wine: launch.mode == RunMode::Proton,
            user_name: user_name(),
            user_id: galaxy::key_id("user", &cfg.device_id),
        };
        let service = match galaxy::Service::start(setup, galaxy::PORT, tx).await {
            Ok(s) => s,
            Err(e) => {
                tracing::info!(
                    "port {} is taken (GOG Galaxy or another launcher is running): {e}",
                    galaxy::PORT
                );
                return None;
            }
        };
        let game = id.to_string();
        let ui2 = ui.clone();
        let schema2 = schema.clone();
        let mut state = known.state.clone();
        let notifier = tokio::spawn(async move {
            while let Some(key) = rx.recv().await {
                if !state.is_unlocked(&key) {
                    state
                        .unlocks
                        .push(plume_core::achievements::AchievementUnlock {
                            key: key.clone(),
                            unlocked_at: chrono::Utc::now().timestamp(),
                        });
                }
                ui2.on_achievement(&notice(&game, &key, Some(&schema2), &state));
            }
        });
        Some(Session {
            game_id: id.to_string(),
            capture: Some(Capture::Galaxy { service, notifier }),
            schema: Some(schema),
            before: known.state,
            ui,
        })
    }

    /// The game exited: collect progress, queue it and try to upload. Returns the keys
    /// unlocked during the session.
    pub(crate) async fn achievements_finish(&self, mut session: Session) -> Vec<String> {
        let id = session.game_id.clone();
        let Some(capture) = session.capture.take() else {
            return Vec::new();
        };
        let sync = match capture {
            Capture::Goldberg { sites, known, poll } => {
                poll.abort();
                let schema = sites.first().map(|s| s.schema());
                let local = tokio::task::spawn_blocking(move || goldberg::read_unlocks(&sites))
                    .await
                    .unwrap_or_default();
                // Unlocks in the last poll interval.
                let fresh = {
                    let mut k = known.lock().unwrap_or_else(|e| e.into_inner());
                    let fresh = goldberg::new_keys(&k, &local);
                    k.extend(fresh.iter().cloned());
                    fresh
                };
                let state = AchievementState {
                    unlocks: local,
                    stats: Vec::new(),
                };
                let merged = merge_state(&session.before, &state, session.schema.as_ref());
                for key in &fresh {
                    session
                        .ui
                        .on_achievement(&notice(&id, key, session.schema.as_ref(), &merged));
                }
                AchievementSync {
                    source: AchievementSdk::Goldberg,
                    state,
                    schema,
                }
            }
            Capture::Galaxy { service, notifier } => {
                let state = service.finish();
                // Let queued notifications drain.
                let _ = tokio::time::timeout(Duration::from_millis(200), notifier).await;
                AchievementSync {
                    source: AchievementSdk::Galaxy,
                    state,
                    schema: None,
                }
            }
        };
        let new: Vec<String> = sync
            .state
            .unlocks
            .iter()
            .filter(|u| !session.before.is_unlocked(&u.key))
            .map(|u| u.key.clone())
            .collect();
        let merged = merge_state(&session.before, &sync.state, session.schema.as_ref());
        let changed = merged != session.before;
        let needs_schema =
            sync.schema.is_some() && self.ach.cached(&id).is_none_or(|c| c.schema.is_none());
        if changed || needs_schema {
            if let Err(e) = self.ach.add_pending(&id, sync) {
                tracing::warn!("cannot queue achievements of {id}: {e}");
            }
            self.flush_achievements(Some(&id)).await;
        }
        new
    }

    /// Upload queued achievement progress. Stops at the first unreachable error.
    pub(crate) async fn flush_achievements(&self, only: Option<&str>) {
        let ids = match only {
            Some(id) => vec![id.to_string()],
            None => self.ach.pending_ids(),
        };
        for id in ids {
            let Some(p) = self.ach.pending(&id) else {
                continue;
            };
            match self.api().sync_achievements(&id, &p).await {
                Ok(g) => {
                    self.ach.put_cached(&id, &g);
                    self.ach.clear_pending(&id, &p);
                }
                Err(Error::NotFound(msg)) if msg != "no such route" => {
                    tracing::info!("dropping achievements of {id}: the server has no such game");
                    self.ach.clear_pending(&id, &p);
                }
                Err(Error::Unreachable(e)) => {
                    tracing::debug!("server unreachable, achievements stay queued: {e}");
                    break;
                }
                Err(e) => tracing::debug!("uploading achievements of {id}: {e}"),
            }
        }
    }
}

async fn poll_goldberg(
    game_id: String,
    sites: Arc<Vec<goldberg::Site>>,
    known: Arc<std::sync::Mutex<BTreeSet<String>>>,
    schema: Option<AchievementSchema>,
    before: AchievementState,
    ui: Arc<dyn SyncUi>,
) {
    let s = sites.clone();
    let mut last = tokio::task::spawn_blocking(move || goldberg::fingerprint(&s))
        .await
        .unwrap_or_default();
    loop {
        tokio::time::sleep(POLL).await;
        let s = sites.clone();
        let Ok(fp) = tokio::task::spawn_blocking(move || goldberg::fingerprint(&s)).await else {
            continue;
        };
        if fp == last {
            continue;
        }
        last = fp;
        let s = sites.clone();
        let local = tokio::task::spawn_blocking(move || goldberg::read_unlocks(&s))
            .await
            .unwrap_or_default();
        let fresh = {
            let mut k = known.lock().unwrap_or_else(|e| e.into_inner());
            let fresh = goldberg::new_keys(&k, &local);
            k.extend(fresh.iter().cloned());
            fresh
        };
        if fresh.is_empty() {
            continue;
        }
        let state = merge_state(
            &before,
            &AchievementState {
                unlocks: local,
                stats: Vec::new(),
            },
            schema.as_ref(),
        );
        for key in fresh {
            ui.on_achievement(&notice(&game_id, &key, schema.as_ref(), &state));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plume_core::achievements::AchievementUnlock;

    fn unlock(k: &str, t: i64) -> AchievementUnlock {
        AchievementUnlock {
            key: k.into(),
            unlocked_at: t,
        }
    }

    #[test]
    fn pending_queue_merges_and_clears() {
        let t = tempfile::tempdir().unwrap();
        let store = Store::new(t.path());
        assert!(store.pending_ids().is_empty());
        let a = AchievementSync {
            source: AchievementSdk::Goldberg,
            state: AchievementState {
                unlocks: vec![unlock("A", 10)],
                stats: vec![],
            },
            schema: None,
        };
        store.add_pending("game/1", a.clone()).unwrap();
        let b = AchievementSync {
            state: AchievementState {
                unlocks: vec![unlock("A", 5), unlock("B", 20)],
                stats: vec![],
            },
            ..a.clone()
        };
        store.add_pending("game/1", b).unwrap();
        let p = store.pending("game/1").unwrap();
        assert_eq!(p.state.unlocks, vec![unlock("A", 5), unlock("B", 20)]);
        assert_eq!(store.pending_ids(), vec!["game_1".to_string()]);
        // A stale copy does not clear newer progress.
        store.clear_pending("game/1", &a);
        assert!(store.pending("game/1").is_some());
        store.clear_pending("game/1", &p);
        assert!(store.pending("game/1").is_none());
    }

    #[test]
    fn effective_overlays_the_queue() {
        let server = GameAchievements {
            sdk: AchievementSdk::Steam,
            schema: None,
            state: AchievementState {
                unlocks: vec![unlock("A", 1)],
                stats: vec![],
            },
        };
        let p = AchievementSync {
            source: AchievementSdk::Goldberg,
            state: AchievementState {
                unlocks: vec![unlock("B", 2)],
                stats: vec![],
            },
            schema: Some(AchievementSchema::default()),
        };
        let g = effective(Some(server), Some(&p));
        assert_eq!(g.sdk, AchievementSdk::Goldberg);
        assert_eq!(g.state.unlocks.len(), 2);
        assert!(g.schema.is_some());
    }
}
