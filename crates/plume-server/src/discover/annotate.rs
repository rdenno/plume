//! Per-request annotations: which Discover items are already in the library
//! (`owned_game_id`) or on the wishlist (`wishlist_id`). Computed per request (cheap, never
//! cached).

use std::collections::HashMap;

use plume_core::api::{DiscoverItem, GameMetadata};
use sqlx::SqlitePool;

use super::loose_key;
use crate::db;

/// GOG product id of a library game.
///
/// Hook for launch detection (GOG `goggame-<id>.info` files): once the game's GOG id is
/// stored, return it here and both Discover ownership matching and wishlist fulfilment pick
/// it up.
pub fn game_gog_id(_game_id: &str) -> Option<u64> {
    None
}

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
        for g in db::list_games(pool).await? {
            let (learned_gog, learned_steam) = learned.get(&g.id).copied().unwrap_or_default();
            let md = metas.get(&g.id).and_then(|m| m.as_ref());
            let mut titles = vec![g.title.clone(), g.id.clone()];
            let (mut igdb, mut steam) = (g.igdb_id, g.steam_appid);
            if let Some(md) = md {
                titles.push(md.title.clone());
                igdb = igdb.or(md.igdb_id.map(|v| v as i64));
                steam = steam.or(md.steam_appid.map(|v| v as i64));
            }
            steam = steam.or(learned_steam);
            if let Some(id) = learned_gog.map(|v| v as u64).or_else(|| game_gog_id(&g.id)) {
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
        Ok(a)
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
    }
}
