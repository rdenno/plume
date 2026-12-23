//! Plume wishlist removals -> Questarr. A game the bridge sent to Questarr is taken out of it
//! again when its item leaves the Plume wishlist, so Questarr stops searching for it and does
//! not download it later. Runs on every reconcile (so a removal is noticed even when its
//! `wishlist.removed` webhook was missed) and right after that webhook.
//!
//! Only what the bridge itself added is removed, and only while Questarr still merely wants or
//! is downloading it: a game you own, one that was already in Questarr, or one another wishlist
//! item still points to is left alone. Library files are never deleted.

use std::collections::{BTreeMap, HashSet};

use plume_core::api::WishlistItem;
use plume_core::meta::normalize_title;
use serde_json::json;

use crate::questarr::{QGame, QGameDownload};
use crate::state::{Entry, Outcome};
use crate::App;

/// A game that is wanted but not had: the only kind removed. A game Questarr imported has a
/// library path even before its status says owned (Plume removes a fulfilled item as soon as the
/// files are in its library), so that alone keeps it.
pub fn removable(game: &QGame) -> bool {
    matches!(game.status.as_str(), "wanted" | "downloading")
        && game.library_path.as_deref().is_none_or(str::is_empty)
}

/// What to do about the records of items that left the wishlist.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// (Plume item id, Questarr game id): take the game out of Questarr, then forget the record.
    pub remove: Vec<(i64, String)>,
    /// Records to drop without touching Questarr.
    pub forget: Vec<i64>,
}

fn game_of<'a>(e: &Entry, games: &'a [QGame]) -> Option<&'a QGame> {
    if let Some(id) = &e.questarr_id {
        return games.iter().find(|g| &g.id == id);
    }
    // Older records have no id: a single exact title match, or nothing.
    let key = normalize_title(&e.title);
    let mut it = games
        .iter()
        .filter(|g| !key.is_empty() && normalize_title(&g.title) == key);
    match (it.next(), it.next()) {
        (Some(g), None) => Some(g),
        _ => None,
    }
}

pub fn plan(state: &BTreeMap<String, Entry>, wishlist: &[WishlistItem], games: &[QGame]) -> Plan {
    let on_list: HashSet<String> = wishlist.iter().map(|i| i.id.to_string()).collect();
    // Questarr games still wanted through an item that is on the wishlist.
    let mut kept: HashSet<&str> = HashSet::new();
    for e in state
        .iter()
        .filter(|(id, _)| on_list.contains(*id))
        .map(|(_, e)| e)
    {
        if let Some(g) = game_of(e, games) {
            kept.insert(g.id.as_str());
        }
    }
    let titles: HashSet<String> = wishlist.iter().map(|i| normalize_title(&i.title)).collect();

    let mut plan = Plan::default();
    for (id, e) in state.iter().filter(|(id, _)| !on_list.contains(*id)) {
        let Ok(id) = id.parse::<i64>() else { continue };
        let target = (e.outcome == Outcome::Added)
            .then(|| game_of(e, games))
            .flatten()
            .filter(|g| removable(g))
            .filter(|g| !kept.contains(g.id.as_str()))
            .filter(|g| !titles.contains(&normalize_title(&g.title)));
        match target {
            Some(g) => plan.remove.push((id, g.id.clone())),
            None => plan.forget.push(id),
        }
    }
    plan
}

/// Downloads of a game that are still in a download client.
fn unfinished(d: &QGameDownload) -> bool {
    !matches!(
        d.status.as_str(),
        "completed" | "imported" | "failed" | "error"
    )
}

/// Downloads that got past downloading: done in the client, being unpacked or imported, waiting
/// for review, or imported. Questarr sends `download.completed` before its import finishes and
/// marks the game owned only after, so a game with one of these is being delivered: never removed.
pub fn delivered(d: &QGameDownload) -> bool {
    matches!(
        d.status.as_str(),
        "completed"
            | "seeding"
            | "repairing"
            | "unpacking"
            | "completed_pending_import"
            | "manual_review_required"
            | "imported"
    )
}

/// Applies [`plan`] for the current wishlist. Returns how many games were taken out of Questarr.
pub async fn run(app: &App, wishlist: &[WishlistItem]) -> anyhow::Result<usize> {
    let Some(session) = app.session.clone() else {
        return Ok(0);
    };
    if !app.cfg.remove_unwished {
        return Ok(0);
    }
    let state = app.state.lock().await.snapshot();
    if state
        .keys()
        .all(|k| wishlist.iter().any(|i| i.id.to_string() == *k))
    {
        return Ok(0);
    }
    let games = session
        .call(|c, t| async move { c.games(&t).await })
        .await?;
    let plan = plan(&state, wishlist, &games);
    let mut removed = 0;
    for (item, game) in &plan.remove {
        let title = games
            .iter()
            .find(|g| &g.id == game)
            .map_or("", |g| g.title.as_str());
        let downloads = {
            let id = game.clone();
            session
                .call(|c, t| {
                    let id = id.clone();
                    async move { c.game_downloads(&t, &id).await }
                })
                .await?
        };
        if downloads.iter().any(delivered) {
            tracing::info!(
                item,
                title,
                "left the wishlist while Questarr delivers it; kept in Questarr"
            );
            app.state.lock().await.forget(*item);
            continue;
        }
        // Questarr's own "remove" does this too: the client's copy first, then the game.
        for d in downloads.iter().filter(|d| unfinished(d)) {
            let path = format!(
                "/api/downloaders/{}/downloads/{}?deleteFiles=true",
                d.downloader_id, d.download_hash
            );
            let res = session
                .call(|c, t| {
                    let path = path.clone();
                    async move {
                        c.send_json(&t, reqwest::Method::DELETE, &path, &json!({}))
                            .await
                    }
                })
                .await;
            if let Err(e) = res {
                tracing::warn!(error = %e, title, "could not remove a download from its client");
            }
        }
        let path = format!("/api/games/{game}");
        session
            .call(|c, t| {
                let path = path.clone();
                async move {
                    c.send_json(&t, reqwest::Method::DELETE, &path, &json!({}))
                        .await
                }
            })
            .await?;
        tracing::info!(
            item,
            title,
            "removed from the Plume wishlist; removed from Questarr"
        );
        app.state.lock().await.forget(*item);
        removed += 1;
    }
    if !plan.forget.is_empty() || removed > 0 {
        let mut st = app.state.lock().await;
        for id in &plan.forget {
            st.forget(*id);
        }
        st.save()?;
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use plume_core::api::WishlistStatus;

    fn game(id: &str, title: &str, status: &str) -> QGame {
        QGame {
            id: id.into(),
            title: title.into(),
            status: status.into(),
            ..Default::default()
        }
    }
    fn entry(title: &str, outcome: Outcome, qid: Option<&str>) -> Entry {
        Entry {
            title: title.into(),
            outcome,
            last_attempt: 0,
            attempts: 1,
            questarr_id: qid.map(str::to_string),
        }
    }
    fn wish(id: i64, title: &str) -> WishlistItem {
        WishlistItem {
            id,
            title: title.into(),
            igdb_id: None,
            steam_appid: None,
            platform: None,
            status: WishlistStatus::Wanted,
            game_id: None,
            notes: None,
            gog_id: None,
            cover_url: None,
            store_url: None,
            progress: None,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn only_games_the_bridge_added_and_nobody_has_are_removed() {
        let games = vec![
            game("g-stardew", "Stardew Valley", "downloading"),
            game("g-celeste", "Celeste", "wanted"),
            game("g-bioshock", "BioShock Remastered", "owned"),
            game("g-tunic", "Tunic", "wanted"),
            game("g-hades", "Hades", "wanted"),
            game("g-kaizen", "Kaizen", "wanted"),
            QGame {
                library_path: Some("/games/Celeste".into()),
                ..game("g-imported", "Imported", "downloading")
            },
        ];
        let state: BTreeMap<String, Entry> = [
            // Removed from the wishlist, still downloading in Questarr: removed.
            (
                5,
                entry("Stardew Valley", Outcome::Added, Some("g-stardew")),
            ),
            // An old record without an id: found by its title.
            (8, entry("Celeste", Outcome::Added, None)),
            // Owned in Questarr: kept.
            (1, entry("BioShock Remastered", Outcome::Added, None)),
            // Was in Questarr before the bridge sent it: kept.
            (2, entry("Tunic", Outcome::Existing, Some("g-tunic"))),
            // Another item on the wishlist still wants the same game: kept.
            (3, entry("Hades", Outcome::Added, Some("g-hades"))),
            (4, entry("Hades", Outcome::Added, Some("g-hades"))),
            // Still on the wishlist: nothing to do.
            (6, entry("Kaizen", Outcome::Added, Some("g-kaizen"))),
            // Gone from Questarr already.
            (7, entry("Gone", Outcome::Added, Some("g-gone"))),
            // Imported (in the library) though not marked owned yet: kept.
            (9, entry("Imported", Outcome::Added, Some("g-imported"))),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let wishlist = vec![wish(4, "Hades"), wish(6, "Kaizen")];
        let p = plan(&state, &wishlist, &games);
        assert_eq!(
            p.remove,
            vec![(5, "g-stardew".to_string()), (8, "g-celeste".to_string())]
        );
        assert_eq!(p.forget, vec![1, 2, 3, 7, 9]);
    }

    #[test]
    fn a_wishlisted_title_keeps_its_game_even_without_a_record() {
        let games = vec![game("g-a", "Celeste", "wanted")];
        let state: BTreeMap<String, Entry> = [(
            "1".to_string(),
            entry("Celeste", Outcome::Added, Some("g-a")),
        )]
        .into_iter()
        .collect();
        // Re-added as a new item the bridge has not recorded yet.
        let p = plan(&state, &[wish(9, "Celeste")], &games);
        assert_eq!(p.remove, vec![]);
        assert_eq!(p.forget, vec![1]);
    }
}
