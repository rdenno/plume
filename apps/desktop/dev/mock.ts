// Browser preview harness: fakes the Tauri IPC layer with fixture data so the UI can be
// rendered (and screenshotted) in a plain browser. Enabled only by `npm run dev` + `?mock`.
//
// Query flags: `bp` (Big Picture), `play=<id>` (launch screen), `conflict` / `offline`
// (prompt during play), `detail=<id>`, `fail` (play error), `discoverfail` (Discover errors), `discoverslow`,
// `setup` (first run, nothing configured). Installing a game reports progress and never finishes.
import type {
  GameView, GameInfo, Config, DiscoverHome, DiscoverItem, DiscoverDetail, BrowseQuery, LaunchCandidate, WishlistItem, Platform, LaunchPin,
  CommandAction, Device, DeviceCommand,
} from "../src/lib/types";
import fixture from "./fixtures/discover.json";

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
  const lines = words(title).map((w, i) => `<text x="300" y="${630 + i * 70}" text-anchor="middle" font-family="Inter, sans-serif" font-weight="900" font-size="64" fill="${c}" stroke="#0008" stroke-width="2" letter-spacing="3">${w}</text>`).join("");
  return svg(scene(id, 600, 846).replace("</svg>", `<rect y="520" width="600" height="326" fill="#0008"/>${lines}</svg>`));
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
type Seed = { id: string; title: string; art: "full" | "cover" | "none"; installed?: number; played?: number; update?: boolean; pending?: boolean; src?: "ludusavi" | "detected" | "manifest" | "none"; status?: "pending" | "unpacking" | "failed" | "unsupported"; message?: string };
const seeds: Seed[] = [
  { id: "nebula-drifter", title: "Nebula Drifter", art: "full", installed: 24, played: 3600 * 3, src: "ludusavi" },
  { id: "ember-keep", title: "Ember Keep", art: "full", installed: 9, played: 86400 * 2, update: true, src: "ludusavi" },
  { id: "tidal-run", title: "Tidal Run", art: "full", installed: 3, played: 86400 * 6, pending: true, src: "detected" },
  { id: "silent-harbor", title: "Silent Harbor", art: "cover", status: "unpacking", message: "unpacking" },
  { id: "crimson-vale", title: "Crimson Vale", art: "none", status: "unsupported", message: "Can't unpack GOG installer: install innoextract on the server" },
  { id: "old-tome", title: "Old Tome", art: "none", status: "failed", message: "Archive is corrupt: unexpected end of file in old_tome.7z" },
  { id: "mossglade", title: "Mossglade", art: "cover", installed: 14, played: 86400 * 11, src: "manifest" },
  { id: "iron-circuit", title: "Iron Circuit", art: "full", installed: 40, src: "none" },
  { id: "paper-moons", title: "Paper Moons", art: "full", src: "ludusavi" },
  { id: "dustline", title: "Dustline", art: "cover", src: "none" },
  { id: "hollow-signal", title: "Hollow Signal", art: "none", src: "none" },
  { id: "sunken-bell", title: "Sunken Bell", art: "none", src: "none" },
];
const summaryText = "Chart a course through a hand-painted galaxy of drifting megastructures. Salvage derelicts, tune your engines and decide who gets to call the frontier home in this atmospheric exploration roguelite.";

const launchFor = (s: Seed) => (s.status ? {} : {
  windows: { exe: s.id === "nebula-drifter" ? "Nebula Drifter.exe" : `bin/${s.title.replace(/ /g, "")}.exe`, args: [], working_dir: null },
  linux: s.id === "ember-keep" ? { exe: "start.sh", args: [], working_dir: null } : undefined,
});
const launchSrc = (s: Seed) => s.status ? { windows: "none", linux: "none", macos: "none" }
  : s.id === "nebula-drifter" ? { windows: "gog", linux: "none", macos: "none" }
  : s.id === "ember-keep" ? { windows: "ludusavi", linux: "gog", macos: "none" }
  : { windows: "detected", linux: "none", macos: "none" };

function mkInfo(s: Seed): GameInfo {
  const full = s.art === "full";
  const hasMeta = s.art !== "none";
  return {
    source: s.status ? { kind: "installer", files: [`setup_${s.id}_1.2.exe`, `setup_${s.id}_1.2-1.bin`], status: s.status, message: s.message ?? null, progress: s.status === "unpacking" ? { phase: "installing", percent: 41, estimated: true, bytes_done: 21.4e9, bytes_total: 52.1e9 } : null } : { kind: "directory", files: [], status: "ready", message: null },
    launch_sources: launchSrc(s) as GameInfo["launch_sources"],
    id: s.id, title: s.title, version: "1.4.2", total_size: 3.2e9 + s.title.length * 1e8, file_count: 1842, manifest_hash: "ab", has_cover: s.art !== "none",
    art: { cover: s.art !== "none", hero: full, logo: full, header: full, screenshots: full ? [1, 2, 3, 4].map((n) => shot(s.id, n)) : [] },
    platforms: ["windows", "linux"],
    meta: { title: s.title, description: hasMeta ? summaryText : null, developer: hasMeta ? "Lantern Works" : null, publisher: hasMeta ? "Northlight Games" : null, release_year: hasMeta ? 2022 : null, genres: hasMeta ? ["Roguelite", "Exploration", "Indie"] : [], launch: launchFor(s) as never },
    metadata: hasMeta ? { source: full ? "igdb" : "steam", title: s.title, igdb_id: 1234, steam_appid: 99, summary: summaryText, genres: ["Roguelite", "Exploration"], developers: ["Lantern Works"], publishers: ["Northlight Games"], release_year: 2022, rating: 84, fetched_at: now } : null,
    save_paths: { source: s.src ?? "none", windows: s.src && s.src !== "none" ? ["<winAppData>/LanternWorks/" + s.title] : [], linux: [], macos: [] },
    latest_save: s.installed ? { game_id: s.id, revision_id: "9f3c2a71beef", parent_rev: null, device_id: "d1", device_name: "Living room PC", created_at: now - 7200, size_bytes: 40000, content_size: 52000, file_count: 4 } : null,
    updated_at: now,
    file_update: s.update ? { at: now - 3 * 3600, version_from: "1.2", version_to: "1.3", trial: true, backup_until: now + 3 * 86400 - 3 * 3600 } : null,
    playtime: s.installed ? { total_secs: s.installed * 3600 + 1260, last_two_weeks_secs: s.id === "nebula-drifter" ? 4 * 3600 + 900 : 0, last_played_at: s.played ? now - s.played : null, sessions: s.installed * 2, now_playing: s.id === "tidal-run" ? [{ session_id: "np1", device_id: "d1", device_name: "Living room PC", platform: "windows", started_at: now - 1800, secs: 1800, heartbeat_at: now - 30 }] : [] } : undefined,
    achievements: achSummary(s.id),
  };
}
function achSummary(id: string): GameInfo["achievements"] {
  if (id === "nebula-drifter") return { sdk: "galaxy", total: mockAchievements.length, unlocked: 5, schema_origin: "override", last_unlocked_at: now - 3700 };
  if (id === "ember-keep") return { sdk: "goldberg", total: 0, unlocked: 0, schema_origin: null, last_unlocked_at: null };
  if (id === "mossglade") return { sdk: "steam", total: 0, unlocked: 0, schema_origin: null, last_unlocked_at: null };
  return { sdk: "none", total: 0, unlocked: 0, schema_origin: null, last_unlocked_at: null };
}
const mockAchievements = [
  ["FIRST_JUMP", "First Jump", "Complete your first warp jump.", 92.4],
  ["SALVAGER", "Salvager", "Strip 25 derelicts for parts.", 61.0],
  ["TUNED", "Fine Tuned", "Upgrade an engine to level 5.", 44.7],
  ["DIPLOMAT", "Diplomat", "Settle a dispute without firing a shot.", 28.3],
  ["CARTOGRAPHER", "Cartographer", "Chart every sector of the Rim.", 12.9],
  ["IRONMAN", "Iron Hull", "Finish a run without repairs.", 4.1],
  ["FRONTIER", "Home on the Frontier", "See the true ending.", 2.2],
  ["SECRET_DOG", "Good Boy", "Find the station dog.", 7.5],
].map(([key, name, description, pct], i) => ({ key: key as string, name: name as string, description: description as string, hidden: i === 7, icon: `icons/${key}.png`, icon_locked: null, global_percent: pct as number }));
const achIcon = (key: string, locked: boolean) => {
  const n = [...key].reduce((x, c) => x + c.charCodeAt(0), 0);
  const hue = (n * 47) % 360;
  return svg(`<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><rect width="64" height="64" rx="10" fill="hsl(${hue} 60% ${locked ? 18 : 32}%)"/><circle cx="32" cy="28" r="14" fill="hsl(${hue} 80% ${locked ? 40 : 65}%)"/><rect x="22" y="44" width="20" height="6" rx="3" fill="hsl(${hue} 80% ${locked ? 40 : 70}%)"/></svg>`);
};
const games: GameView[] = seeds.map((s) => ({
  info: mkInfo(s),
  install: s.installed ? { game_id: s.id, title: s.title, install_dir: `/home/deck/Games/${s.id}`, version: "1.4.2", manifest_hash: "ab", installed_at: now - 86400 * 20, size_bytes: 3e9, last_synced_rev: "9f3c2a71beef", last_synced_at: now - 7200, pending_upload: !!s.pending, last_played_at: s.played ? now - s.played : null, playtime_secs: s.installed * 3600 } : null,
  update_available: !!s.update,
  pending_upload: !!s.pending,
}));

const config: Config = { server_url: "http://192.168.1.10:7878", token: "t", device_id: "6f1c0a52-aaaa-bbbb-cccc-111122223333", device_name: "Steam Deck", library_dir: "/home/deck/Games", prefixes_dir: "/home/deck/Games/prefixes", data_dir: "/home/deck/.local/share/plume", umu_run: "umu-run", default_proton: null, ludusavi_manifest: null, download_concurrency: 4, remote_manage: true, galaxy_stand_in: true, winlator_container: 1 };

// ---- devices -------------------------------------------------------------------------------
const onDevice = (...ids: string[]) => ids.map((id) => ({ game_id: id, manifest_hash: id === "ember-keep" ? "old" : "ab", size_bytes: 3e9 }));
const command = (id: number, device_id: string, action: CommandAction, game_id: string, over: Partial<DeviceCommand>): DeviceCommand =>
  ({ id, device_id, action, game_id, status: "pending", message: null, progress: null, created_at: now - 600, updated_at: now - 300, ...over });
let devices: Device[] = [
  { id: "pc", name: "Living room PC", platform: "windows", accepts_commands: true, installed: onDevice("nebula-drifter", "ember-keep"), free_bytes: 412e9, last_seen_at: now - 10, online: true, commands: [
    command(3, "pc", "uninstall", "iron-circuit", { status: "done", message: "uninstalled (3.0 GB freed)", updated_at: now - 7200 }),
    command(4, "pc", "install", "dustline", { status: "failed", message: "not enough space on the disk", updated_at: now - 3600 }),
    command(5, "pc", "install", "paper-moons", { status: "running", progress: 0.62, updated_at: now - 2 }),
  ] },
  { id: config.device_id, name: config.device_name, platform: "linux", accepts_commands: true, installed: onDevice("tidal-run", "mossglade"), free_bytes: 88e9, last_seen_at: now - 4, online: true, commands: [] },
  { id: "phone", name: "Pixel 9", platform: "android", accepts_commands: false, installed: onDevice("mossglade"), free_bytes: 51e9, last_seen_at: now - 86400 * 2, online: false, commands: [] },
  { id: "laptop", name: "Old laptop", platform: "macos", accepts_commands: true, installed: [], free_bytes: null, last_seen_at: now - 5400, online: false, commands: [
    command(6, "laptop", "install", "hollow-signal", {}),
  ] },
];
let commandSeq = 100;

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


// ---- Discover (real GOG store art from dev/fixtures/discover.json) ---------------------------
const fx = fixture as unknown as { home: DiscoverHome; details: Record<string, Partial<DiscoverDetail> & { logo?: string }> };
const allItems = (() => {
  const m = new Map<string, DiscoverItem>();
  for (const sec of fx.home.sections) for (const it of sec.items) if (!m.has(it.key)) m.set(it.key, it);
  return [...m.values()];
})();
// A few items are on the wishlist (owned games no longer appear on the server's home page).
const wishedBy: Record<string, number> = {};
{
  const sec = (id: string) => fx.home.sections.find((x) => x.id === id)!.items;
  const gog = (id: string, n: number) => sec(id).filter((i) => i.gog_id != null)[n]?.key;
  for (const [k, id] of [[gog("spotlight", 0), 11], [gog("top_rated", 1), 12], [gog("upcoming", 0), 13]] as const) if (k) wishedBy[k] = id;
}
const annotate = (it: DiscoverItem): DiscoverItem => ({ ...it, owned_game_id: null, wishlist_id: it.gog_id != null ? (wishlistItems.find((w) => w.gog_id === it.gog_id)?.id ?? null) : null });

function browse(qy: BrowseQuery) {
  let list = allItems.slice();
  const text = qy.q?.trim().toLowerCase();
  if (text) list = list.filter((i) => i.title.toLowerCase().includes(text));
  if (qy.category) {
    const cat = fx.home.categories.find((c) => c.id === qy.category);
    const name = (cat?.name ?? qy.category).replace(/^tag:/, "").toLowerCase();
    list = list.filter((i) => (i.genres ?? []).some((g) => g.toLowerCase().includes(name.slice(0, 5))));
  }
  if (qy.drm_free_only) list = list.filter((i) => i.drm_free);
  const sort = qy.sort ?? "trending";
  const date = (i: DiscoverItem) => i.release_date ?? "0000";
  if (sort === "new") list.sort((a, b) => date(b).localeCompare(date(a)));
  else if (sort === "upcoming") list = list.filter((i) => i.coming_soon).sort((a, b) => date(a).localeCompare(date(b)));
  else if (sort === "rating") list.sort((a, b) => (b.rating ?? 0) - (a.rating ?? 0));
  else if (sort === "title") list.sort((a, b) => a.title.localeCompare(b.title));
  const per = 24;
  const page = qy.page ?? 1;
  return { items: list.slice((page - 1) * per, page * per).map(annotate), page, total_pages: Math.max(1, Math.ceil(list.length / per)), total_results: list.length };
}
function detailFor(key: string): DiscoverDetail {
  const base = allItems.find((i) => i.key === key);
  if (!base) throw `unknown item ${key}`;
  const d = fx.details[key] ?? {};
  const similar = allItems.filter((i) => i.key !== key && i.genres?.some((g) => base.genres?.includes(g))).slice(0, 10).map(annotate);
  return {
    item: { ...annotate(base), size: { kind: "installed", bytes: 56.2e9, download_bytes: 54.8e9, dlc_bytes: 16.1e9, checked_at: now } },
    description: d.description ?? `${base.title} is a ${base.genres?.join(", ").toLowerCase() || "game"} available on the store.\n\nThis store page is generated from catalogue data, so there is no longer description for this item.`,
    developers: d.developers ?? [], publishers: d.publishers ?? [], tags: d.tags ?? [], features: d.features ?? [],
    screenshots: d.screenshots ?? [],
    // The preview sandbox can't reach YouTube thumbnails; reuse a screenshot as the poster frame.
    videos: (d.videos ?? []).map((v, i) => ({ ...v, thumbnail: d.screenshots?.[i + 1] ?? v.thumbnail })), similar,
  };
}

let wishlistItems: WishlistItem[] = [
  ...Object.entries(wishedBy).map(([key, id]) => {
    const it = allItems.find((i) => i.key === key)!;
    return { id, title: it.title, igdb_id: null, steam_appid: null, platform: null, status: "wanted" as const, game_id: null, notes: null, gog_id: it.gog_id ?? null, cover_url: it.cover_url ?? null, store_url: it.stores?.[0]?.url ?? null, created_at: now - 86400 * (id - 9), updated_at: now };
  }),
  { id: 1, size: { kind: "installed", bytes: 55e9, download_bytes: 51e9, dlc_bytes: 16e9, checked_at: now }, title: "Signal Fires", igdb_id: null, steam_appid: null, platform: "linux", status: "wanted", game_id: null, notes: null, created_at: now, updated_at: now },
  // Added from a library game (a save-only title): no cover of its own, so the game's art stands in.
  { id: 3, title: games[0].info.title, igdb_id: null, steam_appid: null, platform: null, status: "wanted", game_id: games[0].info.id, notes: null, created_at: now, updated_at: now },
  // Handed over by the acquisition tool ("importing") while Plume installs it: the install's progress shows.
  { id: 4, title: "Silent Harbor", igdb_id: null, steam_appid: null, platform: null, status: "wanted", game_id: "silent-harbor", notes: null, progress: { stage: "importing", detail: "Silent Harbor-RUNE", source: "questarr", updated_at: now }, created_at: now, updated_at: now },
  { id: 2, size: { kind: "stated", bytes: 64.4e9, checked_at: now }, title: "Lantern Deep", igdb_id: null, steam_appid: null, platform: null, status: "downloading", game_id: null, notes: null, created_at: now, updated_at: now },
];
let wishSeq = 100;
/** Art picked per `game:kind` (the art picker). */
const artPicks: Record<string, string> = {};
let feedback: Record<string, string> = {};

const candidatesFor = (g: GameView): LaunchCandidate[] => {
  const t = g.info.title.replace(/ /g, "");
  const cur = g.info.meta.launch?.windows?.exe ?? `${t}.exe`;
  const out: LaunchCandidate[] = [
    { platform: "windows", exe: cur, args: [], working_dir: null, source: g.info.launch_sources?.windows ?? "detected", score: 96, reason: g.info.launch_sources?.windows === "gog" ? "GOG primary play task" : "matches the game title; shallow path" },
    { platform: "windows", exe: `bin/${t}_x64.exe`, args: [], working_dir: "bin", source: "detected", score: 71, reason: "64-bit build in bin/; larger file" },
    { platform: "windows", exe: `${t}Launcher.exe`, args: [], working_dir: null, source: "detected", score: 48, reason: "launcher (slight penalty)" },
    { platform: "windows", exe: "tools/ConfigTool.exe", args: [], working_dir: null, source: "detected", score: 12, reason: "settings tool; deep path" },
    { platform: "linux", exe: "start.sh", args: [], working_dir: null, source: "gog", score: 90, reason: "GOG Linux start script" },
    { platform: "linux", exe: `game/${t}.x86_64`, args: [], working_dir: "game", source: "detected", score: 64, reason: "ELF executable matching the title" },
  ];
  return out.filter((c, i, a) => a.findIndex((o) => o.exe === c.exe && o.platform === c.platform) === i);
};

// ---- Android (an Android user agent, or `?android`) ------------------------------------------
const android = q.has("android") || /Android/.test(navigator.userAgent);
if (android) {
  config.device_name = "Pixel 8a";
  config.library_dir = "/storage/emulated/0/Download/Plume";
  const self = devices.find((d) => d.id === config.device_id)!;
  Object.assign(self, { name: config.device_name, platform: "android", accepts_commands: false, commands: [] });
  devices = devices.filter((d) => d.id !== "phone");
  const sep = (p: string) => p.replace("/home/deck/Games", config.library_dir);
  // Play time is not measured for games handed to another app.
  for (const g of games) if (g.install) Object.assign(g.install, { install_dir: sep(g.install.install_dir), playtime_secs: 0 });
}
const androidStatus = {
  storage_access: true, can_install_packages: false, library_dir: config.library_dir,
  apps: [
    { id: "winlator-cmod", name: "Winlator (cmod)", installed: false, direct: false },
    { id: "gamenative", name: "GameNative", installed: true, direct: true },
    { id: "gamehub", name: "GameHub", installed: true, direct: false },
  ],
  // `?runtime=ready|preparing|failed`: the built-in Windows runtime's state.
  runtime: {
    supported: true, unsupported_reason: null,
    preparing: q.get("runtime") === "preparing", ready: q.get("runtime") === "ready",
    stage: q.get("runtime") === "preparing" ? "download" : "", done: 61 * 1024 * 1024, total: 157728899,
    error: q.get("runtime") === "failed" ? "Downloading Winlator 11.3 failed: HTTP 503" : null, running: false,
  },
};

async function handle(cmd: string, a: Record<string, unknown> = {}): Promise<unknown> {
  const g = games.find((x) => x.info.id === a.id);
  // `?setup` (nothing configured) and `?down`: the server cannot be reached.
  if ((q.has("setup") || q.has("down")) && ["server_info", "list_games", "wishlist", "devices"].includes(cmd)) {
    throw `Plume server unreachable: error sending request for url (${config.server_url}/api/v1/${cmd})`;
  }
  switch (cmd) {
    case "platform_info": return { android };
    // ?update shows the "new version ready" bar.
    case "app_update_state":
      return { enabled: true, disabled_reason: null, mode: "auto", current_version: "0.1.11", phase: q.has("update") ? "ready" : "idle", install_kind: "silent", version: q.has("update") ? "0.1.12" : null, notes: null, release_url: "https://example.invalid/release", downloaded: 0, total: null, last_check: now, last_result: null };
    case "android_status": return androidStatus;
    case "android_request_storage": case "android_request_install_permission": case "android_open_runtime_settings": return null;
    case "android_send_runtime_log": return "20261224-201500-manual.log";
    case "android_prepare_runtime": return { ...androidStatus.runtime, preparing: true, stage: "download", error: null };
    case "save_reach": return a.id === "nebula-drifter" ? "sandboxed" : "reachable";
    case "get_launch_args":
      return { big_picture: q.has("bp"), forced: q.has("bp"), play: q.get("play") };
    case "get_config": return q.has("setup") ? { ...config, server_url: android ? "http://localhost:7878" : "", token: null } : config;
    case "server_info": case "save_config": case "test_connection": return { name: "Plume", version: "0.2.0", api_version: "1", auth_required: true };
    case "list_games": return games;
    case "game": return g;
    case "art": {
      const info = g?.info;
      if (!info) return null;
      const k = a.kind as string;
      const picked = artPicks[`${info.id}:${k}`];
      if (picked) return picked;
      if (!info.art?.[k as "cover"]) return null;
      return k === "cover" ? coverArt(info.id, info.title) : k === "hero" ? heroArt(info.id) : k === "logo" ? logoArt(info.id, info.title) : headerArt(info.id);
    }
    case "art_options": {
      // Variants drawn in the other games' colours stand in for IGDB / Steam / GOG images.
      const info = g?.info;
      if (!info) return [];
      const k = a.kind as string;
      const ids = Object.keys(palettes).filter((id) => id !== info.id).slice(0, k === "logo" ? 3 : 6);
      const make = (id: string) => (k === "cover" ? coverArt(id, info.title) : k === "hero" ? heroArt(id) : k === "logo" ? logoArt(id, info.title) : headerArt(id));
      await new Promise((r) => setTimeout(r, 600));
      return ids.map((id) => ({ url: make(id), chosen: artPicks[`${info.id}:${k}`] === make(id) }));
    }
    case "art_choose": case "art_upload": case "art_reset": {
      const info = g?.info;
      if (!info) throw "no such game";
      const key = `${info.id}:${a.kind as string}`;
      if (cmd === "art_reset") delete artPicks[key];
      else artPicks[key] = cmd === "art_upload" ? `data:image/png;base64,${a.data as string}` : (a.url as string);
      info.art = { cover: true, hero: true, logo: true, header: true, screenshots: [], ...info.art, rev: (info.art?.rev ?? 0) + 1 };
      return info;
    }
    case "playtime": {
      const p = g?.info.playtime;
      return { ...(p ?? { total_secs: 0, last_two_weeks_secs: 0, last_played_at: null, sessions: 0, now_playing: [] }), by_device: p ? [{ device_id: "d0", device_name: "Steam Deck", total_secs: Math.round(p.total_secs * 0.6), last_played_at: p.last_played_at }, { device_id: "d1", device_name: "Living room PC", total_secs: Math.round(p.total_secs * 0.4), last_played_at: now - 86400 * 4 }] : [], by_platform: p ? { proton: p.total_secs } : {}, recent: [] };
    }
    case "achievements": {
      const sum = g?.info.achievements;
      if (!sum || sum.sdk !== "galaxy") return { sdk: sum?.sdk ?? "none", schema: null, state: { unlocks: [], stats: [] } };
      return { sdk: "galaxy", schema: { origin: "override", achievements: mockAchievements, stats: [] }, state: { unlocks: mockAchievements.slice(0, 5).map((m, i) => ({ key: m.key, unlocked_at: now - 3700 - i * 86400 * 3 })), stats: [] } };
    }
    case "achievement_icon": return achIcon(a.key as string, !!a.locked);
    case "save_history": return g?.install ? [
      { game_id: g.info.id, revision_id: "9f3c2a71beef", parent_rev: "5d1e0c3a9f00", device_id: "d1", device_name: "Living room PC", created_at: now - 7200, size_bytes: 40000, content_size: 52000, file_count: 4 },
      { game_id: g.info.id, revision_id: "5d1e0c3a9f00", parent_rev: "1a7394390000", device_id: "d2", device_name: "fw13", created_at: now - 86400, size_bytes: 41000, content_size: 53000, file_count: 5 },
      ...Array.from({ length: 6 }, (_, i) => ({ game_id: g.info.id, revision_id: `1a73943${i}0000`, parent_rev: null, device_id: "d3", device_name: "LAPTOP-9EKM59BN", created_at: now - 86400 * (2 + i), size_bytes: 9400000, content_size: 9400000, file_count: 14 - i })),
    ] : [];
    case "restore_save": {
      if (g?.info.latest_save) g.info.latest_save = { ...g.info.latest_save, revision_id: a.revision as string };
      return g?.info.latest_save;
    }
    case "save_paths": return { game_id: a.id, source: g?.info.save_paths?.source ?? "none", platform: "windows", templates: g?.info.save_paths?.windows ?? [], roots: [] };
    case "devices": return structuredClone(devices);
    case "send_device_command": {
      const d = devices.find((x) => x.id === a.deviceId);
      if (!d) throw "unknown device";
      const c = command(++commandSeq, d.id, a.action as CommandAction, a.gameId as string, { created_at: now, updated_at: now });
      d.commands.push(c);
      return c;
    }
    case "cancel_device_command": {
      const c = devices.find((x) => x.id === a.deviceId)?.commands.find((x) => x.id === a.commandId);
      if (c) Object.assign(c, { status: "cancelled", message: "cancelled" });
      return null;
    }
    case "forget_device": devices = devices.filter((d) => d.id !== a.id); return null;
    case "wishlist": return wishlistItems;
    case "wishlist_remove": wishlistItems = wishlistItems.filter((w) => w.id !== a.id); return null;
    case "open_url": console.info("[mock] open_url", a.url); return null;
    case "discover_home": {
      await sleep(q.has("discoverslow") ? 4000 : 350);
      if (q.has("discoverfail")) throw "error sending request for url (https://catalog.gog.com/v1/catalog): connection timed out";
      // Steam screenshots are unreachable from the sandbox that renders the docs, so lead the hero with a GOG item.
      const lead = (sec: { id: string; items: DiscoverItem[] }) => { const n = sec.id === "spotlight" ? sec.items.findIndex((i) => i.gog_id != null) : 0; return n > 0 ? [...sec.items.slice(n), ...sec.items.slice(0, n)] : sec.items; };
      const sections = fx.home.sections.map((sec) => ({ ...sec, items: lead(sec).map(annotate) }));
      // "Recommended for you" from the server's taste profile: the mock reuses a shelf with reasons.
      const base = sections.find((s) => s.id !== "spotlight" && s.items.length >= 6);
      if (base && !q.has("norecs")) {
        const because = ["Because you play Nebula Drifter", "Because you play Ember Keep", "More Role-playing games"];
        sections.splice(1, 0, { id: "recommended", title: "Recommended for you", layout: "shelf", browse: null,
          items: [...base.items].reverse().map((i, n) => ({ ...i, feedback: (feedback[i.key] ?? null) as DiscoverItem["feedback"], reason: because[n % because.length] })) });
      }
      return { ...fx.home, sections, generated_at: Math.floor(Date.now() / 1000) - 240 };
    }
    case "discover_categories": return fx.home.categories;
    case "discover_browse": {
      await sleep(q.has("discoverslow") ? 3000 : 300);
      if (q.has("discoverfail")) throw "discover provider unavailable";
      return browse(a.query as BrowseQuery);
    }
    case "discover_item": {
      await sleep(q.has("discoverslow") ? 3000 : 250);
      if (q.has("discoverfail")) throw "discover item lookup failed (HTTP 502)";
      return detailFor(a.key as string);
    }
    case "discover_feedback_set": feedback[a.key as string] = (a.request as { kind: string }).kind; return { key: a.key, ...(a.request as object), created_at: now };
    case "discover_feedback_clear": delete feedback[a.key as string]; return null;
    case "discover_wishlist": {
      const it = allItems.find((i) => i.key === a.key);
      if (!it) throw "unknown item";
      const ex = wishlistItems.find((w) => w.gog_id === it.gog_id);
      if (ex) return ex;
      const w: WishlistItem = { id: ++wishSeq, title: it.title, igdb_id: null, steam_appid: null, platform: null, status: "wanted", game_id: null, notes: null, gog_id: it.gog_id ?? null, cover_url: it.cover_url ?? null, store_url: it.stores?.[0]?.url ?? null, created_at: now, updated_at: now };
      wishlistItems.push(w);
      return w;
    }
    case "active_installs": return [];
    case "install": case "verify": {
      // Report part of an install and stay there, so the progress UI can be looked at.
      await sleep(100);
      emit("install-progress", { game_id: a.id, phase: "downloading", files_done: 712, files_total: 1842, bytes_done: 1.4e9, bytes_total: 3.4e9, current_file: "game/NebulaDrifter_Data/Managed/Unity.RenderPipelines.Universal.Runtime.dll" });
      await sleep(600000);
      return null;
    }
    case "launch_candidates": return g ? candidatesFor(g) : [];
    case "pin_launch": {
      const pin = a.pin as LaunchPin;
      if (!g) throw "unknown game";
      g.info.meta.launch = { ...g.info.meta.launch, [pin.platform]: { exe: pin.exe, args: pin.args ?? [], working_dir: pin.working_dir ?? null } };
      g.info.launch_sources = { ...g.info.launch_sources, [pin.platform]: "pinned" } as GameInfo["launch_sources"];
      return g.info;
    }
    case "unpin_launch": {
      if (!g) throw "unknown game";
      const p = a.platform as Platform;
      g.info.launch_sources = { ...g.info.launch_sources, [p]: "detected" } as GameInfo["launch_sources"];
      return g.info;
    }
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
          emit("sync-conflict", { request_id: "r1", conflict: { game_id: a.id, title: g?.info.title, local: { revision: "aaaa1111bbbb", device_name: "Steam Deck", modified_at: now - 900, size_bytes: 48210, file_count: 5 }, cloud: { revision: "cccc2222dddd", device_name: "Living room PC", modified_at: now - 7200, size_bytes: 51944, file_count: 6 }, last_synced_at: now - 86400 * 2, since_sync: [
            { game_id: a.id, revision_id: "cccc2222dddd", parent_rev: "bbbb", device_id: "d1", device_name: "Living room PC", created_at: now - 7200, size_bytes: 1, content_size: 51944, file_count: 6 },
            { game_id: a.id, revision_id: "bbbb3333eeee", parent_rev: null, device_id: "d2", device_name: "fw13", created_at: now - 86400, size_bytes: 1, content_size: 50000, file_count: 6 },
          ] } });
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
      if (g?.info.achievements?.total) setTimeout(() => emit("achievement-unlocked", { game_id: a.id, key: "IRONMAN", name: "Iron Hull", description: "Finish a run without repairs.", unlocked_at: now, unlocked: 6, total: 8 }), 700);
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
