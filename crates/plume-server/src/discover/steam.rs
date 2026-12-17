//! Steam store provider (keyless): `featuredcategories`, `storesearch` and `appdetails`.
//!
//! Art comes from the Steam CDN: `library_600x900_2x.jpg` (portrait cover),
//! `library_hero.jpg` (hero) and the API's own `header_image` (landscape capsule).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context;
use plume_core::api::{DiscoverItem, Price, StoreLink, VideoLink};
use serde_json::Value;

use crate::config::DiscoverConfig;

const DEFAULT_STORE: &str = "https://store.steampowered.com";
const DEFAULT_CDN: &str = "https://shared.steamstatic.com";

#[derive(Debug, Clone, Default)]
pub struct Featured {
    pub top_sellers: Vec<DiscoverItem>,
    pub new_releases: Vec<DiscoverItem>,
    pub coming_soon: Vec<DiscoverItem>,
    pub specials: Vec<DiscoverItem>,
}

#[derive(Debug, Clone)]
pub struct SteamDetail {
    pub item: DiscoverItem,
    pub description_html: String,
    pub developers: Vec<String>,
    pub publishers: Vec<String>,
    pub tags: Vec<String>,
    pub features: Vec<String>,
    pub screenshots: Vec<String>,
    pub videos: Vec<VideoLink>,
}

#[derive(Clone)]
pub struct Steam {
    http: reqwest::Client,
    store: String,
    cdn: String,
    cc: String,
    /// appid -> (has `library_600x900_2x.jpg`, has `library_hero.jpg`)
    art: Arc<Mutex<HashMap<u64, (bool, bool)>>>,
}

fn s(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string).filter(|x| !x.is_empty())
}

pub fn currency_symbol(code: &str) -> Option<&'static str> {
    Some(match code {
        "USD" => "$",
        "EUR" => "€",
        "GBP" => "£",
        "JPY" => "¥",
        _ => return None,
    })
}

/// `1999`, `USD` -> `$19.99`.
pub fn format_money(cents: u64, currency: &str) -> String {
    let amount = format!("{}.{:02}", cents / 100, cents % 100);
    match currency_symbol(currency) {
        Some(sym) => format!("{sym}{amount}"),
        None => format!("{amount} {currency}"),
    }
}

/// Hardware, soundtracks and similar are not games.
pub fn is_noise(title: &str) -> bool {
    let t = title.to_lowercase();
    t.contains("soundtrack")
        || t.contains("artbook")
        || (t.starts_with("steam ")
            && ["frame", "machine", "controller", "deck", "link"]
                .iter()
                .any(|h| t.trim_start_matches("steam ").starts_with(h)))
}

/// `Jan 25, 2018` / `25 Jan, 2018` -> `2018-01-25`.
pub fn parse_date(d: &str) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let words: Vec<String> = d
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    let month = words
        .iter()
        .find_map(|w| MONTHS.iter().position(|m| w.starts_with(m)))?;
    let year = words
        .iter()
        .find(|w| w.len() == 4 && w.chars().all(|c| c.is_ascii_digit()))?;
    let day: u32 = words
        .iter()
        .find(|w| w.len() <= 2 && w.chars().all(|c| c.is_ascii_digit()))?
        .parse()
        .ok()?;
    Some(format!("{year}-{:02}-{day:02}", month + 1))
}

impl Steam {
    pub fn new(
        http: reqwest::Client,
        cfg: &DiscoverConfig,
        store: Option<&str>,
        cdn: Option<&str>,
    ) -> Self {
        Self {
            http,
            store: store
                .unwrap_or(DEFAULT_STORE)
                .trim_end_matches('/')
                .to_string(),
            cdn: cdn.unwrap_or(DEFAULT_CDN).trim_end_matches('/').to_string(),
            cc: cfg.country.to_lowercase(),
            art: Arc::default(),
        }
    }

    async fn exists(&self, url: &str) -> bool {
        match self
            .http
            .head(url)
            .timeout(Duration::from_secs(6))
            .send()
            .await
        {
            Ok(r) => !matches!(r.status().as_u16(), 403 | 404 | 410),
            Err(_) => true, // unknown: keep the URL
        }
    }

    /// Newer Steam apps have no `library_600x900_2x.jpg` / `library_hero.jpg` at the
    /// hash-less path (their art lives under a content hash). Probe (cached per appid) and
    /// drop the URLs that 404 so clients fall back to `header_url`.
    pub async fn verify_art(&self, items: &mut [DiscoverItem]) {
        use futures::StreamExt;
        let mut todo: Vec<u64> = items
            .iter()
            .filter(|i| i.gog_id.is_none())
            .filter_map(|i| i.steam_appid)
            .filter(|id| !self.art.lock().unwrap().contains_key(id))
            .collect();
        todo.sort_unstable();
        todo.dedup();
        let probes: Vec<(u64, (bool, bool))> = futures::stream::iter(todo)
            .map(|id| async move {
                let a = self.app_assets(id);
                let (cu, hu) = (
                    format!("{a}/library_600x900_2x.jpg"),
                    format!("{a}/library_hero.jpg"),
                );
                let (c, h) = futures::join!(self.exists(&cu), self.exists(&hu));
                (id, (c, h))
            })
            .buffer_unordered(8)
            .collect()
            .await;
        let mut cache = self.art.lock().unwrap();
        cache.extend(probes);
        for i in items.iter_mut().filter(|i| i.gog_id.is_none()) {
            if let Some((cover, hero)) = i.steam_appid.and_then(|id| cache.get(&id)) {
                if !cover {
                    i.cover_url = None;
                }
                if !hero {
                    i.hero_url = None;
                }
            }
        }
    }

    fn app_assets(&self, id: u64) -> String {
        format!("{}/store_item_assets/steam/apps/{id}", self.cdn)
    }

    pub fn store_url(id: u64) -> String {
        format!("https://store.steampowered.com/app/{id}")
    }

    fn base_item(&self, id: u64, title: String) -> DiscoverItem {
        let a = self.app_assets(id);
        DiscoverItem {
            key: format!("steam:{id}"),
            title,
            cover_url: Some(format!("{a}/library_600x900_2x.jpg")),
            header_url: Some(format!("{a}/header.jpg")),
            hero_url: Some(format!("{a}/library_hero.jpg")),
            release_date: None,
            release_year: None,
            coming_soon: false,
            genres: vec![],
            price: None,
            rating: None,
            drm_free: false,
            platforms: vec![],
            stores: vec![StoreLink {
                store: "steam".into(),
                url: Self::store_url(id),
            }],
            igdb_id: None,
            steam_appid: Some(id),
            gog_id: None,
            owned_game_id: None,
            wishlist_id: None,
        }
    }

    async fn get_json(&self, path: &str, query: &[(&str, &str)]) -> anyhow::Result<Value> {
        let url = format!("{}{path}", self.store);
        let resp = self
            .http
            .get(&url)
            .query(query)
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .with_context(|| format!("GET {url}"))?;
        let status = resp.status();
        anyhow::ensure!(status.is_success(), "Steam {path} returned {status}");
        resp.json()
            .await
            .with_context(|| format!("decoding Steam {path}"))
    }

    fn parse_featured_item(&self, v: &Value, coming_soon: bool) -> Option<DiscoverItem> {
        let id = v["id"].as_u64()?;
        let title = s(&v["name"])?;
        if v["type"].as_u64().unwrap_or(0) != 0 || is_noise(&title) {
            return None;
        }
        let mut item = self.base_item(id, title);
        if let Some(h) = s(&v["header_image"]) {
            item.header_url = Some(h);
        }
        item.coming_soon = coming_soon;
        let mut platforms = vec![];
        for (flag, name) in [
            ("windows_available", "windows"),
            ("linux_available", "linux"),
            ("mac_available", "macos"),
        ] {
            if v[flag].as_bool() == Some(true) {
                platforms.push(name.to_string());
            }
        }
        item.platforms = platforms;
        let currency = s(&v["currency"]).unwrap_or_else(|| "USD".into());
        let fin = v["final_price"].as_u64().unwrap_or(0);
        let orig = v["original_price"].as_u64();
        let discount = v["discount_percent"].as_u64().unwrap_or(0).min(100) as u8;
        if !coming_soon && (fin > 0 || orig.is_some()) {
            item.price = Some(Price {
                final_formatted: format_money(fin, &currency),
                base_formatted: (discount > 0)
                    .then(|| format_money(orig.unwrap_or(fin), &currency)),
                discount_percent: discount,
                currency: Some(currency),
                is_free: fin == 0,
            });
        }
        Some(item)
    }

    pub async fn featured(&self) -> anyhow::Result<Featured> {
        let v = self
            .get_json("/api/featuredcategories", &[("cc", &self.cc), ("l", "en")])
            .await?;
        let list = |key: &str, soon: bool| -> Vec<DiscoverItem> {
            let mut seen = std::collections::HashSet::new();
            v[key]["items"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|i| self.parse_featured_item(i, soon))
                        .filter(|i| seen.insert(i.key.clone()))
                        .collect()
                })
                .unwrap_or_default()
        };
        let f = Featured {
            top_sellers: list("top_sellers", false),
            new_releases: list("new_releases", false),
            coming_soon: list("coming_soon", true),
            specials: list("specials", false),
        };
        anyhow::ensure!(
            v["top_sellers"].is_object() || v["specials"].is_object(),
            "unexpected featuredcategories response"
        );
        Ok(f)
    }

    pub async fn search(&self, term: &str, limit: usize) -> anyhow::Result<Vec<DiscoverItem>> {
        let v = self
            .get_json(
                "/api/storesearch/",
                &[("term", term), ("cc", &self.cc), ("l", "en")],
            )
            .await?;
        let mut out = Vec::new();
        for i in v["items"].as_array().context("storesearch without items")? {
            let (Some(id), Some(title)) = (i["id"].as_u64(), s(&i["name"])) else {
                continue;
            };
            if i["type"].as_str().is_some_and(|t| t != "app") || is_noise(&title) {
                continue;
            }
            let mut item = self.base_item(id, title);
            if let Some(h) = s(&i["tiny_image"]) {
                // tiny capsule (231x87) is a fine landscape fallback for search rows
                item.header_url = Some(h);
            }
            for (flag, name) in [("windows", "windows"), ("linux", "linux"), ("mac", "macos")] {
                if i["platforms"][flag].as_bool() == Some(true) {
                    item.platforms.push(name.to_string());
                }
            }
            item.rating = s(&i["metascore"]).and_then(|m| m.parse().ok());
            let currency = s(&i["price"]["currency"]).unwrap_or_else(|| "USD".into());
            if let Some(fin) = i["price"]["final"].as_u64() {
                let init = i["price"]["initial"].as_u64().unwrap_or(fin);
                let discount = if init > fin {
                    (((init - fin) * 100 + init / 2) / init.max(1)).min(100) as u8
                } else {
                    0
                };
                item.price = Some(Price {
                    final_formatted: format_money(fin, &currency),
                    base_formatted: (discount > 0).then(|| format_money(init, &currency)),
                    discount_percent: discount,
                    currency: Some(currency),
                    is_free: fin == 0,
                });
            }
            out.push(item);
            if out.len() >= limit {
                break;
            }
        }
        Ok(out)
    }

    /// `appdetails`; `None` when Steam says `success: false`.
    pub async fn detail(&self, id: u64) -> anyhow::Result<Option<SteamDetail>> {
        let ids = id.to_string();
        let v = self
            .get_json(
                "/api/appdetails",
                &[("appids", &ids), ("cc", &self.cc), ("l", "en")],
            )
            .await?;
        let entry = &v[&ids];
        if entry["success"].as_bool() != Some(true) {
            return Ok(None);
        }
        let d = &entry["data"];
        let title = s(&d["name"]).context("appdetails without a name")?;
        let mut item = self.base_item(id, title);
        if let Some(h) = s(&d["header_image"]) {
            item.header_url = Some(h);
        }
        item.coming_soon = d["release_date"]["coming_soon"].as_bool().unwrap_or(false);
        let date = s(&d["release_date"]["date"]);
        item.release_date = date.as_deref().and_then(parse_date);
        item.release_year = date.as_deref().and_then(crate::metadata::steam::parse_year);
        item.genres = names(&d["genres"], "description");
        item.rating = d["metacritic"]["score"].as_f64().map(|x| x as f32);
        for (flag, name) in [("windows", "windows"), ("linux", "linux"), ("mac", "macos")] {
            if d["platforms"][flag].as_bool() == Some(true) {
                item.platforms.push(name.to_string());
            }
        }
        let po = &d["price_overview"];
        if let Some(fin) = po["final"].as_u64() {
            let discount = po["discount_percent"].as_u64().unwrap_or(0).min(100) as u8;
            item.price = Some(Price {
                final_formatted: s(&po["final_formatted"])
                    .unwrap_or_else(|| format_money(fin, po["currency"].as_str().unwrap_or("USD"))),
                base_formatted: (discount > 0)
                    .then(|| s(&po["initial_formatted"]))
                    .flatten()
                    .or_else(|| {
                        (discount > 0).then(|| {
                            format_money(
                                po["initial"].as_u64().unwrap_or(fin),
                                po["currency"].as_str().unwrap_or("USD"),
                            )
                        })
                    }),
                discount_percent: discount,
                currency: s(&po["currency"]),
                is_free: fin == 0,
            });
        } else if d["is_free"].as_bool() == Some(true) {
            item.price = Some(Price {
                final_formatted: "Free".into(),
                base_formatted: None,
                discount_percent: 0,
                currency: None,
                is_free: true,
            });
        }
        let page = Self::store_url(id);
        Ok(Some(SteamDetail {
            item,
            description_html: s(&d["about_the_game"])
                .or_else(|| s(&d["detailed_description"]))
                .or_else(|| s(&d["short_description"]))
                .unwrap_or_default(),
            developers: strings(&d["developers"]),
            publishers: strings(&d["publishers"]),
            tags: names(&d["genres"], "description"),
            features: names(&d["categories"], "description"),
            screenshots: names(&d["screenshots"], "path_full"),
            videos: d["movies"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|m| VideoLink {
                            thumbnail: s(&m["thumbnail"]),
                            url: s(&m["mp4"]["max"]).or_else(|| s(&m["webm"]["max"])),
                            page_url: Some(page.clone()),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        }))
    }
}

fn names(v: &Value, key: &str) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().filter_map(|x| s(&x[key])).collect())
        .unwrap_or_default()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().filter_map(s).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_and_dates() {
        assert_eq!(format_money(1999, "USD"), "$19.99");
        assert_eq!(format_money(5, "CHF"), "0.05 CHF");
        assert_eq!(parse_date("Jan 25, 2018").as_deref(), Some("2018-01-25"));
        assert_eq!(parse_date("25 Dec, 2026").as_deref(), Some("2026-12-25"));
        assert_eq!(parse_date("Coming soon"), None);
        assert!(is_noise("Steam Deck"));
        assert!(!is_noise("Steam Hearts"));
    }
}
