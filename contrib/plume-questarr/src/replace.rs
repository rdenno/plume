//! A download Plume cannot unpack (`library.unpack_failed` with `unsupported`, such as a disc
//! image whose installer no tool can open) is replaced: Questarr blacklists the release, Plume
//! deletes its files, and the game goes back to `wanted` with a search started right away.

use std::collections::HashSet;

use serde_json::json;

use crate::questarr::QGame;
use crate::unwish::deleted_matches;
use crate::App;

/// Download states that mean the release is the one in Plume's library.
const DELIVERED: &[&str] = &["imported", "completed"];

/// Replace the release behind Plume game `game_id`. Returns how many Questarr games were reset.
/// A game Questarr did not download is left alone, and so is one whose release is unknown:
/// without a blacklist entry a search could fetch the same release again.
pub async fn replace_unplayable(
    app: &App,
    game_id: &str,
    title: &str,
    library_paths: &[String],
    why: &str,
) -> anyhow::Result<usize> {
    if !app.cfg.replace_unplayable {
        tracing::info!(game_id, "cannot be unpacked; REPLACE_UNPLAYABLE is off");
        return Ok(0);
    }
    let Some(session) = app.session.clone() else {
        tracing::info!(
            game_id,
            "cannot be unpacked; no Questarr login, so it stays"
        );
        return Ok(0);
    };
    let games = session
        .call(|c, t| async move { c.games(&t).await })
        .await?;
    let hits: Vec<QGame> = deleted_matches(
        &games,
        app.cfg.library_root.as_deref(),
        title,
        game_id,
        library_paths,
    )
    .into_iter()
    .cloned()
    .collect();
    if hits.is_empty() {
        tracing::info!(
            game_id,
            "cannot be unpacked; not a Questarr download, left alone"
        );
        return Ok(0);
    }
    // Every release that put this game in the library.
    let mut releases: Vec<(String, String)> = Vec::new();
    for g in &hits {
        let id = g.id.clone();
        let downloads = session
            .call(|c, t| {
                let id = id.clone();
                async move { c.game_downloads(&t, &id).await }
            })
            .await?;
        for d in downloads {
            if DELIVERED.contains(&d.status.as_str()) && !d.download_title.trim().is_empty() {
                releases.push((g.id.clone(), d.download_title));
            }
        }
    }
    if releases.is_empty() {
        tracing::warn!(
            game_id,
            "cannot be unpacked, but Questarr names no release for it; left alone"
        );
        return Ok(0);
    }
    for (qid, release) in &releases {
        let path = format!("/api/games/{qid}/blacklist");
        let listed = session
            .call(|c, t| {
                let path = path.clone();
                async move { c.get_json(&t, &path).await }
            })
            .await?;
        let known: HashSet<&str> = listed
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|e| e["releaseTitle"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        if known.contains(release.as_str()) {
            continue;
        }
        session
            .call(|c, t| {
                let path = path.clone();
                let body = json!({ "releaseTitle": release });
                async move { c.send_json(&t, reqwest::Method::POST, &path, &body).await }
            })
            .await?;
        tracing::info!(game_id, release, "blacklisted in Questarr: {why}");
    }
    // The files go, but the game stays in Questarr: the bridge's own `library.game_removed`
    // handler must not take it out.
    app.replacing
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(game_id.to_string());
    if let Err(e) = app.plume.delete_game(game_id).await {
        app.replacing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(game_id);
        return Err(e);
    }
    for g in &hits {
        let path = format!("/api/games/{}/status", g.id);
        session
            .call(|c, t| {
                let path = path.clone();
                async move {
                    c.send_json(
                        &t,
                        reqwest::Method::PATCH,
                        &path,
                        &json!({ "status": "wanted" }),
                    )
                    .await
                }
            })
            .await?;
        tracing::info!(game_id, title = %g.title, "deleted from Plume; wanted again in Questarr");
    }
    // The picker grabs for wishlist games itself; Questarr's own search would race it.
    if let Some(picker) = &app.picker {
        picker.kick(app.cfg.search_delay);
    } else if let Some(search) = &app.search {
        search.trigger();
    }
    Ok(hits.len())
}
