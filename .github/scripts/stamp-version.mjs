// Write a release version into every manifest that carries one, so binaries, bundles and the
// APK report it. Usage: node .github/scripts/stamp-version.mjs 0.1.3
import { readFileSync, writeFileSync } from "node:fs";

const v = process.argv[2];
if (!/^\d+\.\d+\.\d+$/.test(v ?? "")) {
  console.error(`expected MAJOR.MINOR.PATCH, got ${v}`);
  process.exit(1);
}

function edit(path, fn) {
  const before = readFileSync(path, "utf8");
  const after = fn(before);
  if (after === before) throw new Error(`${path}: version not found`);
  writeFileSync(path, after);
  console.log(`${path} -> ${v}`);
}

// The first `version = "..."` after the given table header.
const tomlVersion = (header) => (s) =>
  s.replace(new RegExp(`(^\\[${header}\\][^\\[]*?^version = )"[^"]*"`, "m"), `$1"${v}"`);

edit("Cargo.toml", tomlVersion("workspace\\.package"));
edit("apps/desktop/src-tauri/Cargo.toml", tomlVersion("package"));
for (const json of ["apps/desktop/src-tauri/tauri.conf.json", "apps/desktop/package.json"]) {
  edit(json, (s) => s.replace(/("version":\s*)"[^"]*"/, `$1"${v}"`));
}
