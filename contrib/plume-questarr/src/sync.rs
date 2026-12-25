//! Plume wishlist -> Questarr import, and Questarr events -> Plume wishlist/scan.

use plume_core::api::{WishlistItem, WishlistStatus};
use plume_core::meta::normalize_title;
use serde::Serialize;

use crate::questarr::{ImportGame, ImportResult, SearchAdd};
use crate::state::Outcome;
use crate::{App, NOTE_PREFIX};

/// Questarr accepts at most 25 games per import call (each is an IGDB lookup).
pub const BATCH_SIZE: usize = 25;

/// Questarr's `store` for an item.
///
/// Questarr's importer matches purely by title through IGDB; `store` only sets the game's `source`
/// label (`gog`, `epic`, or `api` for `other`) and `externalId` is just echoed back in `results[]`.
/// There is no Steam app id or IGDB id input. So: `gog` when Plume knows a GOG id (accurate
/// provenance), otherwise `other`.
pub fn store_for(item: &WishlistItem) -> &'static str {
    if item.gog_id.is_some() {
        "gog"
    } else {
        "other"
    }
}

/// `externalId`: the Plume wishlist item id. Questarr echoes it back, which lets us map each result
/// to exactly one Plume item (store product ids would be ambiguous or absent).
pub fn external_id_for(item: &WishlistItem) -> String {
    item.id.to_string()
}

/// Group items by store (first-seen order) and split into batches of at most [`BATCH_SIZE`].
pub fn plan_batches(items: &[WishlistItem]) -> Vec<(&'static str, Vec<&WishlistItem>)> {
    let mut out = Vec::new();
    for store in ["gog", "other"] {
        let of: Vec<&WishlistItem> = items.iter().filter(|i| store_for(i) == store).collect();
        for chunk in of.chunks(BATCH_SIZE) {
            out.push((store, chunk.to_vec()));
        }
    }
    out
}

/// May the bridge overwrite this note? Only if empty or written by the bridge.
pub fn note_writable(notes: &Option<String>) -> bool {
    let n = notes.as_deref().unwrap_or("");
    n.trim().is_empty() || n.starts_with(NOTE_PREFIX)
}

pub fn note(text: &str) -> String {
    format!("{NOTE_PREFIX}{text}")
}

/// Plume items whose normalised title equals that of `title`.
pub fn matching_items<'a>(items: &'a [WishlistItem], title: &str) -> Vec<&'a WishlistItem> {
    let key = normalize_title(title);
    if key.is_empty() {
        return Vec::new();
    }
    items
        .iter()
        .filter(|i| normalize_title(&i.title) == key)
        .collect()
}

#[derive(Debug, Default, Clone, Serialize, PartialEq, Eq)]
pub struct SyncReport {
    pub sent: usize,
    pub added: usize,
    pub existing: usize,
    pub not_found: usize,
    pub errors: usize,
}

/// Send every `wanted`, not-yet-synced item from `items` to Questarr.
pub async fn sync_items(app: &App, items: Vec<WishlistItem>) -> SyncReport {
    let _guard = app.sync_lock.lock().await;
    let now = chrono::Utc::now().timestamp();
    let todo: Vec<WishlistItem> = {
        let st = app.state.lock().await;
        items
            .into_iter()
            .filter(|i| i.status == WishlistStatus::Wanted && st.needs_send(i.id, now))
            .collect()
    };
    let mut report = SyncReport::default();
    for (store, batch) in plan_batches(&todo) {
        let games: Vec<ImportGame> = batch
            .iter()
            .map(|i| ImportGame {
                title: i.title.clone(),
                external_id: Some(external_id_for(i)),
            })
            .collect();
        report.sent += games.len();
        let resp = match app.questarr.import_wishlist(store, &games).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(error = %e, store, count = games.len(), "questarr import failed; will retry on next reconcile");
                report.errors += games.len();
                continue;
            }
        };
        for (idx, item) in batch.iter().enumerate() {
            let ext = external_id_for(item);
            // Prefer the echoed externalId; fall back to position.
            let entry = resp
                .results
                .iter()
                .find(|r| r.external_id.as_deref() == Some(ext.as_str()))
                .or_else(|| resp.results.get(idx));
            let Some(entry) = entry else {
                tracing::warn!(item = item.id, "questarr returned no result for item");
                report.errors += 1;
                continue;
            };
            let mut found_id: Option<String> = None;
            let (outcome, text) = match entry.result {
                ImportResult::Added => {
                    report.added += 1;
                    (Outcome::Added, "Sent to Questarr")
                }
                ImportResult::Existing => {
                    report.existing += 1;
                    (Outcome::Existing, "Already in Questarr")
                }
                ImportResult::NotFound => match add_from_search(app, &item.title).await {
                    Some(SearchAdd::Added(id)) => {
                        report.added += 1;
                        if !id.is_empty() {
                            found_id = Some(id);
                        }
                        (Outcome::Added, "Sent to Questarr")
                    }
                    Some(SearchAdd::Existing) => {
                        report.existing += 1;
                        (Outcome::Existing, "Already in Questarr")
                    }
                    _ => {
                        report.not_found += 1;
                        (Outcome::NotFound, "Questarr: no IGDB match")
                    }
                },
            };
            tracing::info!(item = item.id, title = %item.title, ?outcome, store, "wishlist item sent to questarr");
            {
                let mut st = app.state.lock().await;
                st.record(item.id, &item.title, outcome, now);
                if let Some(qid) = entry.game_id.as_ref().or(found_id.as_ref()) {
                    st.set_questarr_id(item.id, qid.clone());
                }
            }
            if app.cfg.annotate_notes && note_writable(&item.notes) {
                let n = note(text);
                if item.notes.as_deref() != Some(n.as_str()) {
                    if let Err(e) = app.plume.patch(item.id, None, Some(&n)).await {
                        tracing::warn!(error = %e, item = item.id, "could not annotate plume wishlist item");
                    }
                }
            }
        }
        // Persist after every batch so a crash never causes a full re-send.
        if let Err(e) = app.state.lock().await.save() {
            tracing::error!(error = %e, "could not save state file");
        }
    }
    if report.added > 0 {
        // The picker grabs for wishlist games itself; Questarr's own search would race it.
        if let Some(picker) = &app.picker {
            picker.kick(app.cfg.search_delay);
        } else if let Some(search) = &app.search {
            search.trigger();
        }
    }
    report
}

/// Questarr's import found no IGDB match for `title`: add it from Questarr's own IGDB search
/// (see [`crate::questarr::QuestarrClient::add_wanted_from_search`]). Needs the Questarr login;
/// `None` without it or on an error.
async fn add_from_search(app: &App, title: &str) -> Option<SearchAdd> {
    let session = app.session.as_ref()?;
    let t = title.to_string();
    match session
        .call(|c, tok| {
            let t = t.clone();
            async move { c.add_wanted_from_search(&tok, &t).await }
        })
        .await
    {
        Ok(r) => {
            tracing::info!(title, result = ?r, "questarr import found no match; tried its IGDB search");
            Some(r)
        }
        Err(e) => {
            tracing::warn!(title, error = %format!("{e:#}"), "adding from questarr's IGDB search failed");
            None
        }
    }
}

/// Fetch Plume's wishlist and sync everything outstanding. Records the result for `/healthz`.
pub async fn reconcile(app: &App) -> anyhow::Result<SyncReport> {
    let res = async {
        let items = app.plume.wishlist().await?;
        // Only with a wishlist that was read: an error never looks like an empty wishlist.
        if let Err(e) = crate::unwish::run(app, &items).await {
            tracing::warn!(error = %e, "could not take unwished games out of Questarr");
        }
        Ok::<_, anyhow::Error>(sync_items(app, items).await)
    }
    .await;
    let mut h = app.health.lock().await;
    h.last_reconcile = Some(crate::server::ReconcileResult {
        at: chrono::Utc::now().timestamp(),
        ok: res.is_ok(),
        error: res.as_ref().err().map(|e| e.to_string()),
        report: res.as_ref().ok().cloned(),
    });
    res
}

/// Questarr `download.completed`: mark matching wanted items as downloading, schedule scans.
pub async fn on_download_completed(app: &App, title: &str) {
    app.scans.schedule(&normalize_title(title));
    match app.plume.wishlist().await {
        Ok(items) => {
            for it in matching_items(&items, title) {
                if it.status == WishlistStatus::Wanted {
                    let n = note_writable(&it.notes)
                        .then(|| note("Downloaded by Questarr, waiting for import"));
                    let n = n.filter(|_| app.cfg.annotate_notes);
                    if let Err(e) = app
                        .plume
                        .patch(it.id, Some(WishlistStatus::Downloading), n.as_deref())
                        .await
                    {
                        tracing::warn!(error = %e, item = it.id, "could not mark item downloading");
                    } else {
                        tracing::info!(item = it.id, title = %it.title, "wishlist item -> downloading");
                    }
                }
            }
        }
        Err(e) => tracing::warn!(error = %e, "could not read plume wishlist"),
    }
}

/// Questarr `download.failed` / `import.failed`: put a `downloading` item back to `wanted`.
pub async fn on_failed(app: &App, title: &str, reason: &str) {
    match app.plume.wishlist().await {
        Ok(items) => {
            for it in matching_items(&items, title) {
                if it.status == WishlistStatus::Downloading {
                    let reason: String = reason.chars().take(200).collect();
                    let n = note_writable(&it.notes)
                        .then(|| note(&format!("Questarr failed: {reason}")));
                    let n = n.filter(|_| app.cfg.annotate_notes);
                    if let Err(e) = app
                        .plume
                        .patch(it.id, Some(WishlistStatus::Wanted), n.as_deref())
                        .await
                    {
                        tracing::warn!(error = %e, item = it.id, "could not reset item to wanted");
                    } else {
                        tracing::info!(item = it.id, title = %it.title, "wishlist item -> wanted (failure)");
                    }
                }
            }
        }
        Err(e) => tracing::warn!(error = %e, "could not read plume wishlist"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn item(id: i64, title: &str, gog: Option<u64>) -> WishlistItem {
        WishlistItem {
            id,
            title: title.into(),
            igdb_id: None,
            steam_appid: Some(1),
            platform: None,
            status: WishlistStatus::Wanted,
            game_id: None,
            notes: None,
            gog_id: gog,
            cover_url: None,
            store_url: None,
            progress: None,
            size: None,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn store_mapping() {
        assert_eq!(store_for(&item(1, "A", Some(5))), "gog");
        assert_eq!(store_for(&item(1, "A", None)), "other");
        assert_eq!(external_id_for(&item(42, "A", None)), "42");
    }

    #[test]
    fn batching_by_store_and_size() {
        let mut items: Vec<_> = (0..60).map(|i| item(i, "x", None)).collect();
        items.extend((100..103).map(|i| item(i, "g", Some(i as u64))));
        let plan = plan_batches(&items);
        let sizes: Vec<_> = plan.iter().map(|(s, b)| (*s, b.len())).collect();
        assert_eq!(
            sizes,
            vec![("gog", 3), ("other", 25), ("other", 25), ("other", 10)]
        );
    }

    #[test]
    fn notes_rules() {
        assert!(note_writable(&None));
        assert!(note_writable(&Some("  ".into())));
        assert!(note_writable(&Some(note("Sent to Questarr"))));
        assert!(!note_writable(&Some("my own note".into())));
    }

    #[test]
    fn title_matching() {
        let items = vec![
            item(1, "Hollow Knight: Silksong", None),
            item(2, "Other", None),
        ];
        assert_eq!(matching_items(&items, "hollow knight - silksong").len(), 1);
        assert!(matching_items(&items, "!!!").is_empty());
    }
}
