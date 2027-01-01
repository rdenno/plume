export interface Config {
  server_url: string;
  token: string | null;
  device_id: string;
  device_name: string;
  library_dir: string;
  prefixes_dir: string;
  data_dir: string;
  umu_run: string;
  default_proton: string | null;
  ludusavi_manifest: string | null;
  download_concurrency: number;
  /** Opt in to installs and uninstalls queued from other devices. */
  remote_manage: boolean;
  /** Answer the GOG Galaxy SDK locally to capture achievements of GOG builds. */
  galaxy_stand_in?: boolean;
  galaxy_peer_url?: string;
  /** Android: preferred app for Windows games (`null`/absent = automatic). */
  android_compat_app?: string | null;
  /** Android: Winlator container games start in. */
  winlator_container: number;
  /** How the desktop app updates itself. Changed through `api.appUpdateSetMode`. */
  app_updates?: AppUpdates;
  /** Desktop: closing the window keeps Plume running in the tray. */
  run_in_tray?: boolean;
  /** Desktop: sync saves in the background while Plume runs. */
  auto_sync_saves?: boolean;
}

/** What a background save-sync pass did (`auto-sync` event). */
export type AutoSyncEvent =
  | { kind: "uploaded" | "downloaded"; game_id: string; title: string; revision: string }
  | { kind: "conflict"; game_id: string; title: string }
  | { kind: "newer_elsewhere"; game_id: string; title: string; device_name: string | null; saved_at: number }
  | { kind: "failed"; game_id: string; title: string; message: string };

/** Desktop self-update: download in the background, ask first, or never check. */
export type AppUpdates = "auto" | "ask" | "off";

/** The desktop updater's state (`app-update` event). */
export interface AppUpdateState {
  /** False in development builds, on Android and until update signing is set up. */
  enabled: boolean;
  disabled_reason: string | null;
  mode: AppUpdates;
  current_version: string;
  phase: "idle" | "checking" | "available" | "downloading" | "ready" | "installing" | "error";
  /** `silent`: replaced without questions; `elevated`: a .deb/.rpm, asks for the admin
   *  password; `manual`: not an installed bundle, download by hand. */
  install_kind: "silent" | "elevated" | "manual";
  /** The newer version; null with phase `available` = download it from `release_url`. */
  version: string | null;
  notes: string | null;
  release_url: string | null;
  downloaded: number;
  total: number | null;
  /** Unix seconds. */
  last_check: number | null;
  last_result: string | null;
}

export interface ServerInfo {
  name: string;
  version: string;
  api_version: string;
  auth_required: boolean;
}

export interface SaveRevision {
  game_id: string;
  revision_id: string;
  parent_rev: string | null;
  device_id: string;
  device_name: string | null;
  created_at: number;
  size_bytes: number;
  content_size: number;
  file_count: number;
}

export interface GameMeta {
  title?: string | null;
  version?: string | null;
  description?: string | null;
  developer?: string | null;
  publisher?: string | null;
  release_year?: number | null;
  genres?: string[];
  igdb_id?: number | null;
  steam_appid?: number | null;
  launch?: Partial<Record<Platform, LaunchTarget | null>>;
}

export type Platform = "windows" | "linux" | "macos";
export interface LaunchTarget {
  exe: string;
  args?: string[];
  working_dir?: string | null;
}
export type LaunchSource = "manifest" | "pinned" | "gog" | "ludusavi" | "detected" | "none";
export type LaunchSources = Record<Platform, LaunchSource>;
export interface LaunchCandidate {
  platform: Platform;
  exe: string;
  args: string[];
  working_dir: string | null;
  source: LaunchSource;
  score: number;
  reason: string;
}
export interface LaunchPin {
  platform: Platform;
  exe: string;
  args?: string[];
  working_dir?: string | null;
}
export type SourceKind = "directory" | "archive" | "installer";
export type UnpackStatus = "ready" | "pending" | "unpacking" | "failed" | "unsupported";
export interface GameSource {
  kind: SourceKind;
  files: string[];
  status: UnpackStatus;
  message: string | null;
  /** Only while `unpacking`. */
  progress?: UnpackProgress | null;
}
export interface UnpackProgress {
  phase: "unpacking" | "installing";
  /** 0-99; null when the final size is not known. */
  percent: number | null;
  /** `bytes_total` is the store's size of the game, not read from the source. */
  estimated: boolean;
  bytes_done: number;
  bytes_total: number | null;
}

export interface GameArt {
  cover: boolean;
  hero: boolean;
  logo: boolean;
  header: boolean;
  screenshots: string[];
  /** Changes when the game's art does (a picked image, a metadata refetch). */
  rev?: number;
}
export type ArtKind = "cover" | "hero" | "logo" | "header";

/** An image offered for a game's art of one kind. */
export interface ArtOption {
  url: string;
  /** The image picked for the game now. */
  chosen: boolean;
}

export type MetadataSource = "igdb" | "steam" | "manual";

export interface GameMetadata {
  source: MetadataSource;
  title: string;
  igdb_id?: number | null;
  steam_appid?: number | null;
  summary?: string | null;
  genres: string[];
  developers: string[];
  publishers: string[];
  release_year?: number | null;
  /** 0-100 */
  rating?: number | null;
  website?: string | null;
  fetched_at: number;
}

export type SavePathSource = "manifest" | "ludusavi" | "detected" | "none";
export interface SavePathSet {
  source: SavePathSource;
  ludusavi_name?: string | null;
  windows: string[];
  linux: string[];
  macos: string[];
}
export interface SavePathReport {
  game_id: string;
  source: SavePathSource;
  platform: string;
  templates: string[];
  roots: string[];
}

export interface MetadataCandidate {
  source: MetadataSource;
  title: string;
  igdb_id: number | null;
  steam_appid: number | null;
  release_year: number | null;
  cover_url: string | null;
}
export interface MetadataMatchRequest {
  igdb_id?: number | null;
  steam_appid?: number | null;
  search?: string | null;
}

export interface SteamStatus {
  steam_root: string | null;
  users: string[];
  running: boolean;
}
export interface SteamShortcutResult {
  game_id: string;
  app_id: number;
  user: string;
  art_written: string[];
}

export interface LaunchArgs {
  big_picture: boolean;
  /** `--big-picture` was passed explicitly (overrides the stored preference). */
  forced: boolean;
  play: string | null;
}

export interface GameInfo {
  id: string;
  title: string;
  version: string | null;
  total_size: number;
  file_count: number;
  manifest_hash: string;
  has_cover: boolean;
  art?: GameArt;
  platforms: string[];
  meta: GameMeta;
  metadata?: GameMetadata | null;
  save_paths?: SavePathSet;
  launch_sources?: Partial<LaunchSources>;
  source?: GameSource;
  latest_save: SaveRevision | null;
  updated_at: number;
  playtime?: PlaytimeSummary;
  achievements?: AchievementSummary;
  /** An update on its way, reported by the acquisition tool. */
  acquisition?: AcquisitionProgress | null;
  linux_compat?: LinuxCompat | null;
  /** Installed outside Plume (on Steam, say): Plume keeps only its saves. */
  save_only?: boolean;
  /** Ids of save-only games this game took over. */
  adopted_from?: string[];
  /** A save-only game's expected size on disk, from its store. */
  expected_size?: GameSize | null;
  /** Its files were last updated from the server's dashboard. */
  file_update?: FileUpdate | null;
}

export type PlayPlatform = "windows" | "linux" | "macos" | "proton";

/** A game's files updated from the server's dashboard (`GameInfo.file_update`). */
export interface FileUpdate {
  at: number;
  version_from?: string | null;
  version_to?: string | null;
  /** The previous files are still kept on the server and no one marked it as tested:
   *  devices install it only when asked. */
  trial: boolean;
  backup_until?: number | null;
}

export interface NowPlaying {
  session_id: string;
  device_id: string;
  device_name: string | null;
  platform: PlayPlatform;
  started_at: number;
  secs: number;
  heartbeat_at: number;
}

/** Play time across all devices (`GameInfo.playtime`). */
export interface PlaytimeSummary {
  total_secs: number;
  last_two_weeks_secs: number;
  last_played_at: number | null;
  sessions: number;
  now_playing: NowPlaying[];
}

export interface PlaySession {
  id: string;
  device_id: string;
  device_name: string | null;
  platform: PlayPlatform;
  started_at: number;
  ended_at: number;
  secs: number;
}

export interface DevicePlaytime {
  device_id: string;
  device_name: string | null;
  total_secs: number;
  last_played_at: number | null;
}

export interface Playtime extends PlaytimeSummary {
  by_device: DevicePlaytime[];
  by_platform: Record<string, number>;
  recent: PlaySession[];
}

export type AchievementSdk = "none" | "goldberg" | "galaxy" | "steam" | "epic";
export type SchemaOrigin = "override" | "library" | "client" | "steam";

export interface AchievementSummary {
  sdk: AchievementSdk;
  total: number;
  unlocked: number;
  schema_origin: SchemaOrigin | null;
  last_unlocked_at: number | null;
}

export interface AchievementDef {
  key: string;
  name: string;
  description: string;
  hidden: boolean;
  icon: string | null;
  icon_locked: string | null;
  global_percent: number | null;
}

export interface StatDef {
  key: string;
  kind: "int" | "float" | "avg_rate";
  default: number;
  min: number | null;
  max: number | null;
  increment_only: boolean;
}

export interface AchievementSchema {
  origin: SchemaOrigin;
  achievements: AchievementDef[];
  stats: StatDef[];
}

export interface AchievementState {
  unlocks: { key: string; unlocked_at: number }[];
  stats: { key: string; value: number; updated_at: number }[];
}

export interface GameAchievements {
  sdk: AchievementSdk;
  schema: AchievementSchema | null;
  state: AchievementState;
}

/** `achievement-unlocked` event: unlocked while the game runs. */
export interface AchievementNotice {
  game_id: string;
  key: string;
  name: string;
  description: string;
  unlocked_at: number;
  unlocked: number;
  total: number;
}

export interface InstallRecord {
  game_id: string;
  title: string;
  install_dir: string;
  version: string | null;
  manifest_hash: string;
  installed_at: number;
  size_bytes: number;
  last_synced_rev: string | null;
  last_synced_at: number | null;
  pending_upload: boolean;
  last_played_at: number | null;
  playtime_secs: number;
}

export interface GameView {
  info: GameInfo;
  install: InstallRecord | null;
  update_available: boolean;
  pending_upload: boolean;
  /** Installed here, but deleted from the server: it can only be uninstalled. */
  removed_from_server?: boolean;
  /** A save-only game this device synced: its sync state. */
  save_sync?: SaveSyncRecord | null;
}

/** This device's sync state of a save-only game. */
export interface SaveSyncRecord {
  game_id: string;
  title: string;
  last_synced_rev: string | null;
  last_synced_at: number | null;
  pending_upload: boolean;
}

export interface NewSaveOnlyGame {
  title: string;
  steam_appid?: number | null;
  igdb_id?: number | null;
}

export type InstallPhase = "planning" | "downloading" | "finalizing" | "done";

/** An install running in this app (`active_installs`). */
export interface ActiveInstall {
  game_id: string;
  title: string;
  verify: boolean;
  progress: InstallProgress | null;
}

/** An install starting or ending, also one this page did not start (a resumed one). */
export interface InstallStateEvent {
  game_id: string;
  title: string;
  verify: boolean;
  state: "started" | "done" | "failed";
  message: string | null;
}

export interface InstallProgress {
  game_id: string;
  phase: InstallPhase;
  current_file: string | null;
  bytes_done: number;
  bytes_total: number;
  files_done: number;
  files_total: number;
}

export interface SaveSide {
  revision: string;
  device_name: string | null;
  modified_at: number | null;
  size_bytes: number;
  file_count: number;
}

export interface ConflictInfo {
  game_id: string;
  title: string;
  local: SaveSide;
  cloud: SaveSide;
  /** When this device last synced (the upload time of the save it last had), if known. */
  last_synced_at?: number | null;
  /** Cloud saves made since this device last synced, newest first: progress the local saves
   *  do not have, however recent they look. */
  since_sync?: SaveRevision[];
}

export type ConflictChoice = "keep_local" | "use_cloud" | "cancel";

export interface ConflictEvent {
  request_id: string;
  conflict: ConflictInfo;
}
export interface OfflineEvent {
  request_id: string;
  game_id: string;
  title: string;
}
export interface SyncStatusEvent {
  game_id: string;
  message: string;
}

export type SyncOutcome =
  | { outcome: "up_to_date" }
  | { outcome: "pulled"; revision: string }
  | { outcome: "pushed"; revision: string }
  | { outcome: "kept_local"; revision: string }
  | { outcome: "used_cloud"; revision: string }
  | { outcome: "offline" }
  | { outcome: "cancelled" }
  | { outcome: "pending_upload" }
  | { outcome: "no_save_paths" };

export interface PlayReport {
  game_id: string;
  pre_sync: SyncOutcome;
  command: string[];
  exit_code: number | null;
  played_secs: number;
  post_sync: SyncOutcome | null;
  achievements_unlocked?: string[];
  /** Android: what was started in another app. */
  handoff?: string;
}

/** Whether this device can read a game's saves. */
export type SaveReach = "reachable" | "sandboxed" | "none";

export interface AndroidStatus {
  storage_access: boolean;
  can_install_packages: boolean;
  library_dir: string;
  apps: { id: string; name: string; installed: boolean; direct: boolean }[];
  runtime: RuntimeStatus;
}

/** The Windows runtime built into the Android app (Winlator). */
export interface RuntimeStatus {
  supported: boolean;
  unsupported_reason: string | null;
  /** Setting up in the background. */
  preparing: boolean;
  ready: boolean;
  /** `download`, `verify`, `unpack`, `system` or `container`. */
  stage: string;
  done: number;
  total: number;
  /** Why the last setup failed. */
  error: string | null;
  running: boolean;
}

export type WishlistStatus = "wanted" | "downloading" | "available";

export interface WishlistItem {
  id: number;
  title: string;
  igdb_id: number | null;
  steam_appid: number | null;
  platform: string | null;
  status: WishlistStatus;
  game_id: string | null;
  notes: string | null;
  gog_id?: number | null;
  cover_url?: string | null;
  store_url?: string | null;
  /** What the acquisition tool (Questarr) is doing for it. */
  progress?: AcquisitionProgress | null;
  /** Expected size, once the server looked it up. */
  size?: GameSize | null;
  created_at: number;
  updated_at: number;
}

export type AcquisitionStage =
  | "searching"
  | "needs_attention"
  | "not_found"
  | "queued"
  | "downloading"
  | "paused"
  | "importing"
  | "update_available"
  | "failed";

export interface AcquisitionProgress {
  stage: AcquisitionStage;
  percent?: number | null;
  eta_secs?: number | null;
  detail?: string | null;
  source?: string | null;
  updated_at: number;
}

export interface NewWishlistItem {
  title: string;
  igdb_id?: number | null;
  steam_appid?: number | null;
  platform?: string | null;
  notes?: string | null;
  gog_id?: number | null;
  cover_url?: string | null;
  store_url?: string | null;
}

export interface ScanReport {
  added: string[];
  updated: string[];
  removed: string[];
  unchanged: number;
  wishlist_fulfilled: number[];
  errors: string[];
  duration_ms: number;
}

/** Transient per-game UI activity state. */
export type Activity =
  | { kind: "installing"; progress: InstallProgress | null; verify: boolean }
  | { kind: "syncing"; message: string }
  | { kind: "running" };

// ---- Discover -------------------------------------------------------------------------------

export interface StoreLink {
  /** `gog`, `steam` or `igdb`. */
  store: string;
  url: string;
}
export type DiscoverFeedbackKind = "not_interested" | "more_like_this";

export interface DiscoverFeedback {
  key: string;
  kind: DiscoverFeedbackKind;
  title: string;
  genres: string[];
  created_at: number;
}

export interface DiscoverItem {
  /** `<provider>:<id>`, e.g. `gog:1207658924`. */
  key: string;
  title: string;
  cover_url?: string | null;
  header_url?: string | null;
  hero_url?: string | null;
  release_date?: string | null;
  release_year?: number | null;
  coming_soon?: boolean;
  genres?: string[];
  /** 0-100 */
  rating?: number | null;
  drm_free?: boolean;
  platforms?: string[];
  stores?: StoreLink[];
  igdb_id?: number | null;
  steam_appid?: number | null;
  gog_id?: number | null;
  owned_game_id?: string | null;
  /** The library game this is (owned, or only its saves kept): Discover shows its art and info. */
  library_game_id?: string | null;
  wishlist_id?: number | null;
  /** Why it is recommended ("Because you play Undertale"); only in "Recommended for you". */
  reason?: string | null;
  /** Your Discover feedback on it. */
  feedback?: DiscoverFeedbackKind | null;
  /** Expected size; in lists only when already known. */
  size?: GameSize | null;
}

/** How big a game is before it is downloaded (Windows, English, without DLC). */
export interface GameSize {
  /** `installed`: Steam's files on disk; `download`: GOG's installer; `stated`: the store page's requirement. */
  kind: "installed" | "download" | "stated";
  bytes: number;
  download_bytes?: number | null;
  /** All DLC together, not part of `bytes`. */
  dlc_bytes?: number | null;
  checked_at: number;
}
export type SectionLayout = "hero" | "shelf" | "capsules";
export interface BrowseQuery {
  category?: string | null;
  /** trending | new | upcoming | rating | title */
  sort?: string | null;
  q?: string | null;
  page?: number | null;
  drm_free_only?: boolean | null;
}
export interface DiscoverSection {
  id: string;
  title: string;
  layout: SectionLayout;
  items: DiscoverItem[];
  browse?: BrowseQuery | null;
}
export interface DiscoverCategory {
  id: string;
  name: string;
  /** `genre`, `tag` or `feature` */
  kind: string;
}
export interface DiscoverHome {
  sections: DiscoverSection[];
  categories: DiscoverCategory[];
  providers: string[];
  generated_at: number;
}
export interface BrowsePage {
  items: DiscoverItem[];
  page: number;
  total_pages: number | null;
  total_results: number | null;
}
export interface VideoLink {
  thumbnail: string | null;
  url: string | null;
  page_url: string | null;
}
export interface DiscoverDetail {
  item: DiscoverItem;
  description: string | null;
  developers?: string[];
  publishers?: string[];
  tags?: string[];
  features?: string[];
  screenshots?: string[];
  videos?: VideoLink[];
  similar?: DiscoverItem[];
  linux_compat?: LinuxCompat | null;
}

/** ProtonDB tier and Steam Deck review, by Steam app id. */
export interface LinuxCompat {
  steam_appid: number;
  proton_tier?: string | null;
  proton_trending?: string | null;
  proton_confidence?: string | null;
  proton_reports?: number | null;
  deck_status?: "verified" | "playable" | "unsupported" | "unknown" | null;
  deck_notes?: string[];
  checked_at: number;
}

// ---- Devices --------------------------------------------------------------------------------

export type DevicePlatform = Platform | "android";
export type CommandAction = "install" | "uninstall";
export type CommandStatus = "pending" | "running" | "done" | "failed" | "cancelled";
export interface DeviceCommand {
  id: number;
  device_id: string;
  action: CommandAction;
  game_id: string;
  status: CommandStatus;
  message: string | null;
  /** 0..1 while running. */
  progress: number | null;
  created_at: number;
  updated_at: number;
}
export interface InstalledGame {
  game_id: string;
  manifest_hash: string;
  size_bytes: number;
}
export interface Device {
  id: string;
  name: string;
  platform: DevicePlatform;
  accepts_commands: boolean;
  installed: InstalledGame[];
  free_bytes: number | null;
  last_seen_at: number;
  online: boolean;
  commands: DeviceCommand[];
}
