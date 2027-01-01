//! HTTP API (`/api/v1`) request/response types shared by server and client.

use serde::{Deserialize, Serialize};

use crate::meta::{GameMeta, Platform};

/// Request header: the revision the uploaded save was built on (empty / absent = none).
pub const HDR_PARENT_REV: &str = "x-plume-parent-rev";
/// Request header: the revision id the client computed for the uploaded bundle. The server
/// recomputes it from the bundle and rejects mismatches.
pub const HDR_REVISION: &str = "x-plume-revision";
/// Request header: stable device id (UUID) of the uploading client.
pub const HDR_DEVICE_ID: &str = "x-plume-device-id";
/// Request header: human-readable device name (e.g. "Steam Deck").
pub const HDR_DEVICE_NAME: &str = "x-plume-device-name";
/// Request header: `true` to overwrite the head regardless of parent (conflict "Keep Local").
pub const HDR_FORCE: &str = "x-plume-force";
/// Webhook header: event name.
pub const HDR_EVENT: &str = "x-plume-event";
/// Webhook header: `sha256=<hex hmac of body>` when a secret is configured.
pub const HDR_SIGNATURE: &str = "x-plume-signature";

/// `GET /api/v1/info` (always unauthenticated).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
    pub api_version: String,
    pub auth_required: bool,
}

/// Standard error body for non-2xx responses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApiError {
    /// Machine-readable code, e.g. `not_found`, `conflict`, `unauthorized`, `bad_request`.
    pub code: String,
    pub message: String,
    /// For `conflict` on save upload: the server's current head.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<SaveRevision>,
}

/// A game in the library (`GET /api/v1/games`, `GET /api/v1/games/{id}`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameInfo {
    /// Slug = directory name under the library root.
    pub id: String,
    pub title: String,
    pub version: Option<String>,
    pub total_size: u64,
    pub file_count: u64,
    pub manifest_hash: String,
    /// `GET /api/v1/games/{id}/cover` serves an image when true.
    pub has_cover: bool,
    /// Platforms with launch targets (`windows`, `linux`, `macos`).
    pub platforms: Vec<String>,
    /// Full `plume.toml` contents (defaults when absent).
    pub meta: GameMeta,
    /// Current head of the save history, if any.
    pub latest_save: Option<SaveRevision>,
    /// Artwork available from `GET /api/v1/games/{id}/art/{kind}`.
    #[serde(default)]
    pub art: GameArt,
    /// Automatically fetched metadata (IGDB / Steam). Fields of `meta` that `plume.toml`
    /// leaves empty are already filled from this by the server.
    #[serde(default)]
    pub metadata: Option<GameMetadata>,
    /// Save path templates the server resolved for this game (plume.toml, Ludusavi match or
    /// paths detected by clients). Clients need no local Ludusavi copy.
    #[serde(default)]
    pub save_paths: SavePathSet,
    /// Where `meta.launch` came from. The server fills `meta.launch` per platform from
    /// `plume.toml`, a pinned choice, GOG `goggame-*.info` play tasks, the Ludusavi
    /// manifest, or file heuristics, so clients can launch with no configuration.
    #[serde(default)]
    pub launch_sources: LaunchSources,
    /// How the game arrived in the library (folder, archive, installer) and whether it is
    /// ready to install. Only `ready` games can be installed.
    #[serde(default)]
    pub source: GameSource,
    /// Play time across all devices (from the server's session log).
    #[serde(default)]
    pub playtime: crate::playtime::PlaytimeSummary,
    /// Achievement SDK found in the build and unlock counts.
    #[serde(default)]
    pub achievements: crate::achievements::AchievementSummary,
    /// An acquisition tool's report for this game, such as an update on its way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acquisition: Option<AcquisitionProgress>,
    /// ProtonDB and Steam Deck ratings, when the game has a Steam app id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linux_compat: Option<LinuxCompat>,
    /// A save-only game (`POST /api/v1/save-only-games`): installed some other way (a Steam
    /// copy, say), with only its saves in Plume. It has no files: nothing to install, verify
    /// or launch, but its saves sync like any game's.
    #[serde(default)]
    pub save_only: bool,
    /// Ids of save-only games this game took over (same store id or title, another id). A
    /// device that synced one of them under its old id carries on with this game.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub adopted_from: Vec<String>,
    /// A save-only game's expected size on disk, as a store reports it (like a wishlist
    /// item's), once the server has looked it up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_size: Option<GameSize>,
    /// The last time its files were updated from the dashboard, while that is worth knowing
    /// (the previous files are still kept, or it happened in the last weeks).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_update: Option<FileUpdate>,
    /// Unix seconds of last (re)scan that changed this game.
    pub updated_at: i64,
}

/// A game's files updated from the dashboard (`GameInfo::file_update`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileUpdate {
    /// Unix seconds.
    pub at: i64,
    #[serde(default)]
    pub version_from: Option<String>,
    #[serde(default)]
    pub version_to: Option<String>,
    /// On trial: the previous files are still kept on the server and no one marked the update
    /// as tested. Devices install it only when asked meanwhile, never on their own.
    #[serde(default)]
    pub trial: bool,
    /// Unix seconds when the kept previous files are deleted (while they are kept).
    #[serde(default)]
    pub backup_until: Option<i64>,
}

/// Origin of a platform's launch target.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LaunchSource {
    /// `[launch.<platform>]` in `plume.toml`.
    Manifest,
    /// Chosen by a user via `POST /api/v1/games/{id}/launch`.
    Pinned,
    /// GOG `goggame-<id>.info` primary play task (or GOG Linux `start.sh`).
    Gog,
    /// Ludusavi manifest `launch` entries.
    Ludusavi,
    /// Heuristic scoring of executables in the build.
    Detected,
    #[default]
    None,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchSources {
    pub windows: LaunchSource,
    pub linux: LaunchSource,
    pub macos: LaunchSource,
}

/// A possible executable, from `GET /api/v1/games/{id}/launch/candidates`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaunchCandidate {
    pub platform: Platform,
    /// Path relative to the game root (`/`-separated).
    pub exe: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub working_dir: Option<String>,
    pub source: LaunchSource,
    /// Higher is better; the top candidate per platform is used unless pinned.
    pub score: f32,
    /// Human-readable explanation, e.g. "GOG primary play task" or "matches title".
    pub reason: String,
}

/// `POST /api/v1/games/{id}/launch` — pin the launch target for one platform.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchPin {
    pub platform: Platform,
    pub exe: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub working_dir: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    /// A plain directory of game files.
    #[default]
    Directory,
    /// An archive (`.zip`, `.7z`, `.tar.*`, `.rar`) unpacked by the server.
    Archive,
    /// An installer (GOG `setup_*.exe`, GOG Linux `.sh`, other Inno/NSIS) unpacked by the server.
    Installer,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UnpackStatus {
    #[default]
    Ready,
    /// Queued for unpacking.
    Pending,
    Unpacking,
    Failed,
    /// Format recognised but no unpacker available (e.g. `innoextract` not installed).
    Unsupported,
}

/// What the server is doing with a game's source right now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UnpackPhase {
    /// Extracting an archive or installer.
    #[default]
    Unpacking,
    /// Running a repack's installer.
    Installing,
}

/// How far the unpacking of a game is. A source can take several steps (an archive that holds
/// an installer): the numbers are those of the current step.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UnpackProgress {
    pub phase: UnpackPhase,
    /// 0-99; `None` when the final size is not known.
    pub percent: Option<u8>,
    /// `bytes_total` is a guess (the store's size of the game), not read from the source.
    pub estimated: bool,
    /// Bytes on disk so far.
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameSource {
    pub kind: SourceKind,
    /// Archive/installer file names relative to the library root.
    pub files: Vec<String>,
    pub status: UnpackStatus,
    /// Error or progress message.
    pub message: Option<String>,
    /// Only while `unpacking`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<UnpackProgress>,
}

/// Which artwork exists for a game. Served at `GET /api/v1/games/{id}/art/{kind}` where
/// `kind` is `cover` (portrait 3:4), `hero` (wide background), `logo` (transparent) or
/// `header` (landscape capsule).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameArt {
    pub cover: bool,
    pub hero: bool,
    pub logo: bool,
    pub header: bool,
    /// Remote screenshot URLs (not proxied).
    pub screenshots: Vec<String>,
    /// Changes whenever the art served for the game may have changed (a picked image, a
    /// metadata refetch): clients that cache art fetch it again when it differs.
    pub rev: i64,
}

/// An image offered for a game's art of one kind (`GET /games/{id}/art/{kind}/options`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtOption {
    pub url: String,
    /// It is the image picked for the game now.
    #[serde(default)]
    pub chosen: bool,
}

/// `PUT /games/{id}/art/{kind}`: use the image at this URL (downloaded by the server).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtChoice {
    pub url: String,
}

/// Art kinds accepted by the art route.
pub const ART_KINDS: &[&str] = &["cover", "hero", "logo", "header"];

/// Where game metadata came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MetadataSource {
    Igdb,
    Steam,
    Manual,
}

/// Metadata fetched from an online provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameMetadata {
    pub source: MetadataSource,
    /// Title as known by the provider.
    pub title: String,
    #[serde(default)]
    pub igdb_id: Option<u64>,
    #[serde(default)]
    pub steam_appid: Option<u64>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub developers: Vec<String>,
    #[serde(default)]
    pub publishers: Vec<String>,
    #[serde(default)]
    pub release_year: Option<i32>,
    /// 0-100 aggregated rating when known.
    #[serde(default)]
    pub rating: Option<f32>,
    #[serde(default)]
    pub website: Option<String>,
    /// Unix seconds when fetched.
    pub fetched_at: i64,
}

/// Where a game's save path templates came from (highest priority first).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SavePathSource {
    /// Explicit `[saves]` in `plume.toml`.
    Manifest,
    /// Matched entry of the Ludusavi manifest.
    Ludusavi,
    /// Learned by clients diffing the filesystem around a play session.
    Detected,
    #[default]
    None,
}

/// Save path templates per platform (Ludusavi placeholder syntax). Windows templates are
/// also used for Windows builds running under Wine/Proton.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavePathSet {
    pub source: SavePathSource,
    /// Ludusavi entry name when `source == ludusavi`.
    pub ludusavi_name: Option<String>,
    pub windows: Vec<String>,
    pub linux: Vec<String>,
    pub macos: Vec<String>,
}

impl SavePathSet {
    pub fn for_platform(&self, platform: Platform) -> &[String] {
        match platform {
            Platform::Windows => &self.windows,
            Platform::Linux => &self.linux,
            Platform::Macos => &self.macos,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.windows.is_empty() && self.linux.is_empty() && self.macos.is_empty()
    }
}

/// `POST /api/v1/games/{id}/save-paths/detected` — templates a client learned by watching
/// which files a play session created or modified.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedSavePaths {
    /// Platform the templates apply to (`windows` for Proton runs).
    pub platform: Platform,
    pub templates: Vec<String>,
}

/// `POST /api/v1/games/{id}/metadata/match` — pin the metadata match (fix a wrong guess).
/// Exactly one of the ids, or `search` to re-run matching with a different title.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MetadataMatchRequest {
    pub igdb_id: Option<u64>,
    pub steam_appid: Option<u64>,
    pub search: Option<String>,
}

/// One candidate from `GET /api/v1/metadata/search?q=`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetadataCandidate {
    pub source: MetadataSource,
    pub title: String,
    pub igdb_id: Option<u64>,
    pub steam_appid: Option<u64>,
    pub release_year: Option<i32>,
    pub cover_url: Option<String>,
}

/// Save revision metadata (`GET /api/v1/games/{id}/saves/latest` and history).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveRevision {
    pub game_id: String,
    pub revision_id: String,
    pub parent_rev: Option<String>,
    pub device_id: String,
    pub device_name: Option<String>,
    /// Unix seconds (UTC).
    pub created_at: i64,
    /// Compressed bundle size.
    pub size_bytes: u64,
    /// Uncompressed content size.
    pub content_size: u64,
    pub file_count: u64,
}

/// Response to `PUT /api/v1/games/{id}/saves`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveUploadResponse {
    /// `created` (new revision stored), `unchanged` (already head), or `restored`
    /// (revision existed in history and became head again).
    pub status: String,
    pub revision: SaveRevision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WishlistStatus {
    Wanted,
    Downloading,
    Available,
}

impl WishlistStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            WishlistStatus::Wanted => "wanted",
            WishlistStatus::Downloading => "downloading",
            WishlistStatus::Available => "available",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "wanted" => Some(Self::Wanted),
            "downloading" => Some(Self::Downloading),
            "available" => Some(Self::Available),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WishlistItem {
    pub id: i64,
    pub title: String,
    pub igdb_id: Option<u64>,
    pub steam_appid: Option<u64>,
    pub platform: Option<String>,
    pub status: WishlistStatus,
    /// Library game that fulfilled this item, once available.
    pub game_id: Option<String>,
    pub notes: Option<String>,
    /// GOG product id, when added from the Discover page or a GOG link.
    #[serde(default)]
    pub gog_id: Option<u64>,
    /// Portrait cover image URL (remote) for display.
    #[serde(default)]
    pub cover_url: Option<String>,
    /// Store page URL the item was added from.
    #[serde(default)]
    pub store_url: Option<String>,
    /// What the acquisition tool is doing for this item right now (searching, 43 %...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<AcquisitionProgress>,
    /// Expected size of the game, once looked up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<GameSize>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Where an acquisition tool (Questarr through its bridge, for example) is with a game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcquisitionStage {
    /// Looking for a release.
    Searching,
    /// Releases were found but none could be picked automatically; the tool needs a person.
    NeedsAttention,
    /// Nothing found yet; the tool keeps looking on its schedule.
    NotFound,
    Queued,
    Downloading,
    Paused,
    /// Download finished, being checked, unpacked or moved into the library.
    Importing,
    /// A newer version of a library game exists (the tool only notifies).
    UpdateAvailable,
    Failed,
}

impl AcquisitionStage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Searching => "searching",
            Self::NeedsAttention => "needs_attention",
            Self::NotFound => "not_found",
            Self::Queued => "queued",
            Self::Downloading => "downloading",
            Self::Paused => "paused",
            Self::Importing => "importing",
            Self::UpdateAvailable => "update_available",
            Self::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "searching" => Self::Searching,
            "needs_attention" => Self::NeedsAttention,
            "not_found" => Self::NotFound,
            "queued" => Self::Queued,
            "downloading" => Self::Downloading,
            "paused" => Self::Paused,
            "importing" => Self::Importing,
            "update_available" => Self::UpdateAvailable,
            "failed" => Self::Failed,
            _ => return None,
        })
    }
}

/// `PUT /api/v1/wishlist/{id}/progress` and `PUT /api/v1/games/{id}/progress` body, and how
/// clients see it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcquisitionProgress {
    pub stage: AcquisitionStage,
    /// 0-100, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eta_secs: Option<u64>,
    /// Short human text: the release name, "3 results, pick one in Questarr", an error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Who reported it (`questarr`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Set by the server.
    #[serde(default)]
    pub updated_at: i64,
}

/// `PUT /api/v1/webhooks/{name}`: register (or replace) a receiver at runtime.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookRegistration {
    pub url: String,
    /// Event names; empty = all events.
    #[serde(default)]
    pub events: Vec<String>,
    /// HMAC-SHA256 secret for `x-plume-signature`.
    #[serde(default)]
    pub secret: Option<String>,
}

/// `GET /api/v1/webhooks` entry. Secrets are never returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookInfo {
    /// `None` for receivers from `plume.toml`.
    pub name: Option<String>,
    pub url: String,
    pub events: Vec<String>,
    pub has_secret: bool,
    /// `config` (plume.toml) or `api`.
    pub source: String,
}

/// `POST /api/v1/save-only-games`: keep the saves of a game installed some other way. Its id
/// comes from the title, like a library folder's; the ids help match metadata and save paths.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NewSaveOnlyGame {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_appid: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub igdb_id: Option<u64>,
}

/// `POST /api/v1/wishlist`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NewWishlistItem {
    pub title: String,
    #[serde(default)]
    pub igdb_id: Option<u64>,
    #[serde(default)]
    pub steam_appid: Option<u64>,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub gog_id: Option<u64>,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub store_url: Option<String>,
}

/// `PATCH /api/v1/wishlist/{id}` — all fields optional.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WishlistPatch {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub status: Option<WishlistStatus>,
    #[serde(default)]
    pub game_id: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

/// Response to `POST /api/v1/library/scan`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ScanReport {
    pub added: Vec<String>,
    pub updated: Vec<String>,
    pub removed: Vec<String>,
    pub unchanged: usize,
    /// Wishlist item ids flipped to `available` by this scan.
    pub wishlist_fulfilled: Vec<i64>,
    /// Per-game errors (`slug: message`), e.g. invalid `plume.toml`.
    pub errors: Vec<String>,
    pub duration_ms: u64,
    /// Games whose folder is still changing (an import copying into it) or just went missing:
    /// left as they were, and looked at again once they settle.
    #[serde(default)]
    pub settling: Vec<String>,
    /// Save-only games a library game took over under another id (same store id or title):
    /// `[old id, game id]`. Their saves, play time and achievements moved to the game.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub adopted: Vec<[String; 2]>,
}

/// Body POSTed to webhook URLs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WebhookPayload {
    pub event: String,
    /// Unix seconds.
    pub timestamp: i64,
    pub data: serde_json::Value,
}

/// Webhook event names.
pub mod events {
    pub const WISHLIST_ADDED: &str = "wishlist.added";
    pub const WISHLIST_REMOVED: &str = "wishlist.removed";
    pub const WISHLIST_UPDATED: &str = "wishlist.updated";
    pub const LIBRARY_GAME_ADDED: &str = "library.game_added";
    pub const LIBRARY_GAME_UPDATED: &str = "library.game_updated";
    pub const LIBRARY_GAME_REMOVED: &str = "library.game_removed";
    pub const SAVE_UPLOADED: &str = "save.uploaded";
    pub const METADATA_UPDATED: &str = "metadata.updated";
    /// A play session was uploaded (`game_id`, `device_name`, `secs`, `total_secs`).
    pub const PLAYTIME_SESSION: &str = "playtime.session";
    /// Achievements were unlocked for the first time (`game_id`, `keys`, `names`).
    pub const ACHIEVEMENT_UNLOCKED: &str = "achievement.unlocked";
    /// A game's archive or installer could not be unpacked (`game_id`, `title`, `status`,
    /// `message`, `library_paths`): `status` is `unsupported` (no way to unpack it) or `failed`.
    pub const LIBRARY_UNPACK_FAILED: &str = "library.unpack_failed";
    pub const ALL: &[&str] = &[
        WISHLIST_ADDED,
        WISHLIST_REMOVED,
        WISHLIST_UPDATED,
        LIBRARY_GAME_ADDED,
        LIBRARY_GAME_UPDATED,
        LIBRARY_GAME_REMOVED,
        SAVE_UPLOADED,
        METADATA_UPDATED,
        PLAYTIME_SESSION,
        ACHIEVEMENT_UNLOCKED,
        LIBRARY_UNPACK_FAILED,
    ];
}

// ---------------------------------------------------------------------------------------
// Devices (manage installs on your other devices)
// ---------------------------------------------------------------------------------------

/// Seconds after the last heartbeat during which a device counts as online.
pub const DEVICE_ONLINE_SECS: i64 = 90;

/// Operating system of a device. Separate from [`Platform`] (which describes game builds)
/// because a device can be an Android phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DevicePlatform {
    Windows,
    Linux,
    Macos,
    Android,
}

impl DevicePlatform {
    /// The platform this code was compiled for.
    pub fn current() -> Self {
        if cfg!(target_os = "android") {
            DevicePlatform::Android
        } else {
            match Platform::current() {
                Platform::Windows => DevicePlatform::Windows,
                Platform::Linux => DevicePlatform::Linux,
                Platform::Macos => DevicePlatform::Macos,
            }
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            DevicePlatform::Windows => "windows",
            DevicePlatform::Linux => "linux",
            DevicePlatform::Macos => "macos",
            DevicePlatform::Android => "android",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "windows" => Some(Self::Windows),
            "linux" => Some(Self::Linux),
            "macos" => Some(Self::Macos),
            "android" => Some(Self::Android),
            _ => None,
        }
    }
}

/// A game installed on a device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledGame {
    pub game_id: String,
    pub manifest_hash: String,
    pub size_bytes: u64,
}

/// `PUT /api/v1/devices/{device_id}` — a device's heartbeat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceReport {
    pub name: String,
    pub platform: DevicePlatform,
    /// The device's owner opted in to remote installs and uninstalls.
    pub accepts_commands: bool,
    #[serde(default)]
    pub installed: Vec<InstalledGame>,
    /// Free space where games are installed, when known.
    #[serde(default)]
    pub free_bytes: Option<u64>,
}

/// A device known to the server (`GET /api/v1/devices`, heartbeat response).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub platform: DevicePlatform,
    pub accepts_commands: bool,
    pub installed: Vec<InstalledGame>,
    pub free_bytes: Option<u64>,
    /// Unix seconds of the last heartbeat or command update.
    pub last_seen_at: i64,
    /// Seen within [`DEVICE_ONLINE_SECS`].
    pub online: bool,
    /// Pending and running commands plus the most recent finished ones, oldest first.
    pub commands: Vec<DeviceCommand>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CommandAction {
    Install,
    Uninstall,
}

impl CommandAction {
    pub fn as_str(self) -> &'static str {
        match self {
            CommandAction::Install => "install",
            CommandAction::Uninstall => "uninstall",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "install" => Some(Self::Install),
            "uninstall" => Some(Self::Uninstall),
            _ => None,
        }
    }

    pub fn opposite(self) -> Self {
        match self {
            CommandAction::Install => CommandAction::Uninstall,
            CommandAction::Uninstall => CommandAction::Install,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CommandStatus {
    Pending,
    Running,
    Done,
    Failed,
    Cancelled,
}

impl CommandStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            CommandStatus::Pending => "pending",
            CommandStatus::Running => "running",
            CommandStatus::Done => "done",
            CommandStatus::Failed => "failed",
            CommandStatus::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(Self::Pending),
            "running" => Some(Self::Running),
            "done" => Some(Self::Done),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    /// Done, failed and cancelled commands never change again.
    pub fn is_finished(self) -> bool {
        matches!(
            self,
            CommandStatus::Done | CommandStatus::Failed | CommandStatus::Cancelled
        )
    }

    /// Whether the device may move a command from `self` to `next`. A device claims a
    /// pending command (`running`) before it acts on it, so a command cancelled in the
    /// meantime is never executed. `running` -> `running` updates progress.
    pub fn can_become(self, next: CommandStatus) -> bool {
        use CommandStatus::*;
        matches!(
            (self, next),
            (Pending, Running | Failed | Cancelled)
                | (Running, Running | Done | Failed | Cancelled)
        )
    }
}

/// An install or uninstall queued for a device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceCommand {
    pub id: i64,
    pub device_id: String,
    pub action: CommandAction,
    pub game_id: String,
    pub status: CommandStatus,
    /// Result or error reported by the device.
    pub message: Option<String>,
    /// 0..=1 while running.
    pub progress: Option<f64>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// `POST /api/v1/devices/{id}/commands`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewDeviceCommand {
    pub action: CommandAction,
    pub game_id: String,
}

/// `PATCH /api/v1/devices/{id}/commands/{cmd_id}` — sent by the device executing it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceCommandPatch {
    pub status: CommandStatus,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub progress: Option<f64>,
}

// ---------------------------------------------------------------------------------------
// Discover (store browsing for games you don't own)
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreLink {
    /// `gog`, `steam` or `igdb`.
    pub store: String,
    pub url: String,
}

/// A game on the Discover page. `key` is `<provider>:<id>` (`gog:1207658924`,
/// `steam:504230`, `igdb:1234`) and is URL-safe.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DiscoverItem {
    pub key: String,
    pub title: String,
    /// Portrait 3:4 cover.
    #[serde(default)]
    pub cover_url: Option<String>,
    /// Landscape capsule (~460x215).
    #[serde(default)]
    pub header_url: Option<String>,
    /// Wide background.
    #[serde(default)]
    pub hero_url: Option<String>,
    /// ISO date `YYYY-MM-DD` when known.
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub release_year: Option<i32>,
    #[serde(default)]
    pub coming_soon: bool,
    #[serde(default)]
    pub genres: Vec<String>,
    /// 0-100.
    #[serde(default)]
    pub rating: Option<f32>,
    /// Sold DRM-free (GOG).
    #[serde(default)]
    pub drm_free: bool,
    /// `windows`, `linux`, `macos`.
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default)]
    pub stores: Vec<StoreLink>,
    #[serde(default)]
    pub igdb_id: Option<u64>,
    #[serde(default)]
    pub steam_appid: Option<u64>,
    #[serde(default)]
    pub gog_id: Option<u64>,
    /// Library game id if you already own it.
    #[serde(default)]
    pub owned_game_id: Option<String>,
    /// The library game this item stands for, owned or only its saves kept: Discover shows
    /// that game's art, summary and rating, so a game looks the same everywhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_game_id: Option<String>,
    /// Wishlist item id if it is on your wishlist.
    #[serde(default)]
    pub wishlist_id: Option<i64>,
    /// Why it is recommended ("Because you play Undertale"); only in "Recommended for you".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Your feedback on it, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<DiscoverFeedbackKind>,
    /// Expected size. A store page looks it up; lists only carry sizes already known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<GameSize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SectionLayout {
    /// Large rotating spotlight.
    Hero,
    /// Horizontal row of covers.
    Shelf,
    /// Row of landscape capsules (deals, new releases).
    Capsules,
}

/// Feedback on a Discover item, the taste signal besides the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoverFeedbackKind {
    /// Hidden from Discover; its genres count against the taste profile.
    NotInterested,
    /// Its genres count towards the taste profile.
    MoreLikeThis,
}

impl DiscoverFeedbackKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotInterested => "not_interested",
            Self::MoreLikeThis => "more_like_this",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "not_interested" => Some(Self::NotInterested),
            "more_like_this" => Some(Self::MoreLikeThis),
            _ => None,
        }
    }
}

/// Body of `PUT /api/v1/discover/items/{key}/feedback`. `title` and `genres` describe the
/// item (as the client shows it), so the signal does not depend on the store cache.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiscoverFeedbackRequest {
    pub kind: DiscoverFeedbackKind,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub genres: Vec<String>,
}

/// One stored feedback (`GET /api/v1/discover/feedback`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiscoverFeedback {
    pub key: String,
    pub kind: DiscoverFeedbackKind,
    pub title: String,
    pub genres: Vec<String>,
    pub created_at: i64,
}

/// Parameters for `GET /api/v1/discover/browse` (query string).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BrowseQuery {
    /// Category id from [`DiscoverCategory::id`].
    pub category: Option<String>,
    /// `trending` (default), `new`, `upcoming`, `rating`, `title`. Plume never shows prices:
    /// store links exist only for reference.
    pub sort: Option<String>,
    pub q: Option<String>,
    /// 1-based.
    pub page: Option<u32>,
    pub drm_free_only: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiscoverSection {
    pub id: String,
    pub title: String,
    pub layout: SectionLayout,
    pub items: Vec<DiscoverItem>,
    /// Query that opens the full list ("See all").
    #[serde(default)]
    pub browse: Option<BrowseQuery>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoverCategory {
    pub id: String,
    pub name: String,
    /// `genre`, `tag` or `feature`.
    pub kind: String,
}

/// `GET /api/v1/discover` — the store front page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiscoverHome {
    pub sections: Vec<DiscoverSection>,
    pub categories: Vec<DiscoverCategory>,
    /// Providers that contributed (`gog`, `steam`, `igdb`).
    pub providers: Vec<String>,
    pub generated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrowsePage {
    pub items: Vec<DiscoverItem>,
    pub page: u32,
    pub total_pages: Option<u32>,
    pub total_results: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoLink {
    pub thumbnail: Option<String>,
    /// Directly playable URL (mp4/webm) when available.
    pub url: Option<String>,
    /// External page (e.g. YouTube) when no direct URL exists.
    pub page_url: Option<String>,
}

/// `GET /api/v1/discover/items/{key}` — a store page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiscoverDetail {
    pub item: DiscoverItem,
    /// Plain text (HTML stripped), paragraphs separated by blank lines.
    pub description: Option<String>,
    #[serde(default)]
    pub developers: Vec<String>,
    #[serde(default)]
    pub publishers: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default)]
    pub screenshots: Vec<String>,
    #[serde(default)]
    pub videos: Vec<VideoLink>,
    #[serde(default)]
    pub similar: Vec<DiscoverItem>,
    /// ProtonDB and Steam Deck ratings, for Steam items.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linux_compat: Option<LinuxCompat>,
}

/// What [`GameSize::bytes`] measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SizeKind {
    /// Files on disk, from Steam's depots.
    Installed,
    /// The installer's size on GOG; the installed game is usually larger.
    Download,
    /// The disk space the store page asks for: rounded, often generous.
    Stated,
}

impl SizeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Installed => "installed",
            Self::Download => "download",
            Self::Stated => "stated",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "installed" => Some(Self::Installed),
            "download" => Some(Self::Download),
            "stated" => Some(Self::Stated),
            _ => None,
        }
    }
}

/// How big a game is, looked up by its Steam or GOG id before anything is downloaded. Counts
/// the Windows build in English, without DLC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameSize {
    pub kind: SizeKind,
    pub bytes: u64,
    /// Compressed download from Steam, with `installed` sizes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_bytes: Option<u64>,
    /// Installed size of all DLC together, not part of `bytes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dlc_bytes: Option<u64>,
    /// Unix seconds of the lookup.
    pub checked_at: i64,
}

/// How well a game runs on Linux / Steam Deck: ProtonDB's community tier and Valve's Deck
/// review, looked up by Steam app id.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LinuxCompat {
    pub steam_appid: u64,
    /// ProtonDB tier: `native`, `platinum`, `gold`, `silver`, `bronze`, `borked`, or `pending`
    /// (no reports yet). `None` while not looked up.
    #[serde(default)]
    pub proton_tier: Option<String>,
    /// Tier of recent reports, when it differs in trend.
    #[serde(default)]
    pub proton_trending: Option<String>,
    #[serde(default)]
    pub proton_confidence: Option<String>,
    #[serde(default)]
    pub proton_reports: Option<u32>,
    /// Steam Deck: `verified`, `playable`, `unsupported` or `unknown`.
    #[serde(default)]
    pub deck_status: Option<String>,
    /// What Valve's review flagged ("Controller glyphs do not match the Deck"...).
    #[serde(default)]
    pub deck_notes: Vec<String>,
    /// Unix seconds of the last lookup.
    pub checked_at: i64,
}
