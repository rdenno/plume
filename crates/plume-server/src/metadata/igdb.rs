//! IGDB v4 provider (Twitch client-credentials auth).

use std::time::{Duration, Instant};

use anyhow::Context;
use plume_core::api::{GameMetadata, MetadataSource};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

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
        self.igdb_games(body).await
    }

    /// `POST /games` with an Apicalypse body, decoded as `T` (renews the token once on 401).
    async fn igdb_games<T: DeserializeOwned>(&self, body: String) -> anyhow::Result<Vec<T>> {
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
        // Every artwork, then a few screenshots: the first that downloads is the default
        // background, the rest are offered when picking art.
        art.hero = g
            .artworks
            .iter()
            .chain(g.screenshots.iter().take(4))
            .filter(|i| !i.image_id.is_empty())
            .map(|i| img("t_1080p", &i.image_id))
            .collect();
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

// ---- recommendation candidates (Discover "Recommended for you") ----------------------------

/// A game IGDB suggests: listed as similar to a library game, or well rated in a genre or theme
/// the library likes. `similar_to` holds the library games' IGDB ids that list it as similar.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct IgdbRec {
    pub igdb_id: u64,
    pub title: String,
    pub genres: Vec<String>,
    pub themes: Vec<String>,
    /// 0-100 (`total_rating`).
    pub rating: Option<f32>,
    pub rating_count: u32,
    pub cover_url: Option<String>,
    pub steam_appid: Option<u64>,
    pub gog_id: Option<u64>,
    pub release_year: Option<i32>,
    pub similar_to: Vec<u64>,
}

/// Candidates plus the themes of the library games they were found for.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct IgdbRecs {
    pub candidates: Vec<IgdbRec>,
    pub anchor_themes: Vec<(u64, Vec<String>)>,
}

const REC_FIELDS: &[&str] = &[
    "name",
    "genres.name",
    "themes.name",
    "total_rating",
    "total_rating_count",
    "cover.image_id",
    "external_games.category",
    "external_games.external_game_source",
    "external_games.uid",
    "first_release_date",
    "game_type",
];
/// IGDB external game source / legacy category ids.
const EXT_STEAM: u32 = 1;
const EXT_GOG: u32 = 5;
/// "Well rated" for genre / theme candidates.
const REC_MIN_RATING: u32 = 75;
const REC_MIN_RATINGS: u32 = 20;

#[derive(Deserialize, Default)]
#[serde(default)]
struct RecExternal {
    category: Option<u32>,
    external_game_source: Option<u32>,
    uid: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RecGame {
    id: u64,
    name: String,
    genres: Vec<Named>,
    themes: Vec<Named>,
    total_rating: Option<f32>,
    total_rating_count: Option<u32>,
    cover: Option<Image>,
    external_games: Vec<RecExternal>,
    first_release_date: Option<i64>,
    /// 0 = main game. Editions, DLC, bundles and mods are left out.
    game_type: Option<u32>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AnchorRow {
    id: u64,
    themes: Vec<Named>,
    similar_games: Vec<RecGame>,
}

fn names(v: &[Named]) -> Vec<String> {
    v.iter()
        .map(|n| n.name.clone())
        .filter(|n| !n.is_empty())
        .collect()
}

impl Providers {
    fn rec_from(&self, g: RecGame) -> Option<IgdbRec> {
        if g.game_type.is_some_and(|t| t != 0) || g.name.is_empty() {
            return None;
        }
        let ext = |want: u32| {
            g.external_games
                .iter()
                .find(|e| e.external_game_source.or(e.category) == Some(want))
                .and_then(|e| e.uid.as_deref()?.parse::<u64>().ok())
        };
        Some(IgdbRec {
            igdb_id: g.id,
            title: g.name,
            genres: names(&g.genres),
            themes: names(&g.themes),
            rating: g.total_rating,
            rating_count: g.total_rating_count.unwrap_or(0),
            cover_url: g
                .cover
                .filter(|c| !c.image_id.is_empty())
                .map(|c| format!("{}/t_cover_big_2x/{}.jpg", self.igdb_images(), c.image_id)),
            steam_appid: ext(EXT_STEAM),
            gog_id: ext(EXT_GOG),
            release_year: g.first_release_date.and_then(year_from_unix),
            similar_to: Vec::new(),
        })
    }

    /// Candidates for the taste profile: games IGDB lists as similar to `anchors` (library
    /// games), plus well-rated games in the top `genres` / `themes`. Each source fails on its
    /// own; at most 3 requests.
    pub async fn igdb_recommendations(
        &self,
        anchors: &[(u64, f64)],
        genres: &[String],
        exclude: &[u64],
    ) -> anyhow::Result<IgdbRecs> {
        let nested = REC_FIELDS
            .iter()
            .map(|f| format!("similar_games.{f}"))
            .collect::<Vec<_>>()
            .join(",");
        let flat = REC_FIELDS.join(",");
        let not = if exclude.is_empty() {
            String::new()
        } else {
            let ids: Vec<String> = exclude.iter().map(u64::to_string).collect();
            format!(" & id != ({})", ids.join(","))
        };
        let list = |v: &[String]| v.iter().map(|s| quote(s)).collect::<Vec<_>>().join(",");
        let mut out = IgdbRecs::default();
        let mut by_id: std::collections::HashMap<u64, usize> = std::collections::HashMap::new();
        let mut add = |out: &mut IgdbRecs, r: IgdbRec, similar_to: Option<u64>| {
            let i = *by_id.entry(r.igdb_id).or_insert_with(|| {
                out.candidates.push(r);
                out.candidates.len() - 1
            });
            if let Some(a) = similar_to {
                if !out.candidates[i].similar_to.contains(&a) {
                    out.candidates[i].similar_to.push(a);
                }
            }
        };

        if !anchors.is_empty() {
            let ids: Vec<String> = anchors.iter().map(|(id, _)| id.to_string()).collect();
            let body = format!(
                "fields themes.name,{nested}; where id = ({}); limit {};",
                ids.join(","),
                anchors.len()
            );
            match self.igdb_games::<AnchorRow>(body).await {
                Ok(rows) => {
                    for row in rows {
                        out.anchor_themes.push((row.id, names(&row.themes)));
                        for g in row.similar_games {
                            if exclude.contains(&g.id) {
                                continue;
                            }
                            if let Some(r) = self.rec_from(g) {
                                add(&mut out, r, Some(row.id));
                            }
                        }
                    }
                }
                Err(e) => tracing::warn!(error = %e, "IGDB similar games query failed"),
            }
        }
        // The library's strongest themes, from the anchors' own themes (by their weights).
        let mut theme_w: std::collections::HashMap<&str, f64> = std::collections::HashMap::new();
        for (id, themes) in &out.anchor_themes {
            let w = anchors
                .iter()
                .find(|(a, _)| a == id)
                .map_or(0.0, |(_, w)| *w);
            for t in themes {
                *theme_w.entry(t.as_str()).or_default() += w;
            }
        }
        let mut tv: Vec<(&str, f64)> = theme_w.into_iter().collect();
        tv.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        let themes: Vec<String> = tv.into_iter().take(3).map(|(t, _)| t.to_string()).collect();
        for (field, values) in [("genres.name", genres), ("themes.name", &themes[..])] {
            if values.is_empty() {
                continue;
            }
            let body = format!(
                "fields {flat}; where {field} = ({}) & total_rating >= {REC_MIN_RATING} \
                 & total_rating_count >= {REC_MIN_RATINGS}{not}; sort total_rating_count desc; limit 40;",
                list(values)
            );
            match self.igdb_games::<RecGame>(body).await {
                Ok(games) => {
                    for g in games {
                        if let Some(r) = self.rec_from(g) {
                            add(&mut out, r, None);
                        }
                    }
                }
                Err(e) => tracing::warn!(error = %e, field, "IGDB recommendation query failed"),
            }
        }
        Ok(out)
    }
}
