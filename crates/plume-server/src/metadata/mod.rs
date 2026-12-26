//! Online metadata providers (IGDB, Steam), title matching rules and meta merging.

pub mod igdb;
pub mod steam;

use std::time::{Duration, Instant};

use plume_core::api::{GameMetadata, MetadataCandidate};
use plume_core::meta::{normalize_title, GameMeta};
use tokio::sync::Mutex;

use crate::config::MetadataConfig;

/// Remote image URLs per art kind, best candidate first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtUrls {
    pub cover: Vec<String>,
    pub hero: Vec<String>,
    pub logo: Vec<String>,
    pub header: Vec<String>,
    pub screenshots: Vec<String>,
}

impl ArtUrls {
    pub fn kind(&self, kind: &str) -> &[String] {
        match kind {
            "cover" => &self.cover,
            "hero" => &self.hero,
            "logo" => &self.logo,
            "header" => &self.header,
            _ => &[],
        }
    }
}

/// A provider hit: metadata plus where to get artwork.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub meta: GameMetadata,
    pub art: ArtUrls,
}

impl Found {
    /// Fill gaps in `self` from `other` (self wins); art URLs of `other` are appended as
    /// fallbacks.
    pub fn fill_from(&mut self, o: Found) {
        let m = &mut self.meta;
        let om = o.meta;
        m.igdb_id = m.igdb_id.or(om.igdb_id);
        m.steam_appid = m.steam_appid.or(om.steam_appid);
        if m.summary.as_deref().is_none_or(str::is_empty) {
            m.summary = om.summary;
        }
        if m.genres.is_empty() {
            m.genres = om.genres;
        }
        if m.developers.is_empty() {
            m.developers = om.developers;
        }
        if m.publishers.is_empty() {
            m.publishers = om.publishers;
        }
        m.release_year = m.release_year.or(om.release_year);
        m.rating = m.rating.or(om.rating);
        if m.website.as_deref().is_none_or(str::is_empty) {
            m.website = om.website;
        }
        let a = &mut self.art;
        a.cover.extend(o.art.cover);
        a.hero.extend(o.art.hero);
        a.logo.extend(o.art.logo);
        a.header.extend(o.art.header);
        if a.screenshots.is_empty() {
            a.screenshots = o.art.screenshots;
        }
    }
}

/// Provider clients with shared HTTP client and the cached IGDB token.
pub struct Providers {
    pub(crate) http: reqwest::Client,
    pub(crate) cfg: MetadataConfig,
    pub(crate) token: Mutex<Option<(String, Instant)>>,
}

impl Providers {
    pub fn new(http: reqwest::Client, cfg: MetadataConfig) -> Self {
        Self {
            http,
            cfg,
            token: Mutex::new(None),
        }
    }
    pub fn has_igdb(&self) -> bool {
        self.cfg.igdb_configured()
    }
    pub fn has_steam(&self) -> bool {
        self.cfg.steam
    }

    /// Download an image (<= 25 MiB). Returns bytes and a file extension.
    pub async fn download_image(&self, url: &str) -> anyhow::Result<(Vec<u8>, &'static str)> {
        let resp = self
            .http
            .get(url)
            .timeout(Duration::from_secs(60))
            .send()
            .await?
            .error_for_status()?;
        let ctype = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let bytes = resp.bytes().await?;
        anyhow::ensure!(!bytes.is_empty(), "empty image body");
        anyhow::ensure!(bytes.len() <= 25 << 20, "image too large");
        let ext = sniff_ext(&bytes).or_else(|| match ctype.split(';').next().unwrap_or("") {
            "image/png" => Some("png"),
            "image/jpeg" | "image/jpg" => Some("jpg"),
            "image/webp" => Some("webp"),
            _ => None,
        });
        match ext {
            Some(e) => Ok((bytes.to_vec(), e)),
            None => anyhow::bail!("not a supported image ({ctype})"),
        }
    }

    /// Candidates for the "fix match" UI: IGDB (if configured) then Steam.
    pub async fn search(&self, q: &str, limit: usize) -> anyhow::Result<Vec<MetadataCandidate>> {
        let mut out = Vec::new();
        let mut errors = Vec::new();
        if self.has_igdb() {
            match self.igdb_search(q, limit).await {
                Ok(v) => out.extend(v.into_iter().map(|f| self.candidate_from_found(f))),
                Err(e) => errors.push(format!("igdb: {e:#}")),
            }
        }
        if self.has_steam() {
            match self.steam_search(q, limit).await {
                Ok(v) => out.extend(v.into_iter().map(|h| self.steam_candidate(h))),
                Err(e) => errors.push(format!("steam: {e:#}")),
            }
        }
        if out.is_empty() && !errors.is_empty() {
            anyhow::bail!("{}", errors.join("; "));
        }
        Ok(out)
    }

    fn candidate_from_found(&self, f: Found) -> MetadataCandidate {
        MetadataCandidate {
            source: f.meta.source,
            title: f.meta.title,
            igdb_id: f.meta.igdb_id,
            steam_appid: f.meta.steam_appid,
            release_year: f.meta.release_year,
            cover_url: f.art.cover.into_iter().next(),
        }
    }
}

pub(crate) fn sniff_ext(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG") {
        Some("png")
    } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if b.len() > 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

// ---- title matching --------------------------------------------------------------------------

/// Levenshtein distance over chars.
pub fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j] + cost).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// 1.0 = identical normalized titles, 0.0 = nothing in common.
pub fn similarity(a: &str, b: &str) -> f32 {
    let (a, b) = (normalize_title(a), normalize_title(b));
    let max = a.chars().count().max(b.chars().count());
    if max == 0 {
        return 0.0;
    }
    1.0 - levenshtein(&a, &b) as f32 / max as f32
}

pub const MIN_SIMILARITY: f32 = 0.85;

/// Choose which search result (if any) is acceptable for `query`: a normalized-equal title,
/// else the most similar one at >= [`MIN_SIMILARITY`], else the only result when the query is
/// a prefix of it (and at least 4 normalized characters).
pub fn pick_title(query: &str, results: &[String]) -> Option<usize> {
    let nq = normalize_title(query);
    if nq.is_empty() {
        return None;
    }
    if let Some(i) = results.iter().position(|r| normalize_title(r) == nq) {
        return Some(i);
    }
    let best = results
        .iter()
        .enumerate()
        .map(|(i, r)| (i, similarity(query, r)))
        .filter(|(_, s)| *s >= MIN_SIMILARITY)
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)));
    if let Some((i, _)) = best {
        return Some(i);
    }
    if results.len() == 1
        && nq.chars().count() >= 4
        && normalize_title(&results[0]).starts_with(&nq)
    {
        return Some(0);
    }
    None
}

// ---- meta merging ------------------------------------------------------------------------------

/// Fill empty `plume.toml` fields from fetched metadata. `plume.toml` values always win.
pub fn merge_meta(meta: &GameMeta, md: &GameMetadata) -> GameMeta {
    let mut m = meta.clone();
    let empty = |s: &Option<String>| s.as_deref().is_none_or(|v| v.trim().is_empty());
    if empty(&m.description) {
        m.description = md.summary.clone().filter(|s| !s.trim().is_empty());
    }
    if empty(&m.developer) && !md.developers.is_empty() {
        m.developer = Some(md.developers.join(", "));
    }
    if empty(&m.publisher) && !md.publishers.is_empty() {
        m.publisher = Some(md.publishers.join(", "));
    }
    m.release_year = m.release_year.or(md.release_year);
    if m.genres.is_empty() {
        m.genres = md.genres.clone();
    }
    m.igdb_id = m.igdb_id.or(md.igdb_id);
    m.steam_appid = m.steam_appid.or(md.steam_appid);
    m
}

/// Title shown for a game: `plume.toml` title, else metadata title, else the stored
/// (slug-derived) title.
pub fn effective_title(stored: &str, meta: &GameMeta, md: Option<&GameMetadata>) -> String {
    if meta.title.as_deref().is_some_and(|t| !t.trim().is_empty()) {
        return stored.to_string();
    }
    match md {
        Some(m) if !m.title.trim().is_empty() => m.title.clone(),
        _ => stored.to_string(),
    }
}

pub(crate) fn year_from_unix(secs: i64) -> Option<i32> {
    use chrono::Datelike;
    chrono::DateTime::from_timestamp(secs, 0).map(|d| d.year())
}

#[cfg(test)]
mod tests {
    use super::*;
    use plume_core::api::MetadataSource;

    #[test]
    fn levenshtein_basics() {
        assert_eq!(levenshtein("kitten", "sitting"), 3);
        assert_eq!(levenshtein("", "abc"), 3);
        assert!(similarity("Hollow Knight", "hollow  knight!") > 0.99);
    }

    #[test]
    fn title_acceptance() {
        let r = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            pick_title("Celeste", &r(&["Celeste 64", "celeste"])),
            Some(1)
        );
        // near miss accepted
        assert_eq!(pick_title("Hollow Knigh", &r(&["Hollow Knight"])), Some(0));
        // single prefix result accepted
        assert_eq!(
            pick_title("Hollow Knight", &r(&["Hollow Knight: Silksong"])),
            Some(0)
        );
        // prefix with several results is not enough
        assert_eq!(
            pick_title(
                "Hollow Knight",
                &r(&["Hollow Knight: Silksong", "Hollow Knight Plush"])
            ),
            None
        );
        // weak matches rejected
        assert_eq!(
            pick_title("Celeste", &r(&["Cloudy Frontier", "Castle Story"])),
            None
        );
        assert_eq!(pick_title("Doom", &r(&["Doom Eternal"])), Some(0));
        assert_eq!(pick_title("", &r(&["x"])), None);
    }

    #[test]
    fn merge_rules() {
        let md = GameMetadata {
            source: MetadataSource::Igdb,
            title: "T".into(),
            igdb_id: Some(1),
            steam_appid: Some(2),
            summary: Some("sum".into()),
            genres: vec!["RPG".into()],
            developers: vec!["A".into(), "B".into()],
            publishers: vec!["P".into()],
            release_year: Some(2018),
            rating: None,
            website: None,
            fetched_at: 0,
        };
        let mut meta = GameMeta {
            developer: Some("Mine".into()),
            igdb_id: Some(99),
            ..Default::default()
        };
        let m = merge_meta(&meta, &md);
        assert_eq!(m.developer.as_deref(), Some("Mine"));
        assert_eq!(m.igdb_id, Some(99));
        assert_eq!(m.steam_appid, Some(2));
        assert_eq!(m.description.as_deref(), Some("sum"));
        assert_eq!(m.publisher.as_deref(), Some("P"));
        assert_eq!(m.genres, vec!["RPG"]);
        assert_eq!(m.release_year, Some(2018));
        meta.genres = vec!["Mine".into()];
        assert_eq!(merge_meta(&meta, &md).genres, vec!["Mine"]);
        assert_eq!(effective_title("Slug Title", &meta, Some(&md)), "T");
        meta.title = Some("Custom".into());
        assert_eq!(effective_title("Custom", &meta, Some(&md)), "Custom");
    }
}
