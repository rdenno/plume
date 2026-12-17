//! Assembling `GameInfo`: stored game + metadata + art + effective save paths.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::Context;
use plume_core::api::{GameArt, GameInfo, GameMetadata, SaveRevision, ART_KINDS};
use plume_core::meta::{GameMeta, META_DIR};

use crate::db::{self, GameRow, MetaRow, SavePathRow};
use crate::enrich::ArtRecord;
use crate::metadata::{effective_title, merge_meta};
use crate::savepaths::{decode, detected_map, effective_set};
use crate::AppState;

const IMG_EXTS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];

/// A `.plume/<kind>.<ext>` file shipped with the game; always wins over downloaded art.
fn local_art(state: &AppState, id: &str, kind: &str) -> Option<PathBuf> {
    let dir = state.config().library_dir.join(id).join(META_DIR);
    IMG_EXTS
        .iter()
        .map(|e| dir.join(format!("{kind}.{e}")))
        .find(|p| p.is_file())
}

fn downloaded_art(state: &AppState, id: &str, rec: &ArtRecord, kind: &str) -> Option<PathBuf> {
    let name = rec.get(kind)?;
    let p = state.config().art_dir().join(id).join(name);
    p.is_file().then_some(p)
}

/// File to serve for `GET /games/{id}/art/{kind}`.
pub async fn art_path(state: &AppState, id: &str, kind: &str) -> anyhow::Result<Option<PathBuf>> {
    if !ART_KINDS.contains(&kind) {
        return Ok(None);
    }
    if let Some(p) = local_art(state, id, kind) {
        return Ok(Some(p));
    }
    let rec = db::get_metadata(state.db(), id)
        .await?
        .map(|r| ArtRecord::parse(&r.art_json))
        .unwrap_or_default();
    Ok(downloaded_art(state, id, &rec, kind))
}

struct Ctx {
    metadata: HashMap<String, MetaRow>,
    save_rows: HashMap<String, SavePathRow>,
    detected: HashMap<String, HashMap<String, Vec<String>>>,
}

async fn load_ctx(state: &AppState) -> anyhow::Result<Ctx> {
    let pool = state.db();
    let metadata = db::all_metadata(pool)
        .await?
        .into_iter()
        .map(|r| (r.game_id.clone(), r))
        .collect();
    let save_rows = db::all_save_path_rows(pool)
        .await?
        .into_iter()
        .map(|r| (r.game_id.clone(), r))
        .collect();
    let mut detected: HashMap<String, HashMap<String, Vec<String>>> = HashMap::new();
    for (g, p, j) in db::all_detected(pool).await? {
        detected.entry(g).or_default().insert(p, decode(&j));
    }
    Ok(Ctx {
        metadata,
        save_rows,
        detected,
    })
}

fn build(
    state: &AppState,
    row: GameRow,
    head: Option<SaveRevision>,
    mrow: Option<&MetaRow>,
    srow: Option<&SavePathRow>,
    detected: &HashMap<String, Vec<String>>,
) -> anyhow::Result<GameInfo> {
    let plume_meta: GameMeta =
        serde_json::from_str(&row.meta_json).context("decoding stored game meta")?;
    let md: Option<GameMetadata> = mrow
        .and_then(|m| m.metadata_json.as_deref())
        .and_then(|j| serde_json::from_str(j).ok());
    let rec = mrow
        .map(|m| ArtRecord::parse(&m.art_json))
        .unwrap_or_default();
    let has = |kind: &str| {
        local_art(state, &row.id, kind).is_some()
            || downloaded_art(state, &row.id, &rec, kind).is_some()
    };
    let art = GameArt {
        cover: has("cover"),
        hero: has("hero"),
        logo: has("logo"),
        header: has("header"),
        screenshots: rec.screenshots.clone(),
    };
    let meta = match &md {
        Some(m) => merge_meta(&plume_meta, m),
        None => plume_meta.clone(),
    };
    let title = effective_title(&row.title, &plume_meta, md.as_ref());
    let save_paths = effective_set(&plume_meta, srow, detected);
    Ok(GameInfo {
        id: row.id,
        title,
        version: row.version,
        total_size: row.total_size.max(0) as u64,
        file_count: row.file_count.max(0) as u64,
        manifest_hash: row.manifest_hash,
        has_cover: art.cover,
        platforms: plume_meta
            .platforms()
            .into_iter()
            .map(|p| p.as_str().to_string())
            .collect(),
        meta,
        latest_save: head,
        art,
        metadata: md,
        save_paths,
        launch_sources: Default::default(),
        source: Default::default(),
        updated_at: row.updated_at,
    })
}

/// All games, sorted by (effective) title.
pub async fn list(state: &AppState) -> anyhow::Result<Vec<GameInfo>> {
    let rows = db::list_games(state.db()).await?;
    let mut heads: HashMap<String, SaveRevision> = db::all_save_heads(state.db())
        .await?
        .into_iter()
        .map(|r| (r.game_id.clone(), r.into()))
        .collect();
    let ctx = load_ctx(state).await?;
    let empty = HashMap::new();
    let mut out = rows
        .into_iter()
        .map(|row| {
            let head = heads.remove(&row.id);
            let (m, s) = (ctx.metadata.get(&row.id), ctx.save_rows.get(&row.id));
            let d = ctx.detected.get(&row.id).unwrap_or(&empty);
            build(state, row, head, m, s, d)
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    out.sort_by_cached_key(|g| (g.title.to_lowercase(), g.id.clone()));
    Ok(out)
}

pub async fn get(state: &AppState, id: &str) -> anyhow::Result<Option<GameInfo>> {
    let Some(row) = db::get_game(state.db(), id).await? else {
        return Ok(None);
    };
    let head = db::save_head(state.db(), id).await?.map(Into::into);
    let m = db::get_metadata(state.db(), id).await?;
    let s = db::get_save_path_row(state.db(), id).await?;
    let d = detected_map(
        db::detected_for(state.db(), id)
            .await?
            .into_iter()
            .map(|(_, p, j)| (p, j)),
    );
    build(state, row, head, m.as_ref(), s.as_ref(), &d).map(Some)
}
