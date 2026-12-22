// Renders the UI against the mock IPC (dev/mock.ts) and saves screenshots.
// Usage: npm run dev (port 1420) in another shell, then `node dev/screenshots.mjs`.
// Shots use the default Graphite theme; the `classic-*` ones show the Classic theme.
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");

const base = process.env.PLUME_URL ?? "http://localhost:1420/";
const out = new URL("../docs/screenshots/", import.meta.url).pathname;
// Store art comes from the real GOG CDN; route Chromium through the sandbox proxy when one is set.
const proxy = process.env.HTTPS_PROXY ? { server: process.env.HTTPS_PROXY, bypass: "localhost,127.0.0.1" } : undefined;
const browser = await chromium.launch({ proxy });

/** Waits for every <img> on the page (remote store art included) to finish loading. */
async function settle(page, ms = 9000) {
  await page.waitForTimeout(500);
  await page.waitForFunction(() => [...document.images].every((i) => i.complete), null, { timeout: ms }).catch(() => {});
  await page.waitForTimeout(900);
}
const nav = (p, name) => p.getByRole("tab", { name }).click();

const only = process.env.ONLY?.split(",");
async function shot(name, query, act, theme) {
  if (only && !only.some((o) => name.startsWith(o))) return;
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  if (theme) await ctx.addInitScript((t) => localStorage.setItem("plume.theme", t), theme);
  const page = await ctx.newPage();
  page.on("console", (m) => ["error", "warning"].includes(m.type()) && console.log(`[${name}] ${m.type()}: ${m.text()}`));
  page.on("pageerror", (e) => console.log(`[${name}] pageerror: ${e.message}`));
  await page.goto(`${base}?mock&${query}`);
  await page.waitForTimeout(900);
  if (act) await act(page);
  await settle(page);
  await page.screenshot({ path: `${out}${name}.jpg`, type: "jpeg", quality: 85 });
  await ctx.close();
}
const key = (p, k, n = 1) => (async () => { for (let i = 0; i < n; i++) { await p.keyboard.press(k); await p.waitForTimeout(120); } })();

await shot("desktop-library", "");
await shot("desktop-detail", "detail=nebula-drifter");
await shot("desktop-metadata-match", "detail=nebula-drifter", async (p) => {
  await p.getByText("Options").click();
  await p.getByText("Fix metadata match").click();
  await p.waitForTimeout(500);
});
await shot("desktop-settings", "", async (p) => { await p.getByRole("tab", { name: "Settings" }).click(); });
await shot("desktop-settings-theme", "", async (p) => {
  await p.getByRole("tab", { name: "Settings" }).click();
  await p.getByRole("group", { name: "Theme" }).evaluate((el) => el.closest("fieldset").scrollIntoView({ block: "center" }));
});
await shot("classic-library", "", null, "classic");
await shot("classic-detail", "detail=nebula-drifter", null, "classic");
await shot("bigpicture-shelves", "bp", async (p) => { await key(p, "ArrowRight", 2); });
await shot("bigpicture-shelves-all", "bp", async (p) => { await key(p, "ArrowDown", 2); await key(p, "ArrowRight", 1); });
await shot("bigpicture-detail", "bp", async (p) => { await p.keyboard.press("Enter"); });
await shot("bigpicture-options", "bp", async (p) => { await key(p, "x"); });
await shot("bigpicture-search", "bp", async (p) => { await key(p, "y"); await p.keyboard.type("dr"); });
await shot("bigpicture-menu", "bp", async (p) => { await key(p, "F1"); });
await shot("bigpicture-conflict", "bp&conflict", async (p) => { await p.waitForTimeout(300); });
await shot("play-launching", "play=nebula-drifter&slow");
await shot("play-running", "play=nebula-drifter&running", async (p) => { await p.waitForTimeout(1500); });
await shot("play-conflict", "play=ember-keep&conflict");
await shot("play-result", "play=nebula-drifter", async (p) => { await p.waitForTimeout(2200); });
await shot("desktop-devices", "", async (p) => { await nav(p, "Devices"); });
// ---- Discover / launch picker / unpacking ----
await shot("discover-home", "", async (p) => { await nav(p, "Discover"); await p.mouse.move(760, 330); /* hover pauses the spotlight */ await settle(p); });
await shot("discover-browse", "", async (p) => {
  await nav(p, "Discover");
  await p.locator(".shelf", { hasText: "Top rated" }).getByRole("button", { name: /See all/ }).click();
  await settle(p);
});
await shot("discover-item", "", async (p) => {
  await nav(p, "Discover");
  await p.getByRole("button", { name: "View store page" }).first().click();
  await settle(p);
});
await shot("discover-error", "discoverfail", async (p) => { await nav(p, "Discover"); });
await shot("discover-wishlist", "", async (p) => { await nav(p, "Wishlist"); await settle(p); });
await shot("bigpicture-discover", "bp", async (p) => { await key(p, "e"); await settle(p); await key(p, "ArrowRight", 2); });
await shot("bigpicture-discover-item", "bp", async (p) => { await key(p, "e"); await settle(p); await key(p, "ArrowRight", 1); await p.keyboard.press("Enter"); await settle(p); });
await shot("bigpicture-discover-browse", "bp", async (p) => { await key(p, "e"); await settle(p); await key(p, "y"); await p.keyboard.type("heroes"); await settle(p); });
await shot("bigpicture-wishlist", "bp", async (p) => { await key(p, "e", 2); await settle(p); });
await shot("launch-picker", "detail=nebula-drifter", async (p) => {
  await p.getByText("Options").click();
  await p.getByText("Choose executable…").click();
  await p.waitForTimeout(700);
});
await shot("library-unpacking", "detail=silent-harbor");
await shot("bigpicture-unpacking", "bp", async (p) => { await key(p, "ArrowDown", 2); await key(p, "ArrowRight", 4); });
await browser.close();
