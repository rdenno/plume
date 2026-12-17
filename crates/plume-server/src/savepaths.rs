//! Save path resolution per platform: `plume.toml` wins outright; otherwise the Ludusavi
//! match and client-detected paths are merged. Clients only report detected paths when the
//! known locations stayed empty through a real play session, so a wrong or incomplete
//! Ludusavi entry is corrected automatically (its paths just hold no files).

use std::collections::HashMap;

use plume_core::api::{GameMetadata, SavePathSet, SavePathSource};
use plume_core::meta::{GameMeta, Platform};
use plume_core::savepath::{ludusavi_templates, templates_for};
use sqlx::FromRow;

use crate::db::{self, SavePathRow};
use crate::ludusavi::{LudusaviIndex, MatchQuery};
use crate::AppState;

const PLATFORMS: [Platform; 3] = [Platform::Windows, Platform::Linux, Platform::Macos];

pub(crate) fn decode(json: &str) -> Vec<String> {
    serde_json::from_str(json).unwrap_or_default()
}

/// Effective save path set from the three sources, decided per platform.
pub fn effective_set(
    meta: &GameMeta,
    ludusavi: Option<&SavePathRow>,
    detected: &HashMap<String, Vec<String>>,
) -> SavePathSet {
    let mut set = SavePathSet::default();
    if meta.saves.disabled {
        return set;
    }
    let mut sources = [SavePathSource::None; 3];
    for (i, p) in PLATFORMS.iter().enumerate() {
        let explicit = templates_for(meta, *p, None);
        let lud = ludusavi
            .map(|r| match p {
                Platform::Windows => decode(&r.windows_json),
                Platform::Linux => decode(&r.linux_json),
                Platform::Macos => decode(&r.macos_json),
            })
            .unwrap_or_default();
        let det = detected.get(p.as_str()).cloned().unwrap_or_default();
        let (src, t) = if !explicit.is_empty() {
            (SavePathSource::Manifest, explicit)
        } else if !lud.is_empty() {
            let mut merged = lud;
            for t in det {
                if !merged.contains(&t) {
                    merged.push(t);
                }
            }
            (SavePathSource::Ludusavi, merged)
        } else if !det.is_empty() {
            (SavePathSource::Detected, det)
        } else {
            (SavePathSource::None, vec![])
        };
        sources[i] = src;
        match p {
            Platform::Windows => set.windows = t,
            Platform::Linux => set.linux = t,
            Platform::Macos => set.macos = t,
        }
    }
    set.source = sources
        .iter()
        .copied()
        .find(|s| *s != SavePathSource::None)
        .unwrap_or(SavePathSource::None);
    if sources.contains(&SavePathSource::Ludusavi) {
        set.ludusavi_name = ludusavi.and_then(|r| r.ludusavi_name.clone());
    }
    set
}

pub fn detected_map(
    rows: impl IntoIterator<Item = (String, String)>,
) -> HashMap<String, Vec<String>> {
    rows.into_iter().map(|(p, j)| (p, decode(&j))).collect()
}

#[derive(FromRow)]
struct MatchInput {
    id: String,
    meta_json: String,
    metadata_json: Option<String>,
    /// Steam id read from `steam_appid.txt` in the game files.
    learned_steam: Option<i64>,
}

/// Compute the Ludusavi row for one game (`None` = no match / saves disabled).
fn match_game(
    idx: &LudusaviIndex,
    id: &str,
    meta: &GameMeta,
    md: Option<&GameMetadata>,
    learned_steam: Option<u64>,
) -> Option<SavePathRow> {
    if meta.saves.disabled {
        return None;
    }
    let mut titles: Vec<&str> = Vec::new();
    if let Some(t) = meta.title.as_deref().filter(|t| !t.trim().is_empty()) {
        titles.push(t);
    }
    if let Some(m) = md {
        titles.push(&m.title);
    }
    let q = MatchQuery {
        ludusavi_name: meta.saves.ludusavi.as_deref(),
        steam_appid: meta
            .steam_appid
            .or(md.and_then(|m| m.steam_appid))
            .or(learned_steam),
        titles,
        slug: id,
    };
    let (entry, via) = idx.find(&q)?;
    tracing::debug!(game = id, entry = %entry.name, via, "matched Ludusavi entry");
    let tpl = |p| ludusavi_templates(&entry.game, p, meta.saves.include_config);
    let json = |v: Vec<String>| serde_json::to_string(&v).unwrap_or_else(|_| "[]".into());
    Some(SavePathRow {
        game_id: id.to_string(),
        ludusavi_name: Some(entry.name.clone()),
        steam_appid: entry.primary_steam_id().map(|v| v as i64),
        windows_json: json(tpl(Platform::Windows)),
        linux_json: json(tpl(Platform::Linux)),
        macos_json: json(tpl(Platform::Macos)),
        updated_at: 0,
    })
}

impl AppState {
    /// Re-run Ludusavi matching for every game (cheap; only changed rows are written).
    pub async fn rematch_save_paths(&self) -> anyhow::Result<()> {
        self.rematch(None).await
    }

    /// Re-run matching for one game (after its metadata changed).
    pub async fn rematch_save_paths_for(&self, game_id: &str) -> anyhow::Result<()> {
        self.rematch(Some(game_id)).await
    }

    async fn rematch(&self, only: Option<&str>) -> anyhow::Result<()> {
        let Some(idx) = self.ludusavi_index() else {
            return Ok(());
        };
        let inputs: Vec<MatchInput> = sqlx::query_as(
            "SELECT g.id, g.meta_json, m.metadata_json, l.steam_appid AS learned_steam \
             FROM games g LEFT JOIN game_metadata m ON m.game_id = g.id \
             LEFT JOIN game_launch l ON l.game_id = g.id",
        )
        .fetch_all(self.db())
        .await?;
        let mut existing: HashMap<String, SavePathRow> = db::all_save_path_rows(self.db())
            .await?
            .into_iter()
            .map(|r| (r.game_id.clone(), r))
            .collect();
        let mut steam_changed = Vec::new();
        for inp in inputs {
            if only.is_some_and(|o| o != inp.id) {
                continue;
            }
            let meta: GameMeta = serde_json::from_str(&inp.meta_json).unwrap_or_default();
            let md: Option<GameMetadata> = inp
                .metadata_json
                .as_deref()
                .and_then(|j| serde_json::from_str(j).ok());
            let old = existing.remove(&inp.id);
            match match_game(
                &idx,
                &inp.id,
                &meta,
                md.as_ref(),
                inp.learned_steam.map(|v| v as u64),
            ) {
                Some(mut row) => {
                    let same = old.as_ref().is_some_and(|o| {
                        o.ludusavi_name == row.ludusavi_name
                            && o.steam_appid == row.steam_appid
                            && o.windows_json == row.windows_json
                            && o.linux_json == row.linux_json
                            && o.macos_json == row.macos_json
                    });
                    if !same {
                        row.updated_at = chrono::Utc::now().timestamp();
                        db::put_save_path_row(self.db(), &row).await?;
                        let learned = row.steam_appid.is_some()
                            && old.as_ref().and_then(|o| o.steam_appid) != row.steam_appid
                            && meta.steam_appid.is_none()
                            && md.as_ref().is_none_or(|m| m.steam_appid.is_none());
                        if learned {
                            steam_changed.push(inp.id.clone());
                        }
                    }
                }
                None => {
                    if old.is_some() {
                        db::delete_save_path_row(self.db(), &inp.id).await?;
                    }
                }
            }
        }
        // A Steam id learned from Ludusavi can improve metadata matching.
        for id in steam_changed {
            self.enqueue_metadata(&id);
        }
        Ok(())
    }
}
