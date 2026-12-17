// Regenerates dev/fixtures/discover.json by snapshotting a running Plume server (the server does all
// curation, so nothing is duplicated here). dev/mock.ts replays the snapshot for screenshots.
// Usage: node dev/fixtures/build.mjs   (PLUME_URL defaults to http://127.0.0.1:7999)
import { writeFileSync } from "node:fs";

const base = (process.env.PLUME_URL ?? "http://127.0.0.1:7999").replace(/\/$/, "") + "/api/v1/discover";
const get = async (p) => {
  const r = await fetch(base + p);
  if (!r.ok) throw new Error(`${p}: HTTP ${r.status}`);
  return r.json();
};

const home = await get("");
const categories = await get("/categories");
home.categories = categories;

// Details for every spotlight item plus the first few of each other section.
const keys = new Set();
for (const s of home.sections) for (const it of s.items.slice(0, s.layout === "hero" ? s.items.length : 3)) keys.add(it.key);

const details = {};
for (const key of keys) {
  try {
    const d = await get(`/items/${encodeURIComponent(key)}`);
    details[key] = {
      description: (d.description ?? "").slice(0, 900),
      developers: d.developers ?? [], publishers: d.publishers ?? [],
      tags: (d.tags ?? []).slice(0, 12), features: d.features ?? [],
      screenshots: (d.screenshots ?? []).slice(0, 8),
      videos: (d.videos ?? []).slice(0, 3),
    };
  } catch (e) { console.warn("detail failed", key, e.message); }
}

writeFileSync(new URL("./discover.json", import.meta.url), JSON.stringify({ home, details }));
console.log("sections", home.sections.map((s) => `${s.id}(${s.items.length})`).join(" "), "details", Object.keys(details).length);
