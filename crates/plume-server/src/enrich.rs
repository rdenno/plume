//! Background metadata/art enrichment: queue, workers, resolution and art storage.

use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use anyhow::Context;
use plume_core::api::{events, GameMetadata, MetadataSource, ART_KINDS};
use plume_core::meta::GameMeta;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::Notify;

use crate::db::{self, MetaRow};
use crate::metadata::{pick_title, Found, Providers};
use crate::AppState;

const WORKERS: usize = 2;
/// Games with no match are retried after this long.
const RETRY_SECS: i64 = 24 * 3600;
/// How often the background sweep looks for missing/stale metadata.
const SWEEP_EVERY: Duration = Duration::from_secs(3600);

/// File names of downloaded art (inside `<data_dir>/art/<game_id>/`) + screenshot URLs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArtRecord {
    pub cover: Option<String>,
    pub hero: Option<String>,
    pub logo: Option<String>,
    pub header: Option<String>,
    pub screenshots: Vec<String>,
}

impl ArtRecord {
    pub fn parse(json: &str) -> Self {
        serde_json::from_str(json).unwrap_or_default()
    }
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }
    pub fn get(&self, kind: &str) -> Option<&str> {
        match kind {
            "cover" => self.cover.as_deref(),
            "hero" => self.hero.as_deref(),
            "logo" => self.logo.as_deref(),
            "header" => self.header.as_deref(),
            _ => None,
        }
    }
    fn set(&mut self, kind: &str, name: String) {
        match kind {
            "cover" => self.cover = Some(name),
            "hero" => self.hero = Some(name),
            "logo" => self.logo = Some(name),
            "header" => self.header = Some(name),
            _ => {}
        }
    }
}

/// De-duplicating work queue with an "idle" signal.
#[derive(Default)]
pub struct Queue {
    pending: StdMutex<HashSet<String>>,
    items: StdMutex<VecDeque<String>>,
    wake: Notify,
    outstanding: AtomicUsize,
    idle: Notify,
}

impl Queue {
    pub fn enqueue(&self, id: &str) {
        if self.pending.lock().unwrap().insert(id.to_string()) {
            self.outstanding.fetch_add(1, Ordering::SeqCst);
            self.items.lock().unwrap().push_back(id.to_string());
            self.wake.notify_one();
        }
    }
    fn pop(&self) -> Option<String> {
        self.items.lock().unwrap().pop_front()
    }
    fn done(&self, id: &str) {
        self.pending.lock().unwrap().remove(id);
        if self.outstanding.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.idle.notify_waiters();
        }
    }
    pub async fn wait_idle(&self) {
        loop {
            let n = self.idle.notified();
            tokio::pin!(n);
            n.as_mut().enable();
            if self.outstanding.load(Ordering::SeqCst) == 0 {
                return;
            }
            n.await;
        }
    }
}

/// What to look for.
#[derive(Debug, Clone, Default)]
pub struct Query {
    pub title: String,
    pub igdb_id: Option<u64>,
    pub steam_id: Option<u64>,
    /// `title` came from an explicit user search: take the first hit without the
    /// similarity gate.
    pub user_search: bool,
}

/// IGDB (when configured) then Steam to fill gaps. `Ok(None)` = nothing acceptable found.
pub async fn resolve(p: &Providers, q: &Query) -> anyhow::Result<Option<Found>> {
    let mut errors: Vec<String> = Vec::new();
    let mut igdb: Option<Found> = None;
    if p.has_igdb() {
        let r: anyhow::Result<Option<Found>> = async {
            if let Some(id) = q.igdb_id {
                if let Some(f) = p.igdb_by_id(id).await? {
                    return Ok(Some(f));
                }
            }
            if let Some(sid) = q.steam_id {
                if let Some(f) = p.igdb_by_steam(sid).await? {
                    return Ok(Some(f));
                }
            }
            if q.igdb_id.is_none() {
                let hits = p.igdb_search(&q.title, 8).await?;
                let names: Vec<String> = hits.iter().map(|h| h.meta.title.clone()).collect();
                let pick = if q.user_search {
                    (!hits.is_empty()).then_some(0)
                } else {
                    pick_title(&q.title, &names)
                };
                return Ok(pick.and_then(|i| hits.into_iter().nth(i)));
            }
            Ok(None)
        }
        .await;
        match r {
            Ok(f) => igdb = f,
            Err(e) => errors.push(format!("igdb: {e:#}")),
        }
    }

    let mut steam: Option<Found> = None;
    if p.has_steam() {
        let r: anyhow::Result<Option<Found>> = async {
            let mut sid = q
                .steam_id
                .or(igdb.as_ref().and_then(|f| f.meta.steam_appid));
            let mut hit_name = None;
            if sid.is_none() && (q.igdb_id.is_none() || igdb.is_some()) {
                let title = igdb
                    .as_ref()
                    .map_or(q.title.as_str(), |f| f.meta.title.as_str());
                let hits = p.steam_search(title, 8).await?;
                let names: Vec<String> = hits.iter().map(|h| h.name.clone()).collect();
                let pick = if q.user_search && igdb.is_none() {
                    (!hits.is_empty()).then_some(0)
                } else {
                    pick_title(title, &names)
                };
                if let Some(h) = pick.and_then(|i| hits.get(i)) {
                    sid = Some(h.id);
                    hit_name = Some(h.name.clone());
                }
            }
            let Some(sid) = sid else { return Ok(None) };
            match p.steam_details(sid).await? {
                Some(f) => Ok(Some(f)),
                // Delisted / region-locked: art URLs on the CDN usually still work.
                None => Ok(Some(Found {
                    meta: GameMetadata {
                        source: MetadataSource::Steam,
                        title: hit_name.unwrap_or_default(),
                        igdb_id: None,
                        steam_appid: Some(sid),
                        summary: None,
                        genres: vec![],
                        developers: vec![],
                        publishers: vec![],
                        release_year: None,
                        rating: None,
                        website: None,
                        fetched_at: chrono::Utc::now().timestamp(),
                    },
                    art: p.steam_art(sid),
                })),
            }
        }
        .await;
        match r {
            Ok(f) => steam = f,
            Err(e) => errors.push(format!("steam: {e:#}")),
        }
    }

    let found = match (igdb, steam) {
        (Some(mut i), Some(s)) => {
            i.fill_from(s);
            Some(i)
        }
        (Some(i), None) => Some(i),
        (None, s) => s,
    };
    match found {
        Some(f) if !f.meta.title.is_empty() => Ok(Some(f)),
        Some(_) => Ok(None),
        None if !errors.is_empty() => anyhow::bail!("{}", errors.join("; ")),
        None => Ok(None),
    }
}

async fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    tokio::fs::write(&tmp, bytes).await?;
    tokio::fs::rename(&tmp, path).await
}

impl AppState {
    pub(crate) fn enrichment_active(&self) -> bool {
        let m = &self.config().metadata;
        m.enabled && (m.steam || m.igdb_configured())
    }

    /// Queue a game for (re)enrichment in the background. No-op when metadata is disabled.
    pub fn enqueue_metadata(&self, id: &str) {
        if self.enrichment_active() {
            self.enrich_queue().enqueue(id);
        }
    }

    /// Queue every game with missing, failed (after a day) or stale metadata.
    pub async fn enqueue_stale_metadata(&self) {
        if !self.enrichment_active() {
            return;
        }
        let now = chrono::Utc::now().timestamp();
        let stale = now - self.config().metadata.refresh_days as i64 * 86400;
        match db::games_needing_metadata(self.db(), stale, now - RETRY_SECS).await {
            Ok(ids) => ids.iter().for_each(|id| self.enqueue_metadata(id)),
            Err(e) => tracing::warn!(error = %e, "listing games needing metadata failed"),
        }
    }

    /// Wait until the enrichment queue is empty and no job is running (for tests/tools).
    pub async fn wait_for_enrichment_idle(&self) {
        self.enrich_queue().wait_idle().await
    }

    /// Enrich one game now (uses stored pins). `Ok(None)` when nothing was found.
    pub async fn enrich_now(&self, id: &str) -> anyhow::Result<Option<GameMetadata>> {
        self.enrich_game(id, false).await
    }

    pub(crate) fn spawn_enrichment(&self) {
        if !self.enrichment_active() {
            return;
        }
        for _ in 0..WORKERS {
            let st = self.clone();
            tokio::spawn(async move {
                let q = st.enrich_queue();
                loop {
                    let Some(id) = q.pop() else {
                        q.wake.notified().await;
                        continue;
                    };
                    match st.enrich_game(&id, false).await {
                        Ok(Some(m)) => {
                            tracing::info!(game = %id, title = %m.title, source = ?m.source, "metadata updated")
                        }
                        Ok(None) => tracing::info!(game = %id, "no metadata match"),
                        Err(e) => {
                            tracing::warn!(game = %id, error = %format!("{e:#}"), "metadata fetch failed")
                        }
                    }
                    q.done(&id);
                    if let Err(e) = crate::scan::fulfil_now(&st).await {
                        tracing::warn!(error = %format!("{e:#}"), "wishlist fulfilment failed");
                    }
                    let delay = st.config().metadata.request_delay_ms;
                    if delay > 0 {
                        tokio::time::sleep(Duration::from_millis(delay)).await;
                    }
                }
            });
        }
        let st = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(SWEEP_EVERY).await;
                st.enqueue_stale_metadata().await;
            }
        });
    }

    /// Resolve + store metadata and art for a game. With `reset_art`, existing downloaded art
    /// is discarded first (used when the match changed).
    pub(crate) async fn enrich_game(
        &self,
        id: &str,
        reset_art: bool,
    ) -> anyhow::Result<Option<GameMetadata>> {
        let pool = self.db();
        let Some(game) = db::get_game(pool, id).await? else {
            return Ok(None);
        };
        let plume_meta: GameMeta =
            serde_json::from_str(&game.meta_json).context("decoding stored game meta")?;
        let existing = db::get_metadata(pool, id).await?;
        let pins = existing.clone().unwrap_or_else(|| MetaRow {
            game_id: id.to_string(),
            art_json: "{}".into(),
            ..Default::default()
        });
        let ludusavi_steam = db::get_save_path_row(pool, id)
            .await?
            .and_then(|r| r.steam_appid)
            .map(|v| v as u64);
        let learned_steam = crate::launch::learned_steam_appid(pool, id).await?;
        let user_search = pins.pin_search.clone().filter(|s| !s.trim().is_empty());
        let q = Query {
            title: user_search.clone().unwrap_or_else(|| game.title.clone()),
            igdb_id: pins
                .pin_igdb_id
                .map(|v| v as u64)
                .or(plume_meta.igdb_id)
                .filter(|_| user_search.is_none()),
            steam_id: pins
                .pin_steam_appid
                .map(|v| v as u64)
                .or(plume_meta.steam_appid)
                .or(ludusavi_steam)
                .or(learned_steam)
                .filter(|_| user_search.is_none()),
            user_search: user_search.is_some(),
        };
        let now = chrono::Utc::now().timestamp();
        let found = match resolve(self.providers(), &q).await {
            Ok(f) => f,
            Err(e) => {
                if pins.metadata_json.is_none() {
                    // Remember the attempt so we do not hammer providers; retry next day.
                    db::put_metadata(
                        pool,
                        &MetaRow {
                            attempted_at: now,
                            ..pins
                        },
                    )
                    .await?;
                }
                return Err(e);
            }
        };
        let Some(found) = found else {
            if pins.metadata_json.is_none() || reset_art {
                db::put_metadata(
                    pool,
                    &MetaRow {
                        metadata_json: None,
                        attempted_at: now,
                        ..pins
                    },
                )
                .await?;
            }
            return Ok(None);
        };
        let art = self
            .store_art(id, &found, &pins.art_json, reset_art)
            .await?;
        let md = found.meta;
        // The game may have been removed while we were fetching.
        if !db::game_exists(pool, id).await? {
            return Ok(None);
        }
        db::put_metadata(
            pool,
            &MetaRow {
                game_id: id.to_string(),
                metadata_json: Some(serde_json::to_string(&md)?),
                art_json: art.to_json(),
                fetched_at: now,
                attempted_at: now,
                ..pins
            },
        )
        .await?;
        if let Err(e) = self.rematch_save_paths_for(id).await {
            tracing::warn!(game = id, error = %format!("{e:#}"), "re-matching save paths failed");
        }
        // Better metadata can change which Ludusavi entry (and launch list) applies.
        if self.ludusavi_index().is_some() {
            if let Err(e) = self.detect_launch_for(Some(&[id.to_string()])).await {
                tracing::warn!(game = id, error = %format!("{e:#}"), "launch detection failed");
            }
        }
        self.webhooks().fire(
            events::METADATA_UPDATED,
            json!({ "game_id": id, "source": md.source, "title": md.title }),
        );
        Ok(Some(md))
    }

    async fn store_art(
        &self,
        id: &str,
        found: &Found,
        old_json: &str,
        reset: bool,
    ) -> anyhow::Result<ArtRecord> {
        let dir = self.config().art_dir().join(id);
        let mut rec = if reset {
            let _ = tokio::fs::remove_dir_all(&dir).await;
            ArtRecord::default()
        } else {
            ArtRecord::parse(old_json)
        };
        tokio::fs::create_dir_all(&dir).await?;
        for kind in ART_KINDS {
            for url in found.art.kind(kind) {
                match self.providers().download_image(url).await {
                    Ok((bytes, ext)) => {
                        let name = format!("{kind}.{ext}");
                        for other in ["png", "jpg", "webp"] {
                            if other != ext {
                                let _ = tokio::fs::remove_file(dir.join(format!("{kind}.{other}")))
                                    .await;
                            }
                        }
                        write_atomic(&dir.join(&name), &bytes).await?;
                        rec.set(kind, name);
                        break;
                    }
                    Err(e) => {
                        tracing::debug!(game = id, kind, url = %url, error = %format!("{e:#}"), "art download failed")
                    }
                }
            }
        }
        if !found.art.screenshots.is_empty() {
            rec.screenshots = found.art.screenshots.clone();
        }
        Ok(rec)
    }

    /// Pin a match (clearing other pins) and refetch synchronously.
    pub(crate) async fn pin_metadata(
        &self,
        id: &str,
        igdb: Option<u64>,
        steam: Option<u64>,
        search: Option<String>,
    ) -> anyhow::Result<Option<GameMetadata>> {
        let mut row = db::get_metadata(self.db(), id)
            .await?
            .unwrap_or_else(|| MetaRow {
                game_id: id.to_string(),
                art_json: "{}".into(),
                ..Default::default()
            });
        row.pin_igdb_id = igdb.map(|v| v as i64);
        row.pin_steam_appid = steam.map(|v| v as i64);
        row.pin_search = search;
        db::put_metadata(self.db(), &row).await?;
        self.enrich_game(id, true).await
    }
}
