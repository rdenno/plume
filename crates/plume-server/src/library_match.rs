//! One answer to "is this game in the library?", shared by Discover ("In library") and wishlist
//! fulfilment, so the two never disagree.
//!
//! Store ids decide first (GOG, Steam, IGDB: from `plume.toml`, fetched metadata, and ids
//! learned from `goggame-<id>.info` / `steam_appid.txt`). A title (edition words stripped)
//! decides only when no id contradicts it: a "DOOM" folder whose metadata is DOOM (1993) does
//! not stand for a wish for DOOM (2016). While a game's metadata has not been looked up yet, a
//! title alone does not match an item that carries ids; the next scan after the lookup does.

use std::collections::HashMap;

use plume_core::api::GameMetadata;
use sqlx::SqlitePool;

use crate::db;
use crate::discover::loose_key;

#[derive(Debug, Default, Clone)]
struct Entry {
    id: String,
    gog: Option<u64>,
    steam: Option<u64>,
    /// From `steam_appid.txt`: often a stand-in (480, Spacewar, for Goldberg) or a demo's or
    /// DLC's id, so it only ever confirms a match, never rules one out.
    learned_steam: Option<u64>,
    igdb: Option<u64>,
    /// Metadata is on and was never looked up for this game: its ids may still be unknown.
    ids_pending: bool,
    /// Has files (not an archive or installer still waiting to be unpacked).
    ready: bool,
}

/// What is being looked for: a Discover item or a wishlist item.
#[derive(Debug, Default, Clone, Copy)]
pub struct Want<'a> {
    pub gog: Option<u64>,
    pub steam: Option<u64>,
    pub igdb: Option<u64>,
    pub title: &'a str,
}

impl Want<'_> {
    fn has_ids(&self) -> bool {
        self.gog.is_some() || self.steam.is_some() || self.igdb.is_some()
    }
}

#[derive(Debug, Default)]
pub struct LibraryIndex {
    games: Vec<Entry>,
    by_gog: HashMap<u64, usize>,
    by_steam: HashMap<u64, usize>,
    by_igdb: HashMap<u64, usize>,
    by_title: HashMap<String, Vec<usize>>,
}

/// Steam's test app id, which Goldberg-style emulators put in `steam_appid.txt`.
const SPACEWAR: u64 = 480;

fn differ(a: Option<u64>, b: Option<u64>) -> bool {
    matches!((a, b), (Some(x), Some(y)) if x != y)
}

impl LibraryIndex {
    pub async fn load(pool: &SqlitePool, metadata_enabled: bool) -> anyhow::Result<Self> {
        Self::load_kind(pool, metadata_enabled, false).await
    }

    /// The save-only games alone (installed elsewhere, only their saves kept).
    pub async fn load_save_only(pool: &SqlitePool, metadata_enabled: bool) -> anyhow::Result<Self> {
        Self::load_kind(pool, metadata_enabled, true).await
    }

    async fn load_kind(
        pool: &SqlitePool,
        metadata_enabled: bool,
        save_only: bool,
    ) -> anyhow::Result<Self> {
        let metas: HashMap<String, (Option<GameMetadata>, i64)> = db::all_metadata(pool)
            .await?
            .into_iter()
            .map(|m| {
                let md = m
                    .metadata_json
                    .as_deref()
                    .and_then(|j| serde_json::from_str(j).ok());
                (m.game_id, (md, m.attempted_at.max(m.fetched_at)))
            })
            .collect();
        let learned: HashMap<String, (Option<i64>, Option<i64>)> =
            sqlx::query_as::<_, (String, Option<i64>, Option<i64>)>(
                "SELECT game_id, gog_id, steam_appid FROM game_launch",
            )
            .fetch_all(pool)
            .await?
            .into_iter()
            .map(|(g, gog, steam)| (g, (gog, steam)))
            .collect();
        let mut index = LibraryIndex::default();
        // A save-only game is installed elsewhere: it neither fulfils a wish nor is "In library".
        for g in db::list_games(pool)
            .await?
            .into_iter()
            .filter(|g| g.save_only == save_only)
        {
            let (learned_gog, learned_steam) = learned.get(&g.id).copied().unwrap_or_default();
            let (md, looked_up) = metas
                .get(&g.id)
                .map(|(md, at)| (md.as_ref(), *at > 0))
                .unwrap_or((None, false));
            let mut titles = vec![g.title.clone(), g.id.clone()];
            if let Some(md) = md {
                titles.push(md.title.clone());
            }
            let entry = Entry {
                id: g.id.clone(),
                gog: learned_gog.map(|v| v as u64),
                steam: g
                    .steam_appid
                    .map(|v| v as u64)
                    .or(md.and_then(|m| m.steam_appid)),
                learned_steam: learned_steam.map(|v| v as u64).filter(|v| *v != SPACEWAR),
                igdb: g.igdb_id.map(|v| v as u64).or(md.and_then(|m| m.igdb_id)),
                ids_pending: metadata_enabled && !looked_up,
                ready: g.file_count > 0 || save_only,
            };
            index.push(entry, &titles);
        }
        Ok(index)
    }

    fn push(&mut self, e: Entry, titles: &[String]) {
        let i = self.games.len();
        if let Some(v) = e.gog {
            self.by_gog.entry(v).or_insert(i);
        }
        for v in [e.steam, e.learned_steam].into_iter().flatten() {
            self.by_steam.entry(v).or_insert(i);
        }
        if let Some(v) = e.igdb {
            self.by_igdb.entry(v).or_insert(i);
        }
        let mut keys: Vec<String> = titles.iter().map(|t| loose_key(t)).collect();
        keys.sort();
        keys.dedup();
        for k in keys.into_iter().filter(|k| !k.is_empty()) {
            self.by_title.entry(k).or_default().push(i);
        }
        self.games.push(e);
    }

    /// The library game `w` stands for, if any. With `ready_only`, games still waiting to be
    /// unpacked are left out.
    pub fn find(&self, w: &Want, ready_only: bool) -> Option<&str> {
        let ok = |i: &usize| !ready_only || self.games[*i].ready;
        let by_id = [
            w.gog.and_then(|v| self.by_gog.get(&v)),
            w.steam.and_then(|v| self.by_steam.get(&v)),
            w.igdb.and_then(|v| self.by_igdb.get(&v)),
        ];
        if let Some(i) = by_id.into_iter().flatten().find(|i| ok(i)) {
            return Some(&self.games[*i].id);
        }
        let key = loose_key(w.title);
        if key.is_empty() {
            return None;
        }
        self.by_title
            .get(&key)?
            .iter()
            .filter(|i| ok(i))
            .find_map(|i| {
                let g = &self.games[*i];
                let conflict =
                    differ(w.gog, g.gog) || differ(w.steam, g.steam) || differ(w.igdb, g.igdb);
                let unsure = g.ids_pending && w.has_ids();
                (!conflict && !unsure).then_some(g.id.as_str())
            })
    }

    #[cfg(test)]
    pub fn mark_title(&mut self, title: &str, game_id: &str) {
        self.push(
            Entry {
                id: game_id.into(),
                ready: true,
                ..Entry::default()
            },
            &[title.to_string()],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index() -> LibraryIndex {
        let mut ix = LibraryIndex::default();
        ix.push(
            Entry {
                id: "doom".into(),
                igdb: Some(673),
                ready: true,
                ..Entry::default()
            },
            &["DOOM".into()],
        );
        ix.push(
            Entry {
                id: "cyberpunk-2077".into(),
                ready: true,
                ..Entry::default()
            },
            &["Cyberpunk 2077".into()],
        );
        ix.push(
            Entry {
                id: "fresh".into(),
                ids_pending: true,
                ready: true,
                ..Entry::default()
            },
            &["Fresh Game".into()],
        );
        ix.push(
            Entry {
                id: "boxed".into(),
                steam: Some(10),
                ready: false,
                ..Entry::default()
            },
            &["Boxed".into()],
        );
        ix
    }

    #[test]
    fn ids_decide_and_titles_never_overrule_them() {
        let ix = index();
        let doom2016 = Want {
            igdb: Some(7351),
            title: "DOOM",
            ..Want::default()
        };
        assert_eq!(ix.find(&doom2016, false), None);
        let doom1993 = Want {
            igdb: Some(673),
            title: "Doom (1993)",
            ..Want::default()
        };
        assert_eq!(ix.find(&doom1993, false), Some("doom"));
        let by_title = Want {
            title: "DOOM",
            ..Want::default()
        };
        assert_eq!(ix.find(&by_title, false), Some("doom"));
    }

    #[test]
    fn a_learned_steam_id_confirms_but_never_rules_out() {
        let mut ix = LibraryIndex::default();
        ix.push(
            Entry {
                id: "hades".into(),
                learned_steam: Some(1),
                ready: true,
                ..Entry::default()
            },
            &["Hades".into()],
        );
        let by_id = Want {
            steam: Some(1),
            title: "Something else",
            ..Want::default()
        };
        assert_eq!(ix.find(&by_id, false), Some("hades"));
        let other_id = Want {
            steam: Some(1145360),
            title: "Hades",
            ..Want::default()
        };
        assert_eq!(ix.find(&other_id, false), Some("hades"));
    }

    #[test]
    fn edition_words_do_not_stop_a_title_match() {
        let ix = index();
        let w = Want {
            steam: Some(1091500),
            title: "Cyberpunk 2077: Ultimate Edition",
            ..Want::default()
        };
        assert_eq!(ix.find(&w, false), Some("cyberpunk-2077"));
    }

    #[test]
    fn a_title_waits_for_metadata_when_the_item_has_ids() {
        let ix = index();
        let with_id = Want {
            igdb: Some(1),
            title: "Fresh Game",
            ..Want::default()
        };
        assert_eq!(ix.find(&with_id, false), None);
        let title_only = Want {
            title: "Fresh Game",
            ..Want::default()
        };
        assert_eq!(ix.find(&title_only, false), Some("fresh"));
    }

    #[test]
    fn games_waiting_to_be_unpacked_count_only_when_asked() {
        let ix = index();
        let w = Want {
            steam: Some(10),
            title: "Boxed",
            ..Want::default()
        };
        assert_eq!(ix.find(&w, false), Some("boxed"));
        assert_eq!(ix.find(&w, true), None);
    }
}
