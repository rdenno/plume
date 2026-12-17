# Plume internal contracts

This file pins the interfaces between crates so they can be developed in parallel.
`plume-core` (crates/plume-core) is the source of truth for shared types — read it.

## 1. Server (`plume-server`, binary `plume-server`, lib + bin)

### Configuration
CLI flags (clap, each with env var) override the TOML file:

| Flag | Env | Default |
| --- | --- | --- |
| `--config <file>` | `PLUME_CONFIG` | none |
| `--bind <addr>` | `PLUME_BIND` | `0.0.0.0:7878` |
| `--library <dir>` | `PLUME_LIBRARY` | `./games` |
| `--data-dir <dir>` | `PLUME_DATA_DIR` | `./data` |
| `--token <t>` (repeatable) | `PLUME_TOKENS` (comma separated) | none (auth disabled, warn) |

```toml
bind = "0.0.0.0:7878"
library_dir = "/games"
data_dir = "/data"            # plume.db + saves/<game_id>/<rev>.tar.zst
tokens = ["change-me"]
scan_interval_secs = 300      # 0 disables periodic rescans
max_save_bytes = 536870912    # max uncompressed save content per upload
save_retention = 50           # revisions kept per game (head always kept)

[[webhooks]]
url = "http://questarr-bridge:8080/plume"
events = ["wishlist.added", "wishlist.removed"]   # empty/omitted = all events
secret = "hmac-secret"                            # optional, X-Plume-Signature: sha256=<hex>
```

### Library layout
`<library_dir>/<slug>/` — slug must satisfy `plume_core::meta::is_valid_slug` (other dirs are
skipped with a warning). Optional `<slug>/plume.toml` (`plume_core::meta::GameMeta`) and
`<slug>/.plume/cover.{png,jpg,jpeg,webp}`. Both are excluded from manifests. Scans are
incremental (rehash only files whose size/mtime changed).

### HTTP API (`/api/v1`)
Auth: `Authorization: Bearer <token>` (or `?token=`) on every route except `GET /api/v1/info`
and the dashboard `GET /`. Errors are JSON `plume_core::api::ApiError` with `code` one of
`unauthorized`, `not_found`, `no_saves`, `bad_request`, `revision_mismatch`, `conflict`,
`payload_too_large`, `internal`.

| Method | Path | Notes |
| --- | --- | --- |
| GET | `/api/v1/info` | `ServerInfo` |
| GET | `/api/v1/games` | `Vec<GameInfo>` sorted by title |
| GET | `/api/v1/games/{id}` | `GameInfo` |
| GET | `/api/v1/games/{id}/manifest` | `GameManifest` |
| GET | `/api/v1/games/{id}/files/{*path}` | raw file, supports `Range`/`If-Range`, path must be in manifest |
| GET | `/api/v1/games/{id}/cover` | image or 404 |
| GET | `/api/v1/games/{id}/saves` | `Vec<SaveRevision>` newest first |
| GET | `/api/v1/games/{id}/saves/latest` | `SaveRevision`, or 404 `no_saves` |
| GET | `/api/v1/games/{id}/saves/{rev}` | bundle bytes, `application/zstd` |
| PUT | `/api/v1/games/{id}/saves` | body = bundle; headers below; `SaveUploadResponse` |
| GET | `/api/v1/wishlist` | `Vec<WishlistItem>` |
| POST | `/api/v1/wishlist` | `NewWishlistItem` → 201 `WishlistItem`, fires `wishlist.added` |
| PATCH | `/api/v1/wishlist/{id}` | `WishlistPatch` → `WishlistItem`, fires `wishlist.updated` |
| DELETE | `/api/v1/wishlist/{id}` | 204, fires `wishlist.removed` |
| POST | `/api/v1/library/scan` | runs a scan synchronously → `ScanReport` |

Save upload (`PUT .../saves`) headers: `x-plume-parent-rev` (absent/empty = none),
`x-plume-revision` (client-computed rev; optional), `x-plume-device-id` (required),
`x-plume-device-name`, `x-plume-force: true`. Server algorithm:
1. `plume_core::bundle::inspect_bundle(body, max_save_bytes)` → 400 `bad_request` if invalid;
   400 `revision_mismatch` if `x-plume-revision` given and differs.
2. If revision == current head → 200 `status: "unchanged"`.
3. Unless force: parent must equal current head (both none counts) else 409 `conflict` with
   `head` set.
4. If the revision already exists in this game's history → it becomes head (`restored`, 200),
   else store blob + row (`created`, 201). Prune beyond `save_retention` (never the head).
   Fire `save.uploaded`.

Scan: new dir → `library.game_added`; changed manifest → `library.game_updated`; dir gone →
`library.game_removed`. Wishlist items in `wanted`/`downloading` are flipped to `available`
(with `game_id`) when a game matches by `igdb_id`, `steam_appid`, slug, or
`plume_core::meta::normalize_title(title)`.

Webhooks: POST JSON `WebhookPayload`, headers `x-plume-event`, optional `x-plume-signature`,
fire-and-forget with 3 retries/backoff, 10 s timeout.

## 2. Client library (`plume-client`, lib `plume_client` + bin `plume`)

Client config file: `dirs::config_dir()/plume/config.toml`; data: `dirs::data_dir()/plume/`
(`games/<id>/`, `prefixes/<id>/`, `save-backups/<id>/`, `state.json`).

Public facade (all returned types `Serialize + Deserialize + Clone + Debug`):

```rust
pub struct Config {
    pub server_url: String,              // e.g. "http://192.168.1.10:7878"
    pub token: Option<String>,
    pub device_id: String,               // generated UUID on first run
    pub device_name: String,             // defaults to hostname
    pub library_dir: PathBuf,            // where games are installed
    pub prefixes_dir: PathBuf,           // Wine/Proton prefixes
    pub data_dir: PathBuf,               // state.json, save-backups/
    pub umu_run: String,                 // "umu-run"
    pub default_proton: Option<String>,  // PROTONPATH override, default "GE-Proton"
    pub ludusavi_manifest: Option<PathBuf>,
    pub download_concurrency: usize,     // 4
}
impl Config {
    pub fn default_path() -> PathBuf;
    pub fn load() -> Result<Config>;               // default path, creating defaults if absent
    pub fn load_from(path: &Path) -> Result<Config>;
    pub fn save(&self) -> Result<()>;              // to default path
    pub fn save_to(&self, path: &Path) -> Result<()>;
}

#[derive(Clone)] pub struct Plume { /* Arc inner */ }
impl Plume {
    pub fn new(config: Config) -> Result<Plume>;
    pub fn config(&self) -> Config;
    pub fn set_config(&self, config: Config) -> Result<()>;   // also persists if loaded from disk
    pub async fn server_info(&self) -> Result<ServerInfo>;
    pub async fn list_games(&self) -> Result<Vec<GameView>>;
    pub async fn game(&self, id: &str) -> Result<GameView>;
    pub async fn install(&self, id: &str, progress: Arc<dyn ProgressSink>) -> Result<InstallReport>;
    pub async fn verify(&self, id: &str, progress: Arc<dyn ProgressSink>) -> Result<InstallReport>;
    pub async fn uninstall(&self, id: &str, remove_prefix: bool) -> Result<()>;
    pub async fn sync_saves(&self, id: &str, ui: Arc<dyn SyncUi>) -> Result<SyncOutcome>;
    pub async fn play(&self, id: &str, ui: Arc<dyn SyncUi>, opts: PlayOptions) -> Result<PlayReport>;
    pub async fn save_history(&self, id: &str) -> Result<Vec<SaveRevision>>;
    pub async fn cover(&self, id: &str) -> Result<Option<(String, Vec<u8>)>>; // (content-type, bytes)
    pub async fn wishlist(&self) -> Result<Vec<WishlistItem>>;
    pub async fn wishlist_add(&self, item: NewWishlistItem) -> Result<WishlistItem>;
    pub async fn wishlist_remove(&self, id: i64) -> Result<()>;
    pub async fn scan_library(&self) -> Result<ScanReport>;
    pub fn installed(&self) -> Vec<InstallRecord>;
}

pub struct GameView { pub info: GameInfo, pub install: Option<InstallRecord>,
                      pub update_available: bool, pub pending_upload: bool }
pub struct InstallRecord { pub game_id: String, pub title: String, pub install_dir: PathBuf,
    pub version: Option<String>, pub manifest_hash: String, pub installed_at: i64,
    pub size_bytes: u64, pub last_synced_rev: Option<String>, pub last_synced_at: Option<i64>,
    pub pending_upload: bool, pub last_played_at: Option<i64>, pub playtime_secs: u64 }

pub trait ProgressSink: Send + Sync { fn on_progress(&self, p: &InstallProgress); }
pub struct InstallProgress { pub game_id: String, pub phase: InstallPhase,
    pub current_file: Option<String>, pub bytes_done: u64, pub bytes_total: u64,
    pub files_done: usize, pub files_total: usize }
pub enum InstallPhase { Planning, Downloading, Finalizing, Done }   // serde snake_case
pub struct InstallReport { pub game_id: String, pub downloaded_files: usize,
    pub downloaded_bytes: u64, pub removed_files: usize, pub up_to_date_files: usize }

#[async_trait::async_trait]
pub trait SyncUi: Send + Sync {
    async fn confirm_offline(&self, game_id: &str, title: &str) -> bool;
    async fn resolve_conflict(&self, conflict: &ConflictInfo) -> ConflictChoice; // plume_core::sync
    fn on_status(&self, _game_id: &str, _message: &str) {}
}
pub struct ConflictInfo { pub game_id: String, pub title: String,
    pub local: SaveSide, pub cloud: SaveSide }
pub struct SaveSide { pub revision: String, pub device_name: Option<String>,
    pub modified_at: Option<i64>, pub size_bytes: u64, pub file_count: u64 }

pub enum SyncOutcome {   // serde tag = "outcome", snake_case
    UpToDate, Pulled { revision: String }, Pushed { revision: String },
    KeptLocal { revision: String }, UsedCloud { revision: String },
    Offline, Cancelled, PendingUpload, NoSavePaths }
pub struct PlayOptions { pub skip_sync: bool, pub dry_run: bool }
pub struct PlayReport { pub game_id: String, pub pre_sync: SyncOutcome,
    pub command: Vec<String>, pub exit_code: Option<i32>, pub played_secs: u64,
    pub post_sync: Option<SyncOutcome> }

pub enum Error { ... }  // thiserror; `pub type Result<T> = std::result::Result<T, Error>`
```

`play` returns `Cancelled` pre-sync (and does not launch) when the user cancels the offline
or conflict dialog.

## 3. CLI (`plume`)
`plume login <url> [--token T] [--device-name N]`, `plume config show`,
`plume config set <key> <value>`, `plume games`, `plume info <id>`, `plume install <id>`,
`plume verify <id>`, `plume uninstall <id> [--prefix]`, `plume play <id> [--skip-sync] [--dry-run]`,
`plume sync <id>`, `plume saves <id>`, `plume status`, `plume wishlist [list]`,
`plume wishlist add <title> [--igdb N] [--steam N] [--platform P]`, `plume wishlist rm <id>`,
`plume scan`. Global `--config <file>`, `--yes` (non-interactive: offline=launch, conflict=abort).
