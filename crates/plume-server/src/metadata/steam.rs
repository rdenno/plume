//! Keyless Steam store provider (storesearch + appdetails + CDN art).

use std::time::Duration;

use anyhow::Context;
use plume_core::api::{GameMetadata, MetadataCandidate, MetadataSource};
use serde::Deserialize;
use serde_json::Value;

use super::{ArtUrls, Found, Providers};

const DEFAULT_STORE: &str = "https://store.steampowered.com";
const DEFAULT_CDN: &str = "https://shared.steamstatic.com";

#[derive(Debug, Clone, Deserialize)]
pub struct SteamHit {
    pub id: u64,
    pub name: String,
}

#[derive(Deserialize)]
struct SearchResp {
    #[serde(default)]
    items: Vec<SteamHit>,
}

impl Providers {
    fn steam_store(&self) -> &str {
        self.cfg
            .steam_store_base_url
            .as_deref()
            .unwrap_or(DEFAULT_STORE)
            .trim_end_matches('/')
    }

    fn steam_cdn(&self) -> &str {
        self.cfg
            .steam_cdn_base_url
            .as_deref()
            .unwrap_or(DEFAULT_CDN)
            .trim_end_matches('/')
    }

    pub fn steam_art(&self, appid: u64) -> ArtUrls {
        let base = format!("{}/store_item_assets/steam/apps/{appid}", self.steam_cdn());
        ArtUrls {
            cover: vec![format!("{base}/library_600x900_2x.jpg")],
            hero: vec![format!("{base}/library_hero.jpg")],
            logo: vec![format!("{base}/logo.png")],
            header: vec![format!("{base}/header.jpg")],
            screenshots: vec![],
        }
    }

    pub(crate) fn steam_candidate(&self, h: SteamHit) -> MetadataCandidate {
        let cover = self.steam_art(h.id).cover.into_iter().next();
        MetadataCandidate {
            source: MetadataSource::Steam,
            title: h.name,
            igdb_id: None,
            steam_appid: Some(h.id),
            release_year: None,
            cover_url: cover,
        }
    }

    pub async fn steam_search(&self, term: &str, limit: usize) -> anyhow::Result<Vec<SteamHit>> {
        let resp: SearchResp = self
            .http
            .get(format!("{}/api/storesearch/", self.steam_store()))
            .query(&[("term", term), ("cc", "us"), ("l", "en")])
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .context("Steam storesearch")?
            .error_for_status()
            .context("Steam storesearch")?
            .json()
            .await
            .context("decoding Steam storesearch")?;
        Ok(resp.items.into_iter().take(limit).collect())
    }

    /// `appdetails` for one app; `None` when Steam says `success: false`.
    pub async fn steam_details(&self, appid: u64) -> anyhow::Result<Option<Found>> {
        let v: Value = self
            .http
            .get(format!("{}/api/appdetails", self.steam_store()))
            .query(&[("appids", appid.to_string().as_str()), ("l", "en")])
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .context("Steam appdetails")?
            .error_for_status()
            .context("Steam appdetails")?
            .json()
            .await
            .context("decoding Steam appdetails")?;
        let entry = &v[appid.to_string()];
        if entry["success"].as_bool() != Some(true) {
            return Ok(None);
        }
        let d = &entry["data"];
        let strings = |v: &Value, key: Option<&str>| -> Vec<String> {
            v.as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| match key {
                            Some(k) => x[k].as_str(),
                            None => x.as_str(),
                        })
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut art = self.steam_art(appid);
        art.screenshots = strings(&d["screenshots"], Some("path_full"))
            .into_iter()
            .take(8)
            .collect();
        let meta = GameMetadata {
            source: MetadataSource::Steam,
            title: d["name"].as_str().unwrap_or_default().to_string(),
            igdb_id: None,
            steam_appid: Some(appid),
            summary: d["short_description"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            genres: strings(&d["genres"], Some("description")),
            developers: strings(&d["developers"], None),
            publishers: strings(&d["publishers"], None)
                .into_iter()
                .filter(|p| !p.is_empty())
                .collect(),
            release_year: d["release_date"]["date"].as_str().and_then(parse_year),
            rating: d["metacritic"]["score"].as_f64().map(|s| s as f32),
            website: d["website"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            fetched_at: chrono::Utc::now().timestamp(),
        };
        anyhow::ensure!(!meta.title.is_empty(), "Steam appdetails without a name");
        Ok(Some(Found { meta, art }))
    }
}

/// "Jan 25, 2018" / "2018" / "25 Jan, 2018" -> 2018.
pub fn parse_year(s: &str) -> Option<i32> {
    s.split(|c: char| !c.is_ascii_digit())
        .filter(|t| t.len() == 4)
        .filter_map(|t| t.parse::<i32>().ok())
        .find(|y| (1970..=2100).contains(y))
}

#[cfg(test)]
mod tests {
    #[test]
    fn years() {
        assert_eq!(super::parse_year("Jan 25, 2018"), Some(2018));
        assert_eq!(super::parse_year("Coming soon"), None);
    }
}
