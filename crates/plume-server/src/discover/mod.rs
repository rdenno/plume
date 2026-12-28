//! Discover: store browsing (GOG + Steam) for games you do not own.
//!
//! Layout: [`gog`] / [`steam`] are thin keyless providers, [`cache`] holds provider responses
//! (memory + SQLite, stale-while-revalidate, single-flight), [`Discover`] assembles pages
//! (home sections, browse, categories, detail) and [`annotate`] adds the per-request
//! `owned_game_id` / `wishlist_id` annotations (never cached).

pub mod annotate;
pub mod cache;
pub mod curate;
pub mod gog;
pub mod html;
pub mod steam;
pub mod taste;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use plume_core::api::{
    BrowsePage, BrowseQuery, DiscoverCategory, DiscoverDetail, DiscoverHome, DiscoverItem,
    StoreLink,
};
use plume_core::meta::normalize_title;
use sqlx::SqlitePool;

use crate::config::Config;
use cache::{Cache, Fetched, NotFound};
use curate::HomePools;
use gog::{CatalogQuery, Gog};
use steam::Steam;

pub const TTL_HOME: Duration = Duration::from_secs(3600);
pub const TTL_BROWSE: Duration = Duration::from_secs(30 * 60);
pub const TTL_DETAIL: Duration = Duration::from_secs(24 * 3600);
pub const TTL_CATEGORIES: Duration = Duration::from_secs(24 * 3600);
/// TTL of a page that was built while a provider was failing.
pub const TTL_PARTIAL: Duration = Duration::from_secs(5 * 60);

/// Depth of each home-page pool (sections pick from these, see [`curate`]).
const HOME_POOL: u32 = 48;
const BROWSE_LIMIT: u32 = 48;

/// The request itself is invalid (maps to `bad_request`).
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct BadRequest(pub String);

/// Words that are stripped from the end of a title when matching across stores.
const EDITION_SUFFIXES: &[&str] = &[
    "completeedition",
    "enhancededition",
    "ultimateedition",
    "definitiveedition",
    "gameoftheyearedition",
    "gotyedition",
    "deluxeedition",
    "specialedition",
    "goldedition",
    "collectorsedition",
    "standardedition",
    "legendaryedition",
    "directorscut",
];

/// Title key for cross-store matching: `normalize_title` minus trailing edition words.
pub fn loose_key(title: &str) -> String {
    let mut k = normalize_title(title);
    loop {
        let before = k.len();
        for w in EDITION_SUFFIXES {
            if k.len() > w.len() + 2 && k.ends_with(w) {
                k.truncate(k.len() - w.len());
            }
        }
        if k.len() == before {
            return k;
        }
    }
}

/// Merge `other` into `base` (GOG data wins): ids, stores and platforms are unioned, gaps
/// are filled.
pub fn merge_items(mut base: DiscoverItem, other: DiscoverItem) -> DiscoverItem {
    base.gog_id = base.gog_id.or(other.gog_id);
    base.steam_appid = base.steam_appid.or(other.steam_appid);
    base.igdb_id = base.igdb_id.or(other.igdb_id);
    for l in other.stores {
        if !base.stores.iter().any(|s| s.store == l.store) {
            base.stores.push(l);
        }
    }
    for p in other.platforms {
        if !base.platforms.contains(&p) {
            base.platforms.push(p);
        }
    }
    if base.genres.is_empty() {
        base.genres = other.genres;
    }
    base.cover_url = base.cover_url.or(other.cover_url);
    base.header_url = base.header_url.or(other.header_url);
    base.hero_url = base.hero_url.or(other.hero_url);
    base.release_date = base.release_date.or(other.release_date);
    base.release_year = base.release_year.or(other.release_year);
    base.rating = base.rating.or(other.rating);
    base.drm_free |= other.drm_free;
    base
}

/// Links items of the two providers by [`loose_key`] and de-duplicates lists.
#[derive(Default)]
struct Linker {
    gog: HashMap<String, DiscoverItem>,
    steam: HashMap<String, DiscoverItem>,
}

impl Linker {
    fn learn<'a>(&mut self, items: impl IntoIterator<Item = &'a DiscoverItem>) {
        for i in items {
            let k = loose_key(&i.title);
            if k.is_empty() {
                continue;
            }
            if i.gog_id.is_some() {
                self.gog.entry(k).or_insert_with(|| i.clone());
            } else if i.steam_appid.is_some() {
                self.steam.entry(k).or_insert_with(|| i.clone());
            }
        }
    }

    /// Attach the other store's ids to `item`; a Steam-only item with a GOG twin becomes
    /// the GOG item.
    fn link(&self, item: DiscoverItem) -> DiscoverItem {
        let k = loose_key(&item.title);
        if item.gog_id.is_none() {
            if let Some(g) = self.gog.get(&k) {
                return merge_items(g.clone(), item);
            }
        } else if item.steam_appid.is_none() {
            if let Some(s) = self.steam.get(&k) {
                return merge_items(item, s.clone());
            }
        }
        item
    }

    /// Interleave (GOG first), link, de-duplicate, truncate.
    fn combine(
        &self,
        gog: Vec<DiscoverItem>,
        steam: Vec<DiscoverItem>,
        limit: usize,
    ) -> Vec<DiscoverItem> {
        let mut inter = Vec::with_capacity(gog.len() + steam.len());
        let (mut g, mut s) = (gog.into_iter(), steam.into_iter());
        loop {
            match (g.next(), s.next()) {
                (None, None) => break,
                (a, b) => {
                    inter.extend(a);
                    inter.extend(b);
                }
            }
        }
        let mut out: Vec<DiscoverItem> = Vec::new();
        let mut seen_title = HashSet::new();
        let mut seen_key = HashSet::new();
        for i in inter {
            let i = self.link(i);
            let k = loose_key(&i.title);
            if !seen_key.insert(i.key.clone()) || (!k.is_empty() && !seen_title.insert(k)) {
                continue;
            }
            out.push(i);
            if out.len() >= limit {
                break;
            }
        }
        out
    }
}

/// Parsed, validated browse request.
struct Browse {
    gog: CatalogQuery,
    q: Option<String>,
    steam_merge: bool,
    cache_key: String,
}

fn parse_browse(q: &BrowseQuery) -> Result<Browse, BadRequest> {
    let sort = q.sort.as_deref().unwrap_or("trending");
    let mut c = match sort {
        "trending" => CatalogQuery::new("desc:trending", BROWSE_LIMIT),
        "new" => CatalogQuery::new("desc:releaseDate", BROWSE_LIMIT).status("new-arrival"),
        "upcoming" => CatalogQuery::new("desc:trending", BROWSE_LIMIT).status("upcoming"),
        "rating" => CatalogQuery::new("desc:rating", BROWSE_LIMIT),
        "title" => CatalogQuery::new("asc:title", BROWSE_LIMIT),
        other => return Err(BadRequest(format!("unknown sort `{other}`"))),
    };
    c.page = q.page.unwrap_or(1).clamp(1, 10_000);
    let slug_ok = |s: &str| {
        !s.is_empty()
            && s.len() <= 64
            && s.chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    };
    let category = q
        .category
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(cat) = category {
        let (kind, slug) = cat.split_once(':').unwrap_or(("genre", cat));
        if !slug_ok(slug) {
            return Err(BadRequest(format!("invalid category `{cat}`")));
        }
        match kind {
            "genre" => c.genre = Some(slug.to_string()),
            "tag" => c.tag = Some(slug.to_string()),
            "feature" => c.feature = Some(slug.to_string()),
            _ => return Err(BadRequest(format!("unknown category kind `{kind}`"))),
        }
    }
    let text = q.q.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if let Some(t) = text {
        if t.chars().count() > 100 {
            return Err(BadRequest("search query too long".into()));
        }
        c.query = Some(t.to_string());
    }
    let drm_free_only = q.drm_free_only.unwrap_or(false);
    let steam_merge = text.is_some() && c.page == 1 && category.is_none() && !drm_free_only;
    let cache_key = format!(
        "browse:{}|{:?}|{:?}|{:?}|{}|{}|{:?}|{}",
        c.order,
        c.genre,
        c.tag,
        c.feature,
        c.release_status.unwrap_or(""),
        c.page,
        c.query,
        steam_merge
    );
    Ok(Browse {
        q: c.query.clone(),
        gog: c,
        steam_merge,
        cache_key,
    })
}

pub struct Discover {
    cache: Arc<Cache>,
    gog: Option<Gog>,
    steam: Option<Steam>,
    /// IGDB, when configured: candidates for "Recommended for you".
    igdb: Option<Arc<crate::metadata::Providers>>,
}

/// IGDB recommendation candidates change slowly.
pub const TTL_RECS: Duration = Duration::from_secs(6 * 3600);

impl Discover {
    /// The GOG store's item for a game of this title (exact loose title match), for its art.
    pub async fn gog_item(&self, title: &str) -> Option<DiscoverItem> {
        let gog = self.gog.as_ref()?;
        let mut q = CatalogQuery::new("desc:trending", 10);
        q.query = Some(title.to_string());
        let want = loose_key(title);
        gog.catalog(&q)
            .await
            .ok()?
            .items
            .into_iter()
            .find(|i| loose_key(&i.title) == want)
    }

    pub async fn new(config: &Config, db: SqlitePool) -> anyhow::Result<Arc<Self>> {
        let cfg = &config.discover;
        let http = reqwest::Client::builder()
            .user_agent(concat!("plume-server/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .build()?;
        let cache = Cache::new(db).await;
        // Cached pages were built by the code that ran before this start, which may have filtered
        // or resolved art differently: serve them stale once and rebuild them in the background.
        cache.expire_all().await;
        let igdb = config.metadata.igdb_configured().then(|| {
            Arc::new(crate::metadata::Providers::new(
                http.clone(),
                config.metadata.clone(),
            ))
        });
        Ok(Arc::new(Self {
            igdb,
            cache,
            gog: cfg.gog.then(|| Gog::new(http.clone(), cfg.clone())),
            steam: cfg.steam.then(|| {
                Steam::new(
                    http.clone(),
                    cfg,
                    config.metadata.steam_store_base_url.as_deref(),
                    config.metadata.steam_cdn_base_url.as_deref(),
                    config.metadata.steam_api_base_url.as_deref(),
                )
            }),
        }))
    }

    /// Mark all cached responses expired (they are served stale, refreshed in the
    /// background). For tests.
    #[doc(hidden)]
    pub async fn expire_cache(&self) {
        self.cache.expire_all().await;
    }

    // ---------------------------------------------------------------- home

    /// The store front for one request: cached provider pools, curated for this library
    /// and today (see [`curate`]). Also annotates owned / wishlisted items.
    pub async fn home(&self, ann: &annotate::Annotator) -> anyhow::Result<DiscoverHome> {
        let (gog, steam) = (self.gog.clone(), self.steam.clone());
        let pools: HomePools = self
            .cache
            .get_or_fetch("home_pools", TTL_HOME, move || build_home(gog, steam))
            .await?;
        let mut taste = ann.taste().clone();
        let extra = self.igdb_candidates(ann, &mut taste).await;
        let mut home = curate::curate_with(&pools, ann, curate::day_seed(), &taste, &extra);
        annotate_home(ann, &mut home);
        Ok(home)
    }

    /// IGDB's suggestions for this library (cached), as Discover items with a GOG or Steam page;
    /// adds the library games' IGDB themes to `taste`. Empty without IGDB or on errors.
    async fn igdb_candidates(
        &self,
        ann: &annotate::Annotator,
        taste: &mut taste::Profile,
    ) -> Vec<taste::Extra> {
        let Some(igdb) = self.igdb.clone() else {
            return Vec::new();
        };
        let anchors = taste.igdb_anchors();
        if anchors.is_empty() {
            return Vec::new();
        }
        let genres = taste.top_genre_names(3);
        let exclude = ann.known_igdb_ids();
        let key = format!(
            "igdb_recs:{}:{}",
            anchors
                .iter()
                .map(|(id, w)| format!("{id}@{:.2}", w))
                .collect::<Vec<_>>()
                .join(","),
            genres.join("|").to_lowercase()
        );
        let fetched = self
            .cache
            .get_or_fetch(&key, TTL_RECS, move || async move {
                Ok(Fetched::new(
                    igdb.igdb_recommendations(&anchors, &genres, &exclude)
                        .await?,
                ))
            })
            .await;
        let recs: crate::metadata::igdb::IgdbRecs = match fetched {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(error = %e, "IGDB recommendations unavailable");
                return Vec::new();
            }
        };
        for (id, themes) in &recs.anchor_themes {
            taste.add_anchor_themes(*id, themes);
        }
        taste.finish();
        recs.candidates.into_iter().filter_map(igdb_extra).collect()
    }

    // ---------------------------------------------------------------- categories

    pub async fn categories(&self) -> anyhow::Result<Vec<DiscoverCategory>> {
        let Some(gog) = self.gog.clone() else {
            return Ok(Vec::new());
        };
        self.cache
            .get_or_fetch("categories", TTL_CATEGORIES, move || async move {
                Ok(Fetched::new(gog.categories().await?))
            })
            .await
    }

    // ---------------------------------------------------------------- browse

    pub async fn browse(&self, q: &BrowseQuery) -> anyhow::Result<BrowsePage> {
        let b = parse_browse(q)?;
        let (gog, steam) = (self.gog.clone(), self.steam.clone());
        let key = b.cache_key.clone();
        self.cache
            .get_or_fetch(&key, TTL_BROWSE, move || build_browse(gog, steam, b))
            .await
    }

    // ---------------------------------------------------------------- detail

    pub async fn detail(&self, key: &str) -> anyhow::Result<DiscoverDetail> {
        let (provider, id) = key
            .split_once(':')
            .and_then(|(p, i)| Some((p, i.parse::<u64>().ok()?)))
            .ok_or_else(|| NotFound(format!("unknown item `{key}`")))?;
        let cache_key = format!("detail:{provider}:{id}");
        match provider {
            "gog" => {
                let gog = self
                    .gog
                    .clone()
                    .ok_or_else(|| NotFound("GOG is disabled".into()))?;
                let steam = self.steam.clone();
                self.cache
                    .get_or_fetch(&cache_key, TTL_DETAIL, move || {
                        build_gog_detail(gog, steam, id)
                    })
                    .await
            }
            "steam" => {
                let steam = self
                    .steam
                    .clone()
                    .ok_or_else(|| NotFound("Steam is disabled".into()))?;
                self.cache
                    .get_or_fetch(&cache_key, TTL_DETAIL, move || {
                        build_steam_detail(steam, id)
                    })
                    .await
            }
            _ => Err(NotFound(format!("unknown provider `{provider}`")).into()),
        }
    }
}

// -------------------------------------------------------------------------------------
// builders (free functions so they can be moved into `'static` cache closures)
// -------------------------------------------------------------------------------------

type GogResult = Option<anyhow::Result<gog::CatalogPage>>;

async fn catalog(g: &Option<Gog>, q: CatalogQuery) -> GogResult {
    match g {
        Some(g) => Some(g.catalog(&q).await),
        None => None,
    }
}

/// Unwrap an optional provider result, recording success/failure.
fn take<T: Default>(
    r: Option<anyhow::Result<T>>,
    what: &str,
    ok: &mut bool,
    failed: &mut bool,
) -> T {
    match r {
        None => T::default(),
        Some(Ok(v)) => {
            *ok = true;
            v
        }
        Some(Err(e)) => {
            tracing::warn!(error = %format!("{e:#}"), "discover: {what} failed");
            *failed = true;
            T::default()
        }
    }
}

/// How long a game counts as a new arrival.
const NEW_FOR_DAYS: i64 = 120;

/// The items released in the [`NEW_FOR_DAYS`] up to `today` (an exact date is needed).
fn recent_releases(items: Vec<DiscoverItem>, today: chrono::NaiveDate) -> Vec<DiscoverItem> {
    let from = today - chrono::Duration::days(NEW_FOR_DAYS);
    items
        .into_iter()
        .filter(|i| {
            i.release_date
                .as_deref()
                .and_then(|d| chrono::NaiveDate::parse_from_str(d.get(..10)?, "%Y-%m-%d").ok())
                .is_some_and(|d| d >= from && d <= today)
        })
        .collect()
}

async fn build_home(gog: Option<Gog>, steam: Option<Steam>) -> anyhow::Result<Fetched<HomePools>> {
    use futures::future::join_all;
    use futures::join;
    let l = HOME_POOL;
    let shelf_queries = curate::SHELVES.iter().map(|spec| {
        let q = CatalogQuery::new("desc:trending", l);
        let q = if spec.is_tag {
            q.tag(spec.slug)
        } else {
            q.genre(spec.slug)
        };
        let gog = gog.clone();
        async move { (spec, catalog(&gog, q).await) }
    });
    let (trending, new, top_rated, upcoming, shelves, cats, featured, sellers) = join!(
        catalog(&gog, CatalogQuery::new("desc:trending", l)),
        // the popular recent releases, not every upload of the week
        catalog(
            &gog,
            CatalogQuery::new("desc:trending", l).status("new-arrival")
        ),
        catalog(&gog, CatalogQuery::new("desc:rating", l)),
        catalog(
            &gog,
            CatalogQuery::new("desc:trending", l).status("upcoming")
        ),
        join_all(shelf_queries),
        async {
            match &gog {
                Some(g) => Some(g.categories().await),
                None => None,
            }
        },
        async {
            match &steam {
                Some(s) => Some(s.featured().await),
                None => None,
            }
        },
        async {
            match &steam {
                Some(s) => Some(s.top_sellers().await),
                None => None,
            }
        },
    );
    let (mut gog_ok, mut steam_ok, mut failed) = (false, false, false);
    let mut page = |r: GogResult, what: &str| -> Vec<DiscoverItem> {
        take(r, what, &mut gog_ok, &mut failed).items
    };
    let trending = page(trending, "GOG trending");
    let new = page(new, "GOG new");
    // GOG's rating order lets unrated new releases slip in; keep only rated games.
    let top_rated: Vec<DiscoverItem> = page(top_rated, "GOG top rated")
        .into_iter()
        .filter(|i| i.rating.is_some_and(|r| r > 0.0))
        .collect();
    let upcoming = page(upcoming, "GOG upcoming");
    let shelves: Vec<(&curate::ShelfSpec, Vec<DiscoverItem>)> = shelves
        .into_iter()
        .map(|(spec, r)| (spec, page(r, spec.id)))
        .collect();
    let categories = take(cats, "GOG categories", &mut gog_ok, &mut failed);
    let st = take(featured, "Steam featured", &mut steam_ok, &mut failed);
    let mut top_sellers = take(sellers, "Steam top sellers", &mut steam_ok, &mut failed);
    if top_sellers.is_empty() {
        top_sellers = st.top_sellers.clone();
    }

    if !gog_ok && !steam_ok && (gog.is_some() || steam.is_some()) {
        anyhow::bail!("no Discover provider is reachable");
    }

    let mut linker = Linker::default();
    for list in [&trending, &new, &top_rated, &upcoming] {
        linker.learn(list);
    }
    for (_, items) in &shelves {
        linker.learn(items);
    }
    for list in [&top_sellers, &st.new_releases, &st.coming_soon] {
        linker.learn(list);
    }
    // Steam's featured new / coming-soon lists are chronological (mostly obscure uploads):
    // only a fallback when GOG has nothing.
    let or_steam = |gog: Vec<DiscoverItem>, steam: &[DiscoverItem]| {
        if gog.is_empty() {
            (gog, steam.to_vec())
        } else {
            (gog, Vec::new())
        }
    };
    // New arrivals: games actually released lately. GOG's "new arrival" status also marks old
    // games just added to its store, so only its recent releases count; Steam's best sellers
    // released lately are the new games people buy.
    let today = chrono::Utc::now().date_naive();
    let new = recent_releases(new, today);
    let new_steam = recent_releases(top_sellers.clone(), today);
    let (upcoming, upcoming_steam) = or_steam(upcoming, &st.coming_soon);

    let n = l as usize;
    let mut pools = HomePools {
        spotlight: linker.combine(
            trending.iter().take(16).cloned().collect(),
            top_sellers.iter().take(16).cloned().collect(),
            n,
        ),
        trending: linker.combine(trending, vec![], n),
        new: linker.combine(new_steam, new, n),
        top_rated: linker.combine(top_rated, vec![], n),
        upcoming: linker.combine(upcoming, upcoming_steam, n),
        top_sellers: linker.combine(vec![], top_sellers, n),
        shelves: shelves
            .into_iter()
            .map(|(spec, items)| (spec.id.to_string(), linker.combine(items, vec![], n)))
            .collect(),
        categories,
        providers: Vec::new(),
        generated_at: chrono::Utc::now().timestamp(),
    };

    if let Some(steam) = &steam {
        // Steam-only items: keep only art that exists on the CDN.
        let mut lists: Vec<&mut Vec<DiscoverItem>> = vec![
            &mut pools.spotlight,
            &mut pools.trending,
            &mut pools.new,
            &mut pools.top_rated,
            &mut pools.upcoming,
            &mut pools.top_sellers,
        ];
        lists.extend(pools.shelves.values_mut());
        let mut all: Vec<DiscoverItem> = lists.iter().flat_map(|l| l.iter().cloned()).collect();
        steam.verify_art(&mut all).await;
        let fixed: HashMap<String, DiscoverItem> =
            all.into_iter().map(|i| (i.key.clone(), i)).collect();
        for item in lists.into_iter().flat_map(|l| l.iter_mut()) {
            if let Some(f) = fixed.get(&item.key) {
                item.cover_url = f.cover_url.clone();
                item.hero_url = f.hero_url.clone();
                item.header_url = f.header_url.clone();
            }
        }
    }
    pools.spotlight.retain(|i| i.hero_url.is_some());

    if gog_ok {
        pools.providers.push("gog".to_string());
    }
    if steam_ok {
        pools.providers.push("steam".to_string());
    }
    Ok(if failed {
        Fetched::with_ttl(pools, TTL_PARTIAL)
    } else {
        Fetched::new(pools)
    })
}

/// Words of a title for matching a search: lower case, split on anything not a letter or digit.
fn search_words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// How well `title` answers the search `q`, best first: the title itself, the title followed by
/// more ("Psychopomp 2"), every word of the search in it ("A Psychopomp Besieged"), the search
/// somewhere in it, then the rest.
fn search_rank(title: &str, q: &str) -> u8 {
    let (t, q) = (search_words(title), search_words(q));
    if q.is_empty() {
        return 4;
    }
    if t == q {
        0
    } else if t.starts_with(&q) {
        1
    } else if q.iter().all(|w| t.contains(w)) {
        2
    } else if normalize_title(title).contains(&q.concat()) {
        3
    } else {
        4
    }
}

/// A search page holds GOG's page (in GOG's order, which for a search includes loose matches)
/// and Steam's matches after it. Put the titles that match the search first, each source's order
/// kept within a rank.
fn order_by_search(items: &mut [DiscoverItem], q: &str) {
    items.sort_by_key(|i| search_rank(&i.title, q));
}

async fn build_browse(
    gog: Option<Gog>,
    steam: Option<Steam>,
    b: Browse,
) -> anyhow::Result<Fetched<BrowsePage>> {
    let page_no = b.gog.page;
    let steam_search = async {
        match (&steam, &b.q) {
            (Some(s), Some(q)) if b.steam_merge => Some(s.search(q, 10).await),
            _ => None,
        }
    };
    let gog_page = async {
        match &gog {
            Some(g) => Some(g.catalog(&b.gog).await),
            None => None,
        }
    };
    let (gp, sp) = futures::join!(gog_page, steam_search);
    let mut partial = false;
    let (mut items, pages, mut total) = match gp {
        Some(Ok(p)) => (p.items, Some(p.pages), Some(p.total)),
        Some(Err(e)) => {
            if sp.as_ref().is_some_and(|r| r.is_ok()) {
                tracing::warn!(error = %format!("{e:#}"), "discover: GOG browse failed");
                partial = true;
                (Vec::new(), None, None)
            } else {
                return Err(e);
            }
        }
        None => (Vec::new(), None, None),
    };
    match sp {
        Some(Ok(extra)) => {
            let mut linker = Linker::default();
            linker.learn(&items);
            linker.learn(&extra);
            items = items.into_iter().map(|i| linker.link(i)).collect();
            let have: HashSet<String> = items.iter().map(|i| loose_key(&i.title)).collect();
            let mut extra: Vec<DiscoverItem> = extra
                .into_iter()
                .filter(|i| !have.contains(&loose_key(&i.title)))
                .collect();
            if let Some(s) = &steam {
                s.verify_art(&mut extra).await;
            }
            // Steam-only hits are results too.
            total = Some(total.unwrap_or(0) + extra.len() as u64);
            items.extend(extra);
        }
        Some(Err(e)) => {
            tracing::warn!(error = %format!("{e:#}"), "discover: Steam search failed");
            partial = true;
        }
        None => {}
    }
    if let Some(q) = &b.q {
        order_by_search(&mut items, q);
    }
    let page = BrowsePage {
        items,
        page: page_no,
        total_pages: pages,
        total_results: total,
    };
    Ok(if partial {
        Fetched::with_ttl(page, TTL_PARTIAL)
    } else {
        Fetched::new(page)
    })
}

async fn build_gog_detail(
    gog: Gog,
    steam: Option<Steam>,
    id: u64,
) -> anyhow::Result<Fetched<DiscoverDetail>> {
    let d = gog
        .detail(id)
        .await?
        .ok_or_else(|| NotFound(format!("GOG product {id} not found")))?;
    let genre_slug = d.genres.first().map(|g| g.1.clone());
    let similar_fut = async {
        match &genre_slug {
            Some(slug) => gog
                .catalog(&CatalogQuery::new("desc:trending", 12).genre(slug))
                .await
                .map(|p| p.items)
                .unwrap_or_default(),
            None => Vec::new(),
        }
    };
    let steam_fut = async {
        match &steam {
            Some(s) => s.search(&d.title, 6).await.unwrap_or_default(),
            None => Vec::new(),
        }
    };
    let (found, similar, steam_hits) =
        futures::join!(gog.find_by_title(id, &d.title), similar_fut, steam_fut);
    let key = format!("gog:{id}");
    let mut partial = found.is_err();
    let mut item = match found {
        Ok(Some(i)) => i,
        _ => {
            partial = true;
            DiscoverItem {
                key: key.clone(),
                title: d.title.clone(),
                cover_url: d.cover.clone(),
                header_url: None,
                hero_url: d.hero.clone(),
                release_year: d
                    .release_date
                    .as_deref()
                    .and_then(|x| x.get(..4)?.parse().ok()),
                release_date: d.release_date.clone(),
                coming_soon: false,
                genres: d.genres.iter().map(|g| g.0.clone()).collect(),
                rating: None,
                drm_free: true,
                platforms: vec![],
                stores: vec![],
                igdb_id: None,
                steam_appid: None,
                gog_id: Some(id),
                owned_game_id: None,
                library_game_id: None,
                wishlist_id: None,
                reason: None,
                feedback: None,
                size: None,
            }
        }
    };
    item.cover_url = item.cover_url.or(d.cover.clone());
    item.hero_url = item.hero_url.or(d.hero.clone());
    item.release_date = item.release_date.or(d.release_date.clone());
    if item.genres.is_empty() {
        item.genres = d.genres.iter().map(|g| g.0.clone()).collect();
    }
    if item.stores.is_empty() {
        item.stores.extend(d.store_url.clone().map(|url| StoreLink {
            store: "gog".into(),
            url,
        }));
    }
    let want = loose_key(&d.title);
    if let Some(hit) = steam_hits.into_iter().find(|h| loose_key(&h.title) == want) {
        item = merge_items(item, hit);
    }
    let text = html::html_to_text(&d.description_html);
    let detail = DiscoverDetail {
        item,
        description: (!text.is_empty()).then_some(text),
        developers: d.developers,
        publishers: d.publishers,
        tags: d.tags,
        features: d.features,
        screenshots: d.screenshots,
        videos: d.videos,
        similar: similar
            .into_iter()
            .filter(|i| i.key != key)
            .take(8)
            .collect(),
        linux_compat: None,
    };
    Ok(if partial {
        Fetched::with_ttl(detail, TTL_PARTIAL)
    } else {
        Fetched::new(detail)
    })
}

async fn build_steam_detail(steam: Steam, id: u64) -> anyhow::Result<Fetched<DiscoverDetail>> {
    let d = steam
        .detail(id)
        .await?
        .ok_or_else(|| NotFound(format!("Steam app {id} not found")))?;
    let text = html::html_to_text(&d.description_html);
    let mut item = [d.item];
    steam.verify_art(&mut item).await;
    let [item] = item;
    Ok(Fetched::new(DiscoverDetail {
        item,
        description: (!text.is_empty()).then_some(text),
        developers: d.developers,
        publishers: d.publishers,
        tags: d.tags,
        features: d.features,
        screenshots: d.screenshots,
        videos: d.videos,
        similar: Vec::new(),
        linux_compat: None,
    }))
}

/// Annotate every item of a home page.
/// An IGDB suggestion as a Discover item: keyed by its GOG page, else its Steam page (Plume
/// cannot open a store page without one, so those are left out).
fn igdb_extra(r: crate::metadata::igdb::IgdbRec) -> Option<taste::Extra> {
    let key = match (r.gog_id, r.steam_appid) {
        (Some(id), _) => format!("gog:{id}"),
        (None, Some(id)) => format!("steam:{id}"),
        (None, None) => return None,
    };
    let mut stores = Vec::new();
    if let Some(id) = r.steam_appid {
        stores.push(StoreLink {
            store: "steam".into(),
            url: steam::Steam::store_url(id),
        });
    }
    Some(taste::Extra {
        item: DiscoverItem {
            key,
            title: r.title,
            cover_url: r.cover_url,
            genres: r.genres,
            rating: r.rating,
            release_year: r.release_year,
            stores,
            igdb_id: Some(r.igdb_id),
            steam_appid: r.steam_appid,
            gog_id: r.gog_id,
            ..DiscoverItem::default()
        },
        themes: r.themes,
        similar_to: r.similar_to,
    })
}

pub fn annotate_home(a: &annotate::Annotator, home: &mut DiscoverHome) {
    for s in &mut home.sections {
        s.items.iter_mut().for_each(|i| a.apply(i));
    }
}

/// `searching`: a search shows "Not interested" games too, so they can be found and undone.
pub fn annotate_page(a: &annotate::Annotator, page: &mut BrowsePage, searching: bool) {
    if !searching {
        page.items.retain(|i| !a.hidden(i));
    }
    page.items.iter_mut().for_each(|i| a.apply(i));
}

pub fn annotate_detail(a: &annotate::Annotator, d: &mut DiscoverDetail) {
    a.apply(&mut d.item);
    d.similar.retain(|i| !a.hidden(i));
    d.similar.iter_mut().for_each(|i| a.apply(i));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_ranks_the_matches_first() {
        let titles = [
            "Hello Neighbor 2",
            "Knock on the Coffin Lid",
            "Psychopomp GOLD",
            "Psychopomp 2",
            "Psychopomp OST Vol. 1 + 2",
            "Psychopomp",
            "A Psychopomp Besieged",
            "Dark Fall: Lost Souls",
        ];
        let mut ranked: Vec<&str> = titles.to_vec();
        ranked.sort_by_key(|t| search_rank(t, "psychopomp"));
        assert_eq!(
            ranked,
            [
                "Psychopomp",
                "Psychopomp GOLD",
                "Psychopomp 2",
                "Psychopomp OST Vol. 1 + 2",
                "A Psychopomp Besieged",
                "Hello Neighbor 2",
                "Knock on the Coffin Lid",
                "Dark Fall: Lost Souls",
            ]
        );
        assert_eq!(search_rank("Baldur's Gate 3", "baldurs gate"), 3);
        assert_eq!(search_rank("Baldur's Gate 3", "baldur's gate"), 1);
        assert_eq!(search_rank("Shapez 2", "SHAPEZ"), 1);
        assert_eq!(search_rank("Gate of Baldur", "baldur gate"), 2);
    }

    #[test]
    fn loose_keys() {
        assert_eq!(
            loose_key("Cyberpunk 2077: Ultimate Edition"),
            loose_key("Cyberpunk 2077")
        );
        assert_eq!(loose_key("Baldur's Gate 3"), "baldursgate3");
        assert_ne!(loose_key("Edition"), "");
    }

    #[test]
    fn browse_validation() {
        assert!(parse_browse(&BrowseQuery {
            sort: Some("nope".into()),
            ..Default::default()
        })
        .is_err());
        assert!(parse_browse(&BrowseQuery {
            category: Some("genre:r pg".into()),
            ..Default::default()
        })
        .is_err());
        let b = parse_browse(&BrowseQuery {
            category: Some("tag:indie".into()),
            page: Some(0),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(b.gog.tag.as_deref(), Some("indie"));
        assert_eq!(b.gog.page, 1);
    }
}
