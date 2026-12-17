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

## 4. Round 2: zero-config saves, metadata/art, controller mode

New shared types live in `plume_core::api` (`GameArt`, `ART_KINDS`, `GameMetadata`,
`MetadataSource`, `SavePathSet`, `SavePathSource`, `DetectedSavePaths`,
`MetadataMatchRequest`, `MetadataCandidate`, event `metadata.updated`) and
`plume_core::savepath::{effective_templates, PathContext::templatize}`. `GameInfo` gained
`art`, `metadata`, `save_paths` (`has_cover` stays, = `art.cover`).

### 4.1 Save paths need no user work
Priority: `plume.toml [saves]` (`source: manifest`) → Ludusavi match (`ludusavi`) →
client-detected (`detected`) → none.

* **Server owns the Ludusavi manifest.** Downloads
  `https://raw.githubusercontent.com/mtkennerly/ludusavi-manifest/master/data/manifest.yaml`
  (~18 MB, ~53k entries) to `<data_dir>/ludusavi/manifest.yaml` on startup if missing and then
  every `ludusavi_refresh_hours` (default 168) using `If-None-Match` (ETag). Parse on a
  blocking thread into a compact in-memory index (title, normalized title, steam ids incl.
  `id.steamExtra`, installDir names → files). Config: `[ludusavi] enabled = true,
  url = "...", refresh_hours = 168`. If download fails, keep using the cached copy; if none,
  log a warning and continue (no Ludusavi matches).
* **Matching** (per game, during scan and after manifest refresh): `plume.toml saves.ludusavi`
  name → `steam_appid` (from plume.toml or fetched metadata) → normalized title (plume.toml
  title, then metadata title) → normalized slug vs normalized `installDir` keys. Templates are
  split per platform with `plume_core::savepath::ludusavi_templates` (include_config per
  plume.toml). Entries with no `save`-tagged files don't count as a match.
* **Detected paths:** `POST /api/v1/games/{id}/save-paths/detected` (`DetectedSavePaths`)
  stores templates per (game, platform) in a table, replacing previous ones for that platform;
  only used when there's no manifest/Ludusavi set for that platform. 204 on success, 400 for
  templates that don't start with a known placeholder (`<base>`, `<home>`, `<win*>`, `<xdg*>`)
  or contain `..`.
* `GameInfo.save_paths` carries the effective set (per platform, merged: a Ludusavi set
  might have Windows paths only while Linux paths come from detection — `source` reports the
  Windows source if present, else Linux, else macOS).

### 4.2 Client save detection (fallback)
When the effective templates for the run mode are empty, `play` snapshots candidate roots
before launch, diffs after exit, and derives save roots:
* Candidate roots — Proton: `<prefix>/drive_c/users/steamuser/{AppData/Roaming,AppData/Local,
  AppData/LocalLow,Documents,Saved Games}`, `<prefix>/drive_c/ProgramData`, install dir.
  Native Linux: `$XDG_DATA_HOME`, `$XDG_CONFIG_HOME`, `~/` (depth-limited to 4, skipping
  `.cache`, `.steam`, `.local/share/Steam`, `.var`, plume's own dirs), install dir. Windows:
  `%APPDATA%`, `%LOCALAPPDATA%`, `%USERPROFILE%\AppData\LocalLow`, `Documents`,
  `Saved Games`, install dir.
* Ignore: Wine/Proton internals (`drive_c/windows`, `Temp`, `Microsoft`, `.wine` registries
  `*.reg`), logs (`*.log`, `logs/`), caches (`cache`, `Cache`, `shadercache`, `GPUCache`,
  `DXCache`, `NVIDIA`, `D3DSCache`, `CrashDumps`, `crashes`), files > 256 MiB, and anything
  inside the install dir that is part of the game manifest.
* Group changed files by their directory under the candidate root at depth ≤ 2 below the
  known folder (e.g. `<winAppData>/Publisher/Game`), templatize with
  `PathContext::templatize`, report to the server, cache in state, and immediately use them
  for the post-exit upload. If nothing plausible changed, report nothing.

### 4.3 Metadata & art (server)
Config `[metadata]`: `enabled = true`, `igdb_client_id`, `igdb_client_secret` (Twitch app
credentials; env `PLUME_IGDB_CLIENT_ID` / `PLUME_IGDB_CLIENT_SECRET`), `steam = true`,
`refresh_days = 30`, plus test overrides `igdb_base_url`, `twitch_token_url`,
`steam_store_base_url`, `steam_cdn_base_url`.
* Providers: **IGDB** when credentials are set (OAuth client-credentials token from
  `https://id.twitch.tv/oauth2/token`, cached until expiry; `POST https://api.igdb.com/v4/games`
  with Apicalypse body; by id, by Steam id via `external_games`, or by `search`; cover from
  `https://images.igdb.com/igdb/image/upload/t_cover_big_2x/<image_id>.jpg`, hero from first
  artwork/screenshot `t_1080p`), and **Steam** (keyless):
  `https://store.steampowered.com/api/storesearch/?term=<title>&cc=us&l=en` to find an appid,
  `https://store.steampowered.com/api/appdetails?appids=<id>&l=en` for details, art from
  `https://shared.steamstatic.com/store_item_assets/steam/apps/<id>/library_600x900_2x.jpg`
  (cover), `library_hero.jpg` (hero), `logo.png` (logo), `header.jpg` (header).
* Order: IGDB (if configured) then Steam to fill gaps (art especially). Matching uses
  plume.toml ids first, then the Ludusavi Steam id, then title search; accept a title search
  hit only when `normalize_title` equal, or a strong similarity (e.g. normalized Levenshtein
  ≥ 0.85 or the query is a prefix match of a single result).
* Runs in a background task after scans (never blocks a scan), bounded concurrency 2, small
  delay between requests; failures are logged and retried at next refresh. Results stored in
  DB; art downloaded to `<data_dir>/art/<game_id>/<kind>.<ext>`. Local
  `.plume/{cover,hero,logo,header}.*` files always win over downloaded art.
* `GameInfo.meta` empty fields (description, developer, publisher, release_year, genres,
  igdb_id, steam_appid) are filled from metadata; `title` stays plume.toml title, else the
  metadata title, else title-from-slug.
* Routes: `GET /api/v1/games/{id}/art/{kind}` (image, `Cache-Control: max-age=86400`, 404 if
  none; `/cover` keeps working), `GET /api/v1/metadata/search?q=` →
  `Vec<MetadataCandidate>`, `POST /api/v1/games/{id}/metadata/match`
  (`MetadataMatchRequest`; pins and refetches synchronously → `GameInfo`),
  `POST /api/v1/games/{id}/metadata/refresh` → `GameInfo`. Fires `metadata.updated`.

### 4.4 Client facade additions
```rust
impl Plume {
    pub async fn art(&self, id: &str, kind: &str) -> Result<Option<(String, Vec<u8>)>>;
    pub async fn metadata_search(&self, q: &str) -> Result<Vec<MetadataCandidate>>;
    pub async fn metadata_match(&self, id: &str, req: MetadataMatchRequest) -> Result<GameInfo>;
    pub async fn metadata_refresh(&self, id: &str) -> Result<GameInfo>;
    /// Effective save templates + where they came from, for the current run mode.
    pub async fn save_paths(&self, id: &str) -> Result<SavePathReport>;
    pub fn steam_status(&self) -> SteamStatus;
    pub async fn steam_add_shortcuts(&self, ids: &[String], launcher: SteamLauncher) -> Result<Vec<SteamShortcutResult>>;
    pub async fn steam_remove_shortcuts(&self, ids: &[String]) -> Result<usize>;
}
pub struct SavePathReport { pub game_id: String, pub source: SavePathSource,
    pub platform: Platform, pub templates: Vec<String>, pub roots: Vec<PathBuf> }
pub struct SteamStatus { pub steam_root: Option<PathBuf>, pub users: Vec<String>, pub running: bool }
pub enum SteamLauncher { Desktop { exe: PathBuf }, Cli { exe: PathBuf } }
   // Desktop => target "<exe>" with launch options `--play <id>`;
   // Cli => "<exe>" with `play <id> --yes`
pub struct SteamShortcutResult { pub game_id: String, pub app_id: u32, pub user: String,
    pub art_written: Vec<String> }
```
`SyncUi::on_status` is also called with `"Running"` right after the game process starts.
Steam shortcuts: find Steam root (`~/.steam/steam`, `~/.local/share/Steam`,
`~/.var/app/com.valvesoftware.Steam/.local/share/Steam`, Windows registry-free default
`C:\Program Files (x86)\Steam`), each `userdata/<id>/config/shortcuts.vdf` (binary VDF —
read, upsert entries tagged `plume:<game_id>` in the `tags` map, write atomically with a
`.bak`), app id = CRC32(exe + appname) | 0x80000000 (the Steam convention), grid art copied to
`userdata/<id>/config/grid/` as `<appid>p.jpg` (cover), `<appid>_hero.jpg`, `<appid>_logo.png`,
`<appid>.jpg` (header). Warn that Steam must be restarted.

### 4.5 Controller / SteamOS mode (desktop)
* "Big Picture" UI mode in the desktop app: auto when `SteamDeck=1`, `SteamOS=1`,
  `XDG_CURRENT_DESKTOP=gamescope` or `--big-picture`; toggle in settings and with F11/Select.
  Fullscreen, 1280×800-first layout, large focusable tiles, hero art background.
* Gamepad API navigation: D-pad/left stick move focus, A = activate, B = back/cancel,
  X = game options, Y = search, LB/RB = switch tabs, Start = menu. Button hint bar. All
  dialogs (conflict/offline) fully controller-operable.
* `plume-desktop --play <id>`: opens directly into a compact controller-friendly "launching"
  screen (art + status), performs sync with dialogs, runs the game, does post-exit sync,
  then exits — this is what Steam shortcuts launch.
* Tauri command `steam_status`, `steam_add_shortcuts(ids)` (uses the desktop exe path),
  `steam_remove_shortcuts(ids)`, `art(id, kind)` data URL, `metadata_search`,
  `metadata_match`, `metadata_refresh`, `save_paths`, `get_launch_args`.
