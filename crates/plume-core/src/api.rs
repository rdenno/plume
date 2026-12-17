//! HTTP API (`/api/v1`) request/response types shared by server and client.

use serde::{Deserialize, Serialize};

use crate::meta::GameMeta;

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
    /// Unix seconds of last (re)scan that changed this game.
    pub updated_at: i64,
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
    pub created_at: i64,
    pub updated_at: i64,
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
    pub const ALL: &[&str] = &[
        WISHLIST_ADDED,
        WISHLIST_REMOVED,
        WISHLIST_UPDATED,
        LIBRARY_GAME_ADDED,
        LIBRARY_GAME_UPDATED,
        LIBRARY_GAME_REMOVED,
        SAVE_UPLOADED,
    ];
}
