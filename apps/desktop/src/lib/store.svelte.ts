import { listen } from "@tauri-apps/api/event";
import { api, errMsg } from "./api";
import type {
  Activity, Config, ConflictEvent, GameView, InstallProgress, OfflineEvent,
  ServerInfo, SyncStatusEvent, WishlistItem,
} from "./types";

export type Toast = { id: number; kind: "error" | "success" | "info"; text: string };
export type View = "library" | "wishlist" | "settings";

class Store {
  view = $state<View>("library");
  config = $state<Config | null>(null);
  server = $state<ServerInfo | null>(null);
  online = $state<boolean | null>(null);
  games = $state<GameView[]>([]);
  wishlist = $state<WishlistItem[]>([]);
  loading = $state(false);
  selectedId = $state<string | null>(null);
  activity = $state<Record<string, Activity>>({});
  covers = $state<Record<string, string | null>>({});
  toasts = $state<Toast[]>([]);
  conflict = $state<ConflictEvent | null>(null);
  offline = $state<OfflineEvent | null>(null);
  private toastSeq = 0;
  private coverPending = new Set<string>();

  toast(kind: Toast["kind"], text: string) {
    const id = ++this.toastSeq;
    this.toasts.push({ id, kind, text });
    setTimeout(() => this.dismiss(id), kind === "error" ? 8000 : 4000);
  }
  dismiss(id: number) {
    this.toasts = this.toasts.filter((t) => t.id !== id);
  }
  fail(e: unknown) {
    this.toast("error", errMsg(e));
  }

  get selected(): GameView | null {
    return this.games.find((g) => g.info.id === this.selectedId) ?? null;
  }

  needsSetup(): boolean {
    return !this.config || !this.config.server_url;
  }

  async init() {
    await listen<InstallProgress>("install-progress", (e) => {
      const p = e.payload;
      const cur = this.activity[p.game_id];
      if (cur?.kind === "installing") this.activity[p.game_id] = { ...cur, progress: p };
    });
    await listen<ConflictEvent>("sync-conflict", (e) => (this.conflict = e.payload));
    await listen<OfflineEvent>("sync-offline", (e) => (this.offline = e.payload));
    await listen<SyncStatusEvent>("sync-status", (e) => {
      const { game_id, message } = e.payload;
      const cur = this.activity[game_id];
      if (cur && cur.kind !== "installing") this.activity[game_id] = { kind: "syncing", message };
    });
    try {
      this.config = await api.getConfig();
    } catch (e) {
      this.fail(e);
    }
    if (this.needsSetup()) {
      this.view = "settings";
    } else {
      await this.refresh();
    }
  }

  async refresh() {
    this.loading = true;
    try {
      this.server = await api.serverInfo();
      this.online = true;
    } catch (e) {
      this.online = false;
      this.server = null;
      this.fail(e);
    }
    try {
      this.games = await api.listGames();
      if (this.selectedId && !this.selected) this.selectedId = null;
    } catch (e) {
      this.fail(e);
    } finally {
      this.loading = false;
    }
  }

  async reloadGame(id: string) {
    try {
      const g = await api.game(id);
      const i = this.games.findIndex((x) => x.info.id === id);
      if (i >= 0) this.games[i] = g;
      else this.games.push(g);
    } catch (e) {
      this.fail(e);
    }
  }

  async loadWishlist() {
    try {
      this.wishlist = await api.wishlist();
    } catch (e) {
      this.fail(e);
    }
  }

  async ensureCover(id: string) {
    if (id in this.covers || this.coverPending.has(id)) return;
    this.coverPending.add(id);
    try {
      this.covers[id] = await api.cover(id);
    } catch {
      this.covers[id] = null;
    } finally {
      this.coverPending.delete(id);
    }
  }

  async install(id: string, verify = false) {
    this.activity[id] = { kind: "installing", progress: null, verify };
    try {
      await (verify ? api.verify(id) : api.install(id));
      this.toast("success", verify ? "Verification complete" : "Install complete");
    } catch (e) {
      this.fail(e);
    } finally {
      delete this.activity[id];
      await this.reloadGame(id);
    }
  }

  async uninstall(id: string, removePrefix: boolean) {
    try {
      await api.uninstall(id, removePrefix);
      this.toast("success", "Uninstalled");
    } catch (e) {
      this.fail(e);
    }
    await this.reloadGame(id);
  }

  async play(id: string) {
    this.activity[id] = { kind: "syncing", message: "Checking cloud saves…" };
    try {
      const r = await api.play(id);
      const pre = r.pre_sync.outcome;
      if (pre === "cancelled") this.toast("info", "Launch cancelled");
      else this.toast("success", `Session ended${r.played_secs ? ` after ${Math.round(r.played_secs / 60)} min` : ""}`);
    } catch (e) {
      this.fail(e);
    } finally {
      delete this.activity[id];
      await this.reloadGame(id);
    }
  }

  async syncOnly(id: string) {
    this.activity[id] = { kind: "syncing", message: "Syncing saves…" };
    try {
      const o = await api.syncSaves(id);
      this.toast("success", `Sync: ${o.outcome.replace(/_/g, " ")}`);
    } catch (e) {
      this.fail(e);
    } finally {
      delete this.activity[id];
      await this.reloadGame(id);
    }
  }

  async answerConflict(choice: "keep_local" | "use_cloud" | "cancel") {
    const c = this.conflict;
    this.conflict = null;
    if (c) await api.resolveSyncPrompt(c.request_id, choice).catch((e) => this.fail(e));
  }
  async answerOffline(launch: boolean) {
    const o = this.offline;
    this.offline = null;
    if (o) await api.resolveSyncPrompt(o.request_id, launch ? "launch" : "abort").catch((e) => this.fail(e));
  }
}

export const store = new Store();
