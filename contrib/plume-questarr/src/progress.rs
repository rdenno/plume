//! Progress in Plume: what Questarr is doing for each wishlist item (searching, downloading
//! 43 %, importing) and for library games (an update downloading, or one waiting for you).
//!
//! Every `PROGRESS_SECONDS` the bridge reads Questarr's games and downloads with its session
//! and reports to Plume (`PUT /api/v1/wishlist/{id}/progress`, `PUT /api/v1/games/{id}/progress`).
//! Plume hides a report that was not refreshed for 30 minutes, so a stopped bridge leaves no
//! stale bars behind.

use std::collections::HashMap;
use std::time::Duration;

use plume_core::api::{AcquisitionProgress, AcquisitionStage, GameInfo, WishlistStatus};
use plume_core::meta::normalize_title;
use serde::Serialize;

use crate::questarr::{split_debrid, QGame, QGameDownload, QLiveDownload};
use crate::state::Outcome;
use crate::App;

/// Unchanged reports are sent again this often, well within Plume's 30-minute expiry.
const REFRESH: i64 = 5 * 60;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Pass {
    pub at: i64,
    pub ok: bool,
    pub reported: usize,
    pub error: Option<String>,
}

pub async fn run(app: App) {
    let every = app.cfg.progress_interval.unwrap_or(Duration::from_secs(20));
    let mut sent: HashMap<String, (AcquisitionProgress, i64)> = HashMap::new();
    loop {
        let now = chrono::Utc::now().timestamp();
        let pass = match pass(&app, &mut sent, now).await {
            Ok(n) => Pass {
                at: now,
                ok: true,
                reported: n,
                error: None,
            },
            Err(e) => {
                tracing::debug!(error = %format!("{e:#}"), "progress pass failed");
                Pass {
                    at: now,
                    ok: false,
                    reported: 0,
                    error: Some(format!("{e:#}")),
                }
            }
        };
        app.health.lock().await.progress = Some(pass);
        tokio::time::sleep(every).await;
    }
}

fn p(stage: AcquisitionStage, detail: impl Into<String>) -> AcquisitionProgress {
    let d: String = detail.into();
    AcquisitionProgress {
        stage,
        percent: None,
        eta_secs: None,
        detail: (!d.is_empty()).then_some(d),
        source: Some("questarr".into()),
        updated_at: 0,
    }
}

pub(crate) fn find_live<'a>(
    d: &QGameDownload,
    live: &'a [QLiveDownload],
) -> Option<&'a QLiveDownload> {
    live.iter()
        .find(|l| l.downloader_id == d.downloader_id && l.id.eq_ignore_ascii_case(&d.download_hash))
}

/// Newest download first (`addedAt` is a number of milliseconds or a date string).
pub(crate) fn newest(downloads: &[QGameDownload]) -> Option<&QGameDownload> {
    downloads.iter().max_by(|a, b| {
        let key = |v: &serde_json::Value| match v {
            serde_json::Value::Number(n) => n.as_f64().unwrap_or(0.0).to_string(),
            serde_json::Value::String(s) => s.clone(),
            _ => String::new(),
        };
        let (ka, kb) = (key(&a.added_at), key(&b.added_at));
        match (a.added_at.as_f64(), b.added_at.as_f64()) {
            (Some(x), Some(y)) => x.total_cmp(&y),
            _ => ka.cmp(&kb),
        }
    })
}

/// Progress of one download, from Questarr's record and the download client's live view.
pub fn download_stage(d: &QGameDownload, live: Option<&QLiveDownload>) -> AcquisitionProgress {
    use AcquisitionStage as S;
    let title = d.download_title.clone();
    if let Some(l) = live {
        let title = match &l.phase {
            Some(phase) => format!("{phase} \u{b7} {title}"),
            None => title,
        };
        return match l.status.as_str() {
            "downloading" => AcquisitionProgress {
                percent: Some(l.progress.clamp(0.0, 100.0)),
                eta_secs: l
                    .eta
                    .filter(|e| e.is_finite() && *e >= 0.0)
                    .map(|e| e as u64),
                ..p(S::Downloading, title)
            },
            "paused" => AcquisitionProgress {
                percent: Some(l.progress.clamp(0.0, 100.0)),
                ..p(S::Paused, title)
            },
            "error" => p(S::Failed, d.error_message.clone().unwrap_or(title)),
            "manual_review_required" => p(S::NeedsAttention, "The import needs a look in Questarr"),
            _ => p(S::Importing, title),
        };
    }
    match d.status.as_str() {
        "downloading" => p(S::Queued, title),
        "paused" => p(S::Paused, title),
        "failed" | "error" => p(S::Failed, d.error_message.clone().unwrap_or(title)),
        _ => p(S::Importing, "Waiting for Plume to pick it up"),
    }
}

fn is_delivered(d: &QGameDownload) -> bool {
    matches!(d.status.as_str(), "completed" | "imported")
}

fn is_active(d: &QGameDownload) -> bool {
    !matches!(
        d.status.as_str(),
        "completed" | "imported" | "failed" | "error"
    )
}

/// A wishlist item's progress.
pub fn wishlist_stage(
    game: &QGame,
    downloads: &[QGameDownload],
    live: &[QLiveDownload],
) -> AcquisitionProgress {
    use AcquisitionStage as S;
    // A game back at `wanted` gave up its delivered release (blacklisted as unplayable, or its
    // files deleted): that download is history, not an import still to come.
    let wanted = game.status == "wanted";
    let current: Vec<QGameDownload> = downloads
        .iter()
        .filter(|d| !(wanted && is_delivered(d)))
        .cloned()
        .collect();
    let replaced = current.len() < downloads.len();
    if let Some(d) = newest(&current) {
        return download_stage(d, find_live(d, live));
    }
    match game.status.as_str() {
        "wanted" if game.search_results_available => p(
            S::NeedsAttention,
            "Releases were found but none could be picked automatically; choose one in Questarr",
        ),
        "wanted" if replaced => p(
            S::Searching,
            "The last release could not be used; waiting for Questarr to find another",
        ),
        "wanted" => p(S::Searching, "Waiting for Questarr's next search"),
        // Its download was removed (in Questarr or in the client) and nothing replaced it.
        "downloading" => p(
            S::NeedsAttention,
            "Questarr lists it as downloading but has no download for it; set it back to Wanted there to search again",
        ),
        _ => p(
            S::Importing,
            "In Questarr's library; waiting for Plume to pick it up",
        ),
    }
}

/// A library game's update progress, if there is anything to say.
pub fn update_stage(
    game: &QGame,
    downloads: &[QGameDownload],
    live: &[QLiveDownload],
) -> Option<AcquisitionProgress> {
    if let Some(d) = downloads.iter().rfind(|d| is_active(d)) {
        let mut s = download_stage(d, find_live(d, live));
        if s.stage == AcquisitionStage::Importing && s.detail.is_none() {
            s.detail = Some("Update".into());
        }
        return Some(s);
    }
    game.update_search_results_available.then(|| {
        p(
            AcquisitionStage::UpdateAvailable,
            "A newer version was found; get it in Questarr",
        )
    })
}

/// The Questarr game for a Plume wishlist title, by IGDB id or title.
pub(crate) fn match_wish<'a>(
    games: &'a [QGame],
    igdb: Option<u64>,
    title: &str,
    known_id: Option<&str>,
) -> Option<&'a QGame> {
    if let Some(id) = known_id {
        if let Some(g) = games.iter().find(|g| g.id == id) {
            return Some(g);
        }
    }
    if let Some(i) = igdb {
        if let Some(g) = games.iter().find(|g| g.igdb_id == Some(i)) {
            return Some(g);
        }
    }
    let key = normalize_title(title);
    (!key.is_empty())
        .then(|| games.iter().find(|g| normalize_title(&g.title) == key))
        .flatten()
}

/// The Questarr game for a Plume library game: same folder, Steam id, or title.
/// Why Plume could not unpack or install the library game that holds Questarr game `q`'s
/// download, if it could not. The download is done, but the game cannot be played: not
/// "importing".
fn failed_install(library: &[GameInfo], games: &[QGame], q: &QGame) -> Option<String> {
    use plume_core::api::UnpackStatus;
    library
        .iter()
        .filter(|lg| {
            matches!(
                lg.source.status,
                UnpackStatus::Failed | UnpackStatus::Unsupported
            )
        })
        .find(|lg| match_library(games, lg).is_some_and(|m| m.id == q.id))
        .map(|lg| {
            lg.source
                .message
                .clone()
                .unwrap_or_else(|| "unpacking failed".into())
        })
}

fn match_library<'a>(games: &'a [QGame], g: &GameInfo) -> Option<&'a QGame> {
    let folder = |q: &QGame| {
        q.library_path.as_deref().and_then(|p| {
            p.trim_end_matches('/')
                .rsplit('/')
                .next()
                .map(normalize_title)
        })
    };
    let id_key = normalize_title(&g.id);
    games
        .iter()
        .find(|q| folder(q).is_some_and(|f| !f.is_empty() && f == id_key))
        .or_else(|| {
            g.meta.steam_appid.and_then(|s| {
                games
                    .iter()
                    .find(|q| q.steam_app_id == Some(s) && q.status != "wanted")
            })
        })
        .or_else(|| {
            let key = normalize_title(&g.title);
            games
                .iter()
                .find(|q| q.status != "wanted" && normalize_title(&q.title) == key)
        })
}

async fn pass(
    app: &App,
    sent: &mut HashMap<String, (AcquisitionProgress, i64)>,
    now: i64,
) -> anyhow::Result<usize> {
    let Some(session) = &app.session else {
        return Ok(0);
    };
    let wishlist = app.plume.wishlist().await?;
    let library = app.plume.games().await?;
    let games = session
        .call(|c, t| async move { c.games(&t).await })
        .await?;
    let mut live = session
        .call(|c, t| async move { c.live_downloads(&t).await })
        .await
        .unwrap_or_default();
    if !live.is_empty() {
        let clients = session
            .call(|c, t| async move { c.downloaders(&t).await })
            .await
            .unwrap_or_default();
        split_debrid(&mut live, &clients);
    }
    let summary = session
        .call(|c, t| async move { c.get_json(&t, "/api/downloads/summary").await })
        .await
        .unwrap_or_default();
    let mut want: HashMap<String, AcquisitionProgress> = HashMap::new();
    let downloads_of = |id: String| {
        let s = session.clone();
        async move {
            s.call(|c, t| {
                let id = id.clone();
                async move { c.game_downloads(&t, &id).await }
            })
            .await
            .unwrap_or_default()
        }
    };

    let state = app.state.lock().await.snapshot();
    let mut resend = false;
    for item in wishlist
        .iter()
        .filter(|i| i.status != WishlistStatus::Available)
    {
        let entry = state.get(&item.id.to_string());
        // Not found when it was sent, but Questarr has it now (added by hand, or by the
        // bridge's IGDB search fallback): report what Questarr does with it from here on.
        let not_found = entry.is_some_and(|e| e.outcome == Outcome::NotFound);
        let found_later = not_found
            .then(|| match_wish(&games, item.igdb_id, &item.title, None))
            .flatten();
        if let Some(g) = found_later {
            let mut st = app.state.lock().await;
            st.record(item.id, &item.title, Outcome::Existing, now);
            st.set_questarr_id(item.id, g.id.clone());
            if let Err(e) = st.save() {
                tracing::warn!(error = %e, "saving state");
            }
        }
        if not_found && found_later.is_none() {
            want.insert(
                format!("wishlist/{}", item.id),
                p(
                    AcquisitionStage::NotFound,
                    "Questarr could not match this title on IGDB",
                ),
            );
            continue;
        }
        let known = entry.and_then(|e| e.questarr_id.as_deref());
        let Some(g) = match_wish(&games, item.igdb_id, &item.title, known) else {
            // Sent before, but Questarr no longer has it (removed there): the next reconcile
            // sends it again, while it is still wanted in Plume.
            if entry.is_some() && app.state.lock().await.resend_if_gone(item.id, now) {
                tracing::info!(item = item.id, title = %item.title, "game gone from Questarr; sending it again");
                resend = true;
            }
            continue;
        };
        let downloads = downloads_of(g.id.clone()).await;
        let mut stage = wishlist_stage(g, &downloads, &live);
        if stage.stage == AcquisitionStage::Importing {
            if let Some(why) = failed_install(&library, &games, g) {
                stage = p(
                    AcquisitionStage::Failed,
                    format!("Plume could not install the download: {why}"),
                );
            }
        }
        if matches!(
            stage.stage,
            AcquisitionStage::NeedsAttention | AcquisitionStage::Searching
        ) && g.status == "wanted"
        {
            if let Some(picker) = &app.picker {
                if picker.waiting_for_slot(&g.id).await {
                    stage = p(
                        AcquisitionStage::Queued,
                        "Waiting for a free TorBox download slot; starts when another download finishes",
                    );
                } else if stage.stage == AcquisitionStage::NeedsAttention
                    && picker.will_pick(&g.id).await
                {
                    stage = p(AcquisitionStage::Searching, "Choosing a release");
                }
            }
        }
        want.insert(format!("wishlist/{}", item.id), stage);
    }

    for g in &library {
        let Some(q) = match_library(&games, g) else {
            continue;
        };
        // Only games with a download that is not finished are looked at in detail.
        let top = summary[&q.id]["topStatus"].as_str().unwrap_or("completed");
        let downloads = if matches!(top, "downloading" | "paused") {
            downloads_of(q.id.clone()).await
        } else {
            Vec::new()
        };
        if let Some(s) = update_stage(q, &downloads, &live) {
            want.insert(format!("games/{}", g.id), s);
        }
    }

    if resend {
        if let Err(e) = app.state.lock().await.save() {
            tracing::warn!(error = %e, "saving state");
        }
        let app = app.clone();
        tokio::spawn(async move {
            if let Err(e) = crate::sync::reconcile(&app).await {
                tracing::warn!(error = %e, "reconcile after a game left Questarr failed");
            }
        });
    }

    // Send what changed (or is due for a refresh); clear what is gone.
    let mut reported = 0;
    for (target, prog) in &want {
        let due = match sent.get(target) {
            Some((last, at)) => last != prog || now - at >= REFRESH,
            None => true,
        };
        if due {
            app.plume.put_progress(target, Some(prog)).await?;
            sent.insert(target.clone(), (prog.clone(), now));
        }
        reported += 1;
    }
    let gone: Vec<String> = sent
        .keys()
        .filter(|t| !want.contains_key(*t))
        .cloned()
        .collect();
    for target in gone {
        // A wishlist item that became available is cleared by Plume itself; ignore errors.
        let _ = app.plume.put_progress(&target, None).await;
        sent.remove(&target);
    }
    Ok(reported)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(status: &str) -> QGame {
        QGame {
            id: "g1".into(),
            title: "Kaizen".into(),
            status: status.into(),
            ..Default::default()
        }
    }

    fn dl(status: &str, added: i64) -> QGameDownload {
        QGameDownload {
            downloader_id: "tb".into(),
            download_hash: format!("H{added}"),
            download_title: format!("Kaizen-{added}"),
            status: status.into(),
            added_at: added.into(),
            ..Default::default()
        }
    }

    #[test]
    fn wishlist_stages() {
        use AcquisitionStage as S;
        assert_eq!(
            wishlist_stage(&game("wanted"), &[], &[]).stage,
            S::Searching
        );
        assert_eq!(
            wishlist_stage(&game("downloading"), &[], &[]).stage,
            S::NeedsAttention
        );
        let mut found = game("wanted");
        found.search_results_available = true;
        assert_eq!(wishlist_stage(&found, &[], &[]).stage, S::NeedsAttention);
        // The newest download decides; the live view gives the percentage.
        let live = vec![QLiveDownload {
            id: "h2".into(),
            downloader_id: "tb".into(),
            status: "downloading".into(),
            progress: 43.5,
            eta: Some(120.0),
            ..Default::default()
        }];
        let s = wishlist_stage(
            &game("downloading"),
            &[dl("failed", 1), dl("downloading", 2)],
            &live,
        );
        assert_eq!(s.stage, S::Downloading);
        assert_eq!(s.percent, Some(43.5));
        assert_eq!(s.eta_secs, Some(120));
        assert_eq!(s.detail.as_deref(), Some("Kaizen-2"));
        // Finished in the client, not yet in Plume.
        assert_eq!(
            wishlist_stage(&game("owned"), &[dl("completed", 3)], &[]).stage,
            S::Importing
        );
        // Replaced as unplayable: back at wanted, its imported release is not an import to come.
        let s = wishlist_stage(&game("wanted"), &[dl("imported", 3)], &[]);
        assert_eq!(s.stage, S::Searching);
        assert!(s.detail.as_deref().unwrap().contains("could not be used"));
        let mut f = dl("failed", 4);
        f.error_message = Some("no seeders".into());
        let s = wishlist_stage(&game("wanted"), &[f], &[]);
        assert_eq!(
            (s.stage, s.detail.as_deref()),
            (S::Failed, Some("no seeders"))
        );
    }

    #[test]
    fn debrid_downloads_report_each_phase() {
        use crate::questarr::{split_debrid, QDownloader};
        let clients = vec![
            QDownloader {
                id: "tb".into(),
                kind: "torbox".into(),
                settings: Some(r#"{"fetchMode":"local"}"#.into()),
            },
            QDownloader {
                id: "links".into(),
                kind: "torbox".into(),
                settings: None,
            },
            QDownloader {
                id: "qb".into(),
                kind: "qbittorrent".into(),
                settings: None,
            },
        ];
        let live = |id: &str, client: &str, progress: f64, eta: Option<f64>| QLiveDownload {
            id: id.into(),
            downloader_id: client.into(),
            status: "downloading".into(),
            progress,
            eta,
            ..Default::default()
        };
        let mut l = vec![
            live("fetching", "tb", 6.0, Some(8_640_000.0)),
            live("cached", "tb", 50.0, None),
            live("copying", "tb", 80.0, Some(60.0)),
            live("linkonly", "links", 50.0, None),
            live("plain", "qb", 50.0, Some(30.0)),
            QLiveDownload {
                size: Some(87_345_926.0),
                downloaded: Some(87_345_926.0),
                ..live("finishing", "tb", 50.0, Some(86_018.0))
            },
        ];
        split_debrid(&mut l, &clients);
        let got: Vec<_> = l
            .iter()
            .map(|d| (d.progress, d.eta, d.phase.as_deref()))
            .collect();
        assert_eq!(
            got,
            vec![
                // TorBox's own fetch, stalled: no 100-day ETA.
                (12.0, None, Some("On TorBox")),
                // A cached torrent: nothing copied yet, not "half done".
                (0.0, None, Some("Copying from TorBox")),
                (60.0, Some(60.0), Some("Copying from TorBox")),
                // Link-only TorBox and ordinary clients keep their own percentage.
                (50.0, None, None),
                (50.0, Some(30.0), None),
                // Fetched, but the files are not ready on TorBox yet: not a copy at 0 % with
                // TorBox's day of seeding as the ETA.
                (100.0, None, Some("TorBox is preparing the files")),
            ]
        );
        let mut d = dl("downloading", 1);
        d.download_hash = "cached".into();
        let s = download_stage(&d, Some(&l[1]));
        assert_eq!(s.percent, Some(0.0));
        assert_eq!(
            s.detail.as_deref(),
            Some("Copying from TorBox \u{b7} Kaizen-1")
        );
    }

    #[test]
    fn update_stages() {
        let mut g = game("owned");
        assert!(update_stage(&g, &[dl("completed", 1)], &[]).is_none());
        g.update_search_results_available = true;
        assert_eq!(
            update_stage(&g, &[], &[]).unwrap().stage,
            AcquisitionStage::UpdateAvailable
        );
        assert_eq!(
            update_stage(&g, &[dl("downloading", 2)], &[])
                .unwrap()
                .stage,
            AcquisitionStage::Queued
        );
    }

    #[test]
    fn library_matching_prefers_the_folder() {
        let mut a = game("owned");
        a.id = "a".into();
        a.title = "Undertale".into();
        a.library_path = Some("/games/Undertale".into());
        let mut b = game("wanted");
        b.id = "b".into();
        b.title = "Undertale".into();
        let info: GameInfo = serde_json::from_value(serde_json::json!({
            "id": "undertale", "title": "UNDERTALE", "version": null, "total_size": 0,
            "file_count": 0, "manifest_hash": "", "has_cover": false, "platforms": [],
            "meta": {}, "latest_save": null, "updated_at": 0
        }))
        .unwrap();
        assert_eq!(
            match_library(&[b.clone(), a.clone()], &info).unwrap().id,
            "a"
        );
        assert_eq!(
            match_wish(&[a, b], None, "Undertale", Some("b"))
                .unwrap()
                .id,
            "b"
        );
    }

    #[test]
    fn a_failed_install_is_not_importing() {
        let mut q = game("downloading");
        q.id = "q".into();
        q.title = "Stardew Valley".into();
        q.library_path = Some("/games/Stardew Valley".into());
        let lib = |status: &str| -> GameInfo {
            serde_json::from_value(serde_json::json!({
                "id": "stardew-valley", "title": "Stardew Valley", "version": null,
                "total_size": 0, "file_count": 0, "manifest_hash": "", "has_cover": false,
                "platforms": [], "meta": {}, "latest_save": null, "updated_at": 0,
                "source": {"kind": "installer", "files": [], "status": status,
                           "message": "the download is damaged"}
            }))
            .unwrap()
        };
        assert_eq!(
            failed_install(&[lib("failed")], std::slice::from_ref(&q), &q).as_deref(),
            Some("the download is damaged")
        );
        assert_eq!(
            failed_install(&[lib("unpacking")], std::slice::from_ref(&q), &q),
            None
        );
        assert_eq!(failed_install(&[lib("ready")], &[q.clone()], &q), None);
    }
}
