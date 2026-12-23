//! Achievements on the server: definitions (schemas), Steam rarity and merged progress.
//!
//! Schema sources, most trusted first (`docs/CONTRACTS.md` §6.3):
//! 1. `.plume/achievements.json` (+ `.plume/stats.json`) in the game's library folder, in the
//!    Goldberg `steam_settings` format ([`SchemaOrigin::Override`]);
//! 2. `steam_settings/achievements.json` inside the game files ([`SchemaOrigin::Library`]);
//! 3. definitions a client found in its install directory ([`SchemaOrigin::Client`]);
//! 4. names only, from Steam's public global percentages ([`SchemaOrigin::Steam`]), computed
//!    at read time and never stored.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use anyhow::Context;
use plume_core::achievements::{
    goldberg, merge_state, steam, AchievementSchema, AchievementSdk, AchievementState,
    AchievementSummary, AchievementUnlock, GameAchievements, SchemaOrigin, SdkDetection, StatValue,
};
use plume_core::meta::META_DIR;
use sqlx::{FromRow, SqlitePool};

use crate::AppState;

/// Pause between Steam requests of the rarity worker.
const RARITY_DELAY: Duration = Duration::from_millis(1500);
/// A failed fetch is retried after this long.
const RARITY_RETRY_SECS: i64 = 24 * 3600;

#[derive(FromRow)]
struct SchemaRow {
    game_id: String,
    origin: String,
    schema_json: String,
}

#[derive(FromRow)]
struct RarityRow {
    game_id: String,
    percentages_json: String,
}

fn decode_schema(r: &SchemaRow) -> Option<AchievementSchema> {
    let mut s: AchievementSchema = serde_json::from_str(&r.schema_json).ok()?;
    if let Some(o) = SchemaOrigin::parse(&r.origin) {
        s.origin = o;
    }
    Some(s)
}

async fn stored_schema(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<AchievementSchema>> {
    let row: Option<SchemaRow> = sqlx::query_as(
        "SELECT game_id, origin, schema_json FROM achievement_schemas WHERE game_id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.as_ref().and_then(decode_schema))
}

async fn rarity(pool: &SqlitePool, id: &str) -> sqlx::Result<Vec<(String, f32)>> {
    let j: Option<String> =
        sqlx::query_scalar("SELECT percentages_json FROM achievement_rarity WHERE game_id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    Ok(j.and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default())
}

async fn put_schema(pool: &SqlitePool, id: &str, schema: &AchievementSchema) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO achievement_schemas (game_id, origin, schema_json, total, updated_at) \
         VALUES (?, ?, ?, ?, ?) ON CONFLICT(game_id) DO UPDATE SET origin = excluded.origin, \
         schema_json = excluded.schema_json, total = excluded.total, \
         updated_at = excluded.updated_at",
    )
    .bind(id)
    .bind(schema.origin.as_str())
    .bind(serde_json::to_string(schema).unwrap_or_else(|_| "{}".into()))
    .bind(schema.achievements.len() as i64)
    .bind(chrono::Utc::now().timestamp())
    .execute(pool)
    .await?;
    Ok(())
}

/// The schema to serve: stored definitions with Steam rarity applied, else a names-only schema
/// from Steam's percentages.
/// `rarity_due` row: game, SDK, learned app id, fetched app id, fetched at, error, schema origin.
type RarityDueRow = (
    String,
    String,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<String>,
    Option<String>,
);

/// The SDK to report: a game whose files on the server show no usable SDK, but whose
/// definitions a client found in its install, uses a Goldberg-style setup on that client.
fn reported_sdk(det: &SdkDetection, schema: Option<&AchievementSchema>) -> AchievementSdk {
    if !det.sdk.capturable() && schema.is_some_and(|s| s.origin == SchemaOrigin::Client) {
        AchievementSdk::Goldberg
    } else {
        det.sdk
    }
}

fn effective(
    stored: Option<AchievementSchema>,
    pct: &[(String, f32)],
) -> Option<AchievementSchema> {
    match stored {
        Some(mut s) => {
            steam::apply_percentages(&mut s, pct);
            Some(s)
        }
        None if !pct.is_empty() => Some(steam::guessed_schema(pct)),
        None => None,
    }
}

/// Achievement SDK detection result stored by launch detection.
pub async fn sdk_detection(pool: &SqlitePool, id: &str) -> sqlx::Result<SdkDetection> {
    let j: Option<String> =
        sqlx::query_scalar("SELECT achievements_json FROM game_launch WHERE game_id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    Ok(j.and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default())
}

async fn load_state(pool: &SqlitePool, id: &str) -> sqlx::Result<AchievementState> {
    let unlocks: Vec<(String, i64)> = sqlx::query_as(
        "SELECT key, unlocked_at FROM achievement_unlocks WHERE game_id = ? ORDER BY key",
    )
    .bind(id)
    .fetch_all(pool)
    .await?;
    let stats: Vec<(String, f64, i64)> = sqlx::query_as(
        "SELECT key, value, updated_at FROM game_stats WHERE game_id = ? ORDER BY key",
    )
    .bind(id)
    .fetch_all(pool)
    .await?;
    Ok(AchievementState {
        unlocks: unlocks
            .into_iter()
            .map(|(key, unlocked_at)| AchievementUnlock { key, unlocked_at })
            .collect(),
        stats: stats
            .into_iter()
            .map(|(key, value, updated_at)| StatValue {
                key,
                value,
                updated_at,
            })
            .collect(),
    })
}

/// `GET /games/{id}/achievements`.
pub async fn game_achievements(pool: &SqlitePool, id: &str) -> sqlx::Result<GameAchievements> {
    let det = sdk_detection(pool, id).await?;
    let schema = effective(stored_schema(pool, id).await?, &rarity(pool, id).await?);
    Ok(GameAchievements {
        sdk: reported_sdk(&det, schema.as_ref()),
        schema,
        state: load_state(pool, id).await?,
    })
}

/// Result of merging a client's progress.
pub struct Merged {
    pub game: GameAchievements,
    /// Keys unlocked for the first time by this sync.
    pub newly_unlocked: Vec<String>,
}

/// Merge a client's progress (and maybe its schema) into the stored state.
pub async fn merge_sync(
    pool: &SqlitePool,
    id: &str,
    incoming: &AchievementState,
    client_schema: Option<AchievementSchema>,
    device_id: Option<&str>,
) -> sqlx::Result<Merged> {
    let mut stored = stored_schema(pool, id).await?;
    if let Some(mut cs) = client_schema.filter(|s| !s.is_empty()) {
        // Client definitions only replace other client definitions (or nothing).
        if stored
            .as_ref()
            .is_none_or(|s| s.origin == SchemaOrigin::Client)
        {
            cs.origin = SchemaOrigin::Client;
            if stored.as_ref() != Some(&cs) {
                put_schema(pool, id, &cs).await?;
            }
            stored = Some(cs);
        }
    }
    let current = load_state(pool, id).await?;
    let merged = merge_state(&current, incoming, stored.as_ref());
    let now = chrono::Utc::now().timestamp();
    let mut tx = pool.begin().await?;
    let mut newly = Vec::new();
    for u in &merged.unlocks {
        match current.unlock(&u.key) {
            Some(c) if c.unlocked_at == u.unlocked_at => continue,
            Some(_) => {}
            None => newly.push(u.key.clone()),
        }
        sqlx::query(
            "INSERT INTO achievement_unlocks (game_id, key, unlocked_at, device_id, received_at) \
             VALUES (?, ?, ?, ?, ?) ON CONFLICT(game_id, key) DO UPDATE SET \
             unlocked_at = excluded.unlocked_at",
        )
        .bind(id)
        .bind(&u.key)
        .bind(u.unlocked_at)
        .bind(device_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    for s in &merged.stats {
        let same = current
            .stats
            .iter()
            .any(|c| c.key == s.key && c.value == s.value && c.updated_at == s.updated_at);
        if same {
            continue;
        }
        sqlx::query(
            "INSERT INTO game_stats (game_id, key, value, updated_at) VALUES (?, ?, ?, ?) \
             ON CONFLICT(game_id, key) DO UPDATE SET value = excluded.value, \
             updated_at = excluded.updated_at",
        )
        .bind(id)
        .bind(&s.key)
        .bind(s.value)
        .bind(s.updated_at)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    let det = sdk_detection(pool, id).await?;
    let schema = effective(stored, &rarity(pool, id).await?);
    Ok(Merged {
        game: GameAchievements {
            sdk: reported_sdk(&det, schema.as_ref()),
            schema,
            state: merged,
        },
        newly_unlocked: newly,
    })
}

/// Achievement summaries of every game (for game lists).
pub async fn all_summaries(pool: &SqlitePool) -> sqlx::Result<HashMap<String, AchievementSummary>> {
    let dets: Vec<(String, String)> =
        sqlx::query_as("SELECT game_id, achievements_json FROM game_launch")
            .fetch_all(pool)
            .await?;
    let schemas: Vec<SchemaRow> =
        sqlx::query_as("SELECT game_id, origin, schema_json FROM achievement_schemas")
            .fetch_all(pool)
            .await?;
    let rarities: Vec<RarityRow> =
        sqlx::query_as("SELECT game_id, percentages_json FROM achievement_rarity WHERE total > 0")
            .fetch_all(pool)
            .await?;
    let unlocks: Vec<(String, String, i64)> =
        sqlx::query_as("SELECT game_id, key, unlocked_at FROM achievement_unlocks")
            .fetch_all(pool)
            .await?;
    let mut schema_map: HashMap<String, AchievementSchema> = schemas
        .iter()
        .filter_map(|r| Some((r.game_id.clone(), decode_schema(r)?)))
        .collect();
    let mut pct_map: HashMap<String, Vec<(String, f32)>> = rarities
        .into_iter()
        .filter_map(|r| Some((r.game_id, serde_json::from_str(&r.percentages_json).ok()?)))
        .collect();
    let mut states: HashMap<String, AchievementState> = HashMap::new();
    for (g, key, t) in unlocks {
        states
            .entry(g)
            .or_default()
            .unlocks
            .push(AchievementUnlock {
                key,
                unlocked_at: t,
            });
    }
    let mut out = HashMap::new();
    for (g, j) in dets {
        let det: SdkDetection = serde_json::from_str(&j).unwrap_or_default();
        let schema = effective(
            schema_map.remove(&g),
            &pct_map.remove(&g).unwrap_or_default(),
        );
        let state = states.remove(&g).unwrap_or_default();
        let sdk = reported_sdk(&det, schema.as_ref());
        out.insert(g, AchievementSummary::new(sdk, schema.as_ref(), &state));
    }
    Ok(out)
}

pub async fn summary(pool: &SqlitePool, id: &str) -> sqlx::Result<AchievementSummary> {
    let g = game_achievements(pool, id).await?;
    Ok(AchievementSummary::new(g.sdk, g.schema.as_ref(), &g.state))
}

/// Read an override or library schema from disk. Blocking.
fn read_library_schema(
    meta_dirs: &[std::path::PathBuf],
    root: &Path,
    det: &SdkDetection,
) -> Option<AchievementSchema> {
    for dir in meta_dirs {
        let path = dir.join("achievements.json");
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        match goldberg::parse_definitions(&bytes, META_DIR) {
            Ok(achievements) => {
                let stats = std::fs::read(dir.join("stats.json"))
                    .map(|b| goldberg::parse_stat_definitions(&b))
                    .unwrap_or_default();
                return Some(AchievementSchema {
                    origin: SchemaOrigin::Override,
                    achievements,
                    stats,
                });
            }
            Err(e) => tracing::warn!(path = %path.display(), "ignoring achievement override: {e}"),
        }
    }
    for dir in &det.goldberg_dirs {
        let settings = if dir.is_empty() {
            "steam_settings".to_string()
        } else {
            format!("{dir}/steam_settings")
        };
        let Ok(bytes) = std::fs::read(root.join(&settings).join("achievements.json")) else {
            continue;
        };
        let Ok(achievements) = goldberg::parse_definitions(&bytes, &settings) else {
            continue;
        };
        let stats = ["stats.json", "stats.txt"]
            .iter()
            .find_map(|f| std::fs::read(root.join(&settings).join(f)).ok())
            .map(|b| goldberg::parse_stat_definitions(&b))
            .unwrap_or_default();
        return Some(AchievementSchema {
            origin: SchemaOrigin::Library,
            achievements,
            stats,
        });
    }
    None
}

impl AppState {
    /// `.plume/` directories of a game, most specific first.
    fn meta_dirs(&self, id: &str) -> Vec<std::path::PathBuf> {
        vec![
            self.library_game_dir(id).join(META_DIR),
            self.config().unpack_dir().join(id).join(META_DIR),
        ]
    }

    /// Re-read the library schema of a game after launch detection (or an override change).
    pub(crate) async fn refresh_achievement_schema(
        &self,
        id: &str,
        det: &SdkDetection,
    ) -> anyhow::Result<()> {
        let root = self.game_root(id).await?;
        let dirs = self.meta_dirs(id);
        let det2 = det.clone();
        let found = tokio::task::spawn_blocking(move || read_library_schema(&dirs, &root, &det2))
            .await
            .context("schema task")?;
        let stored = stored_schema(self.db(), id).await?;
        match found {
            Some(s) if stored.as_ref() != Some(&s) => put_schema(self.db(), id, &s).await?,
            Some(_) => {}
            None => {
                // The library file is gone: forget library definitions, keep client ones.
                if stored
                    .as_ref()
                    .is_some_and(|s| s.origin != SchemaOrigin::Client)
                {
                    sqlx::query("DELETE FROM achievement_schemas WHERE game_id = ?")
                        .bind(id)
                        .execute(self.db())
                        .await?;
                }
            }
        }
        Ok(())
    }

    /// Pick up added, edited or removed `.plume/achievements.json` overrides (they are not
    /// part of the game files, so a scan does not see them as a change). Cheap: one `stat`
    /// per game, and a re-read only where an override exists or existed.
    pub(crate) async fn refresh_override_schemas(&self) -> anyhow::Result<()> {
        let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM games")
            .fetch_all(self.db())
            .await?;
        let had: Vec<String> =
            sqlx::query_scalar("SELECT game_id FROM achievement_schemas WHERE origin = 'override'")
                .fetch_all(self.db())
                .await?;
        for id in ids {
            let exists = self
                .meta_dirs(&id)
                .iter()
                .any(|d| d.join("achievements.json").is_file());
            if !exists && !had.contains(&id) {
                continue;
            }
            let det = sdk_detection(self.db(), &id).await?;
            if let Err(e) = self.refresh_achievement_schema(&id, &det).await {
                tracing::warn!(game = %id, error = %format!("{e:#}"), "reading achievement override failed");
            }
        }
        Ok(())
    }

    /// Path to serve for an achievement icon: `.plume/…` from the library folder, anything
    /// else from the game files. URLs are returned as `Err(url)` for a redirect. A locked icon
    /// that is missing falls back to the unlocked one.
    pub(crate) async fn achievement_icon(
        &self,
        id: &str,
        key: &str,
        locked: bool,
    ) -> anyhow::Result<Option<Result<std::path::PathBuf, String>>> {
        let Some(schema) = stored_schema(self.db(), id).await? else {
            return Ok(None);
        };
        let Some(def) = schema.achievement(key) else {
            return Ok(None);
        };
        let root = self.game_root(id).await?;
        let candidates = if locked {
            [def.icon_locked.as_ref(), def.icon.as_ref()]
        } else {
            [def.icon.as_ref(), None]
        };
        let found = candidates
            .into_iter()
            .flatten()
            .find_map(|icon| self.icon_location(id, &root, icon));
        Ok(found)
    }

    /// Where an icon named by a schema is: a file of the game or its `.plume` folder, a URL
    /// (`Err`), or nowhere (a path that is unsafe, or names a file the game does not have).
    fn icon_location(
        &self,
        id: &str,
        root: &Path,
        icon: &str,
    ) -> Option<Result<std::path::PathBuf, String>> {
        if icon.starts_with("http://") || icon.starts_with("https://") {
            return Some(Err(icon.to_string()));
        }
        if icon.split('/').any(|s| s == ".." || s.is_empty()) {
            return None;
        }
        if let Some(rest) = icon.strip_prefix(&format!("{META_DIR}/")) {
            return self
                .meta_dirs(id)
                .into_iter()
                .map(|d| d.join(rest))
                .find(|p| p.is_file())
                .map(Ok);
        }
        let path = root.join(icon);
        path.is_file().then_some(Ok(path))
    }

    /// Leave out icons the game's files on the server do not have, so clients do not ask for them. Some
    /// releases ship an emulator config that names icon images but not the images, and every
    /// such request would be a 404 (a burst of them reads as a scan to intrusion filters).
    pub(crate) async fn without_missing_icons(
        &self,
        id: &str,
        mut game: GameAchievements,
    ) -> anyhow::Result<GameAchievements> {
        let Some(schema) = game.schema.as_mut() else {
            return Ok(game);
        };
        // Only paths into the server's files can be checked here. A client's uploaded
        // definitions name files of its own install, which it reads when the server has none.
        if !matches!(
            schema.origin,
            SchemaOrigin::Library | SchemaOrigin::Override
        ) {
            return Ok(game);
        }
        let root = self.game_root(id).await?;
        for def in &mut schema.achievements {
            for icon in [&mut def.icon, &mut def.icon_locked] {
                if icon
                    .as_deref()
                    .is_some_and(|i| self.icon_location(id, &root, i).is_none())
                {
                    *icon = None;
                }
            }
        }
        Ok(game)
    }

    fn steam_api_base(&self) -> String {
        self.config()
            .achievements
            .steam_api_base_url
            .clone()
            .unwrap_or_else(|| "https://api.steampowered.com".into())
            .trim_end_matches('/')
            .to_string()
    }

    /// Games whose Steam percentages should be (re)fetched: a Steam app id, an SDK Plume can
    /// capture, and no fresh result.
    async fn rarity_due(&self) -> anyhow::Result<Vec<(String, i64)>> {
        let now = chrono::Utc::now().timestamp();
        let fresh = now - self.config().achievements.refresh_days.max(1) as i64 * 86400;
        let rows: Vec<RarityDueRow> = sqlx::query_as(
            "SELECT g.id, l.achievement_sdk, l.steam_appid, r.steam_appid, r.fetched_at, \
                 r.error, s.origin FROM games g JOIN game_launch l ON l.game_id = g.id \
                 LEFT JOIN achievement_rarity r ON r.game_id = g.id \
                 LEFT JOIN achievement_schemas s ON s.game_id = g.id",
        )
        .fetch_all(self.db())
        .await?;
        let metas: HashMap<String, String> =
            sqlx::query_as::<_, (String, String)>("SELECT id, meta_json FROM games")
                .fetch_all(self.db())
                .await?
                .into_iter()
                .collect();
        let md: HashMap<String, Option<String>> = sqlx::query_as::<_, (String, Option<String>)>(
            "SELECT game_id, metadata_json FROM game_metadata",
        )
        .fetch_all(self.db())
        .await?
        .into_iter()
        .collect();
        let mut out = Vec::new();
        for (id, sdk, learned, fetched_appid, fetched_at, error, origin) in rows {
            // A client-found setup counts too (see `reported_sdk`).
            let client_schema = origin.as_deref() == Some(SchemaOrigin::Client.as_str());
            if !AchievementSdk::parse(&sdk).capturable() && !client_schema {
                continue;
            }
            let meta_appid = metas
                .get(&id)
                .and_then(|j| serde_json::from_str::<plume_core::meta::GameMeta>(j).ok())
                .and_then(|m| m.steam_appid);
            let md_appid = md
                .get(&id)
                .and_then(|j| j.as_deref())
                .and_then(|j| serde_json::from_str::<plume_core::api::GameMetadata>(j).ok())
                .and_then(|m| m.steam_appid);
            let Some(appid) = meta_appid
                .or(learned.map(|v| v as u64))
                .or(md_appid)
                .map(|v| v as i64)
            else {
                continue;
            };
            let due = match (fetched_appid, fetched_at) {
                (Some(a), Some(t)) if a == appid => {
                    let limit = if error.is_some() {
                        now - RARITY_RETRY_SECS
                    } else {
                        fresh
                    };
                    t < limit
                }
                _ => true,
            };
            if due {
                out.push((id, appid));
            }
        }
        Ok(out)
    }

    async fn fetch_rarity(&self, id: &str, appid: i64) -> anyhow::Result<()> {
        let url = format!(
            "{}/ISteamUserStats/GetGlobalAchievementPercentagesForApp/v2/?gameid={appid}",
            self.steam_api_base()
        );
        let res = async {
            let r = self
                .http()
                .get(&url)
                .timeout(Duration::from_secs(20))
                .send()
                .await?;
            let status = r.status();
            let body = r.bytes().await?;
            if !status.is_success() {
                anyhow::bail!("HTTP {status}");
            }
            steam::parse_global_percentages(&body).map_err(anyhow::Error::msg)
        }
        .await;
        let now = chrono::Utc::now().timestamp();
        let (json, total, err) = match &res {
            Ok(p) => (serde_json::to_string(p)?, p.len() as i64, None),
            // A game without achievements answers 403/empty: remember that, retry later.
            Err(e) => ("[]".to_string(), 0, Some(format!("{e:#}"))),
        };
        sqlx::query(
            "INSERT INTO achievement_rarity (game_id, steam_appid, percentages_json, total, \
             fetched_at, error) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT(game_id) DO UPDATE SET \
             steam_appid = excluded.steam_appid, \
             percentages_json = CASE WHEN excluded.error IS NULL THEN excluded.percentages_json \
                 ELSE achievement_rarity.percentages_json END, \
             total = CASE WHEN excluded.error IS NULL THEN excluded.total \
                 ELSE achievement_rarity.total END, \
             fetched_at = excluded.fetched_at, error = excluded.error",
        )
        .bind(id)
        .bind(appid)
        .bind(json)
        .bind(total)
        .bind(now)
        .bind(err)
        .execute(self.db())
        .await?;
        if let Err(e) = res {
            tracing::debug!(game = id, appid, "steam achievement percentages: {e:#}");
        }
        Ok(())
    }

    /// One pass of the rarity worker.
    pub async fn refresh_rarity(&self) -> anyhow::Result<usize> {
        if !self.config().achievements.steam_rarity {
            return Ok(0);
        }
        let due = self.rarity_due().await?;
        let n = due.len();
        for (i, (id, appid)) in due.into_iter().enumerate() {
            if i > 0 {
                tokio::time::sleep(RARITY_DELAY).await;
            }
            if let Err(e) = self.fetch_rarity(&id, appid).await {
                tracing::warn!(game = %id, error = %format!("{e:#}"), "storing rarity failed");
            }
        }
        Ok(n)
    }

    /// Background worker: a pass shortly after startup, then every 6 hours or when woken
    /// by launch detection.
    pub(crate) fn spawn_rarity_worker(&self) {
        if !self.config().achievements.steam_rarity {
            return;
        }
        let st = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(20)).await;
            loop {
                if let Err(e) = st.refresh_rarity().await {
                    tracing::warn!(error = %format!("{e:#}"), "achievement rarity pass failed");
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(6 * 3600)) => {}
                    _ = st.rarity_wake().notified() => {
                        // let a scan finish detecting before the next pass
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plume_core::achievements::AchievementDef;

    fn def(k: &str) -> AchievementDef {
        AchievementDef {
            key: k.into(),
            name: k.into(),
            description: String::new(),
            hidden: false,
            icon: None,
            icon_locked: None,
            global_percent: None,
        }
    }

    #[test]
    fn effective_prefers_stored_and_applies_rarity() {
        let pct = vec![("A".to_string(), 12.0), ("B".to_string(), 3.0)];
        let stored = AchievementSchema {
            origin: SchemaOrigin::Library,
            achievements: vec![def("A")],
            stats: vec![],
        };
        let s = effective(Some(stored), &pct).unwrap();
        assert_eq!(s.origin, SchemaOrigin::Library);
        assert_eq!(s.achievements.len(), 1);
        assert_eq!(s.achievements[0].global_percent, Some(12.0));
        let g = effective(None, &pct).unwrap();
        assert_eq!(g.origin, SchemaOrigin::Steam);
        assert_eq!(g.achievements.len(), 2);
        assert!(effective(None, &[]).is_none());
    }

    #[test]
    fn override_beats_steam_settings() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("root");
        let meta = d.path().join("meta");
        std::fs::create_dir_all(root.join("bin/steam_settings")).unwrap();
        std::fs::write(
            root.join("bin/steam_settings/achievements.json"),
            br#"[{"name":"LIB","icon":"img/a.jpg"}]"#,
        )
        .unwrap();
        let det = SdkDetection {
            sdk: AchievementSdk::Goldberg,
            found: vec![AchievementSdk::Goldberg],
            goldberg_dirs: vec!["bin".into()],
        };
        let s = read_library_schema(std::slice::from_ref(&meta), &root, &det).unwrap();
        assert_eq!(s.origin, SchemaOrigin::Library);
        assert_eq!(
            s.achievements[0].icon.as_deref(),
            Some("bin/steam_settings/img/a.jpg")
        );
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::write(
            meta.join("achievements.json"),
            br#"[{"name":"OVR","icon":"icons/o.png"}]"#,
        )
        .unwrap();
        let s = read_library_schema(&[meta], &root, &det).unwrap();
        assert_eq!(s.origin, SchemaOrigin::Override);
        assert_eq!(s.achievements[0].key, "OVR");
        assert_eq!(
            s.achievements[0].icon.as_deref(),
            Some(".plume/icons/o.png")
        );
    }
}
