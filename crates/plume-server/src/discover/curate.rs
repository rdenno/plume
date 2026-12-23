//! Turns the cached provider pools into one request's store front.
//!
//! The providers are fetched (and cached) as deep, ranked *pools*. Each request then picks
//! what to show from them:
//!
//! * **No repeats.** Sections pick in priority order (spotlight first) and a game shown in
//!   one section is skipped by every later one.
//! * **Daily rotation.** Within a pool, an item's rank is jittered by a deterministic random
//!   offset seeded by the date, so the top of each list stays roughly on top but the exact
//!   mix changes every day and stays stable within the day.
//! * **Relevant.** Games already in the library are left out (Discover is for games you do
//!   not own), and the genre shelves are chosen and ordered by the genres the library
//!   actually has; with no signal they rotate daily.

use std::collections::{HashMap, HashSet};

use plume_core::api::{
    BrowseQuery, DiscoverCategory, DiscoverHome, DiscoverItem, DiscoverSection, SectionLayout,
};
use serde::{Deserialize, Serialize};

use super::annotate::Annotator;
use super::loose_key;

/// Items per shelf / capsule row.
pub const SHELF_ITEMS: usize = 16;
/// Spotlight (hero carousel) size.
pub const SPOTLIGHT_ITEMS: usize = 6;
/// A shelf with fewer items than this (after de-duplication) is not shown.
pub const MIN_SHELF_ITEMS: usize = 4;
/// Genre/tag shelves on the home page.
pub const GENRE_SHELVES: usize = 4;

/// A genre or tag shelf the home page can show.
pub struct ShelfSpec {
    pub id: &'static str,
    pub title: &'static str,
    /// GOG catalog slug.
    pub slug: &'static str,
    pub is_tag: bool,
    /// Lower-case substrings that map library genres (IGDB / Steam / GOG names) onto it.
    pub keywords: &'static [&'static str],
}

impl ShelfSpec {
    pub fn category(&self) -> String {
        format!(
            "{}:{}",
            if self.is_tag { "tag" } else { "genre" },
            self.slug
        )
    }
}

pub const SHELVES: &[ShelfSpec] = &[
    ShelfSpec {
        id: "genre_rpg",
        title: "Role-playing",
        slug: "rpg",
        is_tag: false,
        keywords: &["rpg", "role-playing", "role playing"],
    },
    ShelfSpec {
        id: "genre_strategy",
        title: "Strategy",
        slug: "strategy",
        is_tag: false,
        keywords: &["strategy", "tactic", "rts", "4x"],
    },
    ShelfSpec {
        id: "genre_adventure",
        title: "Adventure",
        slug: "adventure",
        is_tag: false,
        keywords: &[
            "adventure",
            "point-and-click",
            "point & click",
            "visual novel",
        ],
    },
    ShelfSpec {
        id: "genre_action",
        title: "Action",
        slug: "action",
        is_tag: false,
        keywords: &[
            "action",
            "hack and slash",
            "platform",
            "fighting",
            "beat 'em up",
        ],
    },
    ShelfSpec {
        id: "genre_shooter",
        title: "Shooter",
        slug: "shooter",
        is_tag: false,
        keywords: &["shooter", "fps"],
    },
    ShelfSpec {
        id: "genre_simulation",
        title: "Simulation",
        slug: "simulation",
        is_tag: false,
        keywords: &["simulat", "management", "city build"],
    },
    ShelfSpec {
        id: "genre_racing",
        title: "Racing",
        slug: "racing",
        is_tag: false,
        keywords: &["racing", "driving"],
    },
    ShelfSpec {
        id: "genre_sports",
        title: "Sports",
        slug: "sports",
        is_tag: false,
        keywords: &["sport"],
    },
    ShelfSpec {
        id: "tag_indie",
        title: "Indie",
        slug: "indie",
        is_tag: true,
        keywords: &["indie"],
    },
];

/// Provider data behind the home page: ranked, linked across stores, de-duplicated within
/// each list. Cached; curated per request by [`curate`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HomePools {
    /// Hero candidates (trending on GOG + Steam top sellers, all with hero art).
    pub spotlight: Vec<DiscoverItem>,
    pub trending: Vec<DiscoverItem>,
    pub new: Vec<DiscoverItem>,
    pub top_rated: Vec<DiscoverItem>,
    pub upcoming: Vec<DiscoverItem>,
    pub top_sellers: Vec<DiscoverItem>,
    /// By [`ShelfSpec::id`].
    pub shelves: HashMap<String, Vec<DiscoverItem>>,
    pub categories: Vec<DiscoverCategory>,
    pub providers: Vec<String>,
    pub generated_at: i64,
}

/// Seed for "today" (server local date), so the page changes daily and is stable within
/// a day.
pub fn day_seed() -> u64 {
    use chrono::Datelike;
    chrono::Local::now().date_naive().num_days_from_ce() as u64
}

/// Deterministic uniform value in `[0, 1)` for `(seed, salt, key)`.
fn unit(seed: u64, salt: &str, key: &str) -> f64 {
    // FNV-1a, then a splitmix64 finalizer: stable across builds and platforms.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in seed
        .to_le_bytes()
        .iter()
        .chain(salt.as_bytes())
        .chain([0u8].iter())
        .chain(key.as_bytes())
    {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h = (h ^ (h >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^= h >> 31;
    (h >> 11) as f64 / (1u64 << 53) as f64
}

/// How many library games fall under `spec`.
fn affinity(spec: &ShelfSpec, library_genres: &HashMap<String, u32>) -> u32 {
    library_genres
        .iter()
        .filter(|(g, _)| spec.keywords.iter().any(|k| g.contains(k)))
        .map(|(_, n)| *n)
        .sum()
}

struct Picker<'a> {
    seed: u64,
    ann: &'a Annotator,
    claimed: HashSet<String>,
}

impl Picker<'_> {
    fn ident(i: &DiscoverItem) -> String {
        let k = loose_key(&i.title);
        if k.is_empty() {
            i.key.clone()
        } else {
            k
        }
    }

    fn available(&self, i: &DiscoverItem) -> bool {
        !self.claimed.contains(&Self::ident(i))
            && !self.claimed.contains(&i.key)
            && self.ann.owned(i).is_none()
            && !self.ann.hidden(i)
    }

    /// Pick up to `n` unclaimed, unowned items. `spread` is how many rank positions an item
    /// can move by the daily jitter (0 = keep the provider's order).
    /// Fewer than `min` available items yields nothing (and claims nothing).
    fn pick(
        &mut self,
        salt: &str,
        pool: &[DiscoverItem],
        n: usize,
        spread: f64,
        min: usize,
    ) -> Vec<DiscoverItem> {
        let mut scored: Vec<(f64, &DiscoverItem)> = pool
            .iter()
            .filter(|i| self.available(i))
            .enumerate()
            .map(|(rank, i)| (rank as f64 + spread * unit(self.seed, salt, &i.key), i))
            .collect();
        scored.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut out = Vec::with_capacity(n);
        for (_, i) in scored {
            if out.len() >= n {
                break;
            }
            // a pool may still hold two items with the same loose title
            if !self.available(i) {
                continue;
            }
            self.claimed.insert(Self::ident(i));
            self.claimed.insert(i.key.clone());
            out.push(i.clone());
        }
        if out.len() < min.max(1) {
            for i in &out {
                self.claimed.remove(&Self::ident(i));
                self.claimed.remove(&i.key);
            }
            out.clear();
        }
        out
    }
}

fn browse(sort: &str, category: Option<String>) -> Option<BrowseQuery> {
    Some(BrowseQuery {
        sort: Some(sort.into()),
        category,
        ..BrowseQuery::default()
    })
}

/// Build the home page for one request.
pub fn curate(pools: &HomePools, ann: &Annotator, seed: u64) -> DiscoverHome {
    curate_with(pools, ann, seed, ann.taste(), &[])
}

/// [`curate`] with a taste profile (it may hold IGDB themes) and IGDB candidates for
/// "Recommended for you".
pub fn curate_with(
    pools: &HomePools,
    ann: &Annotator,
    seed: u64,
    taste: &super::taste::Profile,
    extra: &[super::taste::Extra],
) -> DiscoverHome {
    let mut p = Picker {
        seed,
        ann,
        claimed: HashSet::new(),
    };

    // Priority order: what is picked first wins a game that appears in several pools.
    let spotlight: Vec<DiscoverItem> = {
        let heroes: Vec<DiscoverItem> = pools
            .spotlight
            .iter()
            .filter(|i| i.hero_url.is_some())
            .cloned()
            .collect();
        p.pick("spotlight", &heroes, SPOTLIGHT_ITEMS, 8.0, 1)
    };
    // Taste-ranked picks from everything fetched; claimed like any shelf so they do not repeat.
    let recommended = {
        let pools_iter = pools
            .trending
            .iter()
            .chain(&pools.top_rated)
            .chain(&pools.new)
            .chain(&pools.top_sellers)
            .chain(&pools.spotlight)
            .chain(pools.shelves.values().flatten());
        let igdb = extra.iter().map(|e| super::taste::Candidate {
            item: &e.item,
            themes: &e.themes,
            similar_to: &e.similar_to,
        });
        let picked = super::taste::recommend(
            taste,
            igdb.chain(
                pools_iter
                    .filter(|i| !i.coming_soon)
                    .map(super::taste::Candidate::plain),
            ),
            |i| !p.available(i) || p.ann.wishlisted(i).is_some(),
            SHELF_ITEMS,
            MIN_SHELF_ITEMS,
        );
        for i in &picked {
            p.claimed.insert(Picker::ident(i));
            p.claimed.insert(i.key.clone());
        }
        picked
    };
    let trending = p.pick(
        "trending",
        &pools.trending,
        SHELF_ITEMS,
        10.0,
        MIN_SHELF_ITEMS,
    );
    let new = p.pick("new", &pools.new, SHELF_ITEMS, 4.0, MIN_SHELF_ITEMS);
    let upcoming = p.pick(
        "upcoming",
        &pools.upcoming,
        SHELF_ITEMS,
        4.0,
        MIN_SHELF_ITEMS,
    );
    let top_rated = p.pick(
        "top_rated",
        &pools.top_rated,
        SHELF_ITEMS,
        16.0,
        MIN_SHELF_ITEMS,
    );
    let top_sellers = p.pick(
        "top_sellers",
        &pools.top_sellers,
        SHELF_ITEMS,
        4.0,
        MIN_SHELF_ITEMS,
    );

    // Genre shelves: the library's genres first, the rest rotating daily.
    let mut specs: Vec<(f64, &ShelfSpec)> = SHELVES
        .iter()
        .filter(|s| pools.shelves.get(s.id).is_some_and(|v| !v.is_empty()))
        .map(|s| {
            let score = affinity(s, ann.library_genres()) as f64 + unit(seed, "shelf", s.id);
            (score, s)
        })
        .collect();
    specs.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut genre_sections = Vec::new();
    for (_, spec) in specs {
        if genre_sections.len() >= GENRE_SHELVES {
            break;
        }
        let items = p.pick(
            spec.id,
            &pools.shelves[spec.id],
            SHELF_ITEMS,
            12.0,
            MIN_SHELF_ITEMS,
        );
        if !items.is_empty() {
            genre_sections.push(DiscoverSection {
                id: spec.id.into(),
                title: spec.title.into(),
                layout: SectionLayout::Shelf,
                items,
                browse: browse("trending", Some(spec.category())),
            });
        }
    }

    let mut sections = Vec::new();
    let mut push = |id: &str, title: &str, layout, items: Vec<DiscoverItem>, b| {
        if !items.is_empty() {
            sections.push(DiscoverSection {
                id: id.into(),
                title: title.into(),
                layout,
                items,
                browse: b,
            });
        }
    };
    push(
        "spotlight",
        "Featured",
        SectionLayout::Hero,
        spotlight,
        None,
    );
    push(
        "recommended",
        "Recommended for you",
        SectionLayout::Shelf,
        recommended,
        None,
    );
    push(
        "trending",
        "Trending",
        SectionLayout::Shelf,
        trending,
        browse("trending", None),
    );
    push(
        "new",
        "New arrivals",
        SectionLayout::Capsules,
        new,
        browse("new", None),
    );
    push(
        "top_rated",
        "Top rated",
        SectionLayout::Capsules,
        top_rated,
        browse("rating", None),
    );
    push(
        "upcoming",
        "Coming soon",
        SectionLayout::Shelf,
        upcoming,
        browse("upcoming", None),
    );
    push(
        "top_sellers",
        "Popular on Steam",
        SectionLayout::Shelf,
        top_sellers,
        None,
    );
    sections.extend(genre_sections);

    DiscoverHome {
        sections,
        categories: pools.categories.clone(),
        providers: pools.providers.clone(),
        generated_at: pools.generated_at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(store: &str, title: &str) -> DiscoverItem {
        DiscoverItem {
            key: format!("{store}:{}", title.replace(' ', "_")),
            title: title.into(),
            hero_url: Some("https://img/hero.jpg".into()),
            ..DiscoverItem::default()
        }
    }

    fn pool(prefix: &str, n: usize) -> Vec<DiscoverItem> {
        (0..n)
            .map(|i| item("gog", &format!("{prefix} {i}")))
            .collect()
    }

    /// Every pool lists the same 48 games, as GOG's sorts largely do at the top.
    fn overlapping() -> HomePools {
        let same = pool("Game", 48);
        let mut shelves = HashMap::new();
        for s in SHELVES {
            shelves.insert(s.id.to_string(), same.clone());
        }
        HomePools {
            spotlight: same.clone(),
            trending: same.clone(),
            new: same.clone(),
            top_rated: same.clone(),
            upcoming: same.clone(),
            top_sellers: same,
            shelves,
            ..HomePools::default()
        }
    }

    fn keys(h: &DiscoverHome) -> Vec<String> {
        h.sections
            .iter()
            .flat_map(|s| s.items.iter().map(|i| i.key.clone()))
            .collect()
    }

    #[test]
    fn unit_is_uniform_and_stable() {
        let a = unit(1, "x", "gog:1");
        assert_eq!(a, unit(1, "x", "gog:1"));
        assert_ne!(a, unit(2, "x", "gog:1"));
        let mean: f64 = (0..10_000)
            .map(|i| unit(7, "s", &i.to_string()))
            .sum::<f64>()
            / 1e4;
        assert!((mean - 0.5).abs() < 0.02, "{mean}");
    }

    #[test]
    fn no_game_is_shown_twice() {
        let h = curate(&overlapping(), &Annotator::default(), 42);
        let k = keys(&h);
        let unique: HashSet<_> = k.iter().collect();
        assert_eq!(k.len(), unique.len(), "a game repeated across sections");
        assert_eq!(h.sections[0].id, "spotlight");
        assert_eq!(h.sections[0].items.len(), SPOTLIGHT_ITEMS);
        // 48 games: spotlight 6 + trending 16 + new 16 + upcoming 10 (left over) ...
        assert_eq!(k.len(), 48);
    }

    #[test]
    fn same_game_from_two_stores_counts_once() {
        let p = HomePools {
            spotlight: vec![item("gog", "Hades II")],
            trending: std::iter::once(item("steam", "HADES II"))
                .chain(pool("Other", 6))
                .collect(),
            ..HomePools::default()
        };
        let h = curate(&p, &Annotator::default(), 1);
        assert_eq!(h.sections[0].items[0].title, "Hades II");
        let trending = h.sections.iter().find(|s| s.id == "trending").unwrap();
        assert_eq!(trending.items.len(), 6);
        assert!(trending.items.iter().all(|i| i.title != "HADES II"));
    }

    #[test]
    fn rotates_daily_but_is_stable_within_a_day() {
        let p = overlapping();
        let a = curate(&p, &Annotator::default(), 100);
        let b = curate(&p, &Annotator::default(), 100);
        let c = curate(&p, &Annotator::default(), 101);
        assert_eq!(keys(&a), keys(&b));
        assert_ne!(keys(&a), keys(&c));
        // the top of a list stays near the top
        let spot: Vec<usize> = a.sections[0]
            .items
            .iter()
            .map(|i| i.title["Game ".len()..].parse().unwrap())
            .collect();
        assert!(spot.iter().all(|r| *r < 6 + 8), "{spot:?}");
    }

    #[test]
    fn varies_over_a_week() {
        let p = overlapping();
        let days: HashSet<Vec<String>> = (0..7)
            .map(|d| {
                curate(&p, &Annotator::default(), 1000 + d).sections[1]
                    .items
                    .iter()
                    .map(|i| i.key.clone())
                    .collect()
            })
            .collect();
        assert!(days.len() >= 6, "trending barely changes: {}", days.len());
    }

    #[test]
    fn owned_games_are_left_out() {
        let p = overlapping();
        let mut ann = Annotator::default();
        ann.mark_owned_title("Game 0", "g0");
        ann.mark_owned_title("Game 1", "g1");
        let h = curate(&p, &ann, 5);
        let titles: Vec<String> = h
            .sections
            .iter()
            .flat_map(|s| s.items.iter().map(|i| i.title.clone()))
            .collect();
        assert!(!titles.contains(&"Game 0".to_string()));
        assert!(!titles.contains(&"Game 1".to_string()));
    }

    #[test]
    fn genre_shelves_follow_the_library() {
        let mut p = HomePools::default();
        for (n, s) in SHELVES.iter().enumerate() {
            p.shelves
                .insert(s.id.into(), pool(&format!("{} game", s.id), 20 + n));
        }
        let mut ann = Annotator::default();
        ann.add_library_genres(&["Racing".into(), "Simulator".into()]);
        ann.add_library_genres(&["Racing".into(), "Simulator".into()]);
        ann.add_library_genres(&["Racing".into(), "Shooter".into()]);
        for seed in 0..5 {
            let h = curate(&p, &ann, seed);
            let ids: Vec<&str> = h.sections.iter().map(|s| s.id.as_str()).collect();
            assert_eq!(ids.len(), GENRE_SHELVES);
            assert_eq!(
                &ids[..3],
                ["genre_racing", "genre_simulation", "genre_shooter"]
            );
        }
        // without a library the choice rotates
        let picks: HashSet<String> = (0..10)
            .map(|seed| {
                curate(&p, &Annotator::default(), seed).sections[0]
                    .id
                    .clone()
            })
            .collect();
        assert!(picks.len() > 2);
    }

    #[test]
    fn sparse_shelves_are_dropped() {
        let p = HomePools {
            trending: pool("T", 3),
            new: pool("N", 10),
            ..HomePools::default()
        };
        let h = curate(&p, &Annotator::default(), 0);
        let ids: Vec<&str> = h.sections.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["new"]);
    }
}
