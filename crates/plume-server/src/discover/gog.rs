//! GOG provider: the public catalog (`catalog.gog.com`) and product detail (`api.gog.com`).
//!
//! Image formatters (verified against the live CDN):
//! * portrait cover: `coverVertical` (`<hash>.jpg`) + `_glx_vertical_cover.jpg`
//! * landscape capsule: `coverHorizontal` (a multi-MB PNG as is) + `_product_card_v2_mobile_slider_639.jpg`
//! * hero: `galaxyBackgroundImage` as is, else the first screenshot with `ggvgl_2x`
//! * screenshots (`…_{formatter}.jpg` templates): `ggvgl_2x` (large)

use std::time::Duration;

use anyhow::Context;
use plume_core::api::{DiscoverCategory, DiscoverItem, StoreLink, VideoLink};
use serde_json::Value;

use crate::config::DiscoverConfig;

pub const DEFAULT_CATALOG: &str = "https://catalog.gog.com";
pub const DEFAULT_API: &str = "https://api.gog.com";

pub const FMT_COVER: &str = "glx_vertical_cover";
pub const FMT_CAPSULE: &str = "product_card_v2_mobile_slider_639";
pub const FMT_SCREENSHOT: &str = "ggvgl_2x";

/// Parameters of one catalog request (before locale is added).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CatalogQuery {
    /// e.g. `desc:trending`
    pub order: String,
    pub genre: Option<String>,
    pub tag: Option<String>,
    pub feature: Option<String>,
    /// `upcoming` | `new-arrival`
    pub release_status: Option<&'static str>,
    pub query: Option<String>,
    pub page: u32,
    pub limit: u32,
}

/// Whether a GOG pack's title names several games. GOG has no field for this: single-game packs
/// and bundles both have `productType: "pack"`, and both may list no `editions`.
pub fn is_bundle_title(title: &str) -> bool {
    let t = title.to_lowercase();
    let words: Vec<&str> = t
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let has = |w: &str| words.contains(&w);
    if [
        "bundle",
        "collection",
        "trilogy",
        "duology",
        "quadrilogy",
        "anthology",
    ]
    .iter()
    .any(|w| has(w))
    {
        return true;
    }
    if t.contains("complete series") || t.contains("two pack") || t.contains("dual pack") {
        return true;
    }
    // "6-pack", "3 pack"
    if words
        .windows(2)
        .any(|w| w[1] == "pack" && w[0].bytes().all(|b| b.is_ascii_digit()))
    {
        return true;
    }
    // "1+2", "1+2+3", "1 + 2", "1 & 2". A "+" between names is not enough: "Diablo + Hellfire"
    // is one game with its expansion (so "DOOM + DOOM II" stays too).
    let compact: String = t.chars().filter(|c| !c.is_whitespace()).collect();
    compact
        .as_bytes()
        .windows(3)
        .any(|w| w[0].is_ascii_digit() && (w[1] == b'+' || w[1] == b'&') && w[2].is_ascii_digit())
}

impl CatalogQuery {
    pub fn new(order: &str, limit: u32) -> Self {
        Self {
            order: order.to_string(),
            page: 1,
            limit,
            ..Self::default()
        }
    }
    pub fn genre(mut self, g: &str) -> Self {
        self.genre = Some(g.to_string());
        self
    }
    pub fn tag(mut self, t: &str) -> Self {
        self.tag = Some(t.to_string());
        self
    }
    pub fn status(mut self, s: &'static str) -> Self {
        self.release_status = Some(s);
        self
    }

    /// Catalog query-string parameters.
    pub fn params(&self, cfg: &DiscoverConfig) -> Vec<(String, String)> {
        let mut p = vec![
            ("limit".to_string(), self.limit.to_string()),
            ("page".to_string(), self.page.max(1).to_string()),
            ("order".to_string(), self.order.clone()),
            // Packs are kept: GOG sells many single games as a pack (editions, GOTY,
            // "Remastered"). Multi-game bundles are dropped in `parse_product`.
            ("productType".to_string(), "in:game,pack".to_string()),
            ("countryCode".to_string(), cfg.country.clone()),
            ("currencyCode".to_string(), "USD".to_string()),
            ("locale".to_string(), cfg.locale.clone()),
        ];
        if let Some(g) = &self.genre {
            p.push(("genres".into(), format!("in:{g}")));
        }
        if let Some(t) = &self.tag {
            p.push(("tags".into(), format!("in:{t}")));
        }
        if let Some(f) = &self.feature {
            p.push(("features".into(), format!("in:{f}")));
        }
        if let Some(s) = self.release_status {
            p.push(("releaseStatuses".into(), format!("in:{s}")));
        }
        if let Some(q) = &self.query {
            p.push(("query".into(), format!("like:{q}")));
        }
        p
    }
}

#[derive(Debug, Clone, Default)]
pub struct CatalogPage {
    pub items: Vec<DiscoverItem>,
    pub page: u32,
    pub pages: u32,
    pub total: u64,
}

/// Parsed product detail (v2, or the v1 fallback).
#[derive(Debug, Clone, Default)]
pub struct GogDetail {
    pub id: u64,
    pub title: String,
    pub description_html: String,
    pub developers: Vec<String>,
    pub publishers: Vec<String>,
    pub tags: Vec<String>,
    pub features: Vec<String>,
    pub screenshots: Vec<String>,
    pub videos: Vec<VideoLink>,
    pub cover: Option<String>,
    pub hero: Option<String>,
    pub store_url: Option<String>,
    /// `YYYY-MM-DD`
    pub release_date: Option<String>,
    /// (name, slug) of the product's genres, top level first.
    pub genres: Vec<(String, String)>,
}

#[derive(Clone)]
pub struct Gog {
    http: reqwest::Client,
    catalog: String,
    api: String,
    cfg: DiscoverConfig,
}

fn s(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string).filter(|x| !x.is_empty())
}

/// `<hash>.png` -> `<hash>_<formatter>.jpg`; `..._{formatter}.jpg` templates are substituted.
pub fn format_image(url: &str, formatter: &str) -> String {
    let url = if let Some(rest) = url.strip_prefix("//") {
        format!("https://{rest}")
    } else {
        url.to_string()
    };
    if url.contains("{formatter}") {
        return url.replace("{formatter}", formatter);
    }
    let stem = ["jpg", "jpeg", "png", "webp"]
        .iter()
        .find_map(|e| url.strip_suffix(&format!(".{e}")))
        .unwrap_or(&url);
    format!("{stem}_{formatter}.jpg")
}

/// `2023.08.03` / `2023-08-03T00:00:00+02:00` -> `2023-08-03`.
pub fn iso_date(d: &str) -> Option<String> {
    let d: String = d.chars().take(10).collect();
    let parts: Vec<&str> = d.split(['.', '-']).collect();
    if parts.len() == 3
        && parts[0].len() == 4
        && parts[1].len() == 2
        && parts[2].len() == 2
        && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_digit()))
    {
        Some(format!("{}-{}-{}", parts[0], parts[1], parts[2]))
    } else {
        None
    }
}

impl Gog {
    pub fn new(http: reqwest::Client, cfg: DiscoverConfig) -> Self {
        Self {
            catalog: cfg
                .gog_catalog_base_url
                .clone()
                .unwrap_or_else(|| DEFAULT_CATALOG.to_string())
                .trim_end_matches('/')
                .to_string(),
            api: cfg
                .gog_api_base_url
                .clone()
                .unwrap_or_else(|| DEFAULT_API.to_string())
                .trim_end_matches('/')
                .to_string(),
            http,
            cfg,
        }
    }

    /// Catalog product -> item (no annotations). `None` for a product that is not shown.
    pub fn parse_product(&self, p: &Value) -> Option<DiscoverItem> {
        let id: u64 = p["id"]
            .as_str()
            .and_then(|i| i.parse().ok())
            .or_else(|| p["id"].as_u64())?;
        let title = s(&p["title"])?;
        if self.cfg.hide_adult && is_adult(p) {
            return None;
        }
        // Bundles of several games ("Fallout Franchise Bundle", "Space Quest 1+2+3") are not one
        // game. Single-game packs (editions, GOTY, remasters) stay.
        if p["productType"].as_str() == Some("pack") && is_bundle_title(&title) {
            return None;
        }
        let screenshots: Vec<&str> = p["screenshots"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let hero_url = s(&p["galaxyBackgroundImage"])
            .or_else(|| screenshots.first().map(|u| format_image(u, FMT_SCREENSHOT)));
        let release = s(&p["releaseDate"]).and_then(|d| iso_date(&d));
        let platforms = p["operatingSystems"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(|o| if o == "osx" { "macos" } else { o }.to_string())
                    .collect()
            })
            .unwrap_or_default();
        let genres = p["genres"]
            .as_array()
            .map(|a| a.iter().filter_map(|g| s(&g["name"])).collect())
            .unwrap_or_default();
        let rating = p["reviewsRating"]
            .as_f64()
            .filter(|r| *r > 0.0)
            .map(|r| (r * 2.0).min(100.0) as f32);
        let slug = s(&p["slug"]);
        let store_url = s(&p["storeLink"])
            .or_else(|| slug.map(|sl| format!("https://www.gog.com/en/game/{sl}")));
        Some(DiscoverItem {
            key: format!("gog:{id}"),
            title,
            cover_url: s(&p["coverVertical"]).map(|u| format_image(&u, FMT_COVER)),
            header_url: s(&p["coverHorizontal"]).map(|u| format_image(&u, FMT_CAPSULE)),
            hero_url,
            release_year: release.as_deref().and_then(|d| d[..4].parse().ok()),
            release_date: release,
            coming_soon: p["productState"].as_str() == Some("coming-soon"),
            genres,
            rating,
            drm_free: true,
            platforms,
            stores: store_url
                .map(|url| {
                    vec![StoreLink {
                        store: "gog".into(),
                        url,
                    }]
                })
                .unwrap_or_default(),
            igdb_id: None,
            steam_appid: None,
            gog_id: Some(id),
            owned_game_id: None,
            library_game_id: None,
            wishlist_id: None,
            reason: None,
            feedback: None,
            size: None,
        })
    }

    async fn get_json(&self, url: &str, query: &[(String, String)]) -> anyhow::Result<Value> {
        let resp = self
            .http
            .get(url)
            .query(query)
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .with_context(|| format!("GET {url}"))?;
        let status = resp.status();
        anyhow::ensure!(status.is_success(), "GOG {url} returned {status}");
        resp.json().await.with_context(|| format!("decoding {url}"))
    }

    async fn catalog_raw(&self, q: &CatalogQuery) -> anyhow::Result<Value> {
        self.get_json(
            &format!("{}/v1/catalog", self.catalog),
            &q.params(&self.cfg),
        )
        .await
    }

    pub async fn catalog(&self, q: &CatalogQuery) -> anyhow::Result<CatalogPage> {
        let v = self.catalog_raw(q).await?;
        let products = v["products"]
            .as_array()
            .context("catalog response without products")?;
        let items: Vec<DiscoverItem> = products
            .iter()
            .filter_map(|p| self.parse_product(p))
            .collect();
        // GOG counts what Plume leaves out (multi-game bundles, ...): the count shown is of
        // what is shown, exact for a single page.
        let dropped = (products.len() - items.len()) as u64;
        Ok(CatalogPage {
            items,
            page: q.page.max(1),
            pages: v["pages"].as_u64().unwrap_or(0) as u32,
            total: v["productCount"]
                .as_u64()
                .unwrap_or(0)
                .saturating_sub(dropped),
        })
    }

    /// Genres, popular tags and a few features from the catalog's `filters` block.
    pub async fn categories(&self) -> anyhow::Result<Vec<DiscoverCategory>> {
        let v = self
            .catalog_raw(&CatalogQuery::new("desc:trending", 1))
            .await?;
        let f = &v["filters"];
        let list = |key: &str| -> Vec<(String, String, u64)> {
            f[key]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|g| {
                            Some((
                                s(&g["slug"])?,
                                s(&g["name"])?,
                                g["level"].as_u64().unwrap_or(1),
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut out = Vec::new();
        let mut genre_slugs = std::collections::HashSet::new();
        let full = list("fullGenresList");
        let genres = if full.iter().any(|g| g.2 == 1) {
            full.into_iter().filter(|g| g.2 == 1).collect()
        } else {
            list("genres")
        };
        for (slug, name, _) in genres {
            genre_slugs.insert(slug.clone());
            out.push(DiscoverCategory {
                id: format!("genre:{slug}"),
                name,
                kind: "genre".into(),
            });
        }
        let tags = if f["fullTagsList"].is_array() {
            list("fullTagsList")
        } else {
            list("tags")
        };
        for (slug, name, _) in tags
            .into_iter()
            .filter(|t| !genre_slugs.contains(&t.0))
            .take(40)
        {
            out.push(DiscoverCategory {
                id: format!("tag:{slug}"),
                name,
                kind: "tag".into(),
            });
        }
        for (slug, name, _) in list("features") {
            if ["single", "multi", "coop", "controller_support"].contains(&slug.as_str()) {
                out.push(DiscoverCategory {
                    id: format!("feature:{slug}"),
                    name,
                    kind: "feature".into(),
                });
            }
        }
        anyhow::ensure!(!out.is_empty(), "catalog returned no filters");
        Ok(out)
    }

    /// Product detail; `None` for an unknown id. v2 first, then the v1 `products` endpoint.
    pub async fn detail(&self, id: u64) -> anyhow::Result<Option<GogDetail>> {
        let url = format!("{}/v2/games/{id}", self.api);
        let r = self
            .http
            .get(&url)
            .query(&[("locale", self.cfg.locale.as_str())])
            .timeout(Duration::from_secs(20))
            .send()
            .await;
        match r {
            Ok(resp) if resp.status().is_success() => {
                if let Ok(v) = resp.json::<Value>().await {
                    if let Some(d) = parse_v2(id, &v) {
                        return Ok(Some(d));
                    }
                }
            }
            Ok(resp) if resp.status() == reqwest::StatusCode::NOT_FOUND => return Ok(None),
            _ => {}
        }
        // v1 fallback
        let resp = self
            .http
            .get(format!("{}/products/{id}", self.api))
            .query(&[("expand", "description,screenshots,videos")])
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .context("GOG product detail")?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        anyhow::ensure!(
            resp.status().is_success(),
            "GOG product detail: {}",
            resp.status()
        );
        let v: Value = resp.json().await.context("decoding GOG product detail")?;
        Ok(parse_v1(id, &v))
    }

    /// Find one product in the catalog by title (to get art/rating etc. for the detail page).
    pub async fn find_by_title(
        &self,
        id: u64,
        title: &str,
    ) -> anyhow::Result<Option<DiscoverItem>> {
        let mut q = CatalogQuery::new("desc:trending", 20);
        q.query = Some(title.to_string());
        let page = self.catalog(&q).await?;
        let key = format!("gog:{id}");
        Ok(page.items.into_iter().find(|i| i.key == key))
    }
}

fn name_list(v: &Value, key: &str) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().filter_map(|x| s(&x[key])).collect())
        .unwrap_or_default()
}

fn youtube_watch(embed: &str) -> Option<String> {
    let id = embed.split("/embed/").nth(1)?.split(['?', '&']).next()?;
    Some(format!("https://www.youtube.com/watch?v={id}"))
}

fn parse_v2(id: u64, v: &Value) -> Option<GogDetail> {
    let e = &v["_embedded"];
    let p = &e["product"];
    let title = s(&p["title"])?;
    let description = s(&v["overview"])
        .or_else(|| s(&v["description"]))
        .unwrap_or_default();
    let mut genres: Vec<(u64, String, String)> = e["tags"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|t| {
                    Some((
                        t["level"].as_u64().unwrap_or(9),
                        s(&t["name"])?,
                        s(&t["slug"])?,
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    genres.sort_by_key(|g| g.0);
    Some(GogDetail {
        id,
        title,
        description_html: description,
        developers: name_list(&e["developers"], "name"),
        publishers: name_list(&e["publishers"], "name"),
        tags: name_list(&e["properties"], "name"),
        features: {
            let mut f = name_list(&e["features"], "name");
            f.dedup();
            f
        },
        screenshots: e["screenshots"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| s(&x["_links"]["self"]["href"]))
                    .map(|u| format_image(&u, FMT_SCREENSHOT))
                    .collect()
            })
            .unwrap_or_default(),
        videos: e["videos"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|x| VideoLink {
                        thumbnail: s(&x["_links"]["thumbnail"]["href"]),
                        url: None,
                        page_url: s(&x["_links"]["self"]["href"])
                            .map(|u| youtube_watch(&u).unwrap_or(u)),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        cover: s(&v["_links"]["boxArtImage"]["href"]).map(|u| format_image(&u, FMT_COVER)),
        hero: s(&v["_links"]["galaxyBackgroundImage"]["href"]),
        store_url: s(&v["_links"]["store"]["href"]),
        release_date: s(&p["globalReleaseDate"]).and_then(|d| iso_date(&d)),
        genres: genres.into_iter().map(|g| (g.1, g.2)).collect(),
    })
}

fn parse_v1(id: u64, v: &Value) -> Option<GogDetail> {
    let title = s(&v["title"])?;
    let desc = &v["description"];
    let html = [&desc["lead"], &desc["full"]]
        .iter()
        .filter_map(|x| s(x))
        .collect::<Vec<_>>()
        .join("<br><br>");
    Some(GogDetail {
        id,
        title,
        description_html: html,
        screenshots: v["screenshots"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| s(&x["formatter_template_url"]))
                    .map(|u| format_image(&u.replace(".png", ".jpg"), FMT_SCREENSHOT))
                    .collect()
            })
            .unwrap_or_default(),
        videos: v["videos"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|x| VideoLink {
                        thumbnail: s(&x["thumbnail_url"]),
                        url: None,
                        page_url: s(&x["video_url"]).map(|u| youtube_watch(&u).unwrap_or(u)),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        hero: s(&v["images"]["background"]).map(|u| match u.strip_prefix("//") {
            Some(rest) => format!("https://{rest}"),
            None => u,
        }),
        store_url: s(&v["links"]["product_card"]),
        release_date: s(&v["release_date"]).and_then(|d| iso_date(&d)),
        ..GogDetail::default()
    })
}

/// GOG tags that mark adult-only games (mainstream games tagged `mature`, `nudity` or
/// `sexual-content` are not adult-only).
const ADULT_TAGS: &[&str] = &["nsfw", "hentai"];

fn is_adult(p: &Value) -> bool {
    p["tags"].as_array().is_some_and(|tags| {
        tags.iter()
            .filter_map(|t| t["slug"].as_str())
            .any(|t| ADULT_TAGS.contains(&t))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_formatting() {
        assert_eq!(
            format_image("https://images.gog-statics.com/abc.png", FMT_CAPSULE),
            "https://images.gog-statics.com/abc_product_card_v2_mobile_slider_639.jpg"
        );
        assert_eq!(
            format_image("https://i/abc_{formatter}.jpg", FMT_SCREENSHOT),
            "https://i/abc_ggvgl_2x.jpg"
        );
    }

    #[test]
    fn dates() {
        assert_eq!(iso_date("2023.08.03").as_deref(), Some("2023-08-03"));
        assert_eq!(
            iso_date("2020-10-06T18:50:00+0200").as_deref(),
            Some("2020-10-06")
        );
        assert_eq!(iso_date("soon"), None);
    }
}

#[cfg(test)]
mod bundle_tests {
    use super::is_bundle_title;

    #[test]
    fn bundles_and_single_game_packs() {
        for t in [
            "Fallout Franchise Bundle",
            "Batman™: Arkham Bundle",
            "Dungeons & Dragons: Enhanced Classics Ultimate Bundle",
            "Tomb Raider Definitive Survivor Trilogy",
            "Taboo University Duology",
            "Blitzkrieg 2 Anthology",
            "Dungeon Siege Collection",
            "Yakuza Complete Series",
            "Wolfenstein: The Two Pack",
            "The Surge 1 & 2 - Dual Pack",
            "Might and Magic® 6-pack Limited Edition",
            "Lands of Lore® 1+2",
            "Mortal Kombat 1+2+3",
            "Space Quest 4+5+6",
            "Star Wars®: Rebel Assault 1 + 2",
        ] {
            assert!(is_bundle_title(t), "{t} is a bundle");
        }
        for t in [
            "Cyberpunk 2077: Ultimate Edition",
            "The Witcher 3: Wild Hunt — Remastered",
            "The Elder Scrolls III: Morrowind GOTY Edition",
            "Fallout: New Vegas Ultimate Edition",
            "Sanitarium Enhanced",
            "BioShock® Remastered",
            "DOOM 3",
            "Fallout 2",
            "STAR WARS™: TIE Fighter Special Edition",
            "Planescape: Torment: Enhanced Edition",
            "Wallace & Gromit's Grand Adventures",
            "Diablo + Hellfire",
            "Songs of Rats - Deluxe Edition",
        ] {
            assert!(!is_bundle_title(t), "{t} is one game");
        }
    }
}
