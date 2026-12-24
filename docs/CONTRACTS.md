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
`<library_dir>/<dir>/` — the game's slug is the directory name when it satisfies
`plume_core::meta::is_valid_slug`; any other name is slugified like a loose archive name (§5.3,
e.g. `Kaizen - A Factory Story` → `kaizen-a-factory-story`) and, absent a `plume.toml` title,
gives the default title. A directory with no usable slug, or whose slug another directory already
has (an exact-slug name wins, then the first by name), is skipped with a warning. Optional `<slug>/plume.toml` (`plume_core::meta::GameMeta`) and
`<slug>/.plume/cover.{png,jpg,jpeg,webp}`. Both are excluded from manifests. Scans are
incremental (rehash only files whose size/mtime changed).

### HTTP API (`/api/v1`)
Auth: `Authorization: Bearer <token>` (or `?token=`) on every route except `GET /api/v1/info`
and the dashboard `GET /`. Errors are JSON `plume_core::api::ApiError` with `code` one of
`unauthorized`, `not_found`, `no_saves`, `bad_request`, `revision_mismatch`, `conflict`,
`payload_too_large`, `internal` (later rounds add `not_ready` and `invalid_state`).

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
`library.game_removed` (`{game_id, deleted}`, plus `title` and `library_paths` when `deleted`).
Plain folders are published only after `settle_secs` without changes, and a vanished one is removed
only after `settle_secs` away; an empty or missing library never removes two or more games.
Wishlist items in `wanted`/`downloading` are fulfilled and removed (`wishlist.removed`, the item
as `available` with `game_id`) when a ready game matches through `library_match` (ids first; title
with edition words stripped when no id contradicts it).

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
    pub async fn list_games(&self) -> Result<Vec<GameView>>;  // + installed games the server deleted
    pub async fn game(&self, id: &str) -> Result<GameView>;   // 404 + installed: removed_from_server
    pub async fn install(&self, id: &str, progress: Arc<dyn ProgressSink>) -> Result<InstallReport>;
    pub async fn verify(&self, id: &str, progress: Arc<dyn ProgressSink>) -> Result<InstallReport>;
    pub async fn uninstall(&self, id: &str, remove_prefix: bool) -> Result<()>; // uploads changed saves first, or fails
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
                      pub update_available: bool, pub pending_upload: bool,
                      pub removed_from_server: bool } // installed here, gone from the server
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

## 5. Round 3: launch detection, installer unpacking, Discover

New core types in `plume_core::api`: `LaunchSource`, `LaunchSources`, `LaunchCandidate`,
`LaunchPin`, `SourceKind`, `UnpackStatus`, `GameSource`; `GameInfo.launch_sources`,
`GameInfo.source`; wishlist `gog_id`, `cover_url`, `store_url`; Discover DTOs
(`DiscoverHome`, `DiscoverSection`, `SectionLayout`, `DiscoverItem`, `DiscoverCategory`,
`BrowseQuery`, `BrowsePage`, `DiscoverDetail`, `StoreLink`, `VideoLink`).

### 5.1 Launch detection (pure, in `plume_core::launch_detect`)
```rust
pub struct LudusaviLaunch { pub template: String /* "<base>/Game.exe" */, pub os: Option<String>, pub bit: Option<u8> }
pub struct DetectInput<'a> {
    pub root: &'a Path,              // game root on disk (may read small files: goggame-*.info, start.sh, magic bytes)
    pub files: &'a [FileEntry],      // manifest entries
    pub title: &'a str,
    pub slug: &'a str,
    pub ludusavi: &'a [LudusaviLaunch],
}
pub fn detect_launch(input: &DetectInput) -> DetectedLaunch;
pub struct DetectedLaunch {
    pub launch: LaunchConfig,            // best target per platform (None where nothing plausible)
    pub sources: LaunchSources,
    pub candidates: Vec<LaunchCandidate>, // all, sorted by score desc
    pub gog_id: Option<u64>,             // from goggame-<id>.info
    pub steam_appid: Option<u64>,        // from steam_appid.txt
}
```
Rules (scores are additive, document them in code):
* **GOG**: `goggame-<id>.info` (JSON: `playTasks[]` with `isPrimary`, `type: "FileTask"`,
  `path`, `arguments`, `workingDir`; `category: "game"`) → Windows target, top score.
  GOG Linux layout: `start.sh` at root (or `game/` + `start.sh`) → Linux target.
* **Ludusavi** `launch` entries whose `<base>`-relative path exists in the manifest (prefer
  64-bit, matching os) → next priority.
* **Heuristics**: Windows `.exe` with PE magic `MZ`; Linux ELF (`\x7fELF`) files or `*.x86_64`
  / `*.x86` / `*.sh` with exec bit; macOS `*.app/Contents/MacOS/*`. Penalise/skip: `unins*`,
  `setup*`, `install*`, `*redist*`, `vcredist*`, `vc_redist*`, `dxsetup*`, `dotnet*`,
  `UnityCrashHandler*`, `CrashReport*`, `*crash*`, `*report*`, `*launcher*` (slight penalty
  only — some games need their launcher), `*config*`/`*settings*`, `*server*`, `*editor*`,
  `*benchmark*`, files under `_CommonRedist`, `__redist`, `redist`, `DirectX`, `support`,
  `tools`, `__support`. Reward: normalized filename ≈ normalized title or slug (substring/
  similarity), shallow depth, Unity layout (`X.exe` + `X_Data/`), Unreal layout
  (`Binaries/Win64/*-Win64-Shipping.exe` → prefer the root stub `X.exe` if present), larger
  size, `-Shipping` suffix. 64-bit dirs (`x64`, `Win64`, `bin64`) over 32-bit.
* Working dir defaults to the exe's directory.

### 5.2 Server: launch integration
On scan (after unpacking) compute `detect_launch` (Ludusavi `launch` entries from the index —
extend the index to keep them; `bit`/`os` from `when`). Effective `meta.launch` per platform:
plume.toml → pinned (DB) → detected (GOG/Ludusavi/heuristic). `GameInfo.launch_sources`
reports each. Learned `gog_id`/`steam_appid` feed metadata matching (`steam_appid` into
`meta.steam_appid` when empty) and wishlist fulfilment (`gog_id`).
Routes: `GET /api/v1/games/{id}/launch/candidates` → `Vec<LaunchCandidate>`;
`POST /api/v1/games/{id}/launch` (`LaunchPin`, exe must be in the manifest) → `GameInfo`;
`DELETE /api/v1/games/{id}/launch/{platform}` → `GameInfo`.

### 5.3 Server: unpacking archives and installers
Recognised inputs in the library root:
* a **loose file** `<library>/<Name>.<ext>` → game slug = slugified `Name` (lowercase, `-`,
  strip version/platform noise like `_v1.2.3`, `(GOG)`, `setup_`, `_(64bit)`, gog build
  numbers `_(12345)`), or
* a **directory containing only installer/archive files** (plus optional `plume.toml`,
  `.plume/`) → slug = directory slug (above). Multi-part GOG installers (`setup_x.exe` +
  `setup_x-1.bin`, `-2.bin`) count as one installer.
Formats: `.zip` (zip crate), `.7z` (sevenz-rust), `.tar`, `.tar.gz`/`.tgz`, `.tar.xz`,
`.tar.zst`, `.tar.bz2` (tar + flate2/xz2/zstd/bzip2), `.rar` (external `unrar` or `7z`
if on PATH, else `unsupported`), GOG Windows installer `setup_*.exe` / any Inno Setup exe
(external `innoextract --gog --silent -d <out>`; if the output has a single `app/` dir use
it as root; drop `__redist`, `tmp`, `commonappdata` dirs; else `unsupported` with message
"install innoextract"), GOG Linux installer `*.sh` (MojoSetup: find the embedded zip by
scanning for the last local-file-header/EOCD and open with the zip crate at that offset;
game files under `data/noarch/` → root), other `.exe` installers: try `7z x` (handles NSIS)
if present, else `unsupported`. `.dmg`/`.pkg`: `unsupported`.
Unpacking writes to `<data_dir>/unpacked/<slug>/` (staging dir + atomic rename), records
the source file sizes+mtimes so a changed archive is re-unpacked, runs on a background
worker (one at a time), and the game is listed immediately with `source.status` `pending` /
`unpacking` / `failed` / `unsupported` (manifest/files routes return 409 `not_ready` until
`ready`). Wrap a single top-level directory (archive containing `Game/…`) by using it as
root. Guard against zip-slip/absolute paths/symlinks out of root, and cap total extracted
size (config `max_unpack_bytes`, default 512 GiB). Config `[unpack] enabled = true`,
`dir` (default `<data_dir>/unpacked`), `delete_source_after = false`, tool paths
`innoextract = "innoextract"`, `sevenzip = "7z"`, `unrar = "unrar"`.
While a job runs, `GameSource.progress: Option<UnpackProgress>` (`phase: UnpackPhase`
`unpacking` | `installing`, `percent: Option<u8>` capped at 99, `estimated`, `bytes_done`,
`bytes_total: Option<u64>`) says how far its current step is. The step's directory is measured
every few seconds; the total is the archive's own listing (zip, 7z), the source's size (iso, tar),
or for the game's installer the size its store gives (§5.4), else unknown.
The scanner then treats the unpacked dir as the game root (manifest, files, cover lookup
in the original dir's `.plume/` still works).
Dockerfile: install `innoextract p7zip-full` (and `unrar-free` if available) in runtime.

### 5.4 Server: Discover (`/api/v1/discover…`)
Providers (keyless by default), all base URLs configurable, responses cached in memory +
SQLite with TTL (home 1 h, browse 30 min, detail 24 h, categories 24 h), stale-while-
revalidate, never fail the whole page if one provider errors:
* **GOG catalog** `https://catalog.gog.com/v1/catalog?limit=48&page=N&order=desc:trending|desc:releaseDate|desc:rating|asc:title&productType=in:game,pack&genres=in:<slug>&tags=in:<id>&releaseStatuses=in:upcoming|new-arrival&query=like:<q>&countryCode=US&currencyCode=USD&locale=en-US`
  (fields: `id, slug, title, coverHorizontal, coverVertical, releaseDate (YYYY.MM.DD),
  storeReleaseDate, genres[{name,slug}], tags[{name,slug}], operatingSystems, reviewsRating (0-50), productState,
  developers, publishers, screenshots` with `{formatter}` → replace with `ggvgm_2x` /
  `product_card_v2_mobile_slider_639` etc. — check real responses). `filters.fullGenresList`
  / `fullTagsList` give categories.
  Detail: `https://api.gog.com/v2/games/<id>?locale=en-US` (`_embedded.product`,
  `description`, `_links.boxArtImage`, `_embedded.screenshots`, `videos`) — fall back to
  `https://api.gog.com/products/<id>?expand=description,screenshots,videos`.
* **Steam store** top sellers: `https://store.steampowered.com/search/results/?filter=topsellers&json=1&count=50&category1=998&hidef2p=1&cc=US&l=english`
  (`items[{name, logo}]`, appid parsed from the `logo` URL; games only, no free-to-play).
  `https://store.steampowered.com/api/featuredcategories?cc=us&l=en`
  (`top_sellers`, `new_releases`, `coming_soon` → `items[{id, name,
  large_capsule_image, header_image, windows_available, linux_available, mac_available}]`),
  detail via `appdetails` (reuse the metadata provider), art via steamstatic
  (`library_600x900_2x.jpg`, `library_hero.jpg`, `header.jpg`). Steam search for browse
  `q` via `storesearch`.
* **IGDB** (only when credentials are set): popular (`popularity_primitives`), upcoming,
  by genre.
Home sections (in order, skip sparse): `spotlight` (Hero: GOG trending + Steam top
sellers with hero art), `trending` (GOG trending), `new` (GOG new arrivals ordered by
trending), `top_rated` (GOG `order=desc:rating`, rated only, Capsules), `upcoming`
(GOG upcoming by trending), `top_sellers` (Steam store-search top sellers), then four genre
shelves. Steam's featured `new_releases` / `coming_soon` are chronological and only used
when GOG returns nothing. Pools are cached (`home_pools`, 1 h); `discover::curate` builds each
response from them (see below). De-duplicate across providers by normalized title
(merge ids: an item may have both `gog_id` and `steam_appid`; prefer GOG data, mark
`drm_free`). Annotate every item with `owned_game_id` (library match by gog_id /
steam_appid / igdb_id / normalized title) and `wishlist_id`.

The home page is curated per request from cached, ranked provider pools (48 deep): a game
appears in at most one section (spotlight picks first), the selection rotates daily (each
pool's ranking is jittered by a date-seeded offset, so popular games stay near the top but the
mix changes every day and is stable within a day), games already in the library are left out,
and the four genre shelves are the library's most common genres first (rotating daily without
a library). Shelves with fewer than 4 items are dropped. Adult-only games (GOG `nsfw` /
`hentai` tags) are hidden unless `[discover] hide_adult = false`.
Routes (authenticated): `GET /api/v1/discover` → `DiscoverHome`;
`GET /api/v1/discover/browse?category=&sort=&q=&page=&drm_free_only=` →
`BrowsePage` (GOG-backed; when `q` set also merges Steam search results);
`GET /api/v1/discover/categories` → `Vec<DiscoverCategory>`;
`GET /api/v1/discover/items/{key}` → `DiscoverDetail` (404 unknown);
`POST /api/v1/discover/items/{key}/wishlist` → 201 `WishlistItem` (creates from the item:
title, ids, cover_url, store_url) — idempotent (returns existing).
Config `[discover] enabled = true, country = "US", locale = "en-US",
gog = true, steam = true, gog_catalog_base_url, gog_api_base_url` (+ steam bases reuse).
Wishlist fulfilment also matches `gog_id`.
Expected sizes: `DiscoverItem.size` / `WishlistItem.size: Option<GameSize>` (`kind: SizeKind`
`installed` | `download` | `stated`, `bytes`, `download_bytes`, `dlc_bytes`, `checked_at`), kept in
`game_sizes`. Sources in order: `https://api.steamcmd.net/v1/info/<appid>` (public depots; Windows,
English, DLC apart), the "Storage" line of `appdetails`, then for games without a Steam size
`https://api.gog.com/products/<id>?expand=downloads`. Only the detail route, a background pass over
the wishlist and a running unpack job look sizes up; lists show what is kept. Config `[sizes]
enabled = true, refresh_days = 30` (+ base URLs).

### 5.5 Client facade additions
```rust
impl Plume {
    pub async fn discover_home(&self) -> Result<DiscoverHome>;
    pub async fn discover_browse(&self, q: BrowseQuery) -> Result<BrowsePage>;
    pub async fn discover_categories(&self) -> Result<Vec<DiscoverCategory>>;
    pub async fn discover_item(&self, key: &str) -> Result<DiscoverDetail>;
    pub async fn discover_wishlist(&self, key: &str) -> Result<WishlistItem>;
    pub async fn launch_candidates(&self, id: &str) -> Result<Vec<LaunchCandidate>>;
    pub async fn pin_launch(&self, id: &str, pin: LaunchPin) -> Result<GameInfo>;
    pub async fn unpin_launch(&self, id: &str, platform: Platform) -> Result<GameInfo>;
}
```
`install` on a game whose `source.status != ready` → `Error::NotReady(status, message)`.
CLI: `plume discover [--section ID]`, `plume discover browse [--category C] [--sort S]
[--drm-free] [--page N] [query]`, `plume discover show <key>`,
`plume discover want <key>`, `plume launch <id>` (candidates + current),
`plume launch <id> --pin <exe> [--platform P] [-- args]`, `plume launch <id> --unpin [--platform P]`.
`plume games` shows `source.status` for non-ready games.

## 6. Round 4: managing installs on other devices

Types in `plume_core::api`: `DevicePlatform` (`windows|linux|macos|android`, separate from the
game-build `Platform`), `InstalledGame`, `DeviceReport`, `Device`, `CommandAction`, `CommandStatus`
(`can_become` is the state machine), `DeviceCommand`, `NewDeviceCommand`, `DeviceCommandPatch`,
`DEVICE_ONLINE_SECS` (90). Routes, status codes and transitions: [API.md](API.md#devices-and-remote-installs).
Server tables `devices` and `device_commands` (migration `0006`).

### 6.1 Client

Config key `remote_manage` (bool, default `false`): the opt-in, sent as `accepts_commands`.

```rust
impl Plume {
    pub async fn devices(&self) -> Result<Vec<Device>>;
    pub async fn send_device_command(&self, device_id: &str, action: CommandAction, game_id: &str)
        -> Result<DeviceCommand>;
    pub async fn cancel_device_command(&self, device_id: &str, cmd_id: i64) -> Result<()>;
    pub async fn forget_device(&self, id: &str) -> Result<()>;
    pub fn device_report(&self) -> DeviceReport;
    pub async fn device_sync(&self, progress: Arc<dyn ProgressSink>) -> Result<DeviceSyncReport>;
}
pub struct DeviceSyncReport { pub accepts_commands: bool, pub executed: Vec<DeviceCommand>,
                              pub deferred: usize }
pub trait ProgressSink: Send + Sync {
    fn on_progress(&self, p: &InstallProgress);
    fn on_command(&self, _command: &DeviceCommand) {}   // a remote command started or stopped
}
```

`device_sync` is one pass: heartbeat, then (only with `remote_manage`) claim, execute and report
each open command, heartbeating while it runs. Call it about every 30 s. A busy game's command
stays queued. A command interrupted by an unreachable server stays `running` and is resumed.

Every per-game operation also takes an OS file lock (`<data_dir>/locks/`), so the desktop app, the
CLI and `plume agent` on one machine never work on the same game at once. `state.json` is re-read
before each write for the same reason.

### 6.2 Remote uninstall

Never removes Wine prefixes or save backups. In order:

1. Upload saves changed since the last sync. If that is not possible (conflict, server error), or
   the save location is unknown while an upload is pending, fail the command and remove nothing.
2. Delete only files Plume downloaded whose size and mtime are unchanged, partial downloads and
   directories that became empty. Saves, settings and other files written into the install folder
   stay, and the command message says where.

### 6.3 CLI and desktop

`plume devices [list]`, `plume devices install|uninstall <device> <game>` (device id or name),
`plume devices cancel <device> <command>`, `plume devices forget <device>`,
`plume agent [--interval SECS] [--once]` (loop for headless machines; 5 to 80 s, default 30).

Desktop: Tauri commands `devices`, `send_device_command`, `cancel_device_command`, `forget_device`;
`device_sync` runs every 30 s while the app is open (not in `--play` mode) and emits
`install-progress` and `remote-command` (a `DeviceCommand`).

## 7. Round 5: play time and achievements

Store-agnostic: nothing signs in to GOG, Steam or any other account, and Plume never installs,
downloads or modifies a Steam API library. Shared types live in `plume_core::playtime` and
`plume_core::achievements` (+ `achievements::goldberg`, `achievements::steam`).

### 7.1 Play time
* A session is `PlaySession { id (client UUID), device_id, device_name, platform
  (windows|linux|macos|proton), started_at, ended_at, secs }`. `secs` is measured with a
  monotonic clock (sleep/suspend is not counted), not `ended_at - started_at`.
* The server keeps an append-only log (`play_sessions`, primary key `id`, so uploads are
  idempotent) and derives `PlaytimeSummary { total_secs, last_two_weeks_secs, last_played_at,
  sessions, now_playing }` (embedded in every `GameInfo` as `playtime`) and `Playtime`
  (summary + `by_device`, `by_platform`, `recent` (50)). A session that straddles the two-week
  cutoff counts proportionally.
* "Now playing": the client `PUT`s a `NowPlaying` heartbeat every 60 s; entries older than
  `NOW_PLAYING_STALE_SECS` (180) are not reported. Uploading the session (or `DELETE`) clears it.
* Client: the game runs in its own process group (Linux) and the session lasts until no
  non-helper process of that group is left (launchers that exit early are still timed; Wine/
  Proton helpers such as `wineserver` are ignored). Elsewhere only the direct child is timed.
  `<data_dir>/playtime-active.json` is rewritten every 60 s; a checkpoint left by a Plume that
  died becomes a session at the next start (at most one interval is lost). Finished sessions
  are queued in `state.json` (`pending_sessions`) and uploaded from there, so offline play is
  uploaded later; `GameView` already counts queued sessions.

### 7.2 Achievements model
* `AchievementSdk` (from the file list, `detect_sdk`, stored per game as part of launch
  detection): `goldberg` (a `steam_settings/` folder next to a `steam_api`/`steamclient`
  library) > `galaxy` (`Galaxy.dll`/`Galaxy64.dll`/`libGalaxy*`/`Galaxy.framework`) > `steam`
  > `epic` > `none`. Only `goldberg` and `galaxy` are capturable. A game whose server files
  show `steam` but for which a client uploaded definitions (`origin = client`) is reported as
  `goldberg`.
* `AchievementSchema { origin, achievements: Vec<AchievementDef>, stats: Vec<StatDef> }`.
  Origins, strongest first: `override` (`<game>/.plume/achievements.json` + optional
  `stats.json`, Goldberg format, icons relative to `.plume/`), `library` (`steam_settings/` in
  the server's copy), `client` (`steam_settings/` found in a client's install and uploaded;
  only replaces another `client` schema), `steam` (API names only, from Steam's public global
  percentages; a guess for GOG builds).
* `AchievementState { unlocks: [{key, unlocked_at}], stats: [{key, value, updated_at}] }`.
  `merge_state` is commutative and idempotent: unlocks are a union (earliest known time wins,
  0 = unknown), increment-only stats keep the maximum, other stats the newest `updated_at`.
  Clearing an achievement is therefore local to one device.
* Rarity: with `[achievements] steam_rarity = true` (default) the server fetches
  `ISteamUserStats/GetGlobalAchievementPercentagesForApp/v2` (no key) for capturable games with
  a Steam app id (plume.toml, launch detection or metadata), every `refresh_days` (7), and
  fills `AchievementDef.global_percent`. Failures are retried after a day; old values are kept.

### 7.3 Achievements API
| Method | Path | Notes |
| --- | --- | --- |
| GET | `/api/v1/games/{id}/playtime` | `Playtime` |
| POST | `/api/v1/games/{id}/playtime/sessions` | `Vec<PlaySession>` (≤ 500) → `PlaytimeSummary`; duplicates ignored; fires `playtime.session` per new session |
| PUT | `/api/v1/games/{id}/playtime/now` | `NowPlaying` heartbeat → 204 |
| DELETE | `/api/v1/games/{id}/playtime/now` | clears the heartbeat of `x-plume-device-id` → 204 |
| GET | `/api/v1/games/{id}/achievements` | `GameAchievements { sdk, schema, state }` |
| POST | `/api/v1/games/{id}/achievements` | `AchievementSync { source, state, schema? }` → merged `GameAchievements`; fires `achievement.unlocked` for first unlocks |
| GET | `/api/v1/games/{id}/achievements/{key}/icon[?locked=true]` | icon file from the library, 307 to an icon URL, or 404 |

`GameInfo` gains `playtime: PlaytimeSummary` and `achievements: AchievementSummary { sdk,
total, unlocked, schema_origin, last_unlocked_at }` (both `#[serde(default)]`).
Config: `[achievements] steam_rarity = true, refresh_days = 7, steam_api_base_url`.

### 7.4 Client capture
* Goldberg-style setups are found on disk at each launch (so a setup added after install
  counts), with the emulator's own rules: app id from `steam_settings/steam_appid.txt`, then
  `steam_appid.txt` next to the library or in the install root, then `SteamAppId`/`SteamGameId`;
  save base from `GseSavePath`, `[user::saves] local_save_path` in `steam_settings/configs.*.ini`,
  the original Goldberg's `local_save.txt`, then `%APPDATA%` (inside the prefix under Proton) or
  `$XDG_DATA_HOME`/`~/.local/share`, with `saves_folder_name`, `GSE Saves` or
  `Goldberg SteamEmu Saves`. Without an app id, numeric folders whose keys are all defined are
  used. Before launch, known unlocks are added to the progress file (only defined keys, never
  removing anything); during play it is polled every 3 s; after exit its unlocks (plus the
  definitions) are uploaded. Stats are not read from Goldberg.
* GOG Galaxy builds (Windows builds natively or under Proton, macOS builds): when
  `Config::galaxy_stand_in` (default true) and the server has a schema, the client listens on
  `127.0.0.1:9977` for the session and answers the SDK as a local user: library info (the
  GalaxyPeer directory, `Z:\…` under Proton), auth, achievements (stable 48-bit ids from the
  keys), unlock/clear/delete, stats get/update/delete, time played, game session, webbroker
  subscriptions; leaderboards are answered as absent. The peer is downloaded from
  `Config::galaxy_peer_url` (GOG's public component CDN), SHA-256 checked, rechecked daily. If
  the port is taken (GOG Galaxy running) or the peer is unavailable, the game runs without it.
* Captured progress is merged into `<data_dir>/achievements/<id>.pending.json` and uploaded
  from there; the last server answer is cached in `<id>.json` for offline launches.

### 7.5 Client facade additions
```rust
impl Plume {
    pub async fn flush_pending(&self);   // queued sessions + achievements (list_games calls it)
    pub async fn playtime(&self, id: &str) -> Result<Playtime>;
    pub async fn achievements(&self, id: &str) -> Result<GameAchievements>;
    pub async fn achievement_icon(&self, id: &str, key: &str, locked: bool)
        -> Result<Option<(String, Vec<u8>)>>;
}
trait SyncUi { fn on_achievement(&self, _: &AchievementNotice) {} }  // default no-op
```
`PlayReport.achievements_unlocked: Vec<String>`. CLI: `plume playtime [id]`,
`plume achievements <id> [--all]`; `plume info` shows both. Desktop: Tauri commands
`playtime`, `achievements`, `achievement_icon`; event `achievement-unlocked`.

## 8. Android

The desktop app also builds for Android ([ANDROID.md](ANDROID.md)).

### 8.1 Client additions
```rust
pub struct Config { /* … */
    pub android_compat_app: Option<String>, // id from `android::COMPAT_APPS`; None = automatic
    pub winlator_container: u32,            // 1
}
impl Config { pub fn load_or_create(path: &Path, default: impl FnOnce() -> Config) -> Result<Config>; }
impl Plume {
    pub fn open_or_create(path: impl Into<PathBuf>, default: impl FnOnce() -> Config) -> Result<Plume>;
    pub fn set_sandboxed_saves(&self, on: bool);   // default: true on Android
    pub async fn local_game(&self, id: &str) -> Result<LocalGame>;        // record + meta
    pub async fn save_reach(&self, id: &str) -> Result<SaveReach>;        // reachable|sandboxed|none
    pub async fn has_unsynced_saves(&self, id: &str) -> Result<bool>;
    pub fn mark_played(&self, id: &str) -> Result<()>;
}
```
`plume_client::android` holds the pure parts: runner choice, the compatibility app table, launch
intents, Winlator shortcut files and APK set selection.

### 8.2 Sandboxed saves
Games run inside other apps, so Plume can read only their install folder. A game is synced only
if **every** effective save template is inside `<base>`; otherwise it is not synced at all. A
partial save set must never be uploaded.

### 8.3 Play time and achievements
A handed-off launch never goes through `Plume::play`: no play session, "now playing" heartbeat or
achievement capture happens, and `achievements_unlocked` is empty. The app only records when the
game was last started and hides the `galaxy_stand_in` setting.

### 8.4 Desktop-app commands
`platform_info` → `{android}`; `android_status` → `{storage_access, can_install_packages,
library_dir, apps: [{id, name, installed, direct}]}`; `android_request_storage`;
`android_request_install_permission`; `save_reach(id)` → `"reachable"|"sandboxed"|"none"`. On
Android `play` also returns `handoff: string`, what was started in another app. Kotlin side:
`gen/android/app/src/main/java/dev/plume/launcher/`.

### 8.5 Remote commands on a sandboxed device
On top of section 6: an update, like an uninstall, first uploads changed saves and fails if it
cannot. A downloaded APK is not installed until someone presses Play there, and a remote
uninstall leaves an installed app in place; the command message says both. Commands run only
while the app is open.

### 8.6 First run
Until a server is set (the URL is still the `http://localhost:7878` default), the Android app
shows a setup prompt and sends no requests, the background device sync included.

### 8.7 UI preferences
Kept in the web view's `localStorage`, not in `config.json`: `plume.primary` (`play|manage`, the
start screen and main install button on Android) and `plume.remoteDevice` (last install target).
The Android layout is keyed on `html[data-mobile]`.
