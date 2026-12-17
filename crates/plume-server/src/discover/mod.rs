//! Discover: store browsing (GOG + Steam) for games you do not own.
//!
//! Layout: [`gog`] / [`steam`] are thin keyless providers, [`cache`] holds provider responses
//! (memory + SQLite, stale-while-revalidate, single-flight), [`Discover`] assembles pages
//! (home sections, browse, categories, detail) and [`annotate`] adds the per-request
//! `owned_game_id` / `wishlist_id` annotations (never cached).

pub mod annotate;
pub mod cache;
pub mod gog;
pub mod html;
pub mod steam;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use plume_core::api::{
    BrowsePage, BrowseQuery, DiscoverCategory, DiscoverDetail, DiscoverHome, DiscoverItem,
    DiscoverSection, SectionLayout, StoreLink,
};
use plume_core::meta::normalize_title;
use sqlx::SqlitePool;

use crate::config::Config;
use cache::{Cache, Fetched, NotFound};
use gog::{CatalogQuery, Gog};
use steam::Steam;

pub const TTL_HOME: Duration = Duration::from_secs(3600);
pub const TTL_BROWSE: Duration = Duration::from_secs(30 * 60);
pub const TTL_DETAIL: Duration = Duration::from_secs(24 * 3600);
pub const TTL_CATEGORIES: Duration = Duration::from_secs(24 * 3600);
/// TTL of a page that was built while a provider was failing.
pub const TTL_PARTIAL: Duration = Duration::from_secs(5 * 60);

const HOME_LIMIT: u32 = 20;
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
    base.price = base.price.or(other.price);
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
    on_sale: bool,
    cache_key: String,
}

fn parse_browse(q: &BrowseQuery) -> Result<Browse, BadRequest> {
    let sort = q.sort.as_deref().unwrap_or("trending");
    let mut c = match sort {
        "trending" => CatalogQuery::new("desc:trending", BROWSE_LIMIT),
        "new" => CatalogQuery::new("desc:releaseDate", BROWSE_LIMIT).status("new-arrival"),
        "upcoming" => CatalogQuery::new("desc:trending", BROWSE_LIMIT).status("upcoming"),
        "rating" => CatalogQuery::new("desc:rating", BROWSE_LIMIT),
        "discount" => CatalogQuery::new("desc:discount", BROWSE_LIMIT),
        "price" => CatalogQuery::new("asc:price", BROWSE_LIMIT),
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
    let on_sale = q.on_sale.unwrap_or(false);
    c.discounted = on_sale;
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
        "browse:{}|{:?}|{:?}|{:?}|{}|{}|{}|{:?}|{}",
        c.order,
        c.genre,
        c.tag,
        c.feature,
        c.discounted,
        c.release_status.unwrap_or(""),
        c.page,
        c.query,
        steam_merge
    );
    Ok(Browse {
        q: c.query.clone(),
        gog: c,
        steam_merge,
        on_sale,
        cache_key,
    })
}

pub struct Discover {
    cache: Arc<Cache>,
    gog: Option<Gog>,
    steam: Option<Steam>,
}

impl Discover {
    pub async fn new(config: &Config, db: SqlitePool) -> anyhow::Result<Arc<Self>> {
        let cfg = &config.discover;
        let http = reqwest::Client::builder()
            .user_agent(concat!("plume-server/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .build()?;
        Ok(Arc::new(Self {
            cache: Cache::new(db).await,
            gog: cfg.gog.then(|| Gog::new(http.clone(), cfg.clone())),
            steam: cfg.steam.then(|| {
                Steam::new(
                    http.clone(),
                    cfg,
                    config.metadata.steam_store_base_url.as_deref(),
                    config.metadata.steam_cdn_base_url.as_deref(),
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

    pub async fn home(&self) -> anyhow::Result<DiscoverHome> {
        let (gog, steam) = (self.gog.clone(), self.steam.clone());
        self.cache
            .get_or_fetch("home", TTL_HOME, move || build_home(gog, steam))
            .await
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

async fn build_home(
    gog: Option<Gog>,
    steam: Option<Steam>,
) -> anyhow::Result<Fetched<DiscoverHome>> {
    use futures::join;
    let l = HOME_LIMIT;
    let (trending, new, deals, upcoming, rpg, strategy, indie, adventure, cats, featured) = join!(
        catalog(&gog, CatalogQuery::new("desc:trending", l)),
        catalog(
            &gog,
            CatalogQuery::new("desc:releaseDate", l).status("new-arrival")
        ),
        catalog(&gog, CatalogQuery::new("desc:trending", l).discounted()),
        catalog(
            &gog,
            CatalogQuery::new("desc:trending", l).status("upcoming")
        ),
        catalog(&gog, CatalogQuery::new("desc:trending", l).genre("rpg")),
        catalog(
            &gog,
            CatalogQuery::new("desc:trending", l).genre("strategy")
        ),
        catalog(&gog, CatalogQuery::new("desc:trending", l).tag("indie")),
        catalog(
            &gog,
            CatalogQuery::new("desc:trending", l).genre("adventure")
        ),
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
    );
    let (mut gog_ok, mut steam_ok, mut failed) = (false, false, false);
    let mut page = |r: GogResult, what: &str| -> Vec<DiscoverItem> {
        take(r, what, &mut gog_ok, &mut failed).items
    };
    let trending = page(trending, "GOG trending");
    let new = page(new, "GOG new");
    let deals = page(deals, "GOG deals");
    let upcoming = page(upcoming, "GOG upcoming");
    let shelves = [
        (
            "genre_rpg",
            "Role-playing",
            "genre:rpg",
            page(rpg, "GOG rpg"),
        ),
        (
            "genre_strategy",
            "Strategy",
            "genre:strategy",
            page(strategy, "GOG strategy"),
        ),
        ("tag_indie", "Indie", "tag:indie", page(indie, "GOG indie")),
        (
            "genre_adventure",
            "Adventure",
            "genre:adventure",
            page(adventure, "GOG adventure"),
        ),
    ];
    let categories = take(cats, "GOG categories", &mut gog_ok, &mut failed);
    let st = take(featured, "Steam featured", &mut steam_ok, &mut failed);

    if !gog_ok && !steam_ok && (gog.is_some() || steam.is_some()) {
        anyhow::bail!("no Discover provider is reachable");
    }

    let mut linker = Linker::default();
    for list in [&trending, &new, &deals, &upcoming] {
        linker.learn(list);
    }
    for s in &shelves {
        linker.learn(&s.3);
    }
    for list in [
        &st.top_sellers,
        &st.new_releases,
        &st.coming_soon,
        &st.specials,
    ] {
        linker.learn(list);
    }

    let n = l as usize;
    let mut sections = Vec::new();
    let mut push = |id: &str,
                    title: &str,
                    layout: SectionLayout,
                    items: Vec<DiscoverItem>,
                    browse: Option<BrowseQuery>| {
        if !items.is_empty() {
            sections.push(DiscoverSection {
                id: id.into(),
                title: title.into(),
                layout,
                items,
                browse,
            });
        }
    };
    let bq = |sort: &str, category: Option<&str>, on_sale: Option<bool>| BrowseQuery {
        sort: Some(sort.into()),
        category: category.map(Into::into),
        on_sale,
        ..BrowseQuery::default()
    };

    let spotlight: Vec<DiscoverItem> = linker
        .combine(
            trending.iter().take(5).cloned().collect(),
            st.top_sellers.iter().take(5).cloned().collect(),
            20,
        )
        .into_iter()
        .filter(|i| i.hero_url.is_some())
        .take(8)
        .collect();
    push(
        "spotlight",
        "Featured",
        SectionLayout::Hero,
        spotlight,
        None,
    );
    push(
        "trending",
        "Trending DRM-free",
        SectionLayout::Shelf,
        linker.combine(trending, vec![], n),
        Some(bq("trending", None, None)),
    );
    push(
        "new",
        "New releases",
        SectionLayout::Capsules,
        linker.combine(new, st.new_releases.clone(), n),
        Some(bq("new", None, None)),
    );
    push(
        "deals",
        "Deals",
        SectionLayout::Capsules,
        linker.combine(deals, st.specials.clone(), n),
        Some(bq("trending", None, Some(true))),
    );
    push(
        "upcoming",
        "Coming soon",
        SectionLayout::Shelf,
        linker.combine(upcoming, st.coming_soon.clone(), n),
        Some(bq("upcoming", None, None)),
    );
    push(
        "top_sellers",
        "Top sellers on Steam",
        SectionLayout::Shelf,
        linker.combine(vec![], st.top_sellers.clone(), n),
        None,
    );
    for (id, title, cat, items) in shelves {
        push(
            id,
            title,
            SectionLayout::Shelf,
            linker.combine(items, vec![], n),
            Some(bq("trending", Some(cat), None)),
        );
    }

    if let Some(steam) = &steam {
        let mut all: Vec<DiscoverItem> = sections.iter().flat_map(|s| s.items.clone()).collect();
        steam.verify_art(&mut all).await;
        let fixed: HashMap<String, DiscoverItem> =
            all.into_iter().map(|i| (i.key.clone(), i)).collect();
        for item in sections.iter_mut().flat_map(|s| s.items.iter_mut()) {
            if let Some(f) = fixed.get(&item.key) {
                item.cover_url = f.cover_url.clone();
                item.hero_url = f.hero_url.clone();
            }
        }
        // a spotlight item needs hero art
        sections.retain_mut(|s| {
            if s.id == "spotlight" {
                s.items.retain(|i| i.hero_url.is_some());
                s.items.truncate(6);
            }
            !s.items.is_empty()
        });
    }

    let mut providers = Vec::new();
    if gog_ok {
        providers.push("gog".to_string());
    }
    if steam_ok {
        providers.push("steam".to_string());
    }
    let home = DiscoverHome {
        sections,
        categories,
        providers,
        generated_at: chrono::Utc::now().timestamp(),
    };
    Ok(if failed {
        Fetched::with_ttl(home, TTL_PARTIAL)
    } else {
        Fetched::new(home)
    })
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
    let (mut items, pages, total) = match gp {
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
        Some(Ok(mut extra)) => {
            if b.on_sale {
                extra.retain(|i| i.price.as_ref().is_some_and(|p| p.discount_percent > 0));
            }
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
            items.extend(extra);
        }
        Some(Err(e)) => {
            tracing::warn!(error = %format!("{e:#}"), "discover: Steam search failed");
            partial = true;
        }
        None => {}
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
                price: None,
                rating: None,
                drm_free: true,
                platforms: vec![],
                stores: vec![],
                igdb_id: None,
                steam_appid: None,
                gog_id: Some(id),
                owned_game_id: None,
                wishlist_id: None,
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
    }))
}

/// Annotate every item of a home page.
pub fn annotate_home(a: &annotate::Annotator, home: &mut DiscoverHome) {
    for s in &mut home.sections {
        s.items.iter_mut().for_each(|i| a.apply(i));
    }
}

pub fn annotate_page(a: &annotate::Annotator, page: &mut BrowsePage) {
    page.items.iter_mut().for_each(|i| a.apply(i));
}

pub fn annotate_detail(a: &annotate::Annotator, d: &mut DiscoverDetail) {
    a.apply(&mut d.item);
    d.similar.iter_mut().for_each(|i| a.apply(i));
}

#[cfg(test)]
mod tests {
    use super::*;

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
