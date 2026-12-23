//! Per-request annotations: which Discover items are already in the library
//! (`owned_game_id`) or on the wishlist (`wishlist_id`). Computed per request (cheap, never
//! cached).

use std::collections::HashMap;

use plume_core::api::{DiscoverFeedbackKind, DiscoverItem, GameMetadata};
use sqlx::SqlitePool;

use super::loose_key;
use crate::db;

#[derive(Default)]
pub struct Annotator {
    owned_gog: HashMap<u64, String>,
    owned_steam: HashMap<u64, String>,
    owned_igdb: HashMap<u64, String>,
    owned_title: HashMap<String, String>,
    wish_gog: HashMap<u64, i64>,
    wish_steam: HashMap<u64, i64>,
    wish_igdb: HashMap<u64, i64>,
    wish_title: HashMap<String, i64>,
    /// Lower-case genre -> number of library games with it (for Discover relevance).
    library_genres: HashMap<String, u32>,
    /// Taste profile behind "Recommended for you".
    taste: super::taste::Profile,
    /// Discover feedback by item key, and the loose titles of "Not interested" items (a game
    /// sold on both stores is hidden under both keys).
    feedback: HashMap<String, DiscoverFeedbackKind>,
    hidden_titles: std::collections::HashSet<String>,
}

impl Annotator {
    pub async fn load(pool: &SqlitePool) -> anyhow::Result<Self> {
        let mut a = Annotator::default();
        let metas: HashMap<String, Option<GameMetadata>> = db::all_metadata(pool)
            .await?
            .into_iter()
            .map(|m| {
                let md = m
                    .metadata_json
                    .as_deref()
                    .and_then(|j| serde_json::from_str(j).ok());
                (m.game_id, md)
            })
            .collect();
        // GOG / Steam ids learned by launch detection (goggame-<id>.info, steam_appid.txt).
        let learned: HashMap<String, (Option<i64>, Option<i64>)> =
            sqlx::query_as::<_, (String, Option<i64>, Option<i64>)>(
                "SELECT game_id, gog_id, steam_appid FROM game_launch",
            )
            .fetch_all(pool)
            .await?
            .into_iter()
            .map(|(g, gog, steam)| (g, (gog, steam)))
            .collect();
        let played = crate::playtime::all_summaries(pool, chrono::Utc::now().timestamp()).await?;
        for g in db::list_games(pool).await? {
            let (learned_gog, learned_steam) = learned.get(&g.id).copied().unwrap_or_default();
            let md = metas.get(&g.id).and_then(|m| m.as_ref());
            if let Some(md) = md {
                let secs = played.get(&g.id).map_or(0, |p| p.total_secs);
                let igdb_id = md.igdb_id.or(g.igdb_id.map(|v| v as u64));
                a.taste
                    .add_library_game(&g.title, &md.genres, secs, igdb_id);
            }
            let mut titles = vec![g.title.clone(), g.id.clone()];
            let (mut igdb, mut steam) = (g.igdb_id, g.steam_appid);
            if let Some(md) = md {
                a.add_library_genres(&md.genres);
                titles.push(md.title.clone());
                igdb = igdb.or(md.igdb_id.map(|v| v as i64));
                steam = steam.or(md.steam_appid.map(|v| v as i64));
            }
            steam = steam.or(learned_steam);
            if let Some(id) = learned_gog.map(|v| v as u64) {
                a.owned_gog.entry(id).or_insert_with(|| g.id.clone());
            }
            if let Some(id) = steam {
                a.owned_steam
                    .entry(id as u64)
                    .or_insert_with(|| g.id.clone());
            }
            if let Some(id) = igdb {
                a.owned_igdb
                    .entry(id as u64)
                    .or_insert_with(|| g.id.clone());
            }
            for t in titles {
                let k = loose_key(&t);
                if !k.is_empty() {
                    a.owned_title.entry(k).or_insert_with(|| g.id.clone());
                }
            }
        }
        for w in db::list_wishlist(pool).await? {
            if let Some(id) = w.gog_id {
                a.wish_gog.entry(id as u64).or_insert(w.id);
            }
            if let Some(id) = w.steam_appid {
                a.wish_steam.entry(id as u64).or_insert(w.id);
            }
            if let Some(id) = w.igdb_id {
                a.wish_igdb.entry(id as u64).or_insert(w.id);
            }
            let k = loose_key(&w.title);
            if !k.is_empty() {
                a.wish_title.entry(k).or_insert(w.id);
            }
        }
        for f in db::list_discover_feedback(pool).await? {
            a.taste.add_feedback(f.kind, &f.genres);
            if f.kind == DiscoverFeedbackKind::NotInterested {
                let k = loose_key(&f.title);
                if !k.is_empty() {
                    a.hidden_titles.insert(k);
                }
            }
            a.feedback.insert(f.key, f.kind);
        }
        a.taste.finish();
        Ok(a)
    }

    /// IGDB ids of library and wishlist games (left out of IGDB candidate queries).
    pub fn known_igdb_ids(&self) -> Vec<u64> {
        let mut v: Vec<u64> = self
            .owned_igdb
            .keys()
            .chain(self.wish_igdb.keys())
            .copied()
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    pub fn taste(&self) -> &super::taste::Profile {
        &self.taste
    }

    /// "Not interested": left out of every Discover list.
    pub fn hidden(&self, i: &DiscoverItem) -> bool {
        self.feedback.get(&i.key) == Some(&DiscoverFeedbackKind::NotInterested)
            || self.hidden_titles.contains(&loose_key(&i.title))
    }

    /// Count one library game's genres.
    pub fn add_library_genres(&mut self, genres: &[String]) {
        let mut seen = std::collections::HashSet::new();
        for g in genres {
            let g = g.trim().to_lowercase();
            if !g.is_empty() && seen.insert(g.clone()) {
                *self.library_genres.entry(g).or_default() += 1;
            }
        }
    }

    pub fn library_genres(&self) -> &HashMap<String, u32> {
        &self.library_genres
    }

    #[cfg(test)]
    pub fn mark_owned_title(&mut self, title: &str, game_id: &str) {
        self.owned_title.insert(loose_key(title), game_id.into());
    }

    pub fn owned(&self, i: &DiscoverItem) -> Option<String> {
        i.gog_id
            .and_then(|id| self.owned_gog.get(&id))
            .or_else(|| i.steam_appid.and_then(|id| self.owned_steam.get(&id)))
            .or_else(|| i.igdb_id.and_then(|id| self.owned_igdb.get(&id)))
            .or_else(|| self.owned_title.get(&loose_key(&i.title)))
            .cloned()
    }

    pub fn wishlisted(&self, i: &DiscoverItem) -> Option<i64> {
        i.gog_id
            .and_then(|id| self.wish_gog.get(&id))
            .or_else(|| i.steam_appid.and_then(|id| self.wish_steam.get(&id)))
            .or_else(|| i.igdb_id.and_then(|id| self.wish_igdb.get(&id)))
            .or_else(|| self.wish_title.get(&loose_key(&i.title)))
            .copied()
    }

    pub fn apply(&self, i: &mut DiscoverItem) {
        i.owned_game_id = self.owned(i);
        i.wishlist_id = self.wishlisted(i);
        i.feedback = self.feedback.get(&i.key).copied();
    }
}
