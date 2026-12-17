// Browser preview harness: fakes the Tauri IPC layer with fixture data so the UI can be
// rendered (and screenshotted) in a plain browser. Enabled only by `npm run dev` + `?mock`.
//
// Query flags: `bp` (Big Picture), `play=<id>` (launch screen), `conflict` / `offline`
// (prompt during play), `detail=<id>`, `fail` (play error).
import type { GameView, GameInfo, Config } from "../src/lib/types";

const q = new URLSearchParams(location.search);

// ---- generated artwork ---------------------------------------------------------------------
const svg = (s: string) => `data:image/svg+xml;utf8,${encodeURIComponent(s)}`;
const palettes: Record<string, [string, string, string]> = {
  "nebula-drifter": ["#1e1b4b", "#7c3aed", "#f0abfc"],
  "ember-keep": ["#431407", "#ea580c", "#fde68a"],
  "tidal-run": ["#042f2e", "#0891b2", "#a5f3fc"],
  "mossglade": ["#052e16", "#16a34a", "#d9f99d"],
  "iron-circuit": ["#0f172a", "#475569", "#38bdf8"],
  "paper-moons": ["#3b0764", "#db2777", "#fecdd3"],
  "dustline": ["#422006", "#ca8a04", "#fef08a"],
  "hollow-signal": ["#111827", "#0f766e", "#5eead4"],
};
function pal(id: string): [string, string, string] {
  return palettes[id] ?? ["#0c4a6e", "#0284c7", "#bae6fd"];
}
function scene(id: string, w: number, h: number): string {
  const [a, b, c] = pal(id);
  let seed = [...id].reduce((x, ch) => (x * 31 + ch.charCodeAt(0)) >>> 0, 7);
  const rnd = () => ((seed = (seed * 1664525 + 1013904223) >>> 0) / 2 ** 32);
  let shapes = "";
  for (let i = 0; i < 9; i++) {
    const cx = rnd() * w, cy = h * (0.25 + rnd() * 0.7), r = (0.08 + rnd() * 0.26) * Math.min(w, h);
    shapes += `<circle cx="${cx}" cy="${cy}" r="${r}" fill="${rnd() > 0.5 ? b : c}" opacity="${0.12 + rnd() * 0.3}"/>`;
  }
  let ridges = "";
  for (let k = 0; k < 3; k++) {
    let d = `M0 ${h}`;
    for (let x = 0; x <= w; x += w / 14) d += ` L${x} ${h * (0.62 + k * 0.1) - rnd() * h * 0.22}`;
    ridges += `<path d="${d} L${w} ${h}Z" fill="${a}" opacity="${0.45 + k * 0.2}"/>`;
  }
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}">
    <defs><linearGradient id="g" x1="0" y1="0" x2="0.4" y2="1"><stop offset="0" stop-color="${b}"/><stop offset="1" stop-color="${a}"/></linearGradient></defs>
    <rect width="${w}" height="${h}" fill="url(#g)"/>${shapes}<circle cx="${w * 0.72}" cy="${h * 0.3}" r="${Math.min(w, h) * 0.12}" fill="${c}" opacity=".9"/>${ridges}</svg>`;
}
const words = (t: string) => t.toUpperCase().split(" ");
function coverArt(id: string, title: string): string {
  const [, , c] = pal(id);
  const lines = words(title).map((w, i) => `<text x="300" y="${590 + i * 70}" text-anchor="middle" font-family="Inter, sans-serif" font-weight="900" font-size="64" fill="${c}" stroke="#0008" stroke-width="2" letter-spacing="3">${w}</text>`).join("");
  return svg(scene(id, 600, 800).replace("</svg>", `<rect y="480" width="600" height="320" fill="#0008"/>${lines}</svg>`));
}
const heroArt = (id: string) => svg(scene(id, 1920, 1080));
const headerArt = (id: string) => svg(scene(id, 460, 215));
function logoArt(id: string, title: string): string {
  const [, , c] = pal(id);
  const ws = words(title);
  const lines = ws.length <= 2 ? [ws.join(" ")] : [ws.slice(0, 2).join(" "), ws.slice(2).join(" ")];
  const text = lines.map((w, i) => `<text x="260" y="${72 + i * 80}" text-anchor="middle" font-family="Inter, sans-serif" font-weight="900" font-size="54" fill="${c}" stroke="#000" stroke-opacity=".5" stroke-width="3" paint-order="stroke" letter-spacing="3">${w}</text>`).join("");
  return svg(`<svg xmlns="http://www.w3.org/2000/svg" width="520" height="${30 + lines.length * 80}" viewBox="0 0 520 ${30 + lines.length * 80}">${text}</svg>`);
}
const shot = (id: string, n: number) => svg(scene(id + n, 640, 360));

// ---- fixtures ------------------------------------------------------------------------------
const now = Math.floor(Date.now() / 1000);
type Seed = { id: string; title: string; art: "full" | "cover" | "none"; installed?: number; played?: number; update?: boolean; pending?: boolean; src?: "ludusavi" | "detected" | "manifest" | "none" };
const seeds: Seed[] = [
  { id: "nebula-drifter", title: "Nebula Drifter", art: "full", installed: 24, played: 3600 * 3, src: "ludusavi" },
  { id: "ember-keep", title: "Ember Keep", art: "full", installed: 9, played: 86400 * 2, update: true, src: "ludusavi" },
  { id: "tidal-run", title: "Tidal Run", art: "full", installed: 3, played: 86400 * 6, pending: true, src: "detected" },
  { id: "mossglade", title: "Mossglade", art: "cover", installed: 14, played: 86400 * 11, src: "manifest" },
  { id: "iron-circuit", title: "Iron Circuit", art: "full", installed: 40, src: "none" },
  { id: "paper-moons", title: "Paper Moons", art: "full", src: "ludusavi" },
  { id: "dustline", title: "Dustline", art: "cover", src: "none" },
  { id: "hollow-signal", title: "Hollow Signal", art: "none", src: "none" },
  { id: "sunken-bell", title: "Sunken Bell", art: "none", src: "none" },
];
const summaryText = "Chart a course through a hand-painted galaxy of drifting megastructures. Salvage derelicts, tune your engines and decide who gets to call the frontier home in this atmospheric exploration roguelite.";

function mkInfo(s: Seed): GameInfo {
  const full = s.art === "full";
  const hasMeta = s.art !== "none";
  return {
    id: s.id, title: s.title, version: "1.4.2", total_size: 3.2e9 + s.title.length * 1e8, file_count: 1842, manifest_hash: "ab", has_cover: s.art !== "none",
    art: { cover: s.art !== "none", hero: full, logo: full, header: full, screenshots: full ? [1, 2, 3, 4].map((n) => shot(s.id, n)) : [] },
    platforms: ["windows", "linux"],
    meta: { title: s.title, description: hasMeta ? summaryText : null, developer: hasMeta ? "Lantern Works" : null, publisher: hasMeta ? "Northlight Games" : null, release_year: hasMeta ? 2022 : null, genres: hasMeta ? ["Roguelite", "Exploration", "Indie"] : [] },
    metadata: hasMeta ? { source: full ? "igdb" : "steam", title: s.title, igdb_id: 1234, steam_appid: 99, summary: summaryText, genres: ["Roguelite", "Exploration"], developers: ["Lantern Works"], publishers: ["Northlight Games"], release_year: 2022, rating: 84, fetched_at: now } : null,
    save_paths: { source: s.src ?? "none", windows: s.src && s.src !== "none" ? ["<winAppData>/LanternWorks/" + s.title] : [], linux: [], macos: [] },
    latest_save: s.installed ? { game_id: s.id, revision_id: "9f3c2a71beef", parent_rev: null, device_id: "d1", device_name: "Living room PC", created_at: now - 7200, size_bytes: 40000, content_size: 52000, file_count: 4 } : null,
    updated_at: now,
  };
}
const games: GameView[] = seeds.map((s) => ({
  info: mkInfo(s),
  install: s.installed ? { game_id: s.id, title: s.title, install_dir: `/home/deck/Games/${s.id}`, version: "1.4.2", manifest_hash: "ab", installed_at: now - 86400 * 20, size_bytes: 3e9, last_synced_rev: "9f3c2a71beef", last_synced_at: now - 7200, pending_upload: !!s.pending, last_played_at: s.played ? now - s.played : null, playtime_secs: s.installed * 3600 } : null,
  update_available: !!s.update,
  pending_upload: !!s.pending,
}));

const config: Config = { server_url: "http://192.168.1.10:7878", token: "t", device_id: "6f1c0a52-aaaa-bbbb-cccc-111122223333", device_name: "Steam Deck", library_dir: "/home/deck/Games", prefixes_dir: "/home/deck/Games/prefixes", data_dir: "/home/deck/.local/share/plume", umu_run: "umu-run", default_proton: null, ludusavi_manifest: null, download_concurrency: 4 };

// ---- fake IPC ------------------------------------------------------------------------------
type Cb = (e: unknown) => void;
const callbacks = new Map<number, Cb>();
const listeners = new Map<string, { eid: number; handler: number }[]>();
let seq = 1;
const emit = (event: string, payload: unknown) =>
  (listeners.get(event) ?? []).forEach((l) => callbacks.get(l.handler)?.({ event, id: l.eid, payload }));
let pendingPrompt: ((c: string) => void) | null = null;
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

const candidates = [
  { source: "igdb", title: "Nebula Drifter", igdb_id: 1234, steam_appid: null, release_year: 2022, cover_url: coverArt("nebula-drifter", "Nebula Drifter") },
  { source: "steam", title: "Nebula Drifter", igdb_id: null, steam_appid: 99, release_year: 2022, cover_url: coverArt("tidal-run", "Nebula Drifter") },
  { source: "igdb", title: "Nebula Drifter: Afterglow", igdb_id: 5678, steam_appid: null, release_year: 2024, cover_url: coverArt("paper-moons", "Afterglow") },
  { source: "igdb", title: "Drifter's Nebula", igdb_id: 91, steam_appid: null, release_year: null, cover_url: null },
];

async function handle(cmd: string, a: Record<string, unknown> = {}): Promise<unknown> {
  const g = games.find((x) => x.info.id === a.id);
  switch (cmd) {
    case "get_launch_args":
      return { big_picture: q.has("bp"), forced: q.has("bp"), play: q.get("play") };
    case "get_config": return config;
    case "server_info": case "save_config": case "test_connection": return { name: "Plume", version: "0.2.0", api_version: "1", auth_required: true };
    case "list_games": return games;
    case "game": return g;
    case "art": {
      const info = g?.info;
      if (!info) return null;
      const k = a.kind as string;
      if (!info.art?.[k as "cover"]) return null;
      return k === "cover" ? coverArt(info.id, info.title) : k === "hero" ? heroArt(info.id) : k === "logo" ? logoArt(info.id, info.title) : headerArt(info.id);
    }
    case "save_history": return g?.install ? [{ game_id: g.info.id, revision_id: "9f3c2a71beef", parent_rev: null, device_id: "d1", device_name: "Living room PC", created_at: now - 7200, size_bytes: 40000, content_size: 52000, file_count: 4 }] : [];
    case "save_paths": return { game_id: a.id, source: g?.info.save_paths?.source ?? "none", platform: "windows", templates: g?.info.save_paths?.windows ?? [], roots: [] };
    case "wishlist": return [
      { id: 1, title: "Signal Fires", igdb_id: null, steam_appid: null, platform: "linux", status: "wanted", game_id: null, notes: null, created_at: now, updated_at: now },
      { id: 2, title: "Lantern Deep", igdb_id: null, steam_appid: null, platform: null, status: "downloading", game_id: null, notes: null, created_at: now, updated_at: now },
    ];
    case "steam_status": return { steam_root: "/home/deck/.local/share/Steam", users: ["1001"], running: true };
    case "steam_add_shortcuts": return (a.ids as string[]).map((id) => ({ game_id: id, app_id: 2147483000, user: "1001", art_written: ["cover"] }));
    case "steam_remove_shortcuts": return (a.ids as string[]).length;
    case "metadata_search": return candidates;
    case "metadata_match": case "metadata_refresh": return g?.info;
    case "scan_library": return { added: [], updated: [], removed: [], unchanged: games.length, wishlist_fulfilled: [], errors: [], duration_ms: 12 };
    case "resolve_sync_prompt": pendingPrompt?.(a.choice as string); pendingPrompt = null; return null;
    case "exit_app": console.info("[mock] exit_app"); return null;
    case "play": {
      emit("sync-status", { game_id: a.id, message: "Checking cloud saves…" });
      await sleep(q.has("slow") ? 60000 : 500);
      if (q.has("fail")) throw "umu-run not found in PATH";
      if (q.has("conflict")) {
        const choice = await new Promise<string>((res) => {
          pendingPrompt = res;
          emit("sync-conflict", { request_id: "r1", conflict: { game_id: a.id, title: g?.info.title, local: { revision: "aaaa1111bbbb", device_name: "Steam Deck", modified_at: now - 900, size_bytes: 48210, file_count: 5 }, cloud: { revision: "cccc2222dddd", device_name: "Living room PC", modified_at: now - 7200, size_bytes: 51944, file_count: 6 } } });
        });
        if (choice === "cancel") return { game_id: a.id, pre_sync: { outcome: "cancelled" }, command: [], exit_code: null, played_secs: 0, post_sync: null };
      }
      if (q.has("offline")) {
        const choice = await new Promise<string>((res) => {
          pendingPrompt = res;
          emit("sync-offline", { request_id: "r2", game_id: a.id, title: g?.info.title });
        });
        if (choice === "abort") return { game_id: a.id, pre_sync: { outcome: "cancelled" }, command: [], exit_code: null, played_secs: 0, post_sync: null };
      }
      emit("sync-status", { game_id: a.id, message: "Running" });
      await sleep(q.has("running") ? 600000 : 1200);
      return { game_id: a.id, pre_sync: { outcome: "pulled", revision: "x" }, command: [], exit_code: 0, played_secs: 2520, post_sync: { outcome: "pushed", revision: "y" } };
    }
    default:
      if (cmd.startsWith("plugin:event|listen")) {
        const eid = seq++;
        const arr = listeners.get(a.event as string) ?? [];
        arr.push({ eid, handler: a.handler as number });
        listeners.set(a.event as string, arr);
        return eid;
      }
      if (cmd.startsWith("plugin:")) return null;
      console.warn("[mock] unhandled command", cmd, a);
      return null;
  }
}

const w = window as unknown as Record<string, unknown>;
w.__TAURI_INTERNALS__ = {
  invoke: (cmd: string, args?: Record<string, unknown>) => handle(cmd, args),
  transformCallback: (cb: Cb) => { const id = seq++; callbacks.set(id, cb); return id; },
  unregisterCallback: (id: number) => callbacks.delete(id),
  convertFileSrc: (p: string) => p,
  metadata: { currentWindow: { label: "main" }, currentWebview: { windowLabel: "main", label: "main" } },
};
w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
w.__mockEmit = emit;

// Conflict / offline dialogs on the regular library screens (screenshots).
const detail = q.get("detail");
if (detail) setTimeout(() => (document.querySelector<HTMLElement>(`[data-game="${detail}"], [data-tile="${detail}"]`))?.click(), 600);
if (q.has("conflict") && !q.get("play")) {
  setTimeout(() => void handle("play", { id: "nebula-drifter" }), 800);
}
