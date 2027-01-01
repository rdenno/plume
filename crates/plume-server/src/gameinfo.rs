//! Assembling `GameInfo`: stored game + metadata + art + effective save paths.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::Context;
use plume_core::achievements::AchievementSummary;
use plume_core::api::{GameArt, GameInfo, GameMetadata, SaveRevision, UnpackStatus, ART_KINDS};
use plume_core::meta::{GameMeta, META_DIR};
use plume_core::playtime::PlaytimeSummary;

use crate::db::{self, GameRow, MetaRow, SavePathRow};
use crate::enrich::ArtRecord;
use crate::launch::{self, LaunchRow, PinRow};
use crate::metadata::{effective_title, merge_meta};
use crate::savepaths::{decode, detected_map, effective_set};
use crate::unpack::{self, JobRow};
use crate::AppState;

const IMG_EXTS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];

/// A `.plume/<kind>.<ext>` file shipped with the game; always wins over downloaded art.
fn local_art(state: &AppState, id: &str, kind: &str) -> Option<PathBuf> {
    // `.plume/` next to the source in the library wins over one inside an unpacked tree.
    let dirs = [
        state.library_game_dir(id).join(META_DIR),
        state.config().unpack_dir().join(id).join(META_DIR),
    ];
    dirs.iter().find_map(|dir| {
        IMG_EXTS
            .iter()
            .map(|e| dir.join(format!("{kind}.{e}")))
            .find(|p| p.is_file())
    })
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
    // Art picked for the game wins over everything else.
    if let Some(p) = crate::art_choice::path(state, id, kind) {
        return Ok(Some(p));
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
    launch: HashMap<String, LaunchRow>,
    pins: HashMap<String, Vec<PinRow>>,
    jobs: HashMap<String, JobRow>,
    playtime: HashMap<String, PlaytimeSummary>,
    achievements: HashMap<String, AchievementSummary>,
    progress: HashMap<String, plume_core::api::AcquisitionProgress>,
    compat: HashMap<u64, plume_core::api::LinuxCompat>,
    aliases: HashMap<String, Vec<String>>,
    sizes: crate::sizes::Sizes,
    file_updates: HashMap<String, plume_core::api::FileUpdate>,
}

/// Per-game extras beyond metadata / save paths (launch detection, pins, unpack source).
#[derive(Default)]
struct Extra<'a> {
    launch: Option<&'a LaunchRow>,
    pins: &'a [PinRow],
    job: Option<&'a JobRow>,
    playtime: Option<PlaytimeSummary>,
    achievements: Option<AchievementSummary>,
    acquisition: Option<plume_core::api::AcquisitionProgress>,
    /// Ratings by Steam app id (the game's id is only known once its meta is merged).
    compat: Option<&'a HashMap<u64, plume_core::api::LinuxCompat>>,
    /// Old ids of save-only games this game took over.
    adopted_from: Vec<String>,
    /// Kept store sizes (for a save-only game's expected size).
    sizes: Option<&'a crate::sizes::Sizes>,
    /// Its last update from the dashboard.
    file_update: Option<plume_core::api::FileUpdate>,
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
    let launch = launch::all_launch_rows(pool)
        .await?
        .into_iter()
        .map(|r| (r.game_id.clone(), r))
        .collect();
    let mut pins: HashMap<String, Vec<PinRow>> = HashMap::new();
    for p in launch::all_pins(pool).await? {
        pins.entry(p.game_id.clone()).or_default().push(p);
    }
    let jobs = unpack::all_jobs(pool)
        .await?
        .into_iter()
        .map(|j| (j.slug.clone(), j))
        .collect();
    let now = chrono::Utc::now().timestamp();
    Ok(Ctx {
        metadata,
        save_rows,
        detected,
        launch,
        pins,
        jobs,
        playtime: crate::playtime::all_summaries(pool, now).await?,
        achievements: crate::achievements::all_summaries(pool).await?,
        progress: db::list_progress(pool, now).await?,
        compat: crate::compat::all(pool).await?,
        aliases: db::aliases(pool).await?,
        sizes: crate::sizes::all(pool).await?,
        file_updates: crate::updates::all_file_updates(pool, now).await?,
    })
}

fn build(
    state: &AppState,
    row: GameRow,
    head: Option<SaveRevision>,
    mrow: Option<&MetaRow>,
    srow: Option<&SavePathRow>,
    detected: &HashMap<String, Vec<String>>,
    extra: Extra<'_>,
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
        crate::art_choice::path(state, &row.id, kind).is_some()
            || local_art(state, &row.id, kind).is_some()
            || downloaded_art(state, &row.id, &rec, kind).is_some()
    };
    let fetched_ms = mrow.map_or(0, |m| m.fetched_at.max(0) * 1000);
    let art = GameArt {
        cover: has("cover"),
        hero: has("hero"),
        logo: has("logo"),
        header: has("header"),
        screenshots: rec.screenshots.clone(),
        rev: crate::art_choice::rev(state, &row.id).max(fetched_ms),
    };
    let mut meta = match &md {
        Some(m) => merge_meta(&plume_meta, m),
        None => plume_meta.clone(),
    };
    // Effective launch targets: plume.toml, then pinned, then detected.
    let (launch_cfg, launch_sources) =
        launch::effective_launch(&plume_meta, extra.pins, extra.launch);
    meta.launch = launch_cfg;
    // Ids learned from the files (steam_appid.txt) fill gaps.
    if meta.steam_appid.is_none() {
        meta.steam_appid = extra.launch.and_then(|l| l.steam_appid).map(|v| v as u64);
    }
    let title = effective_title(&row.title, &plume_meta, md.as_ref());
    let save_paths = effective_set(&plume_meta, srow, detected);
    let linux_compat = meta
        .steam_appid
        .and_then(|id| extra.compat.and_then(|m| m.get(&id)).cloned());
    let mut source = extra.job.map(JobRow::to_source).unwrap_or_default();
    if source.status == UnpackStatus::Unpacking {
        source.progress = state.unpack().progress(&row.id);
    }
    let expected_size = row
        .save_only
        .then(|| extra.sizes?.get(meta.steam_appid, None))
        .flatten();
    Ok(GameInfo {
        id: row.id,
        title,
        version: row.version,
        total_size: row.total_size.max(0) as u64,
        file_count: row.file_count.max(0) as u64,
        manifest_hash: row.manifest_hash,
        has_cover: art.cover,
        platforms: meta
            .platforms()
            .into_iter()
            .map(|p| p.as_str().to_string())
            .collect(),
        meta,
        latest_save: head,
        art,
        metadata: md,
        save_paths,
        launch_sources,
        source,
        playtime: extra.playtime.unwrap_or_default(),
        achievements: extra.achievements.unwrap_or_default(),
        acquisition: extra.acquisition,
        linux_compat,
        save_only: row.save_only,
        adopted_from: extra.adopted_from,
        expected_size,
        file_update: extra.file_update,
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
    let mut ctx = load_ctx(state).await?;
    let empty = HashMap::new();
    let mut out = rows
        .into_iter()
        .map(|row| {
            let head = heads.remove(&row.id);
            let (m, s) = (ctx.metadata.get(&row.id), ctx.save_rows.get(&row.id));
            let d = ctx.detected.get(&row.id).unwrap_or(&empty);
            let extra = Extra {
                launch: ctx.launch.get(&row.id),
                pins: ctx.pins.get(&row.id).map(Vec::as_slice).unwrap_or(&[]),
                job: ctx.jobs.get(&row.id),
                playtime: ctx.playtime.remove(&row.id),
                achievements: ctx.achievements.remove(&row.id),
                acquisition: ctx.progress.remove(&db::progress_target_game(&row.id)),
                compat: Some(&ctx.compat),
                adopted_from: ctx.aliases.remove(&row.id).unwrap_or_default(),
                sizes: Some(&ctx.sizes),
                file_update: ctx.file_updates.remove(&row.id),
            };
            build(state, row, head, m, s, d, extra)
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
    let lrow = launch::get_launch_row(state.db(), id).await?;
    let pins = launch::pins_for(state.db(), id).await?;
    let job = unpack::get_job(state.db(), id).await?;
    let now = chrono::Utc::now().timestamp();
    let compat = crate::compat::all(state.db()).await?;
    let sizes = crate::sizes::all(state.db()).await?;
    let extra = Extra {
        launch: lrow.as_ref(),
        pins: &pins,
        job: job.as_ref(),
        playtime: Some(crate::playtime::summary(state.db(), id, now).await?),
        achievements: Some(crate::achievements::summary(state.db(), id).await?),
        acquisition: db::get_progress(state.db(), &db::progress_target_game(id), now).await?,
        compat: Some(&compat),
        adopted_from: db::aliases(state.db())
            .await?
            .remove(id)
            .unwrap_or_default(),
        sizes: Some(&sizes),
        file_update: crate::updates::file_update(state.db(), id, now).await?,
    };
    build(state, row, head, m.as_ref(), s.as_ref(), &d, extra).map(Some)
}
