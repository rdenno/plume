//! "Recommended for you": a taste profile from the library and Discover feedback ranks candidate
//! games: the ones Discover already fetched and, when IGDB is configured, games IGDB lists as
//! similar to library games or rates well in the library's genres and themes.
//!
//! * Signals: every library game's genres (and, through IGDB, its themes), weighted by play time
//!   (an unplayed game counts 0.6, ten hours or more 1.0); "More like this" adds 1.0 for the
//!   item's genres, "Not interested" subtracts 1.0.
//! * Genres from IGDB, Steam and GOG are put on one scale through the shelf keywords of
//!   [`super::curate::SHELVES`] ("Role-playing (RPG)", "RPG" and "Role-playing" are all
//!   `genre_rpg`); genres no shelf covers are compared by name.
//! * Score: genre match x3 + theme match x2 + "similar to a library game" x3 (by that game's
//!   weight), plus a bonus when critics rate it 80 or more (only if it already matches).
//!   Each pick carries the reason it was picked.

use std::collections::{HashMap, HashSet};

use plume_core::api::{DiscoverFeedbackKind, DiscoverItem};

use super::curate::SHELVES;

const UNPLAYED_WEIGHT: f64 = 0.6;
const FULL_WEIGHT_HOURS: f64 = 10.0;
const FEEDBACK_WEIGHT: f64 = 1.0;
const ACCLAIM_THRESHOLD: f32 = 80.0;
const GENRE_FACTOR: f64 = 3.0;
const THEME_FACTOR: f64 = 2.0;
const SIMILAR_FACTOR: f64 = 3.0;
/// Library games whose IGDB "similar games" are fetched.
pub const MAX_ANCHORS: usize = 10;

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

fn lower_set(v: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in v {
        let t = t.trim().to_lowercase();
        if !t.is_empty() && !out.contains(&t) {
            out.push(t);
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
    igdb_id: Option<u64>,
}

fn normalise(raw: &HashMap<String, f64>) -> HashMap<String, f64> {
    let max = raw.values().fold(0.0_f64, |m, v| m.max(v.abs()));
    if max > 0.0 {
        raw.iter().map(|(k, v)| (k.clone(), v / max)).collect()
    } else {
        HashMap::new()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Profile {
    /// Canonical genre / lower-case theme -> affinity in `[-1, 1]`.
    genres: HashMap<String, f64>,
    themes: HashMap<String, f64>,
    /// Library games, strongest first: anchors of "similar" and of reasons.
    anchors: Vec<Anchor>,
    raw: HashMap<String, f64>,
    raw_themes: HashMap<String, f64>,
    /// Genre names as the providers spell them (for IGDB queries), by weight.
    raw_names: HashMap<String, f64>,
}

/// An IGDB candidate already shaped as a Discover item (cached with the home page inputs).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Extra {
    pub item: DiscoverItem,
    pub themes: Vec<String>,
    pub similar_to: Vec<u64>,
}

/// A game to rank: a Discover item, with IGDB's themes and "similar to" when known.
pub struct Candidate<'a> {
    pub item: &'a DiscoverItem,
    pub themes: &'a [String],
    /// IGDB ids of library games that list it as similar.
    pub similar_to: &'a [u64],
}

impl<'a> Candidate<'a> {
    pub fn plain(item: &'a DiscoverItem) -> Self {
        Candidate {
            item,
            themes: &[],
            similar_to: &[],
        }
    }
}

impl Profile {
    pub fn add_library_game(
        &mut self,
        title: &str,
        genres: &[String],
        play_secs: u64,
        igdb_id: Option<u64>,
    ) {
        let canon = canonical(genres);
        if canon.is_empty() && igdb_id.is_none() {
            return;
        }
        let w = play_weight(play_secs);
        for g in &canon {
            *self.raw.entry(g.clone()).or_default() += w;
        }
        for g in genres {
            let g = g.trim();
            if !g.is_empty() {
                *self.raw_names.entry(g.to_string()).or_default() += w;
            }
        }
        self.anchors.push(Anchor {
            title: title.to_string(),
            genres: canon,
            weight: w,
            igdb_id,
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

    /// Themes of a library game (from IGDB), counted with that game's weight. Call
    /// [`Profile::finish`] again afterwards.
    pub fn add_anchor_themes(&mut self, igdb_id: u64, themes: &[String]) {
        let Some(w) = self
            .anchors
            .iter()
            .find(|a| a.igdb_id == Some(igdb_id))
            .map(|a| a.weight)
        else {
            return;
        };
        for t in lower_set(themes) {
            *self.raw_themes.entry(t).or_default() += w;
        }
    }

    /// Normalise after all signals were added.
    pub fn finish(&mut self) {
        self.genres = normalise(&self.raw);
        self.themes = normalise(&self.raw_themes);
        self.anchors.sort_by(|a, b| {
            b.weight
                .total_cmp(&a.weight)
                .then_with(|| a.title.cmp(&b.title))
        });
    }

    /// Nothing positive to go on: no row.
    pub fn is_empty(&self) -> bool {
        !self.genres.values().any(|v| *v > 0.0) && !self.anchors.iter().any(|a| a.igdb_id.is_some())
    }

    /// Strongest library games that have an IGDB id, with their weights.
    pub fn igdb_anchors(&self) -> Vec<(u64, f64)> {
        self.anchors
            .iter()
            .filter_map(|a| a.igdb_id.map(|id| (id, a.weight)))
            .take(MAX_ANCHORS)
            .collect()
    }

    /// The `n` strongest genre names, as providers spell them.
    pub fn top_genre_names(&self, n: usize) -> Vec<String> {
        let mut v: Vec<(&String, &f64)> =
            self.raw_names.iter().filter(|(_, w)| **w > 0.0).collect();
        v.sort_by(|a, b| b.1.total_cmp(a.1).then_with(|| a.0.cmp(b.0)));
        v.into_iter().take(n).map(|(k, _)| k.clone()).collect()
    }

    /// Score and reason of one candidate; `None` when it does not match the taste.
    pub fn score(&self, c: &Candidate) -> Option<(f64, String)> {
        let canon = canonical(&c.item.genres);
        let themes = lower_set(c.themes);
        let mean = |keys: &[String], map: &HashMap<String, f64>| {
            if keys.is_empty() {
                0.0
            } else {
                keys.iter()
                    .map(|k| map.get(k).copied().unwrap_or(0.0))
                    .sum::<f64>()
                    / keys.len() as f64
            }
        };
        let similar: Vec<&Anchor> = self
            .anchors
            .iter()
            .filter(|a| a.igdb_id.is_some_and(|id| c.similar_to.contains(&id)))
            .collect();
        let similar_w: f64 = similar.iter().map(|a| a.weight).sum();
        let mut score = mean(&canon, &self.genres) * GENRE_FACTOR
            + mean(&themes, &self.themes) * THEME_FACTOR
            + similar_w.min(2.0) * SIMILAR_FACTOR;
        if score <= 0.0 {
            return None;
        }
        if let Some(r) = c.item.rating.filter(|r| *r >= ACCLAIM_THRESHOLD) {
            score += 0.5 + f64::from(r - ACCLAIM_THRESHOLD) / 20.0;
        }
        // Reason: the strongest library game listing it as similar; else the library game that
        // shares the most of its genres; else its best genre.
        if let Some(a) = similar.first() {
            return Some((score, format!("Similar to {}", a.title)));
        }
        let best = canon
            .iter()
            .filter(|g| self.genres.get(*g).copied().unwrap_or(0.0) > 0.0)
            .max_by(|a, b| {
                self.genres[*a]
                    .total_cmp(&self.genres[*b])
                    .then_with(|| b.cmp(a))
            });
        let anchor = best.and_then(|best| {
            self.anchors
                .iter()
                .filter(|a| a.genres.contains(best))
                .max_by_key(|a| a.genres.iter().filter(|g| canon.contains(g)).count())
        });
        let best_theme = themes
            .iter()
            .filter(|t| self.themes.get(*t).copied().unwrap_or(0.0) > 0.0)
            .max_by(|a, b| {
                self.themes[*a]
                    .total_cmp(&self.themes[*b])
                    .then_with(|| b.cmp(a))
            });
        let reason = match (anchor, best, best_theme) {
            (Some(a), _, _) => format!("Because you play {}", a.title),
            (None, Some(g), _) => format!("More {} games", display(g)),
            (None, None, Some(t)) => format!("More {} games", display(t)),
            (None, None, None) => return None,
        };
        Some((score, reason))
    }
}

/// The best `n` candidates by taste, each once (first occurrence wins: put the richer IGDB
/// candidates first), skipping `skip` (owned, wishlisted, hidden or already shown). Fewer than
/// `min` matches yields nothing.
pub fn recommend<'a>(
    profile: &Profile,
    candidates: impl IntoIterator<Item = Candidate<'a>>,
    mut skip: impl FnMut(&DiscoverItem) -> bool,
    n: usize,
    min: usize,
) -> Vec<DiscoverItem> {
    if profile.is_empty() {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    let mut scored: Vec<(f64, DiscoverItem)> = Vec::new();
    for c in candidates {
        let item = c.item;
        let ident = super::loose_key(&item.title);
        if !seen.insert(if ident.is_empty() {
            item.key.clone()
        } else {
            ident
        }) || skip(item)
        {
            continue;
        }
        if let Some((s, reason)) = profile.score(&c) {
            let mut it = item.clone();
            it.reason = Some(reason);
            scored.push((s, it));
        }
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.key.cmp(&b.1.key)));
    let out = interleave(scored, n);
    if out.len() < min.max(1) {
        Vec::new()
    } else {
        out
    }
}

/// Take picks in turns from each library game they come from (best first within each),
/// games ordered by their best pick, so one library game does not fill the whole row.
fn interleave(scored: Vec<(f64, DiscoverItem)>, n: usize) -> Vec<DiscoverItem> {
    let mut groups: Vec<(String, std::collections::VecDeque<DiscoverItem>)> = Vec::new();
    for (_, it) in scored {
        // One group per library game: "Similar to X" and "Because you play X" are both X.
        let reason = it.reason.clone().unwrap_or_default();
        let reason = reason
            .strip_prefix("Similar to ")
            .or_else(|| reason.strip_prefix("Because you play "))
            .unwrap_or(&reason)
            .to_string();
        match groups.iter_mut().find(|(r, _)| *r == reason) {
            Some((_, g)) => g.push_back(it),
            None => groups.push((reason, std::collections::VecDeque::from([it]))),
        }
    }
    let mut out = Vec::with_capacity(n);
    while out.len() < n && groups.iter().any(|(_, g)| !g.is_empty()) {
        for (_, g) in groups.iter_mut() {
            if out.len() >= n {
                break;
            }
            if let Some(it) = g.pop_front() {
                out.push(it);
            }
        }
    }
    out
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

    fn plain(pool: &[DiscoverItem]) -> Vec<Candidate<'_>> {
        pool.iter().map(Candidate::plain).collect()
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
        p.add_library_game(
            "Undertale",
            &v(&["Role-playing (RPG)", "Indie"]),
            20 * 3600,
            None,
        );
        p.add_library_game("Megabonk", &v(&["Action"]), 0, None);
        p.add_feedback(DiscoverFeedbackKind::NotInterested, &v(&["Racing"]));
        p.finish();
        let pool = vec![
            item("gog:1", &["Role-playing"], Some(90.0)),
            item("gog:2", &["Action"], None),
            item("gog:3", &["Racing"], Some(95.0)),
            item("gog:4", &["Puzzle"], None),
        ];
        let out = recommend(&p, plain(&pool), |_| false, 10, 1);
        let keys: Vec<&str> = out.iter().map(|i| i.key.as_str()).collect();
        assert_eq!(
            keys,
            vec!["gog:1", "gog:2"],
            "racing (not interested) and puzzle (no taste) out"
        );
        assert_eq!(out[0].reason.as_deref(), Some("Because you play Undertale"));
        assert_eq!(out[1].reason.as_deref(), Some("Because you play Megabonk"));
        let out = recommend(&p, plain(&pool), |i| i.key == "gog:1", 10, 1);
        assert_eq!(out[0].key, "gog:2");
    }

    #[test]
    fn similar_games_outrank_genre_matches_and_themes_count() {
        let mut p = Profile::default();
        p.add_library_game(
            "Kaizen",
            &v(&["Puzzle", "Simulator", "Strategy"]),
            0,
            Some(333883),
        );
        p.add_library_game("Megabonk", &v(&["Shooter", "Indie"]), 0, Some(327405));
        p.add_anchor_themes(333883, &v(&["Business"]));
        p.finish();
        assert_eq!(p.igdb_anchors().len(), 2);
        assert!(p.top_genre_names(3).contains(&"Puzzle".to_string()));
        let shapez = item("steam:2162800", &["Puzzle", "Simulator"], Some(88.0));
        let generic = item("gog:9", &["Strategy"], Some(95.0));
        let business = item("gog:10", &["Adventure"], None);
        let business_themes = vec!["Business".to_string()];
        let cands = vec![
            Candidate {
                item: &shapez,
                themes: &[],
                similar_to: &[333883],
            },
            Candidate::plain(&generic),
            Candidate {
                item: &business,
                themes: &business_themes,
                similar_to: &[],
            },
        ];
        let out = recommend(&p, cands, |_| false, 10, 1);
        assert_eq!(out[0].key, "steam:2162800");
        assert_eq!(out[0].reason.as_deref(), Some("Similar to Kaizen"));
        assert!(
            out.iter().any(|i| i.key == "gog:10"),
            "a theme alone can match"
        );
    }

    #[test]
    fn empty_library_gives_no_row() {
        let mut p = Profile::default();
        p.finish();
        let pool = [item("gog:1", &["Action"], None)];
        assert!(recommend(&p, plain(&pool), |_| false, 10, 1).is_empty());
    }
}
