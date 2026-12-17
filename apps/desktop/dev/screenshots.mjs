// Renders the UI against the mock IPC (dev/mock.ts) and saves screenshots.
// Usage: npm run dev (port 1420) in another shell, then `node dev/screenshots.mjs`.
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");

const base = process.env.PLUME_URL ?? "http://localhost:1420/";
const out = new URL("../docs/screenshots/", import.meta.url).pathname;
const browser = await chromium.launch();

async function shot(name, query, act) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
  const page = await ctx.newPage();
  page.on("console", (m) => ["error", "warning"].includes(m.type()) && console.log(`[${name}] ${m.type()}: ${m.text()}`));
  page.on("pageerror", (e) => console.log(`[${name}] pageerror: ${e.message}`));
  await page.goto(`${base}?mock&${query}`);
  await page.waitForTimeout(900);
  if (act) await act(page);
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${out}${name}.png` });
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
await browser.close();
