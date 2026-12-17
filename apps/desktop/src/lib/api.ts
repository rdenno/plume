import { invoke } from "@tauri-apps/api/core";
import type {
  Config, ServerInfo, GameView, SaveRevision, WishlistItem, NewWishlistItem,
  ScanReport, ConflictChoice, PlayReport, SyncOutcome,
} from "./types";

export const api = {
  getConfig: () => invoke<Config>("get_config"),
  saveConfig: (config: Config) => invoke<ServerInfo>("save_config", { config }),
  testConnection: (config: Config) => invoke<ServerInfo>("test_connection", { config }),
  serverInfo: () => invoke<ServerInfo>("server_info"),
  listGames: () => invoke<GameView[]>("list_games"),
  game: (id: string) => invoke<GameView>("game", { id }),
  install: (id: string) => invoke<void>("install", { id }),
  verify: (id: string) => invoke<void>("verify", { id }),
  uninstall: (id: string, removePrefix: boolean) => invoke<void>("uninstall", { id, removePrefix }),
  play: (id: string, skipSync = false) => invoke<PlayReport>("play", { id, skipSync }),
  syncSaves: (id: string) => invoke<SyncOutcome>("sync_saves", { id }),
  saveHistory: (id: string) => invoke<SaveRevision[]>("save_history", { id }),
  cover: (id: string) => invoke<string | null>("cover", { id }),
  wishlist: () => invoke<WishlistItem[]>("wishlist"),
  wishlistAdd: (item: NewWishlistItem) => invoke<WishlistItem>("wishlist_add", { item }),
  wishlistRemove: (id: number) => invoke<void>("wishlist_remove", { id }),
  scanLibrary: () => invoke<ScanReport>("scan_library"),
  resolveSyncPrompt: (requestId: string, choice: ConflictChoice | "launch" | "abort") =>
    invoke<void>("resolve_sync_prompt", { requestId, choice }),
};

export function errMsg(e: unknown): string {
  return typeof e === "string" ? e : e instanceof Error ? e.message : JSON.stringify(e);
}
