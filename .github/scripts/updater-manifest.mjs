// Write `latest.json`, the manifest the desktop app's updater (tauri-plugin-updater) reads from
// https://github.com/<repo>/releases/latest/download/latest.json. It lists every bundle that has
// an updater signature (`<bundle>.sig`, made by `tauri build` with createUpdaterArtifacts and the
// TAURI_SIGNING_PRIVATE_KEY secret). Without signatures it writes nothing and the release goes
// out as before.
//
// Usage: node .github/scripts/updater-manifest.mjs <dir> <version> <owner/repo>
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const ARCH = { x64: "x86_64", amd64: "x86_64", x86_64: "x86_64", arm64: "aarch64", aarch64: "aarch64" };

/** The updater target (`{os}-{arch}-{installer}`) of a bundle file name, or null. */
export function targetOf(name) {
  const arch = (re, fallback = null) => ARCH[name.match(re)?.[1]] ?? fallback;
  if (/-setup\.exe$/i.test(name)) return withArch("windows", arch(/_(x64|arm64)-setup\.exe$/i), "nsis");
  if (/\.msi$/i.test(name)) return withArch("windows", arch(/_(x64|arm64)_[^_]+\.msi$/i), "msi");
  if (/\.AppImage$/.test(name)) return withArch("linux", arch(/_(amd64|aarch64)\.AppImage$/), "appimage");
  if (/\.deb$/.test(name)) return withArch("linux", arch(/_(amd64|arm64)\.deb$/), "deb");
  if (/\.rpm$/.test(name)) return withArch("linux", arch(/\.(x86_64|aarch64)\.rpm$/), "rpm");
  // `Plume.app.tar.gz` carries no architecture; the release builds macOS on Apple silicon only.
  if (/\.app\.tar\.gz$/.test(name)) return withArch("darwin", arch(/_(x64|aarch64)\.app\.tar\.gz$/, "aarch64"), "app");
  return null;
}

function withArch(os, arch, installer) {
  return arch ? `${os}-${arch}-${installer}` : null;
}

/** Without an entry for its own bundle type, an install falls back to `{os}-{arch}`. Only
 *  bundles that can replace any install of that OS get it: not a .deb over an AppImage. */
const FALLBACK = { nsis: true, app: true };

/** The manifest for `files` (name -> signature text). */
export function manifest(files, version, repo, date = new Date()) {
  const platforms = {};
  const base = `https://github.com/${repo}/releases/download/v${version}`;
  for (const [name, signature] of Object.entries(files).sort()) {
    const target = targetOf(name);
    if (!target) continue;
    const entry = { signature: signature.trim(), url: `${base}/${encodeURIComponent(name)}` };
    platforms[target] = entry;
    const [os, arch, installer] = target.split("-");
    if (FALLBACK[installer]) platforms[`${os}-${arch}`] = entry;
  }
  return {
    version,
    notes: `https://github.com/${repo}/releases/tag/v${version}`,
    pub_date: date.toISOString(),
    platforms,
  };
}

function main([dir, version, repo]) {
  if (!dir || !/^\d+\.\d+\.\d+$/.test(version ?? "") || !/^[\w.-]+\/[\w.-]+$/.test(repo ?? "")) {
    console.error("usage: updater-manifest.mjs <dir> <MAJOR.MINOR.PATCH> <owner/repo>");
    process.exit(1);
  }
  const files = {};
  for (const sig of readdirSync(dir).filter((f) => f.endsWith(".sig"))) {
    const name = sig.slice(0, -4);
    if (existsSync(join(dir, name))) files[name] = readFileSync(join(dir, sig), "utf8");
  }
  const m = manifest(files, version, repo);
  if (!Object.keys(m.platforms).length) {
    console.log("No updater signatures: latest.json not written (the app will not see this release).");
    return;
  }
  writeFileSync(join(dir, "latest.json"), JSON.stringify(m, null, 2) + "\n");
  console.log(`latest.json: ${Object.keys(m.platforms).join(", ")}`);
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) main(process.argv.slice(2));
