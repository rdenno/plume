// Regenerates dev/fixtures/discover.json from the live GOG catalog (a trimmed, DiscoverHome-shaped
// snapshot used by dev/mock.ts so screenshots show real store art). Usage: node dev/fixtures/build.mjs
import { writeFileSync } from "node:fs";

const CAT = "https://catalog.gog.com/v1/catalog?productType=in:game,pack&countryCode=US&currencyCode=USD&locale=en-US";
const IMG = "https://images.gog-statics.com/";
const get = async (u) => (await fetch(u)).json();
const strip = (h) =>
  h.replace(/<(video|script|style)[\s\S]*?<\/\1>/gi, "").replace(/<br\s*\/?>|<\/p>|<\/li>|<\/h\d>/gi, "\n").replace(/<[^>]+>/g, "")
    .replace(/&amp;/g, "&").replace(/&quot;/g, '"').replace(/&#39;|&rsquo;/g, "'").replace(/&nbsp;/g, " ").replace(/&[a-z]+;/g, " ")
    .replace(/[ \t]+/g, " ").replace(/\n\s*\n+/g, "\n\n").trim();
const hashOf = (u) => (u ? u.replace(IMG, "").replace(/\..*$/, "") : null);
const fmt = (u, f) => (u ? `${IMG}${hashOf(u)}${f}.jpg` : null);
const details = {};
const toItem = (p, withDetail = false) => {
  const pr = p.price;
  const disc = pr?.discount ? Math.abs(parseInt(pr.discount, 10)) : 0;
  const key = `gog:${p.id}`;
  const rd = p.releaseDate ? p.releaseDate.replace(/\./g, "-") : null;
  const item = {
    key, title: p.title,
    cover_url: fmt(p.coverVertical, "_392"),
    header_url: fmt(p.coverHorizontal, "_product_card_v2_mobile_slider_639"),
    hero_url: p.galaxyBackgroundImage ? fmt(p.galaxyBackgroundImage, "_bg_crop_1366x655") : null,
    release_date: rd, release_year: rd ? +rd.slice(0, 4) : null,
    coming_soon: p.productState === "coming-soon" || (rd && rd > new Date().toISOString().slice(0, 10)),
    genres: (p.genres ?? []).map((g) => g.name),
    price: pr ? { final_formatted: pr.final, base_formatted: disc ? pr.base : null, discount_percent: disc, currency: pr.finalMoney?.currency ?? "USD", is_free: pr.finalMoney?.amount === "0.00" } : null,
    rating: p.reviewsRating ? p.reviewsRating * 2 : null,
    drm_free: true,
    platforms: (p.operatingSystems ?? []).map((o) => (o === "osx" ? "macos" : o)),
    stores: [{ store: "gog", url: p.storeLink }],
    igdb_id: null, steam_appid: null, gog_id: +p.id, owned_game_id: null, wishlist_id: null,
  };
  details[key] = {
    developers: p.developers ?? [], publishers: p.publishers ?? [],
    tags: (p.tags ?? []).slice(0, 12).map((t) => t.name),
    features: [...new Set((p.features ?? []).map((f) => f.name))],
    screenshots: (p.screenshots ?? []).slice(0, 8).map((s) => s.replace("{formatter}", "ggvgm_2x")),
    logo: p.logo ?? null,
  };
  return item;
};
const q = async (extra, n) => (await get(`${CAT}&limit=${n}&${extra}`));

const trending = await q("order=desc:trending", 24);
const deals = await q("order=desc:discount&discounted=eq:true", 12);
const upcoming = await q("order=desc:releaseDate&releaseStatuses=in:upcoming", 12);
const fresh = await q("order=desc:releaseDate&releaseStatuses=in:new-arrival", 16);
const genres = { rpg: "Role-playing", strategy: "Strategy", simulation: "Simulation", adventure: "Adventure" };
const genreRes = {};
for (const g of Object.keys(genres)) genreRes[g] = await q(`order=desc:trending&genres=in:${g}`, 16);

const sections = [];
const spot = trending.products.filter((p) => p.galaxyBackgroundImage && p.logo).slice(0, 6).map(toItem);
sections.push({ id: "spotlight", title: "Spotlight", layout: "hero", items: spot, browse: null });
sections.push({ id: "trending", title: "Trending now", layout: "shelf", items: trending.products.slice(0, 18).map(toItem), browse: { sort: "trending" } });
sections.push({ id: "deals", title: "Special offers", layout: "capsules", items: deals.products.slice(0, 8).map(toItem), browse: { sort: "discount", on_sale: true } });
sections.push({ id: "new", title: "New releases", layout: "shelf", items: fresh.products.map(toItem), browse: { sort: "new" } });
sections.push({ id: "upcoming", title: "Coming soon", layout: "capsules", items: upcoming.products.slice(0, 8).map(toItem), browse: { sort: "upcoming" } });
for (const [g, name] of Object.entries(genres)) sections.push({ id: `genre-${g}`, title: name, layout: "shelf", items: genreRes[g].products.map(toItem), browse: { category: g, sort: "trending" } });

const categories = [
  ...trending.filters.fullGenresList.filter((g) => g.level === 1).map((g) => ({ id: g.slug, name: g.name, kind: "genre" })),
  ...trending.filters.fullTagsList.slice(0, 12).map((t) => ({ id: `tag:${t.slug}`, name: t.name, kind: "tag" })),
];

// Descriptions for the spotlight items (api.gog.com v2).
for (const it of sections[0].items) {
  try {
    const d = await get(`https://api.gog.com/v2/games/${it.gog_id}?locale=en-US`);
    details[it.key].description = strip(d.description ?? "").slice(0, 900);
    details[it.key].videos = (d._embedded.videos ?? []).slice(0, 3).map((v) => ({ thumbnail: v._links.thumbnail.href, url: null, page_url: `https://www.youtube.com/watch?v=${v.videoId}` }));
  } catch (e) { console.warn("detail failed", it.key, e.message); }
}
const home = { sections, categories, providers: ["gog"], generated_at: Math.floor(Date.now() / 1000) };
writeFileSync(new URL("./discover.json", import.meta.url), JSON.stringify({ home, details }, null, 0));
console.log("items", sections.reduce((n, s) => n + s.items.length, 0), "categories", categories.length);
