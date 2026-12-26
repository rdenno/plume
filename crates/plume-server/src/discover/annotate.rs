//! Per-request annotations: which Discover items are already in the library
//! (`owned_game_id`) or on the wishlist (`wishlist_id`). Computed per request (cheap, never
//! cached).

use std::collections::HashMap;

use plume_core::api::{DiscoverFeedbackKind, DiscoverItem, GameMetadata};
use sqlx::SqlitePool;

use super::loose_key;
use crate::db;

fn want(i: &DiscoverItem) -> crate::library_match::Want<'_> {
    crate::library_match::Want {
        gog: i.gog_id,
        steam: i.steam_appid,
        igdb: i.igdb_id,
        title: &i.title,
    }
}

#[derive(Default)]
pub struct Annotator {
    /// Library games, matched the same way wishlist fulfilment matches them.
    library: crate::library_match::LibraryIndex,
    /// Save-only games: not owned, but their art and metadata still apply.
    saves: crate::library_match::LibraryIndex,
    /// IGDB ids of library games (left out of IGDB candidate queries).
    owned_igdb: Vec<u64>,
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
    pub async fn load(pool: &SqlitePool, metadata_enabled: bool) -> anyhow::Result<Self> {
        let mut a = Annotator {
            library: crate::library_match::LibraryIndex::load(pool, metadata_enabled).await?,
            saves: crate::library_match::LibraryIndex::load_save_only(pool, metadata_enabled)
                .await?,
            ..Annotator::default()
        };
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
        let played = crate::playtime::all_summaries(pool, chrono::Utc::now().timestamp()).await?;
        for g in db::list_games(pool).await? {
            let md = metas.get(&g.id).and_then(|m| m.as_ref());
            if let Some(md) = md {
                let secs = played.get(&g.id).map_or(0, |p| p.total_secs);
                let igdb_id = md.igdb_id.or(g.igdb_id.map(|v| v as u64));
                a.taste
                    .add_library_game(&g.title, &md.genres, secs, igdb_id);
                a.add_library_genres(&md.genres);
            }
            if let Some(id) = g.igdb_id.map(|v| v as u64).or(md.and_then(|m| m.igdb_id)) {
                a.owned_igdb.push(id);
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
            .iter()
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
        self.library.mark_title(title, game_id);
    }

    pub fn owned(&self, i: &DiscoverItem) -> Option<String> {
        self.library.find(&want(i), false).map(str::to_string)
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
        i.library_game_id = i
            .owned_game_id
            .clone()
            .or_else(|| self.saves.find(&want(i), false).map(str::to_string));
        i.wishlist_id = self.wishlisted(i);
        i.feedback = self.feedback.get(&i.key).copied();
    }
}
