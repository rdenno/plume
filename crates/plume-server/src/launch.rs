//! Launch target integration (`docs/CONTRACTS.md` §5.2): runs
//! [`plume_core::launch_detect`] during scans and Ludusavi reloads, stores the result, and
//! resolves the effective launch config per platform: `plume.toml` → pinned → detected.

use std::collections::{BTreeMap, HashMap};

use plume_core::api::{GameMetadata, LaunchCandidate, LaunchSource, LaunchSources};
use plume_core::launch_detect::{detect_launch, DetectInput, DetectedLaunch, LudusaviLaunch};
use plume_core::manifest::FileEntry;
use plume_core::meta::{GameMeta, LaunchConfig, LaunchTarget, Platform};
use sqlx::{FromRow, SqlitePool};

use crate::ludusavi::{LudusaviIndex, MatchQuery};
use crate::AppState;

pub const PLATFORMS: [Platform; 3] = [Platform::Windows, Platform::Linux, Platform::Macos];

#[derive(Debug, Clone, Default, FromRow)]
pub struct LaunchRow {
    pub game_id: String,
    pub launch_json: String,
    pub sources_json: String,
    pub candidates_json: String,
    pub gog_id: Option<i64>,
    pub steam_appid: Option<i64>,
    pub ludusavi_name: Option<String>,
    pub detected_at: i64,
}

#[derive(Debug, Clone, FromRow)]
pub struct PinRow {
    pub game_id: String,
    pub platform: String,
    pub exe: String,
    pub args_json: String,
    pub working_dir: Option<String>,
}

const LAUNCH_COLS: &str =
    "game_id, launch_json, sources_json, candidates_json, gog_id, steam_appid, ludusavi_name, detected_at";
const PIN_COLS: &str = "game_id, platform, exe, args_json, working_dir";

impl LaunchRow {
    pub fn candidates(&self) -> Vec<LaunchCandidate> {
        serde_json::from_str(&self.candidates_json).unwrap_or_default()
    }
}

pub async fn get_launch_row(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<LaunchRow>> {
    sqlx::query_as(&format!(
        "SELECT {LAUNCH_COLS} FROM game_launch WHERE game_id = ?"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn all_launch_rows(pool: &SqlitePool) -> sqlx::Result<Vec<LaunchRow>> {
    sqlx::query_as(&format!("SELECT {LAUNCH_COLS} FROM game_launch"))
        .fetch_all(pool)
        .await
}

pub async fn pins_for(pool: &SqlitePool, id: &str) -> sqlx::Result<Vec<PinRow>> {
    sqlx::query_as(&format!(
        "SELECT {PIN_COLS} FROM launch_pins WHERE game_id = ?"
    ))
    .bind(id)
    .fetch_all(pool)
    .await
}

pub async fn all_pins(pool: &SqlitePool) -> sqlx::Result<Vec<PinRow>> {
    sqlx::query_as(&format!("SELECT {PIN_COLS} FROM launch_pins"))
        .fetch_all(pool)
        .await
}

pub async fn put_pin(pool: &SqlitePool, p: &PinRow) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO launch_pins (game_id, platform, exe, args_json, working_dir, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT(game_id, platform) DO UPDATE SET \
         exe = excluded.exe, args_json = excluded.args_json, \
         working_dir = excluded.working_dir, updated_at = excluded.updated_at",
    )
    .bind(&p.game_id)
    .bind(&p.platform)
    .bind(&p.exe)
    .bind(&p.args_json)
    .bind(&p.working_dir)
    .bind(chrono::Utc::now().timestamp())
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn delete_pin(pool: &SqlitePool, id: &str, platform: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM launch_pins WHERE game_id = ? AND platform = ?")
        .bind(id)
        .bind(platform)
        .execute(pool)
        .await?;
    Ok(())
}

fn set_target(cfg: &mut LaunchConfig, p: Platform, t: Option<LaunchTarget>) {
    match p {
        Platform::Windows => cfg.windows = t,
        Platform::Linux => cfg.linux = t,
        Platform::Macos => cfg.macos = t,
    }
}

fn set_source(s: &mut LaunchSources, p: Platform, v: LaunchSource) {
    match p {
        Platform::Windows => s.windows = v,
        Platform::Linux => s.linux = v,
        Platform::Macos => s.macos = v,
    }
}

fn get_source(s: &LaunchSources, p: Platform) -> LaunchSource {
    match p {
        Platform::Windows => s.windows,
        Platform::Linux => s.linux,
        Platform::Macos => s.macos,
    }
}

fn get_target(c: &LaunchConfig, p: Platform) -> Option<&LaunchTarget> {
    match p {
        Platform::Windows => c.windows.as_ref(),
        Platform::Linux => c.linux.as_ref(),
        Platform::Macos => c.macos.as_ref(),
    }
}

/// Effective launch config per platform: `plume.toml` first, then a pinned choice, then the
/// detected target. Also reports where each came from.
pub fn effective_launch(
    meta: &GameMeta,
    pins: &[PinRow],
    detected: Option<&LaunchRow>,
) -> (LaunchConfig, LaunchSources) {
    let det_cfg: LaunchConfig = detected
        .and_then(|r| serde_json::from_str(&r.launch_json).ok())
        .unwrap_or_default();
    let det_src: LaunchSources = detected
        .and_then(|r| serde_json::from_str(&r.sources_json).ok())
        .unwrap_or_default();
    let mut cfg = LaunchConfig::default();
    let mut src = LaunchSources::default();
    for p in PLATFORMS {
        if let Some(t) = meta.launch_target(p) {
            set_target(&mut cfg, p, Some(t.clone()));
            set_source(&mut src, p, LaunchSource::Manifest);
        } else if let Some(pin) = pins.iter().find(|r| r.platform == p.as_str()) {
            let t = LaunchTarget {
                exe: pin.exe.clone(),
                args: serde_json::from_str(&pin.args_json).unwrap_or_default(),
                working_dir: pin.working_dir.clone(),
                env: BTreeMap::new(),
            };
            set_target(&mut cfg, p, Some(t));
            set_source(&mut src, p, LaunchSource::Pinned);
        } else if let Some(t) = get_target(&det_cfg, p) {
            set_target(&mut cfg, p, Some(t.clone()));
            let s = match get_source(&det_src, p) {
                LaunchSource::None => LaunchSource::Detected,
                s => s,
            };
            set_source(&mut src, p, s);
        }
    }
    (cfg, src)
}

/// Ludusavi `launch` entries for a game (`None` when no entry matches).
fn ludusavi_launch(
    idx: &LudusaviIndex,
    id: &str,
    title: &str,
    meta: &GameMeta,
    md: Option<&GameMetadata>,
    learned_steam: Option<u64>,
) -> (Vec<LudusaviLaunch>, Option<String>) {
    let mut titles: Vec<&str> = Vec::new();
    if let Some(t) = meta.title.as_deref().filter(|t| !t.trim().is_empty()) {
        titles.push(t);
    }
    if let Some(m) = md {
        titles.push(&m.title);
    }
    titles.push(title);
    let q = MatchQuery {
        ludusavi_name: meta.saves.ludusavi.as_deref(),
        steam_appid: meta
            .steam_appid
            .or(md.and_then(|m| m.steam_appid))
            .or(learned_steam),
        titles,
        slug: id,
    };
    match idx.find_any(&q) {
        Some((e, _)) if !e.launch.is_empty() => (e.launch.clone(), Some(e.name.clone())),
        _ => (Vec::new(), None),
    }
}

#[derive(FromRow)]
struct DetectInputRow {
    id: String,
    title: String,
    meta_json: String,
    metadata_json: Option<String>,
    learned_steam: Option<i64>,
}

#[derive(FromRow)]
struct FileRow {
    path: String,
    size: i64,
    executable: bool,
}

impl AppState {
    /// Detect launch targets for `ids` (plus any game that has never been analysed).
    /// `None` = every game. Skips games that are not unpacked yet.
    pub async fn detect_launch_for(&self, ids: Option<&[String]>) -> anyhow::Result<()> {
        let pool = self.db();
        let rows: Vec<DetectInputRow> = sqlx::query_as(
            "SELECT g.id, g.title, g.meta_json, m.metadata_json, l.steam_appid AS learned_steam \
             FROM games g LEFT JOIN game_metadata m ON m.game_id = g.id \
             LEFT JOIN game_launch l ON l.game_id = g.id \
             WHERE g.file_count > 0 AND (? OR g.id IN (SELECT value FROM json_each(?)) \
                   OR l.game_id IS NULL) \
             ORDER BY g.id",
        )
        .bind(ids.is_none())
        .bind(serde_json::to_string(&ids.unwrap_or(&[]))?)
        .fetch_all(pool)
        .await?;
        let idx = self.ludusavi_index();
        for r in rows {
            if let Err(e) = self.detect_one(r, idx.as_deref()).await {
                tracing::warn!(error = %format!("{e:#}"), "launch detection failed");
            }
        }
        Ok(())
    }

    async fn detect_one(
        &self,
        r: DetectInputRow,
        idx: Option<&LudusaviIndex>,
    ) -> anyhow::Result<()> {
        let pool = self.db();
        let meta: GameMeta = serde_json::from_str(&r.meta_json).unwrap_or_default();
        let md: Option<GameMetadata> = r
            .metadata_json
            .as_deref()
            .and_then(|j| serde_json::from_str(j).ok());
        let files: Vec<FileEntry> = sqlx::query_as::<_, FileRow>(
            "SELECT path, size, executable FROM game_files WHERE game_id = ? ORDER BY path",
        )
        .bind(&r.id)
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(|f| FileEntry {
            path: f.path,
            size: f.size.max(0) as u64,
            sha256: String::new(),
            executable: f.executable,
        })
        .collect();
        let root = self.game_root(&r.id).await?;
        let learned = r.learned_steam.map(|v| v as u64);
        let id = r.id.clone();
        let title = r.title.clone();
        let (lud_name, detected) = {
            let (lud, name) = match idx {
                Some(i) => ludusavi_launch(i, &id, &title, &meta, md.as_ref(), learned),
                None => (Vec::new(), None),
            };
            let detect = |lud: Vec<LudusaviLaunch>,
                          files: Vec<FileEntry>,
                          root: std::path::PathBuf,
                          id: String,
                          title: String| {
                tokio::task::spawn_blocking(move || {
                    detect_launch(&DetectInput {
                        root: &root,
                        files: &files,
                        title: &title,
                        slug: &id,
                        ludusavi: &lud,
                    })
                })
            };
            let d = detect(
                lud.clone(),
                files.clone(),
                root.clone(),
                id.clone(),
                title.clone(),
            )
            .await?;
            // A Steam id read from `steam_appid.txt` can unlock a Ludusavi entry.
            match (idx, d.steam_appid) {
                (Some(i), Some(sid)) if learned != Some(sid) => {
                    let (lud2, name2) =
                        ludusavi_launch(i, &id, &title, &meta, md.as_ref(), Some(sid));
                    if lud2 != lud {
                        let d2 = detect(lud2.clone(), files, root, id.clone(), title).await?;
                        (name2, d2)
                    } else {
                        (name, d)
                    }
                }
                _ => (name, d),
            }
        };
        self.store_detected(&r.id, lud_name, detected, learned)
            .await
    }

    async fn store_detected(
        &self,
        id: &str,
        ludusavi_name: Option<String>,
        d: DetectedLaunch,
        old_steam: Option<u64>,
    ) -> anyhow::Result<()> {
        let pool = self.db();
        sqlx::query(
            "INSERT INTO game_launch (game_id, launch_json, sources_json, candidates_json, \
             gog_id, steam_appid, ludusavi_name, detected_at, achievement_sdk, achievements_json) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(game_id) DO UPDATE SET launch_json = excluded.launch_json, \
             sources_json = excluded.sources_json, candidates_json = excluded.candidates_json, \
             gog_id = excluded.gog_id, steam_appid = excluded.steam_appid, \
             ludusavi_name = excluded.ludusavi_name, detected_at = excluded.detected_at, \
             achievement_sdk = excluded.achievement_sdk, \
             achievements_json = excluded.achievements_json",
        )
        .bind(id)
        .bind(serde_json::to_string(&d.launch)?)
        .bind(serde_json::to_string(&d.sources)?)
        .bind(serde_json::to_string(&d.candidates)?)
        .bind(d.gog_id.map(|v| v as i64))
        .bind(d.steam_appid.map(|v| v as i64))
        .bind(ludusavi_name)
        .bind(chrono::Utc::now().timestamp())
        .bind(d.achievements.sdk.as_str())
        .bind(serde_json::to_string(&d.achievements)?)
        .execute(pool)
        .await?;
        if let Err(e) = self.refresh_achievement_schema(id, &d.achievements).await {
            tracing::warn!(game = id, error = %format!("{e:#}"), "reading achievement definitions failed");
        }
        if d.achievements.sdk.capturable() {
            self.rarity_wake().notify_one();
        }
        if d.steam_appid.is_some() && d.steam_appid != old_steam {
            // A learned Steam id improves metadata and Ludusavi (save path) matching.
            if let Err(e) = self.rematch_save_paths_for(id).await {
                tracing::warn!(game = id, error = %format!("{e:#}"), "re-matching save paths failed");
            }
            self.enqueue_metadata(id);
        }
        Ok(())
    }

    /// GOG product id read from `goggame-<id>.info`, per game.
    pub async fn learned_gog_ids(&self) -> anyhow::Result<HashMap<String, u64>> {
        let rows: Vec<(String, i64)> =
            sqlx::query_as("SELECT game_id, gog_id FROM game_launch WHERE gog_id IS NOT NULL")
                .fetch_all(self.db())
                .await?;
        Ok(rows.into_iter().map(|(g, v)| (g, v as u64)).collect())
    }
}

/// Learned Steam app id (from `steam_appid.txt`), if any.
pub async fn learned_steam_appid(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<u64>> {
    let v: Option<Option<i64>> =
        sqlx::query_scalar("SELECT steam_appid FROM game_launch WHERE game_id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    Ok(v.flatten().map(|v| v as u64))
}
