//! Ludusavi manifest ownership: download (ETag), compact index, matching.
//!
//! The server keeps the (~18 MB, ~50k entries) community manifest at
//! `<data_dir>/ludusavi/manifest.yaml`, parses it on a blocking thread into a small in-memory
//! [`LudusaviIndex`] and matches library games against it so that clients need no local copy.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::Context;
use plume_core::launch_detect::LudusaviLaunch;
use plume_core::meta::normalize_title;
use plume_core::savepath::{LudusaviFile, LudusaviGame, LudusaviSteam};
use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};
use serde::Deserialize;
use tokio::sync::watch;

use crate::AppState;

/// One manifest entry reduced to what Plume needs.
#[derive(Debug, Clone)]
pub struct LudusaviEntry {
    pub name: String,
    /// `steam.id` first, then `id.steamExtra`.
    pub steam_ids: Vec<u64>,
    pub game: LudusaviGame,
    install_dirs: Vec<String>,
    /// Whether the entry has `save`-tagged files (entries kept only for their `launch`
    /// list do not take part in save-path matching).
    pub has_save: bool,
    /// `launch` templates (`<base>/Game.exe`) with the `os` / `bit` they apply to.
    pub launch: Vec<LudusaviLaunch>,
}

impl LudusaviEntry {
    pub fn primary_steam_id(&self) -> Option<u64> {
        self.steam_ids.first().copied()
    }
}

/// What we know about a game when matching it.
#[derive(Debug, Default)]
pub struct MatchQuery<'a> {
    /// `plume.toml [saves] ludusavi = "..."`.
    pub ludusavi_name: Option<&'a str>,
    pub steam_appid: Option<u64>,
    /// Candidate titles in priority order (plume.toml title, metadata title...).
    pub titles: Vec<&'a str>,
    pub slug: &'a str,
}

#[derive(Debug, Default)]
pub struct LudusaviIndex {
    entries: Vec<LudusaviEntry>,
    by_name: HashMap<String, usize>,
    by_steam: HashMap<u64, usize>,
    by_title: HashMap<String, usize>,
    by_install: HashMap<String, usize>,
}

// ---- parsing ------------------------------------------------------------------------------

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawGame {
    files: Option<BTreeMap<String, Option<LudusaviFile>>>,
    #[serde(rename = "installDir")]
    install_dir: Option<BTreeMap<String, IgnoredAny>>,
    steam: Option<LudusaviSteam>,
    id: Option<RawIds>,
    launch: Option<BTreeMap<String, Option<Vec<RawLaunch>>>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawLaunch {
    when: Vec<RawWhen>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawWhen {
    os: Option<String>,
    bit: Option<u8>,
}

/// Most launch templates kept per entry (some entries list hundreds of scripts).
const MAX_LAUNCH_PER_ENTRY: usize = 32;

fn convert_launch(raw: Option<BTreeMap<String, Option<Vec<RawLaunch>>>>) -> Vec<LudusaviLaunch> {
    let mut out: Vec<LudusaviLaunch> = Vec::new();
    for (template, entries) in raw.unwrap_or_default() {
        if !template.starts_with("<base>/") {
            continue;
        }
        // Store conditions are irrelevant here; only distinct (os, bit) pairs matter.
        let mut combos: Vec<(Option<String>, Option<u8>)> = Vec::new();
        for e in entries.unwrap_or_default() {
            if e.when.is_empty() {
                combos.push((None, None));
            }
            for w in e.when {
                combos.push((w.os, w.bit));
            }
        }
        if combos.is_empty() {
            combos.push((None, None));
        }
        combos.sort();
        combos.dedup();
        for (os, bit) in combos {
            out.push(LudusaviLaunch {
                template: template.clone(),
                os,
                bit,
            });
        }
        if out.len() >= MAX_LAUNCH_PER_ENTRY {
            out.truncate(MAX_LAUNCH_PER_ENTRY);
            break;
        }
    }
    out
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawIds {
    #[serde(rename = "steamExtra")]
    steam_extra: Vec<u64>,
}

impl RawGame {
    /// `None` when the entry has neither `save`-tagged files nor launch entries.
    fn into_entry(self, name: String) -> Option<LudusaviEntry> {
        let mut files = BTreeMap::new();
        let mut has_save = false;
        for (path, f) in self.files.unwrap_or_default() {
            let Some(mut f) = f else { continue };
            // Untagged files count as saves, as in Ludusavi, except in the game's own folder
            // (`<base>`, `<root>`: logs, caches).
            let untagged = f.tags.is_empty();
            f.tags.retain(|t| t == "save" || t == "config");
            if untagged && !path.starts_with("<base>") && !path.starts_with("<root>") {
                f.tags.push("save".into());
            }
            if f.tags.is_empty() {
                continue;
            }
            has_save |= f.tags.iter().any(|t| t == "save");
            files.insert(path, f);
        }
        let launch = convert_launch(self.launch);
        if !has_save && launch.is_empty() {
            return None;
        }
        let steam_id = self.steam.as_ref().and_then(|s| s.id);
        let mut steam_ids: Vec<u64> = steam_id.into_iter().collect();
        for id in self.id.unwrap_or_default().steam_extra {
            if !steam_ids.contains(&id) {
                steam_ids.push(id);
            }
        }
        let install_dirs = self
            .install_dir
            .unwrap_or_default()
            .into_keys()
            .map(|k| normalize_title(&k))
            .filter(|k| !k.is_empty())
            .collect();
        Some(LudusaviEntry {
            name,
            steam_ids,
            game: LudusaviGame {
                files,
                install_dir: BTreeMap::new(),
                steam: steam_id.map(|id| LudusaviSteam { id: Some(id) }),
            },
            install_dirs,
            has_save,
            launch,
        })
    }
}

/// Streams the top-level YAML mapping and keeps only useful entries (low peak memory).
struct Entries(Vec<LudusaviEntry>);

impl<'de> Deserialize<'de> for Entries {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Entries;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a mapping of game names to entries")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Entries, A::Error> {
                let mut out = Vec::new();
                while let Some((name, raw)) = map.next_entry::<String, Option<RawGame>>()? {
                    if let Some(e) = raw.and_then(|r| r.into_entry(name)) {
                        out.push(e);
                    }
                }
                Ok(Entries(out))
            }
        }
        d.deserialize_map(V)
    }
}

/// Split on column-0 keys and parse each chunk as its own one-entry mapping. `None` if the
/// input is not shaped like that (caller falls back to a full parse).
fn parse_chunked(bytes: &[u8]) -> Option<Vec<LudusaviEntry>> {
    let mut starts = Vec::new();
    let mut pos = 0;
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        match line.first() {
            Some(b'#' | b' ' | b'\t' | b'\n' | b'\r' | b'-') | None => {}
            _ => starts.push(pos),
        }
        pos += line.len();
    }
    if starts.is_empty() {
        return None;
    }
    starts.push(bytes.len());
    let mut out = Vec::new();
    for w in starts.windows(2) {
        let Entries(mut e) = serde_yaml::from_slice(&bytes[w[0]..w[1]]).ok()?;
        out.append(&mut e);
    }
    Some(out)
}

impl LudusaviIndex {
    /// Parse a manifest. The real file is a flat block mapping with one top-level key per
    /// line starting in column 0, so it is parsed entry by entry (peak memory stays near the
    /// file size instead of serde_yaml's whole-document event buffer). Anything that does not
    /// look like that falls back to a single full parse.
    pub fn from_yaml(bytes: &[u8]) -> anyhow::Result<Self> {
        if let Some(entries) = parse_chunked(bytes) {
            return Ok(Self::from_entries(entries));
        }
        let Entries(entries) =
            serde_yaml::from_slice(bytes).context("parsing Ludusavi manifest")?;
        Ok(Self::from_entries(entries))
    }

    fn from_entries(entries: Vec<LudusaviEntry>) -> Self {
        let mut idx = LudusaviIndex::default();
        // Entries with saves are indexed first so launch-only entries never shadow them.
        let order = (0..entries.len())
            .filter(|&i| entries[i].has_save)
            .chain((0..entries.len()).filter(|&i| !entries[i].has_save));
        for i in order {
            let e = &entries[i];
            idx.by_name.insert(e.name.clone(), i);
            for id in &e.steam_ids {
                idx.by_steam.entry(*id).or_insert(i);
            }
            let t = normalize_title(&e.name);
            if !t.is_empty() {
                idx.by_title.entry(t).or_insert(i);
            }
            for d in &e.install_dirs {
                idx.by_install.entry(d.clone()).or_insert(i);
            }
        }
        idx.entries = entries;
        idx
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn by_name(&self, name: &str) -> Option<&LudusaviEntry> {
        self.by_name.get(name).map(|&i| &self.entries[i])
    }

    /// Match in priority order: explicit name, Steam id (incl. `steamExtra`), normalized title,
    /// normalized slug against `installDir` names (and entry titles). Returns the entry and a
    /// short description of how it matched.
    pub fn find(&self, q: &MatchQuery<'_>) -> Option<(&LudusaviEntry, &'static str)> {
        self.find_where(q, |e| e.has_save)
    }

    /// Like [`find`](Self::find) but also considers entries that only carry `launch` data.
    pub fn find_any(&self, q: &MatchQuery<'_>) -> Option<(&LudusaviEntry, &'static str)> {
        self.find_where(q, |_| true)
    }

    fn find_where(
        &self,
        q: &MatchQuery<'_>,
        ok: impl Fn(&LudusaviEntry) -> bool,
    ) -> Option<(&LudusaviEntry, &'static str)> {
        let get = |i: usize| Some(&self.entries[i]).filter(|e| ok(e));
        if let Some(name) = q.ludusavi_name.map(str::trim).filter(|n| !n.is_empty()) {
            if let Some(e) = self.by_name.get(name).and_then(|&i| get(i)) {
                return Some((e, "name"));
            }
            if let Some(e) = self
                .by_title
                .get(&normalize_title(name))
                .and_then(|&i| get(i))
            {
                return Some((e, "name"));
            }
        }
        if let Some(e) = q
            .steam_appid
            .and_then(|id| self.by_steam.get(&id))
            .and_then(|&i| get(i))
        {
            return Some((e, "steam"));
        }
        for t in &q.titles {
            if let Some(e) = self.by_title.get(&normalize_title(t)).and_then(|&i| get(i)) {
                return Some((e, "title"));
            }
        }
        let slug = normalize_title(q.slug);
        if !slug.is_empty() {
            if let Some(e) = self.by_install.get(&slug).and_then(|&i| get(i)) {
                return Some((e, "install_dir"));
            }
            if let Some(e) = self.by_title.get(&slug).and_then(|&i| get(i)) {
                return Some((e, "slug"));
            }
        }
        None
    }
}

// ---- shared state ---------------------------------------------------------------------------

/// Index holder + readiness signal; lives in `AppState`.
pub struct Shared {
    index: RwLock<Option<Arc<LudusaviIndex>>>,
    ready: watch::Sender<bool>,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            index: RwLock::new(None),
            ready: watch::channel(false).0,
        }
    }
}

impl Shared {
    pub fn index(&self) -> Option<Arc<LudusaviIndex>> {
        self.index.read().unwrap().clone()
    }
    fn set(&self, idx: LudusaviIndex) {
        *self.index.write().unwrap() = Some(Arc::new(idx));
    }
    fn mark_ready(&self) {
        self.ready.send_replace(true);
    }
    /// Resolves once the first load/download cycle has finished (index may still be absent).
    pub async fn wait_ready(&self) {
        let mut rx = self.ready.subscribe();
        let _ = rx.wait_for(|r| *r).await;
    }
}

// ---- files / download -----------------------------------------------------------------------

pub fn manifest_path(dir: &Path) -> std::path::PathBuf {
    dir.join("manifest.yaml")
}
fn etag_path(dir: &Path) -> std::path::PathBuf {
    dir.join("manifest.etag")
}

async fn parse_blocking(bytes: Vec<u8>) -> anyhow::Result<LudusaviIndex> {
    tokio::task::spawn_blocking(move || LudusaviIndex::from_yaml(&bytes)).await?
}

/// Conditionally fetch the manifest. `Ok(Some(index))` when a new copy was stored,
/// `Ok(None)` on `304 Not Modified`.
pub async fn download(
    http: &reqwest::Client,
    url: &str,
    dir: &Path,
) -> anyhow::Result<Option<LudusaviIndex>> {
    tokio::fs::create_dir_all(dir).await?;
    let mp = manifest_path(dir);
    let mut req = http.get(url).timeout(Duration::from_secs(300));
    if mp.is_file() {
        if let Ok(etag) = tokio::fs::read_to_string(etag_path(dir)).await {
            let etag = etag.trim();
            if !etag.is_empty() {
                req = req.header(reqwest::header::IF_NONE_MATCH, etag);
            }
        }
    }
    let resp = req.send().await.context("requesting Ludusavi manifest")?;
    if resp.status() == reqwest::StatusCode::NOT_MODIFIED {
        return Ok(None);
    }
    let resp = resp
        .error_for_status()
        .context("Ludusavi manifest download")?;
    let etag = resp
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let bytes = resp.bytes().await.context("reading Ludusavi manifest")?;
    // Validate before replacing a known-good cached copy.
    let index = parse_blocking(bytes.to_vec()).await?;
    let tmp = dir.join("manifest.yaml.tmp");
    tokio::fs::write(&tmp, &bytes).await?;
    tokio::fs::rename(&tmp, &mp).await?;
    match etag {
        Some(e) => {
            let tmp = dir.join("manifest.etag.tmp");
            tokio::fs::write(&tmp, e).await?;
            tokio::fs::rename(&tmp, etag_path(dir)).await?;
        }
        None => {
            let _ = tokio::fs::remove_file(etag_path(dir)).await;
        }
    }
    Ok(Some(index))
}

impl AppState {
    /// The current Ludusavi index, if one has been loaded.
    pub fn ludusavi_index(&self) -> Option<Arc<LudusaviIndex>> {
        self.ludusavi().index()
    }

    /// Wait for the first Ludusavi load/download cycle (cached parse + conditional fetch).
    pub async fn wait_for_ludusavi(&self) {
        self.ludusavi().wait_ready().await
    }

    /// Conditionally download the manifest now; on a new copy swap the index and re-match all
    /// games. Returns whether a new manifest was installed. No-op when `[ludusavi] enabled`
    /// is false.
    pub async fn refresh_ludusavi(&self) -> anyhow::Result<bool> {
        let cfg = &self.config().ludusavi;
        if !cfg.enabled {
            return Ok(false);
        }
        let dir = self.config().ludusavi_dir();
        match download(self.http(), &cfg.url, &dir).await? {
            Some(idx) => {
                tracing::info!(entries = idx.len(), "Ludusavi manifest updated");
                self.ludusavi().set(idx);
                self.rematch_save_paths().await?;
                self.detect_launch_for(None).await?;
                Ok(true)
            }
            None => {
                tracing::debug!("Ludusavi manifest not modified");
                Ok(false)
            }
        }
    }

    /// Load the cached manifest from disk (if present) and match.
    async fn load_cached_ludusavi(&self) -> anyhow::Result<()> {
        let mp = manifest_path(&self.config().ludusavi_dir());
        if !mp.is_file() {
            return Ok(());
        }
        let bytes = tokio::fs::read(&mp).await?;
        let started = std::time::Instant::now();
        let idx = parse_blocking(bytes).await?;
        tracing::info!(
            entries = idx.len(),
            ms = started.elapsed().as_millis() as u64,
            "Ludusavi manifest loaded"
        );
        self.ludusavi().set(idx);
        self.rematch_save_paths().await?;
        self.detect_launch_for(None).await
    }

    /// Background task: cached copy first (instant matches), then download/refresh loop.
    pub(crate) async fn ludusavi_task(self) {
        if let Err(e) = self.load_cached_ludusavi().await {
            tracing::warn!(error = %format!("{e:#}"), "loading cached Ludusavi manifest failed");
        }
        if let Err(e) = self.refresh_ludusavi().await {
            if self.ludusavi_index().is_none() {
                tracing::warn!(error = %format!("{e:#}"), "Ludusavi manifest unavailable; save paths fall back to plume.toml / detection");
            } else {
                tracing::warn!(error = %format!("{e:#}"), "Ludusavi refresh failed, keeping cached copy");
            }
        }
        self.ludusavi().mark_ready();
        let hours = self.config().ludusavi.refresh_hours;
        if !self.config().ludusavi.enabled || hours == 0 {
            return;
        }
        loop {
            tokio::time::sleep(Duration::from_secs(hours.saturating_mul(3600))).await;
            if let Err(e) = self.refresh_ludusavi().await {
                tracing::warn!(error = %format!("{e:#}"), "Ludusavi refresh failed, keeping cached copy");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const YAML: &str = r#"
Celeste:
  files:
    "<winAppData>/Celeste/Saves":
      tags: [save]
      when: [{os: windows}]
    "<xdgData>/Celeste/Saves":
      tags: [save]
      when: [{os: linux}]
  installDir:
    Celeste: {}
  steam:
    id: 504230
  id:
    steamExtra: [1234]
NoSaves:
  files:
    "<base>/cfg.ini":
      tags: [config]
  steam:
    id: 9
Weird: ~
Crab:
  files:
    "<home>/AppData/LocalLow/Odd/Crab/Slot_*save":
      when: [{store: steam}]
  steam:
    id: 77
OnlyLogs:
  files:
    "<base>/logs": {}
  steam:
    id: 78
"#;

    #[test]
    fn parses_filters_and_matches() {
        let idx = LudusaviIndex::from_yaml(YAML.as_bytes()).unwrap();
        // Celeste, and Crab, whose only path is untagged (a save, as in Ludusavi). OnlyLogs'
        // untagged path is in the game's own folder: no saves.
        assert_eq!(idx.len(), 2);
        let crab = MatchQuery {
            slug: "x",
            steam_appid: Some(77),
            ..Default::default()
        };
        let (e, _) = idx.find(&crab).unwrap();
        assert_eq!(e.game.files.values().next().unwrap().tags, ["save"]);
        let q = |f: &dyn Fn(&mut MatchQuery)| {
            let mut q = MatchQuery {
                slug: "x",
                ..Default::default()
            };
            f(&mut q);
            idx.find(&q).map(|(e, v)| (e.name.clone(), v))
        };
        assert_eq!(q(&|q| q.steam_appid = Some(1234)).unwrap().1, "steam");
        assert_eq!(q(&|q| q.titles = vec!["celeste!"]).unwrap().1, "title");
        assert_eq!(q(&|q| q.slug = "celeste").unwrap().1, "install_dir");
        assert!(q(&|q| q.steam_appid = Some(9)).is_none());
    }
}
