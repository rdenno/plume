//! Public data types and callback traits of the client facade.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use plume_core::api::{DeviceCommand, GameInfo, SavePathSource, SaveRevision};
use plume_core::meta::Platform;
use plume_core::sync::ConflictChoice;
use serde::{Deserialize, Serialize};

/// A library game as seen from this device.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameView {
    /// Server-side metadata.
    pub info: GameInfo,
    /// Local install record, if installed.
    pub install: Option<InstallRecord>,
    /// Installed, and the server has a different build than the installed one.
    pub update_available: bool,
    /// Local saves changed but could not be uploaded yet.
    pub pending_upload: bool,
    /// Installed here, but the server no longer has the game. `info` is rebuilt from the
    /// install record and cached metadata; the game can only be uninstalled.
    #[serde(default)]
    pub removed_from_server: bool,
    /// A save-only game (`info.save_only`) whose saves this device synced: its sync state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_sync: Option<SaveSyncRecord>,
}

/// What this device knows about the saves of a save-only game: installed some other way (a
/// Steam copy, say), so there is no [`InstallRecord`], but the sync needs the same bookkeeping.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SaveSyncRecord {
    pub game_id: String,
    pub title: String,
    /// Save revision last pulled from / pushed to the server.
    pub last_synced_rev: Option<String>,
    pub last_synced_at: Option<i64>,
    /// Local saves changed after a failed/offline upload.
    #[serde(default)]
    pub pending_upload: bool,
}

/// What this device knows about an installed game.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstallRecord {
    pub game_id: String,
    pub title: String,
    pub install_dir: PathBuf,
    pub version: Option<String>,
    pub manifest_hash: String,
    /// Unix seconds.
    pub installed_at: i64,
    pub size_bytes: u64,
    /// Save revision last pulled from / pushed to the server.
    pub last_synced_rev: Option<String>,
    pub last_synced_at: Option<i64>,
    /// Local saves changed after a failed/offline upload.
    pub pending_upload: bool,
    pub last_played_at: Option<i64>,
    pub playtime_secs: u64,
}

/// Receives install / verify progress. Calls are throttled and may come from any thread.
pub trait ProgressSink: Send + Sync {
    fn on_progress(&self, p: &InstallProgress);
    /// A remote command started (`running`) or stopped during `device_sync`. Any other
    /// status means this device is no longer working on it (`pending`: it will retry).
    fn on_command(&self, _command: &DeviceCommand) {}
}

/// A [`ProgressSink`] that ignores everything.
#[derive(Debug, Default, Clone, Copy)]
pub struct NullProgress;

impl ProgressSink for NullProgress {
    fn on_progress(&self, _p: &InstallProgress) {}
}

impl NullProgress {
    /// Convenience constructor returning an `Arc<dyn ProgressSink>`.
    pub fn arc() -> Arc<dyn ProgressSink> {
        Arc::new(NullProgress)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstallProgress {
    pub game_id: String,
    pub phase: InstallPhase,
    pub current_file: Option<String>,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub files_done: usize,
    pub files_total: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallPhase {
    /// Hashing local files and diffing against the manifest.
    Planning,
    Downloading,
    /// Removing stale files and writing the install record.
    Finalizing,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallReport {
    pub game_id: String,
    pub downloaded_files: usize,
    pub downloaded_bytes: u64,
    pub removed_files: usize,
    pub up_to_date_files: usize,
}

/// What one [`crate::Plume::device_sync`] pass did.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DeviceSyncReport {
    /// This device is opted in (`remote_manage`).
    pub accepts_commands: bool,
    /// Commands this pass executed, in their final state.
    pub executed: Vec<DeviceCommand>,
    /// Commands left queued because their game was busy (playing, installing, ...).
    pub deferred: usize,
}

/// User interaction needed by save sync.
#[async_trait]
pub trait SyncUi: Send + Sync {
    /// The server cannot be reached. Return `true` to launch anyway (risking divergence).
    async fn confirm_offline(&self, game_id: &str, title: &str) -> bool;
    /// Both local and cloud saves changed. Pick one side or cancel.
    async fn resolve_conflict(&self, conflict: &ConflictInfo) -> ConflictChoice;
    /// Informational status line ("Downloading cloud save...").
    fn on_status(&self, _game_id: &str, _message: &str) {}
    /// An achievement was unlocked while the game runs (or just before it exited).
    fn on_achievement(&self, _notice: &AchievementNotice) {}
}

/// An achievement unlocked during play, for a notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AchievementNotice {
    pub game_id: String,
    pub key: String,
    pub name: String,
    pub description: String,
    pub unlocked_at: i64,
    /// Unlocked achievements of the game, this one included.
    pub unlocked: u32,
    /// Defined achievements (0 when unknown).
    pub total: u32,
}

/// A [`SyncUi`] that answers every question with fixed values. Used for `--yes`.
#[derive(Debug, Clone, Copy)]
pub struct FixedUi {
    pub launch_offline: bool,
    pub conflict: ConflictChoice,
}

impl FixedUi {
    /// Launch when offline, abort on conflicts.
    pub fn non_interactive() -> Self {
        FixedUi {
            launch_offline: true,
            conflict: ConflictChoice::Cancel,
        }
    }
}

#[async_trait]
impl SyncUi for FixedUi {
    async fn confirm_offline(&self, _game_id: &str, _title: &str) -> bool {
        self.launch_offline
    }
    async fn resolve_conflict(&self, _conflict: &ConflictInfo) -> ConflictChoice {
        self.conflict
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConflictInfo {
    pub game_id: String,
    pub title: String,
    pub local: SaveSide,
    pub cloud: SaveSide,
    /// When this device last synced: the upload time of the cloud save it last had. `None`
    /// when it never synced, or that save is no longer in the cloud history.
    #[serde(default)]
    pub last_synced_at: Option<i64>,
    /// Cloud saves made since this device last synced, newest first. The local saves carry
    /// on from the older one, so progress in these is not in them: a game left open for days
    /// while other devices played looks newer than it is. Empty when this device never
    /// synced, or the history cannot be read.
    #[serde(default)]
    pub since_sync: Vec<SaveRevision>,
}

/// One side of a save conflict.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveSide {
    pub revision: String,
    pub device_name: Option<String>,
    /// Unix seconds: newest file mtime (local) or upload time (cloud).
    pub modified_at: Option<i64>,
    /// Uncompressed size of the save files.
    pub size_bytes: u64,
    pub file_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum SyncOutcome {
    UpToDate,
    Pulled { revision: String },
    Pushed { revision: String },
    KeptLocal { revision: String },
    UsedCloud { revision: String },
    Offline,
    Cancelled,
    PendingUpload,
    NoSavePaths,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayOptions {
    /// Do not sync saves before/after the game.
    pub skip_sync: bool,
    /// Sync saves and build the launch command, but do not start the game.
    pub dry_run: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayReport {
    pub game_id: String,
    pub pre_sync: SyncOutcome,
    /// Program followed by its arguments (empty when the launch was cancelled).
    pub command: Vec<String>,
    pub exit_code: Option<i32>,
    pub played_secs: u64,
    pub post_sync: Option<SyncOutcome>,
    /// Achievement keys unlocked during the session.
    #[serde(default)]
    pub achievements_unlocked: Vec<String>,
}

/// Effective save path templates of a game on this device and where they came from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavePathReport {
    pub game_id: String,
    /// `manifest` (plume.toml), `ludusavi`, `detected` or `none`.
    pub source: SavePathSource,
    /// Platform whose templates apply to this device's run mode (`windows` under Proton).
    pub platform: Platform,
    pub templates: Vec<String>,
    /// Templates resolved to directories on this machine (inside the Wine prefix for
    /// Windows builds under Proton).
    pub roots: Vec<PathBuf>,
}

/// Steam installation(s) found on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SteamStatus {
    pub steam_root: Option<PathBuf>,
    /// Steam user ids (`userdata/<id>`).
    pub users: Vec<String>,
    /// Steam appears to be running (it must be restarted to see new shortcuts).
    pub running: bool,
}

/// How a Steam shortcut starts a game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SteamLauncher {
    /// `"<exe>"` with launch options `--play <id>` (the desktop app).
    Desktop { exe: PathBuf },
    /// `"<exe>"` with launch options `play <id> --yes` (the CLI).
    Cli { exe: PathBuf },
}

/// One shortcut written to one Steam user's `shortcuts.vdf`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SteamShortcutResult {
    pub game_id: String,
    pub app_id: u32,
    pub user: String,
    /// Grid art files written (`<appid>p.jpg`, ...).
    pub art_written: Vec<String>,
}

/// An installed game with its launch metadata.
#[derive(Debug, Clone)]
pub struct LocalGame {
    pub record: InstallRecord,
    pub meta: plume_core::meta::GameMeta,
}

/// Whether a game's saves can be read on this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SaveReach {
    Reachable,
    /// The game saves outside its folder, inside an app Plume cannot read.
    Sandboxed,
    /// No save locations are known.
    None,
}
