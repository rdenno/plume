export function bytes(n: number): string {
  if (!n) return "0 B";
  const u = ["B", "KB", "MB", "GB", "TB"];
  const i = Math.min(u.length - 1, Math.floor(Math.log(n) / Math.log(1024)));
  const v = n / 1024 ** i;
  return `${v >= 100 || i === 0 ? v.toFixed(0) : v.toFixed(1)} ${u[i]}`;
}

/** The "Update available" chip of a game: with the new version, and whether it is still
 *  being tried out on the server (then it is not installed on its own). */
export function updateChip(info: { file_update?: { version_to?: string | null; trial: boolean } | null }): { label: string; title: string } {
  const fu = info.file_update;
  const label = fu?.version_to ? `Update: ${fu.version_to}` : "Update available";
  const title = fu?.trial
    ? "New files being tested on your server: installed when you press Update, not on its own"
    : "New files on your server";
  return { label, title };
}

export function when(ts: number | null | undefined): string {
  if (!ts) return "unknown";
  return new Date(ts * 1000).toLocaleString(undefined, {
    year: "numeric", month: "short", day: "numeric", hour: "2-digit", minute: "2-digit",
  });
}

export function ago(ts: number | null | undefined): string {
  if (!ts) return "never";
  const s = Math.max(0, Date.now() / 1000 - ts);
  if (s < 60) return "just now";
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  if (s < 86400 * 30) return `${Math.floor(s / 86400)} d ago`;
  return when(ts);
}

export function duration(secs: number): string {
  if (secs < 60) return `${secs}s`;
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  return h ? `${h}h ${m}m` : `${m}m`;
}

export const short = (rev: string | null | undefined) => (rev ? rev.slice(0, 8) : "none");

import type { AcquisitionProgress, GameInfo, ArtKind, SavePathSource, LaunchSource, Platform, GameView, UnpackStatus, UnpackProgress, GameSize } from "./types";

export function hasArt(info: GameInfo, kind: ArtKind): boolean {
  return info.art?.[kind] ?? (kind === "cover" && info.has_cover);
}

export function saveStatus(src: SavePathSource | undefined): string {
  switch (src) {
    case "ludusavi": return "Cloud saves: found via Ludusavi";
    case "detected": return "Cloud saves: detected automatically";
    case "manifest": return "Cloud saves: from plume.toml";
    default: return "Cloud saves: will be detected on first play";
  }
}

export function sourceLabel(s: string): string {
  return s === "igdb" ? "IGDB" : s === "steam" ? "Steam" : "Manual";
}

export function isReady(g: { info: GameInfo }): boolean {
  return (g.info.source?.status ?? "ready") === "ready";
}
/** The unpack job's progress, while one runs. */
export function unpackProgress(info: GameInfo): UnpackProgress | null {
  return info.source?.status === "unpacking" ? (info.source.progress ?? null) : null;
}
/** "Installing 43%" */
export function unpackLabel(info: GameInfo): string {
  const p = unpackProgress(info);
  if (!p) return statusLabel(info.source?.status ?? "ready");
  const verb = p.phase === "installing" ? "Installing" : "Unpacking";
  return p.percent != null ? `${verb} ${p.percent}%` : `${verb}…`;
}
/** "21.5 GB of about 50.0 GB" */
export function unpackAmount(p: UnpackProgress): string {
  if (!p.bytes_total) return `${bytes(p.bytes_done)} so far`;
  return `${bytes(p.bytes_done)} of ${p.estimated ? "about " : ""}${bytes(p.bytes_total)}`;
}
/** "52.3 GB installed", "107 GB download", "about 60 GB" */
export function sizeLabel(s: GameSize): string {
  const b = bytes(s.bytes);
  return s.kind === "stated" ? `about ${b}` : `${b} ${s.kind === "installed" ? "installed" : "download"}`;
}
/** Where a size comes from and what it leaves out. */
export function sizeTitle(s: GameSize): string {
  const from = {
    installed: "Files on disk, according to Steam",
    download: "Size of GOG's installer; the installed game is usually larger",
    stated: "Disk space the Steam page asks for",
  }[s.kind];
  const more = [
    s.download_bytes ? `${bytes(s.download_bytes)} download on Steam` : "",
    s.dlc_bytes ? `DLC adds up to ${bytes(s.dlc_bytes)}` : "",
  ].filter(Boolean);
  return [from, ...more].join(". ") + ".";
}
export function statusLabel(st: UnpackStatus): string {
  switch (st) {
    case "pending": return "Queued";
    case "unpacking": return "Unpacking…";
    case "failed": return "Failed";
    case "unsupported": return "Unsupported";
    default: return "Ready";
  }
}
/** Explains a not-ready game to the user. */
export function statusMessage(g: GameView | { info: GameInfo }): string {
  const s = g.info.source;
  if (!s) return "";
  const kind = s.kind === "installer" ? "installer" : "archive";
  switch (s.status) {
    case "pending": return `Waiting to unpack the ${kind} on the server…`;
    case "unpacking": return s.progress?.phase === "installing" ? "The server is running this game's installer. This can take a while." : `The server is unpacking this ${kind}…`;
    case "failed": return s.message ?? `Unpacking the ${kind} failed.`;
    case "unsupported": return s.message ?? `The server can't unpack this ${kind}.`;
    default: return "";
  }
}
export function launchSourceLabel(s: LaunchSource | undefined): string {
  switch (s) {
    case "manifest": return "set in plume.toml";
    case "pinned": return "chosen by you";
    case "gog": return "detected from GOG info";
    case "ludusavi": return "detected from the Ludusavi database";
    case "detected": return "detected automatically";
    default: return "not detected";
  }
}
export function hostPlatform(): Platform {
  const p = (typeof navigator !== "undefined" ? navigator.userAgent : "").toLowerCase();
  return p.includes("windows") ? "windows" : p.includes("mac") ? "macos" : "linux";
}
/** The launch target to display: the host platform's, else any platform that has one. */
export function launchTargetFor(info: GameInfo): { platform: Platform; exe: string; source: LaunchSource } | null {
  const host = hostPlatform();
  const order: Platform[] = [host, "windows", "linux", "macos"];
  for (const p of order) {
    const exe = info.meta.launch?.[p]?.exe;
    if (exe) return { platform: p, exe, source: info.launch_sources?.[p] ?? "none" };
  }
  return null;
}


const STAGE_LABEL: Record<AcquisitionProgress["stage"], string> = {
  searching: "Searching",
  needs_attention: "Needs you",
  not_found: "Not found",
  queued: "Queued",
  downloading: "Downloading",
  paused: "Paused",
  importing: "Importing",
  update_available: "Update available",
  failed: "Failed",
};

/** "Downloading 43% · 2m left" */
export function progressLabel(p: AcquisitionProgress, update = false): string {
  let s = STAGE_LABEL[p.stage] ?? p.stage;
  if (update && ["queued", "downloading", "paused", "importing"].includes(p.stage)) s = `Update: ${s.toLowerCase()}`;
  if (p.percent != null && (p.stage === "downloading" || p.stage === "paused")) s += ` ${Math.floor(p.percent)}%`;
  if (p.eta_secs && p.stage === "downloading") s += ` · ${duration(p.eta_secs)} left`;
  return s;
}

/** Chip colour for a stage. */
export function progressTone(p: AcquisitionProgress): "ok" | "info" | "warn" {
  if (p.stage === "failed" || p.stage === "needs_attention" || p.stage === "not_found") return "warn";
  if (p.stage === "update_available") return "ok";
  return "info";
}
