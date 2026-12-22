//! "Recommended for you": a taste profile from the library and Discover feedback ranks the store
//! games Discover already fetched (no extra provider requests).
//!
//! * Signals: every library game's genres, weighted by play time (an unplayed game counts 0.6, ten
//!   hours or more 1.0); "More like this" adds 1.0 for the item's genres, "Not interested"
//!   subtracts 1.0.
//! * Genres from IGDB, Steam and GOG are put on one scale through the shelf keywords of
//!   [`super::curate::SHELVES`] ("Role-playing (RPG)", "RPG" and "Role-playing" are all
//!   `genre_rpg`); genres no shelf covers are compared by name.
//! * A candidate scores the mean affinity of its genres, plus a small bonus when critics rate it
//!   80 or more (only if it already matches). Each pick carries the reason it was picked.

use std::collections::{HashMap, HashSet};

use plume_core::api::{DiscoverFeedbackKind, DiscoverItem};

use super::curate::SHELVES;

const UNPLAYED_WEIGHT: f64 = 0.6;
const FULL_WEIGHT_HOURS: f64 = 10.0;
const FEEDBACK_WEIGHT: f64 = 1.0;
const ACCLAIM_THRESHOLD: f32 = 80.0;

/// Canonical genre ids of a provider's genre names (deduplicated).
pub fn canonical(genres: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for g in genres {
        let g = g.trim().to_lowercase();
        if g.is_empty() {
            continue;
        }
        let mut matched = false;
        for s in SHELVES.iter().filter(|s| !s.is_tag) {
            if s.keywords.iter().any(|k| g.contains(k)) {
                matched = true;
                if !out.iter().any(|o| o == s.id) {
                    out.push(s.id.to_string());
                }
            }
        }
        if !matched && !out.contains(&g) {
            out.push(g);
        }
    }
    out
}

/// Display name of a canonical genre id.
fn display(id: &str) -> String {
    if let Some(s) = SHELVES.iter().find(|s| s.id == id) {
        return s.title.to_string();
    }
    let mut c = id.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// Weight of one library game from its play time.
pub fn play_weight(secs: u64) -> f64 {
    let hours = secs as f64 / 3600.0;
    UNPLAYED_WEIGHT + (1.0 - UNPLAYED_WEIGHT) * (hours / FULL_WEIGHT_HOURS).min(1.0)
}

#[derive(Debug, Clone)]
struct Anchor {
    title: String,
    genres: Vec<String>,
    weight: f64,
}

#[derive(Debug, Clone, Default)]
pub struct Profile {
    /// Canonical genre -> affinity in `[-1, 1]` (normalised by the strongest one).
    genres: HashMap<String, f64>,
    /// Library games, strongest first: the "Because you play ..." of a reason.
    anchors: Vec<Anchor>,
    raw: HashMap<String, f64>,
}

impl Profile {
    pub fn add_library_game(&mut self, title: &str, genres: &[String], play_secs: u64) {
        let canon = canonical(genres);
        if canon.is_empty() {
            return;
        }
        let w = play_weight(play_secs);
        for g in &canon {
            *self.raw.entry(g.clone()).or_default() += w;
        }
        self.anchors.push(Anchor {
            title: title.to_string(),
            genres: canon,
            weight: w,
        });
    }

    pub fn add_feedback(&mut self, kind: DiscoverFeedbackKind, genres: &[String]) {
        let w = match kind {
            DiscoverFeedbackKind::MoreLikeThis => FEEDBACK_WEIGHT,
            DiscoverFeedbackKind::NotInterested => -FEEDBACK_WEIGHT,
        };
        for g in canonical(genres) {
            *self.raw.entry(g).or_default() += w;
        }
    }

    /// Normalise after all signals were added.
    pub fn finish(&mut self) {
        let max = self.raw.values().fold(0.0_f64, |m, v| m.max(v.abs()));
        self.genres = if max > 0.0 {
            self.raw.iter().map(|(k, v)| (k.clone(), v / max)).collect()
        } else {
            HashMap::new()
        };
        self.anchors.sort_by(|a, b| {
            b.weight
                .total_cmp(&a.weight)
                .then_with(|| a.title.cmp(&b.title))
        });
    }

    /// Nothing positive to go on: no row.
    pub fn is_empty(&self) -> bool {
        !self.genres.values().any(|v| *v > 0.0)
    }

    /// Score and reason of one candidate; `None` when it does not match the taste.
    pub fn score(&self, item: &DiscoverItem) -> Option<(f64, String)> {
        let canon = canonical(&item.genres);
        if canon.is_empty() {
            return None;
        }
        let aff: Vec<(&String, f64)> = canon
            .iter()
            .map(|g| (g, self.genres.get(g).copied().unwrap_or(0.0)))
            .collect();
        let mut score = aff.iter().map(|(_, a)| a).sum::<f64>() / aff.len() as f64;
        if score <= 0.0 {
            return None;
        }
        if let Some(r) = item.rating.filter(|r| *r >= ACCLAIM_THRESHOLD) {
            score += 0.25 * (0.5 + f64::from(r - ACCLAIM_THRESHOLD) / 20.0);
        }
        let best = aff
            .iter()
            .filter(|(_, a)| *a > 0.0)
            .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.cmp(a.0)))
            .map(|(g, _)| (*g).clone())?;
        // The library game that shares the most of its genres (strongest first on ties).
        let anchor = self
            .anchors
            .iter()
            .filter(|a| a.genres.contains(&best))
            .max_by_key(|a| a.genres.iter().filter(|g| canon.contains(g)).count());
        let reason = match anchor {
            Some(a) => format!("Because you play {}", a.title),
            None => format!("More {} games", display(&best)),
        };
        Some((score, reason))
    }
}

/// The best `n` candidates by taste, each once, skipping `skip` (owned, wishlisted, hidden or
/// already shown). Fewer than `min` matches yields nothing.
pub fn recommend<'a>(
    profile: &Profile,
    candidates: impl IntoIterator<Item = &'a DiscoverItem>,
    mut skip: impl FnMut(&DiscoverItem) -> bool,
    n: usize,
    min: usize,
) -> Vec<DiscoverItem> {
    if profile.is_empty() {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    let mut scored: Vec<(f64, DiscoverItem)> = Vec::new();
    for item in candidates {
        let ident = super::loose_key(&item.title);
        if !seen.insert(if ident.is_empty() {
            item.key.clone()
        } else {
            ident
        }) || skip(item)
        {
            continue;
        }
        if let Some((s, reason)) = profile.score(item) {
            let mut it = item.clone();
            it.reason = Some(reason);
            scored.push((s, it));
        }
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.key.cmp(&b.1.key)));
    let out: Vec<DiscoverItem> = scored.into_iter().take(n).map(|(_, i)| i).collect();
    if out.len() < min.max(1) {
        Vec::new()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(key: &str, genres: &[&str], rating: Option<f32>) -> DiscoverItem {
        DiscoverItem {
            key: key.into(),
            title: key.into(),
            genres: genres.iter().map(|g| g.to_string()).collect(),
            rating,
            ..DiscoverItem::default()
        }
    }

    fn v(g: &[&str]) -> Vec<String> {
        g.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn genre_names_from_all_providers_meet() {
        let a = canonical(&v(&["Role-playing (RPG)"]));
        let b = canonical(&v(&["RPG"]));
        assert_eq!(a, b);
        assert_eq!(canonical(&v(&["Puzzle", "puzzle"])), v(&["puzzle"]));
    }

    #[test]
    fn play_time_weights() {
        assert!((play_weight(0) - 0.6).abs() < 1e-9);
        assert!((play_weight(36_000) - 1.0).abs() < 1e-9);
        assert!((play_weight(360_000) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn ranks_by_taste_with_reasons_and_feedback() {
        let mut p = Profile::default();
        p.add_library_game("Undertale", &v(&["Role-playing (RPG)", "Indie"]), 20 * 3600);
        p.add_library_game("Megabonk", &v(&["Action"]), 0);
        p.add_feedback(DiscoverFeedbackKind::NotInterested, &v(&["Racing"]));
        p.finish();
        let pool = vec![
            item("gog:1", &["Role-playing"], Some(90.0)),
            item("gog:2", &["Action"], None),
            item("gog:3", &["Racing"], Some(95.0)),
            item("gog:4", &["Puzzle"], None),
        ];
        let out = recommend(&p, &pool, |_| false, 10, 1);
        let keys: Vec<&str> = out.iter().map(|i| i.key.as_str()).collect();
        assert_eq!(
            keys,
            vec!["gog:1", "gog:2"],
            "racing (not interested) and puzzle (no taste) out"
        );
        assert_eq!(out[0].reason.as_deref(), Some("Because you play Undertale"));
        assert_eq!(out[1].reason.as_deref(), Some("Because you play Megabonk"));
        // Owned / hidden items are skipped by the caller's filter.
        let out = recommend(&p, &pool, |i| i.key == "gog:1", 10, 1);
        assert_eq!(out[0].key, "gog:2");
    }

    #[test]
    fn empty_library_gives_no_row() {
        let mut p = Profile::default();
        p.finish();
        assert!(recommend(&p, &[item("gog:1", &["Action"], None)], |_| false, 10, 1).is_empty());
    }
}
