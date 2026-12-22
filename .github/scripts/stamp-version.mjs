// Write a release version into every manifest that carries one, so binaries, bundles and the
// APK report it. Usage: node .github/scripts/stamp-version.mjs 0.1.3
import { readFileSync, writeFileSync } from "node:fs";

const v = process.argv[2];
if (!/^\d+\.\d+\.\d+$/.test(v ?? "")) {
  console.error(`expected MAJOR.MINOR.PATCH, got ${v}`);
  process.exit(1);
}

// Fails only when the version field is missing. Stamping the version a file already has (the
// first release of a series, e.g. 0.1.0 over 0.1.0) leaves it unchanged and is fine.
function edit(path, re) {
  const before = readFileSync(path, "utf8");
  if (!re.test(before)) throw new Error(`${path}: version not found`);
  writeFileSync(path, before.replace(re, `$1"${v}"`));
  console.log(`${path} -> ${v}`);
}

// The first `version = "..."` after the given table header.
const tomlVersion = (header) => new RegExp(`(^\\[${header}\\][^\\[]*?^version = )"[^"]*"`, "m");

edit("Cargo.toml", tomlVersion("workspace\\.package"));
edit("apps/desktop/src-tauri/Cargo.toml", tomlVersion("package"));
for (const json of ["apps/desktop/src-tauri/tauri.conf.json", "apps/desktop/package.json"]) {
  edit(json, /("version":\s*)"[^"]*"/);
}
