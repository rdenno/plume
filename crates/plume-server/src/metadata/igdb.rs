//! IGDB v4 provider (Twitch client-credentials auth).

use std::time::{Duration, Instant};

use anyhow::Context;
use plume_core::api::{GameMetadata, MetadataSource};
use serde::Deserialize;

use super::{year_from_unix, ArtUrls, Found, Providers};

const FIELDS: &str = "fields name,summary,genres.name,involved_companies.company.name,\
involved_companies.developer,involved_companies.publisher,first_release_date,\
aggregated_rating,total_rating,cover.image_id,artworks.image_id,screenshots.image_id,\
external_games.category,external_games.uid,websites.url;";

const DEFAULT_BASE: &str = "https://api.igdb.com/v4";
const DEFAULT_TOKEN_URL: &str = "https://id.twitch.tv/oauth2/token";
const DEFAULT_IMAGES: &str = "https://images.igdb.com/igdb/image/upload";

#[derive(Deserialize)]
struct Token {
    access_token: String,
    #[serde(default)]
    expires_in: u64,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Named {
    name: String,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Image {
    image_id: String,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Company {
    company: Option<Named>,
    developer: bool,
    publisher: bool,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct External {
    category: Option<u32>,
    uid: Option<String>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Website {
    url: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Game {
    id: u64,
    name: String,
    summary: Option<String>,
    genres: Vec<Named>,
    involved_companies: Vec<Company>,
    first_release_date: Option<i64>,
    aggregated_rating: Option<f32>,
    total_rating: Option<f32>,
    cover: Option<Image>,
    artworks: Vec<Image>,
    screenshots: Vec<Image>,
    external_games: Vec<External>,
    websites: Vec<Website>,
}

/// Escape a string for an Apicalypse double-quoted literal.
fn quote(s: &str) -> String {
    format!(
        "\"{}\"",
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace(['\n', '\r'], " ")
    )
}

impl Providers {
    fn igdb_base(&self) -> &str {
        self.cfg
            .igdb_base_url
            .as_deref()
            .unwrap_or(DEFAULT_BASE)
            .trim_end_matches('/')
    }

    fn igdb_images(&self) -> &str {
        self.cfg
            .igdb_image_base_url
            .as_deref()
            .unwrap_or(DEFAULT_IMAGES)
            .trim_end_matches('/')
    }

    async fn igdb_token(&self, force_new: bool) -> anyhow::Result<String> {
        let mut guard = self.token.lock().await;
        if !force_new {
            if let Some((t, exp)) = guard.as_ref() {
                if *exp > Instant::now() {
                    return Ok(t.clone());
                }
            }
        }
        let url = self
            .cfg
            .twitch_token_url
            .as_deref()
            .unwrap_or(DEFAULT_TOKEN_URL);
        let resp = self
            .http
            .post(url)
            .query(&[
                (
                    "client_id",
                    self.cfg.igdb_client_id.as_deref().unwrap_or(""),
                ),
                (
                    "client_secret",
                    self.cfg.igdb_client_secret.as_deref().unwrap_or(""),
                ),
                ("grant_type", "client_credentials"),
            ])
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .context("requesting Twitch token")?
            .error_for_status()
            .context("Twitch token request")?;
        let t: Token = resp.json().await.context("decoding Twitch token")?;
        let ttl = t.expires_in.saturating_sub(60).max(30);
        *guard = Some((
            t.access_token.clone(),
            Instant::now() + Duration::from_secs(ttl),
        ));
        Ok(t.access_token)
    }

    async fn igdb_query(&self, body: String) -> anyhow::Result<Vec<Game>> {
        let url = format!("{}/games", self.igdb_base());
        for attempt in 0..2 {
            let token = self.igdb_token(attempt > 0).await?;
            let resp = self
                .http
                .post(&url)
                .header(
                    "Client-ID",
                    self.cfg.igdb_client_id.as_deref().unwrap_or(""),
                )
                .bearer_auth(token)
                .header(reqwest::header::ACCEPT, "application/json")
                .body(body.clone())
                .timeout(Duration::from_secs(30))
                .send()
                .await
                .context("querying IGDB")?;
            if resp.status() == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
                continue;
            }
            return resp
                .error_for_status()
                .context("IGDB query")?
                .json()
                .await
                .context("decoding IGDB response");
        }
        unreachable!()
    }

    pub async fn igdb_by_id(&self, id: u64) -> anyhow::Result<Option<Found>> {
        let games = self
            .igdb_query(format!("{FIELDS} where id = {id}; limit 1;"))
            .await?;
        Ok(games.into_iter().next().map(|g| self.igdb_found(g)))
    }

    /// IGDB `external_games.category = 1` is Steam.
    pub async fn igdb_by_steam(&self, appid: u64) -> anyhow::Result<Option<Found>> {
        let games = self
            .igdb_query(format!(
                "{FIELDS} where external_games.category = 1 & external_games.uid = \"{appid}\"; limit 1;"
            ))
            .await?;
        Ok(games.into_iter().next().map(|g| {
            let mut f = self.igdb_found(g);
            f.meta.steam_appid.get_or_insert(appid);
            f
        }))
    }

    pub async fn igdb_search(&self, q: &str, limit: usize) -> anyhow::Result<Vec<Found>> {
        let games = self
            .igdb_query(format!("{FIELDS} search {}; limit {limit};", quote(q)))
            .await?;
        Ok(games.into_iter().map(|g| self.igdb_found(g)).collect())
    }

    fn igdb_found(&self, g: Game) -> Found {
        let img = |size: &str, id: &str| format!("{}/{size}/{id}.jpg", self.igdb_images());
        let names = |f: fn(&Company) -> bool| -> Vec<String> {
            g.involved_companies
                .iter()
                .filter(|c| f(c))
                .filter_map(|c| c.company.as_ref().map(|n| n.name.clone()))
                .collect()
        };
        let steam_appid = g
            .external_games
            .iter()
            .filter(|e| e.category == Some(1))
            .find_map(|e| e.uid.as_deref().and_then(|u| u.parse::<u64>().ok()));
        let mut art = ArtUrls::default();
        if let Some(c) = g.cover.as_ref().filter(|c| !c.image_id.is_empty()) {
            art.cover.push(img("t_cover_big_2x", &c.image_id));
        }
        if let Some(a) = g
            .artworks
            .iter()
            .chain(g.screenshots.iter())
            .find(|i| !i.image_id.is_empty())
        {
            art.hero.push(img("t_1080p", &a.image_id));
        }
        art.screenshots = g
            .screenshots
            .iter()
            .filter(|i| !i.image_id.is_empty())
            .take(8)
            .map(|i| img("t_screenshot_big", &i.image_id))
            .collect();
        let meta = GameMetadata {
            source: MetadataSource::Igdb,
            title: g.name.clone(),
            igdb_id: Some(g.id),
            steam_appid,
            summary: g.summary.clone().filter(|s| !s.trim().is_empty()),
            genres: g.genres.iter().map(|n| n.name.clone()).collect(),
            developers: names(|c| c.developer),
            publishers: names(|c| c.publisher),
            release_year: g.first_release_date.and_then(year_from_unix),
            rating: g.aggregated_rating.or(g.total_rating).map(|r| r.round()),
            website: g.websites.first().map(|w| w.url.clone()),
            fetched_at: chrono::Utc::now().timestamp(),
        };
        Found { meta, art }
    }
}
