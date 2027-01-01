import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, errMsg, openExternal } from "./api";
import { configure, start as startNav } from "./nav";
import { enableBack } from "./back";
import { prefs } from "./prefs.svelte";
import { hostPlatform } from "./format";
import type {
  Activity, ArtKind, Config, ConflictEvent, GameInfo, GameView, InstallProgress, InstallStateEvent, LaunchArgs,
  LaunchPin, MetadataMatchRequest, OfflineEvent, Platform, ServerInfo, SteamStatus, SyncStatusEvent, WishlistItem, AchievementNotice, AutoSyncEvent,
  DeviceCommand, AppUpdateState, AppUpdates, NowPlaying,
} from "./types";

export type Toast = { id: number; kind: "error" | "success" | "info"; text: string };
export type View = "library" | "discover" | "wishlist" | "devices" | "settings";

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
  /** Art data URLs keyed `<id>:<kind>`; bounded (oldest evicted, the backend re-serves from its own cache). */
  art = $state<Record<string, string | null>>({});
  launch = $state<LaunchArgs | null>(null);
  ready = $state(false);
  /** Big Picture (controller) mode. */
  bp = $state(false);
  lastInput = $state<"keyboard" | "gamepad">("keyboard");
  /** Running as the Android app. */
  android = $state(false);
  focusedId = $state<string | null>(null);
  steam = $state<SteamStatus | null>(null);
  /** Dialog targets (shared by desktop and Big Picture). */
  matchFor = $state<string | null>(null);
  /** Game whose art picker is open. */
  artFor = $state<string | null>(null);
  /** Game whose launch executable is being chosen. */
  launchFor = $state<string | null>(null);
  toasts = $state<Toast[]>([]);
  conflict = $state<ConflictEvent | null>(null);
  offline = $state<OfflineEvent | null>(null);
  /** "This game is open on another device": asked before Play, answered by `answerElsewhere`. */
  elsewhere = $state<{ title: string; playing: NowPlaying[]; answer: (play: boolean) => void } | null>(null);
  /** Self-update of the desktop app (null on Android and in the browser preview). */
  appUpdate = $state<AppUpdateState | null>(null);
  /** The version whose update notice was dismissed ("Later"), for this session. */
  appUpdateDismissed = $state<string | null>(null);
  private toastSeq = 0;
  private artPending = new Set<string>();
  private static ART_LIMIT = 320;

  /** The start screen; on Android it follows the "primary behavior" setting. */
  get home(): View {
    return this.android && prefs.primary === "manage" ? "devices" : "library";
  }

  /** Controller-friendly chrome (Big Picture or `--play` launch screen). */
  get consoleUi(): boolean {
    return this.bp || !!this.launch?.play;
  }
  get playId(): string | null {
    return this.launch?.play ?? null;
  }

  async setBigPicture(on: boolean) {
    if (on && this.android) return; // a TV layout, not a phone one
    this.bp = on;
    try { localStorage.setItem("plume.bigpicture", on ? "1" : "0"); } catch { /* ignore */ }
    configure({ consoleMode: on || !!this.playId });
    try { await getCurrentWindow().setFullscreen(on); } catch { /* not available (browser preview) */ }
  }
  toggleBigPicture() {
    if (this.playId) return;
    void this.setBigPicture(!this.bp);
  }

  toast(kind: Toast["kind"], text: string, ms = kind === "error" ? 8000 : 4000) {
    // A message already on screen says nothing more the second time.
    if (this.toasts.some((t) => t.kind === kind && t.text === text)) return;
    const id = ++this.toastSeq;
    this.toasts.push({ id, kind, text });
    setTimeout(() => this.dismiss(id), ms);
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

  /** Android with no server set: ask for one instead of sending requests nowhere. */
  get setupPending(): boolean {
    return this.android && this.needsSetup();
  }

  needsSetup(): boolean {
    // A phone is never its own server, so Android's untouched default means "not set up".
    const unset = this.android && this.config?.server_url === "http://localhost:7878";
    return !this.config || !this.config.server_url || unset;
  }

  async init() {
    try {
      this.android = (await api.platformInfo()).android;
    } catch {
      // browser preview
    }
    if (this.android) {
      document.documentElement.dataset.mobile = "";
      enableBack();
    }
    let launch: LaunchArgs;
    try {
      launch = await api.getLaunchArgs();
    } catch {
      launch = { big_picture: false, forced: false, play: null };
    }
    const pref = (() => { try { return localStorage.getItem("plume.bigpicture"); } catch { return null; } })();
    const wantBp = !this.android && !launch.play && (launch.forced || (pref !== null ? pref === "1" : launch.big_picture));
    configure({
      consoleMode: wantBp || !!launch.play,
      onSelect: () => this.toggleBigPicture(),
      onInputKind: (k) => { if (this.lastInput !== k) this.lastInput = k; },
    });
    startNav();
    if (wantBp) {
      this.bp = true;
      try { await getCurrentWindow().setFullscreen(true); } catch { /* ignore */ }
    }
    await listen<InstallProgress>("install-progress", (e) => {
      const p = e.payload;
      const cur = this.activity[p.game_id];
      if (cur?.kind === "installing") this.activity[p.game_id] = { ...cur, progress: p };
    });
    // Installs this page did not start itself: resumed after the app was closed part-way.
    await listen<InstallStateEvent>("install-state", (e) => void this.installState(e.payload));
    try {
      for (const a of await api.activeInstalls()) {
        this.activity[a.game_id] = { kind: "installing", progress: a.progress, verify: a.verify };
      }
    } catch { /* an older shell, or no server yet */ }
    await listen<DeviceCommand>("remote-command", (e) => this.remoteCommand(e.payload));
    await listen<string>("device-id", (e) => { if (this.config) this.config.device_id = e.payload; });
    await listen<string[]>("games-found", (e) => void this.gamesFound(e.payload));
    await listen<ConflictEvent>("sync-conflict", (e) => (this.conflict = e.payload));
    await listen<OfflineEvent>("sync-offline", (e) => (this.offline = e.payload));
    await listen<AchievementNotice>("achievement-unlocked", (e) => {
      const n = e.payload;
      this.toast("success", `Achievement unlocked: ${n.name}${n.total ? ` (${n.unlocked}/${n.total})` : ""}`);
    });
    if (!this.android) {
      await listen<AppUpdateState>("app-update", (e) => (this.appUpdate = e.payload));
      try { this.appUpdate = await api.appUpdateState(); } catch { /* browser preview */ }
      // Background save sync (tray mode): keep what is on screen current.
      await listen<AutoSyncEvent>("auto-sync", (e) => {
        const ev = e.payload;
        if (ev.kind === "newer_elsewhere") {
          this.toast("info", `${ev.title}: ${ev.device_name ?? "another device"} has newer progress. The game open here started from older saves; close it to pick that progress up.`, 15000);
        } else if (ev.kind === "conflict") {
          this.toast("info", `${ev.title}: saves changed on two devices. Press Sync saves to choose which to keep.`, 12000);
        } else if (ev.kind === "downloaded") {
          this.toast("info", `${ev.title}: newer saves downloaded from your server`);
        }
        if (this.games.some((g) => g.info.id === ev.game_id)) void this.reloadGame(ev.game_id);
      });
    }
    await listen<SyncStatusEvent>("sync-status", (e) => {
      const { game_id, message } = e.payload;
      const cur = this.activity[game_id];
      if (message === "Running") this.activity[game_id] = { kind: "running" };
      else if (cur && cur.kind !== "installing") this.activity[game_id] = { kind: "syncing", message };
    });
    try {
      this.config = await api.getConfig();
    } catch (e) {
      this.fail(e);
    }
    this.launch = launch; // set last: `--play` mode needs the config loaded first
    if (this.playId) {
      this.ready = true;
      return;
    }
    if (this.needsSetup()) {
      this.view = "settings";
      if (this.bp) await this.setBigPicture(false);
    } else {
      this.view = this.home;
      this.ready = true;
      this.prepareWindowsRuntime();
      await this.refresh();
      this.startBackground();
      void this.runAutoUpdates();
    }
    this.ready = true;
  }

  async setAppUpdates(mode: AppUpdates) {
    try {
      this.appUpdate = await api.appUpdateSetMode(mode);
      if (this.config) this.config.app_updates = mode;
    } catch (e) {
      this.fail(e);
    }
  }
  async checkAppUpdate() {
    try {
      this.appUpdate = await api.appUpdateCheck();
      if (this.appUpdate.phase === "idle" && this.appUpdate.last_result) this.toast("info", this.appUpdate.last_result);
    } catch (e) {
      this.fail(e);
    }
  }
  /** Install the update and restart, or open the release page when it cannot be installed here. */
  async installAppUpdate() {
    const u = this.appUpdate;
    if (u && (u.install_kind === "manual" || !u.version) && u.release_url) {
      return openExternal(u.release_url);
    }
    try {
      this.appUpdate = await api.appUpdateInstall();
    } catch (e) {
      this.fail(e);
    }
  }

  async refresh() {
    if (this.setupPending) return;
    this.loading = true;
    try {
      this.server = await api.serverInfo();
      this.online = true;
    } catch (e) {
      this.online = false;
      this.server = null;
      this.fail(e);
    }
    for (const k of Object.keys(this.art)) if (this.art[k] === null) delete this.art[k];
    try {
      this.games = await api.listGames();
      if (this.selectedId && !this.selected) this.selectedId = null;
    } catch (e) {
      this.fail(e);
    } finally {
      this.loading = false;
    }
  }

  private background: ReturnType<typeof setInterval> | null = null;

  /** Quiet library refresh every minute, then automatic updates. Started once. */
  startBackground() {
    if (this.background) return;
    this.background = setInterval(() => {
      if (document.visibilityState !== "visible" || this.setupPending || this.loading) return;
      void this.quietRefresh();
    }, 60_000);
    // Follow a running unpack job more closely, so its progress moves.
    setInterval(() => {
      if (document.visibilityState !== "visible" || this.setupPending || this.loading) return;
      if (!this.games.some((g) => ["pending", "unpacking"].includes(g.info.source?.status ?? "ready"))) return;
      api.listGames().then((g) => (this.games = g)).catch(() => {});
    }, 5_000);
  }

  /** Whether installed games update by themselves (default: yes, except on Android). */
  get autoUpdate(): boolean {
    return prefs.autoUpdate ?? !this.android;
  }

  /** Whether ProtonDB and Steam Deck ratings show (default: only on Linux, Steam Deck included). */
  get showCompat(): boolean {
    return prefs.showCompat ?? (!this.android && hostPlatform() === "linux");
  }

  private updating = false;
  /** Automatic updates that failed: not retried before `until`; `delay` doubles per failure. */
  private updateFailures: Record<string, { until: number; delay: number }> = {};

  async quietRefresh() {
    try {
      this.games = await api.listGames();
      this.online = true;
    } catch {
      return;
    }
    await this.runAutoUpdates();
  }

  /**
   * Install new builds of installed games, one at a time, never while one is in use. A game
   * that is busy (running from a Steam shortcut, say) is skipped until the next round; one that
   * fails is retried after 1 minute, doubling up to 1 hour, and its error shows only once.
   */
  async runAutoUpdates() {
    if (!this.autoUpdate || this.updating) return;
    this.updating = true;
    const tried = new Set<string>();
    try {
      for (;;) {
        const now = Date.now();
        const g = this.games.find(
          (x) =>
            x.install &&
            x.update_available &&
            // New files still being tested on the server: installed only when asked.
            !x.info.file_update?.trial &&
            !x.removed_from_server &&
            !this.activity[x.info.id] &&
            (x.info.source?.status ?? "ready") === "ready" &&
            !tried.has(x.info.id) &&
            (this.updateFailures[x.info.id]?.until ?? 0) <= now,
        );
        if (!g) break;
        const id = g.info.id;
        tried.add(id);
        this.activity[id] = { kind: "installing", progress: null, verify: false };
        try {
          await api.install(id);
          delete this.updateFailures[id];
          this.toast("success", `Updated ${g.info.title}`);
        } catch (e) {
          const msg = errMsg(e);
          if (!/is busy/.test(msg)) {
            const prev = this.updateFailures[id];
            const delay = prev ? Math.min(prev.delay * 2, 3_600_000) : 60_000;
            this.updateFailures[id] = { until: Date.now() + delay, delay };
            if (!prev) this.toast("error", `Couldn't update ${g.info.title}: ${msg}. Plume will keep trying in the background.`);
          }
        } finally {
          delete this.activity[id];
          await this.reloadGame(id);
        }
      }
    } finally {
      this.updating = false;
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

  /** Games found on this phone that a reinstall of Plume had forgotten. */
  private async gamesFound(ids: string[]) {
    for (const id of ids) await this.reloadGame(id);
    const titles = ids.map((id) => this.games.find((g) => g.info.id === id)?.info.title ?? id);
    this.toast("success", `Already on this device: ${titles.join(", ")}`);
  }

  /** Another device's install/uninstall started or stopped on this machine. */
  private remoteCommand(c: DeviceCommand) {
    if (c.status === "running") {
      this.activity[c.game_id] = c.action === "install"
        ? { kind: "installing", progress: null, verify: false }
        : { kind: "syncing", message: "Uninstalling (requested remotely)…" };
      return;
    }
    delete this.activity[c.game_id];
    const game = this.games.find((g) => g.info.id === c.game_id);
    const what = `Remote ${c.action} of ${game?.info.title ?? c.game_id}`;
    if (c.status === "done") this.toast("success", `${what} finished`);
    else if (c.status === "failed") this.toast("error", `${what} failed: ${c.message ?? "unknown error"}`);
    if (game) void this.reloadGame(c.game_id);
  }

  async loadWishlist() {
    if (this.setupPending) return;
    try {
      this.wishlist = await api.wishlist();
    } catch (e) {
      this.fail(e);
    }
  }

  /** The game's art revision: it changes when its art does (picked on any device). */
  private artRev(id: string): number {
    return this.games.find((g) => g.info.id === id)?.info.art?.rev ?? 0;
  }
  private artKey(id: string, kind: ArtKind): string {
    return `${id}:${kind}:${this.artRev(id)}`;
  }

  /** Fetches (once per art revision) and caches art for a game; read it through `artUrl`. */
  async ensureArt(id: string, kind: ArtKind) {
    const key = this.artKey(id, kind);
    if (key in this.art || this.artPending.has(key)) return;
    this.artPending.add(key);
    try {
      const url = await api.art(id, kind, this.artRev(id));
      const keys = Object.keys(this.art);
      if (keys.length >= Store.ART_LIMIT) for (const k of keys.slice(0, 40)) delete this.art[k];
      this.art[key] = url;
    } catch {
      this.art[key] = null;
    } finally {
      this.artPending.delete(key);
    }
  }
  artUrl(id: string, kind: ArtKind): string | null {
    return this.art[this.artKey(id, kind)] ?? null;
  }
  dropArt(id: string) {
    for (const k of Object.keys(this.art)) if (k.startsWith(`${id}:`)) delete this.art[k];
  }

  /** Use an offered image or an image URL as a game's art; saved on the server for every device. */
  async chooseArt(id: string, kind: ArtKind, url: string): Promise<boolean> {
    try {
      this.applyInfo(id, await api.artChoose(id, kind, url));
      return true;
    } catch (e) {
      this.fail(e);
      return false;
    }
  }
  /** Use an image file (PNG, JPEG or WebP) as a game's art. */
  async uploadArt(id: string, kind: ArtKind, file: File): Promise<boolean> {
    if (file.size > 25 * 1024 * 1024) {
      this.toast("error", "That image is larger than 25 MB");
      return false;
    }
    try {
      const data = await new Promise<string>((resolve, reject) => {
        const r = new FileReader();
        r.onload = () => resolve(String(r.result).split(",", 2)[1] ?? "");
        r.onerror = () => reject(r.error ?? new Error("could not read the file"));
        r.readAsDataURL(file);
      });
      this.applyInfo(id, await api.artUpload(id, kind, data));
      return true;
    } catch (e) {
      this.fail(e);
      return false;
    }
  }
  /** Back to the art Plume picks itself. */
  async resetArt(id: string, kind: ArtKind): Promise<boolean> {
    try {
      this.applyInfo(id, await api.artReset(id, kind));
      return true;
    } catch (e) {
      this.fail(e);
      return false;
    }
  }

  async refreshMetadata(id: string) {
    try {
      const info = await api.metadataRefresh(id);
      this.applyInfo(id, info);
      this.toast("success", "Metadata refreshed");
    } catch (e) {
      this.fail(e);
    }
  }
  async matchMetadata(id: string, req: MetadataMatchRequest): Promise<boolean> {
    try {
      const info = await api.metadataMatch(id, req);
      this.applyInfo(id, info);
      this.toast("success", `Matched to ${info.metadata?.title ?? info.title}`);
      return true;
    } catch (e) {
      this.fail(e);
      return false;
    }
  }
  private applyInfo(id: string, info: GameInfo, dropArt = true) {
    if (dropArt) this.dropArt(id);
    const g = this.games.find((x) => x.info.id === id);
    if (g) g.info = info;
  }

  async pinLaunch(id: string, pin: LaunchPin): Promise<boolean> {
    try {
      this.applyInfo(id, await api.pinLaunch(id, pin), false);
      this.toast("success", `Launch target set to ${pin.exe.split("/").pop()}`);
      return true;
    } catch (e) {
      this.fail(e);
      return false;
    }
  }
  async unpinLaunch(id: string, platform: Platform): Promise<boolean> {
    try {
      this.applyInfo(id, await api.unpinLaunch(id, platform), false);
      this.toast("success", "Launch target reset to automatic");
      return true;
    } catch (e) {
      this.fail(e);
      return false;
    }
  }

  async loadSteam() {
    try {
      this.steam = await api.steamStatus();
    } catch (e) {
      this.steam = { steam_root: null, users: [], running: false };
      this.fail(e);
    }
  }
  async addToSteam(ids: string[]) {
    if (!ids.length) return this.toast("info", "No installed games to add");
    try {
      const r = await api.steamAddShortcuts(ids);
      const users = new Set(r.map((x) => x.user)).size;
      this.toast("success", `Added ${ids.length} game${ids.length === 1 ? "" : "s"} to Steam${users > 1 ? ` (${users} users)` : ""}. Restart Steam to see ${ids.length === 1 ? "it" : "them"}.`);
      void this.loadSteam();
    } catch (e) {
      this.fail(e);
    }
  }
  async removeFromSteam(ids: string[]) {
    try {
      const n = await api.steamRemoveShortcuts(ids);
      this.toast("success", `Removed ${n} Steam shortcut${n === 1 ? "" : "s"}. Restart Steam to apply.`);
    } catch (e) {
      this.fail(e);
    }
  }

  /** Games whose install this page started and is waiting for (it reports those itself). */
  private ownInstalls = new Set<string>();

  private async installState(ev: InstallStateEvent) {
    const id = ev.game_id;
    if (ev.state === "started") {
      if (!this.activity[id]) this.activity[id] = { kind: "installing", progress: null, verify: ev.verify };
      return;
    }
    if (this.ownInstalls.has(id)) return;
    delete this.activity[id];
    if (ev.state === "done") this.toast("success", `${ev.title}: ${ev.verify ? "verification" : "install"} complete`);
    else this.toast("error", `${ev.title}: ${ev.message ?? "install failed"}`);
    await this.reloadGame(id);
  }

  async install(id: string, verify = false) {
    const st = this.games.find((g) => g.info.id === id)?.info.source;
    if (st && st.status !== "ready") {
      this.toast("info", st.message ?? `Not ready yet (${st.status})`);
      return;
    }
    this.activity[id] = { kind: "installing", progress: null, verify };
    this.ownInstalls.add(id);
    try {
      await (verify ? api.verify(id) : api.install(id));
      delete this.updateFailures[id];
      this.toast("success", verify ? "Verification complete" : "Install complete");
    } catch (e) {
      this.fail(e);
    } finally {
      this.ownInstalls.delete(id);
      delete this.activity[id];
      await this.reloadGame(id);
    }
  }

  async uninstall(id: string, removePrefix: boolean) {
    const gone = !!this.games.find((g) => g.info.id === id)?.removed_from_server;
    try {
      await api.uninstall(id, removePrefix);
      this.toast("success", "Uninstalled");
    } catch (e) {
      this.fail(e);
      await this.reloadGame(id);
      return;
    }
    delete this.updateFailures[id];
    if (gone) {
      // Nothing left of it anywhere: drop it from the list.
      this.games = this.games.filter((g) => g.info.id !== id);
      if (this.selectedId === id) this.selectedId = null;
    } else {
      await this.reloadGame(id);
    }
  }

  /**
   * Android, mainly for playing here, with the built-in runtime: get Windows games ready before
   * the first one is played. Downloads Winlator once (about 160 MB) in the background and
   * resumes an interrupted download; a no-op once it is set up.
   */
  prepareWindowsRuntime() {
    if (!this.android || prefs.primary !== "play") return;
    const runner = this.config?.android_compat_app;
    if (runner && runner !== "builtin") return;
    // A failure is shown under Settings and retried at the next start or the first Play.
    void api.androidPrepareRuntime().catch(() => {});
  }

  /** Other devices playing `id` right now (fresh heartbeats). Empty when that cannot be told. */
  async playingElsewhere(id: string): Promise<NowPlaying[]> {
    const me = this.config?.device_id;
    try {
      const pt = await Promise.race([
        api.playtime(id),
        new Promise<null>((res) => setTimeout(() => res(null), 4000)),
      ]);
      return (pt?.now_playing ?? []).filter((n) => n.device_id !== me);
    } catch {
      return [];
    }
  }

  async play(id: string) {
    this.activity[id] = { kind: "syncing", message: "Checking cloud saves…" };
    const playing = await this.playingElsewhere(id);
    if (playing.length) {
      const title = this.games.find((g) => g.info.id === id)?.info.title ?? id;
      const go = await new Promise<boolean>((answer) => (this.elsewhere = { title, playing, answer }));
      if (!go) {
        delete this.activity[id];
        this.toast("info", "Launch cancelled");
        return;
      }
    }
    try {
      const r = await api.play(id);
      const pre = r.pre_sync.outcome;
      if (pre === "cancelled") this.toast("info", "Launch cancelled");
      else if (r.handoff) this.toast("info", r.handoff, 12000);
      else this.toast("success", `Session ended${r.played_secs ? ` after ${Math.round(r.played_secs / 60)} min` : ""}`);
    } catch (e) {
      this.fail(e);
    } finally {
      delete this.activity[id];
      await this.reloadGame(id);
    }
  }

  /** Keep the saves of a game installed outside Plume (on Steam, say). Opens it on success. */
  async addSaveOnly(title: string, steamAppid: number | null): Promise<boolean> {
    try {
      const info = await api.saveOnlyAdd({ title, steam_appid: steamAppid });
      this.toast("success", `${info.title} added: Sync saves keeps its saves in Plume`);
      await this.refresh();
      this.selectedId = info.id;
      return true;
    } catch (e) {
      this.fail(e);
      return false;
    }
  }

  /** The wishlist item asking for a save-only game's files, if there is one (same store id,
   *  or the same title). Load the wishlist first. */
  wishFor(info: GameInfo): WishlistItem | null {
    const steam = info.meta.steam_appid ?? info.metadata?.steam_appid ?? null;
    const igdb = info.meta.igdb_id ?? info.metadata?.igdb_id ?? null;
    const loose = (t: string) => t.toLowerCase().replace(/[^a-z0-9]+/g, "");
    const title = loose(info.title);
    return (
      this.wishlist.find(
        (w) =>
          (steam != null && w.steam_appid === steam) ||
          (igdb != null && w.igdb_id === igdb) ||
          w.game_id === info.id ||
          loose(w.title) === title,
      ) ?? null
    );
  }

  /** The library game a wishlist item is for (a save-only title waiting for its files), if any:
   *  its art stands in for the item's own cover, which items added from the library lack. */
  gameForWish(w: WishlistItem): GameInfo | null {
    const hit = this.games.find(({ info }) => {
      const steam = info.meta.steam_appid ?? info.metadata?.steam_appid ?? null;
      const igdb = info.meta.igdb_id ?? info.metadata?.igdb_id ?? null;
      return (
        (w.game_id != null && w.game_id === info.id) ||
        (steam != null && w.steam_appid === steam) ||
        (igdb != null && w.igdb_id === igdb)
      );
    });
    return hit?.info ?? null;
  }

  /** Put a save-only game on the wishlist, so its files are fetched for Plume, or take it off.
   *  When the files arrive under the same id they take the save-only record over, saves and all. */
  async toggleWishFor(info: GameInfo) {
    const w = this.wishFor(info);
    try {
      if (w) {
        await api.wishlistRemove(w.id);
        this.toast("info", `Removed ${info.title} from your wishlist`);
      } else {
        await api.wishlistAdd({
          title: info.title,
          steam_appid: info.meta.steam_appid ?? info.metadata?.steam_appid ?? null,
          igdb_id: info.meta.igdb_id ?? info.metadata?.igdb_id ?? null,
        });
        this.toast("success", `Added ${info.title} to your wishlist: its saves stay with it when the files arrive`);
      }
    } catch (e) {
      this.fail(e);
    }
    await this.loadWishlist();
  }

  /** Forget a save-only game. Its cloud saves stay on the server. */
  async removeSaveOnly(id: string) {
    try {
      await api.saveOnlyRemove(id);
      this.toast("success", "Removed. Its cloud saves stay on your server.");
      this.games = this.games.filter((g) => g.info.id !== id);
      if (this.selectedId === id) this.selectedId = null;
    } catch (e) {
      this.fail(e);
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

  /** Make an earlier cloud save the current one, then bring it to this device when the game
   *  syncs here (the save it replaces stays in the history, and a local one is backed up). */
  async restoreSave(id: string, revision: string, syncHere: boolean): Promise<boolean> {
    try {
      await api.restoreSave(id, revision);
    } catch (e) {
      this.fail(e);
      return false;
    }
    if (syncHere) await this.syncOnly(id);
    else {
      this.toast("success", "Restored. Your devices get it the next time they sync this game.");
      await this.reloadGame(id);
    }
    return true;
  }

  async answerConflict(choice: "keep_local" | "use_cloud" | "cancel") {
    const c = this.conflict;
    this.conflict = null;
    if (c) await api.resolveSyncPrompt(c.request_id, choice).catch((e) => this.fail(e));
  }
  answerElsewhere(play: boolean) {
    const e = this.elsewhere;
    this.elsewhere = null;
    e?.answer(play);
  }
  async answerOffline(launch: boolean) {
    const o = this.offline;
    this.offline = null;
    if (o) await api.resolveSyncPrompt(o.request_id, launch ? "launch" : "abort").catch((e) => this.fail(e));
  }
}

export const store = new Store();
