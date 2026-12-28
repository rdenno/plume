import { invoke } from "@tauri-apps/api/core";
import type {
  ActiveInstall, Config, ServerInfo, GameView, SaveRevision, WishlistItem, NewWishlistItem, NewSaveOnlyGame,
  ScanReport, ConflictChoice, PlayReport, SyncOutcome, ArtKind, GameInfo, MetadataCandidate,
  MetadataMatchRequest, SavePathReport, SteamStatus, SteamShortcutResult, LaunchArgs,
  AndroidStatus, RuntimeStatus, SaveReach, BrowsePage, BrowseQuery, DiscoverCategory, DiscoverDetail, DiscoverHome, LaunchCandidate, LaunchPin, Platform,
  CommandAction, Device, DeviceCommand, AppUpdateState, AppUpdates,
  Playtime, GameAchievements, DiscoverFeedback, DiscoverFeedbackKind, ArtOption } from "./types";

export const api = {
  platformInfo: () => invoke<{ android: boolean }>("platform_info"),
  saveReach: (id: string) => invoke<SaveReach>("save_reach", { id }),
  androidStatus: () => invoke<AndroidStatus>("android_status"),
  androidRequestStorage: () => invoke<void>("android_request_storage"),
  androidRequestInstallPermission: () => invoke<void>("android_request_install_permission"),
  androidPrepareRuntime: () => invoke<RuntimeStatus>("android_prepare_runtime"),
  androidOpenRuntimeSettings: () => invoke<void>("android_open_runtime_settings"),
  androidSendRuntimeLog: () => invoke<string>("android_send_runtime_log"),
  getConfig: () => invoke<Config>("get_config"),
  saveConfig: (config: Config) => invoke<ServerInfo>("save_config", { config }),
  testConnection: (config: Config) => invoke<ServerInfo>("test_connection", { config }),
  serverInfo: () => invoke<ServerInfo>("server_info"),
  listGames: () => invoke<GameView[]>("list_games"),
  game: (id: string) => invoke<GameView>("game", { id }),
  install: (id: string) => invoke<void>("install", { id }),
  verify: (id: string) => invoke<void>("verify", { id }),
  activeInstalls: () => invoke<ActiveInstall[]>("active_installs"),
  uninstall: (id: string, removePrefix: boolean) => invoke<void>("uninstall", { id, removePrefix }),
  play: (id: string, skipSync = false) => invoke<PlayReport>("play", { id, skipSync }),
  syncSaves: (id: string) => invoke<SyncOutcome>("sync_saves", { id }),
  saveHistory: (id: string) => invoke<SaveRevision[]>("save_history", { id }),
  restoreSave: (id: string, revision: string) => invoke<SaveRevision>("restore_save", { id, revision }),
  art: (id: string, kind: ArtKind, rev = 0) => invoke<string | null>("art", { id, kind, rev }),
  artOptions: (id: string, kind: ArtKind) => invoke<ArtOption[]>("art_options", { id, kind }),
  artChoose: (id: string, kind: ArtKind, url: string) => invoke<GameInfo>("art_choose", { id, kind, url }),
  artUpload: (id: string, kind: ArtKind, data: string) => invoke<GameInfo>("art_upload", { id, kind, data }),
  artReset: (id: string, kind: ArtKind) => invoke<GameInfo>("art_reset", { id, kind }),
  playtime: (id: string) => invoke<Playtime>("playtime", { id }),
  achievements: (id: string) => invoke<GameAchievements>("achievements", { id }),
  achievementIcon: (id: string, key: string, locked: boolean) =>
    invoke<string | null>("achievement_icon", { id, key, locked }),
  metadataSearch: (q: string) => invoke<MetadataCandidate[]>("metadata_search", { q }),
  metadataMatch: (id: string, req: MetadataMatchRequest) => invoke<GameInfo>("metadata_match", { id, req }),
  metadataRefresh: (id: string) => invoke<GameInfo>("metadata_refresh", { id }),
  savePaths: (id: string) => invoke<SavePathReport>("save_paths", { id }),
  steamStatus: () => invoke<SteamStatus>("steam_status"),
  steamAddShortcuts: (ids: string[]) => invoke<SteamShortcutResult[]>("steam_add_shortcuts", { ids }),
  steamRemoveShortcuts: (ids: string[]) => invoke<number>("steam_remove_shortcuts", { ids }),
  getLaunchArgs: () => invoke<LaunchArgs>("get_launch_args"),
  exitApp: () => invoke<void>("exit_app"),
  wishlist: () => invoke<WishlistItem[]>("wishlist"),
  wishlistAdd: (item: NewWishlistItem) => invoke<WishlistItem>("wishlist_add", { item }),
  wishlistRemove: (id: number) => invoke<void>("wishlist_remove", { id }),
  saveOnlyAdd: (game: NewSaveOnlyGame) => invoke<GameInfo>("save_only_add", { game }),
  saveOnlyRemove: (id: string) => invoke<void>("save_only_remove", { id }),
  discoverHome: () => invoke<DiscoverHome>("discover_home"),
  discoverBrowse: (query: BrowseQuery) => invoke<BrowsePage>("discover_browse", { query }),
  discoverCategories: () => invoke<DiscoverCategory[]>("discover_categories"),
  discoverItem: (key: string) => invoke<DiscoverDetail>("discover_item", { key }),
  discoverWishlist: (key: string) => invoke<WishlistItem>("discover_wishlist", { key }),
  discoverFeedbackSet: (key: string, request: { kind: DiscoverFeedbackKind; title: string; genres: string[] }) =>
    invoke<DiscoverFeedback>("discover_feedback_set", { key, request }),
  discoverFeedbackClear: (key: string) => invoke<void>("discover_feedback_clear", { key }),
  launchCandidates: (id: string) => invoke<LaunchCandidate[]>("launch_candidates", { id }),
  pinLaunch: (id: string, pin: LaunchPin) => invoke<GameInfo>("pin_launch", { id, pin }),
  unpinLaunch: (id: string, platform: Platform) => invoke<GameInfo>("unpin_launch", { id, platform }),
  openUrl: (url: string) => invoke<void>("open_url", { url }),
  scanLibrary: () => invoke<ScanReport>("scan_library"),
  devices: () => invoke<Device[]>("devices"),
  sendDeviceCommand: (deviceId: string, action: CommandAction, gameId: string) =>
    invoke<DeviceCommand>("send_device_command", { deviceId, action, gameId }),
  cancelDeviceCommand: (deviceId: string, commandId: number) =>
    invoke<void>("cancel_device_command", { deviceId, commandId }),
  forgetDevice: (id: string) => invoke<void>("forget_device", { id }),
  appUpdateState: () => invoke<AppUpdateState>("app_update_state"),
  appUpdateCheck: () => invoke<AppUpdateState>("app_update_check"),
  /** Downloads if needed, installs and restarts (on Windows the installer takes over). */
  appUpdateInstall: () => invoke<AppUpdateState>("app_update_install"),
  appUpdateSetMode: (mode: AppUpdates) => invoke<AppUpdateState>("app_update_set_mode", { mode }),
  autostartEnabled: () => invoke<boolean>("autostart_enabled"),
  setAutostart: (enabled: boolean) => invoke<boolean>("set_autostart", { enabled }),
  autoSyncStatus: () => invoke<string>("auto_sync_status"),
  autoSyncNow: () => invoke<void>("auto_sync_now"),
  resolveSyncPrompt: (requestId: string, choice: ConflictChoice | "launch" | "abort") =>
    invoke<void>("resolve_sync_prompt", { requestId, choice }),
};

export function errMsg(e: unknown): string {
  return typeof e === "string" ? e : e instanceof Error ? e.message : JSON.stringify(e);
}

/** Opens a URL in the system browser (falls back to `window.open` in the browser preview). */
export async function openExternal(url: string): Promise<void> {
  if (!/^https?:\/\//i.test(url)) return;
  try {
    await api.openUrl(url);
  } catch {
    window.open(url, "_blank", "noopener");
  }
}
