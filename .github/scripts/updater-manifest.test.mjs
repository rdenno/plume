// node --test .github/scripts/updater-manifest.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { manifest, targetOf } from "./updater-manifest.mjs";

test("release asset names map to updater targets", () => {
  // The names of the v0.1.8 release assets.
  assert.equal(targetOf("Plume_0.1.8_x64-setup.exe"), "windows-x86_64-nsis");
  assert.equal(targetOf("Plume_0.1.8_x64_en-US.msi"), "windows-x86_64-msi");
  assert.equal(targetOf("Plume_0.1.8_amd64.AppImage"), "linux-x86_64-appimage");
  assert.equal(targetOf("Plume_0.1.8_amd64.deb"), "linux-x86_64-deb");
  assert.equal(targetOf("Plume-0.1.8-1.x86_64.rpm"), "linux-x86_64-rpm");
  assert.equal(targetOf("Plume.app.tar.gz"), "darwin-aarch64-app");
  assert.equal(targetOf("Plume_0.1.8_arm64.deb"), "linux-aarch64-deb");
  for (const other of ["SHA256SUMS.txt", "plume-android-v0.1.8-arm64.apk", "plume-server-v0.1.8-x86_64-pc-windows-msvc.zip", "Plume_0.1.8_x64.dmg"]) {
    assert.equal(targetOf(other), null, other);
  }
});

test("manifest lists signed bundles, with OS fallbacks only where safe", () => {
  const m = manifest(
    {
      "Plume_0.1.9_x64-setup.exe": "sig-nsis\n",
      "Plume_0.1.9_x64_en-US.msi": "sig-msi",
      "Plume_0.1.9_amd64.AppImage": "sig-appimage",
      "Plume_0.1.9_amd64.deb": "sig-deb",
    },
    "0.1.9",
    "rdenno/plume",
    new Date("2026-12-24T00:00:00Z"),
  );
  assert.equal(m.version, "0.1.9");
  assert.equal(m.pub_date, "2026-12-24T00:00:00.000Z");
  assert.deepEqual(m.platforms["windows-x86_64-nsis"], {
    signature: "sig-nsis",
    url: "https://github.com/rdenno/plume/releases/download/v0.1.9/Plume_0.1.9_x64-setup.exe",
  });
  assert.equal(m.platforms["windows-x86_64"].signature, "sig-nsis");
  assert.equal(m.platforms["windows-x86_64-msi"].signature, "sig-msi");
  assert.equal(m.platforms["linux-x86_64-appimage"].signature, "sig-appimage");
  assert.equal(m.platforms["linux-x86_64-deb"].signature, "sig-deb");
  // A deb install must never be handed an AppImage, nor the reverse.
  assert.equal(m.platforms["linux-x86_64"], undefined);
});

test("no signatures, no platforms", () => {
  assert.deepEqual(manifest({}, "0.1.9", "rdenno/plume").platforms, {});
});
