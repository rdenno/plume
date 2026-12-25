//! SQLite access: pool setup, row types and queries (runtime-checked `sqlx` queries).

use std::collections::HashMap;
use std::time::Duration;

use anyhow::Context;
use plume_core::api::{SaveRevision, WishlistItem, WishlistStatus};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{FromRow, SqlitePool};

use crate::config::Config;

pub async fn open(config: &Config) -> anyhow::Result<SqlitePool> {
    tokio::fs::create_dir_all(&config.data_dir)
        .await
        .with_context(|| format!("creating data dir {}", config.data_dir.display()))?;
    let opts = SqliteConnectOptions::new()
        .filename(config.db_path())
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(Duration::from_secs(10));
    let pool = SqlitePoolOptions::new()
        .max_connections(8)
        .connect_with(opts)
        .await
        .with_context(|| format!("opening database {}", config.db_path().display()))?;
    let migrator = sqlx::migrate!("./migrations");
    heal_line_endings(&pool, &migrator)
        .await
        .context("checking applied migrations")?;
    migrator.run(&pool).await.context("running migrations")?;
    Ok(pool)
}

/// sqlx checks each applied migration against a checksum of the file's bytes, so a server built
/// from a checkout with the other line endings (Windows `CRLF` vs `LF`) refuses to start with
/// "migration N was previously applied but has been modified", although nothing changed. An
/// applied migration whose stored checksum is that of the same file with the other line
/// endings is updated to the current one.
async fn heal_line_endings(
    pool: &SqlitePool,
    migrator: &sqlx::migrate::Migrator,
) -> sqlx::Result<()> {
    use sha2::{Digest, Sha384};
    let table: Option<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'",
    )
    .fetch_optional(pool)
    .await?;
    if table.is_none() {
        return Ok(());
    }
    let applied: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT version, checksum FROM _sqlx_migrations")
            .fetch_all(pool)
            .await?;
    for m in migrator.iter() {
        let Some((_, stored)) = applied.iter().find(|(v, _)| *v == m.version) else {
            continue;
        };
        if stored.as_slice() == &*m.checksum {
            continue;
        }
        let sql: &str = &m.sql;
        let other = if sql.contains("\r\n") {
            sql.replace("\r\n", "\n")
        } else {
            sql.replace('\n', "\r\n")
        };
        if Sha384::digest(other.as_bytes()).as_slice() == stored.as_slice() {
            sqlx::query("UPDATE _sqlx_migrations SET checksum = ? WHERE version = ?")
                .bind(&*m.checksum)
                .bind(m.version)
                .execute(pool)
                .await?;
            tracing::info!(
                version = m.version,
                "migration was applied from a file with other line endings; checksum updated"
            );
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- games

#[derive(Debug, Clone, FromRow)]
pub struct GameRow {
    pub id: String,
    pub title: String,
    pub version: Option<String>,
    pub meta_json: String,
    pub manifest_hash: String,
    pub total_size: i64,
    pub file_count: i64,
    pub cover_file: Option<String>,
    pub igdb_id: Option<i64>,
    pub steam_appid: Option<i64>,
    pub updated_at: i64,
    /// Added by hand to keep its saves; no library folder, nothing to install.
    pub save_only: bool,
}

const GAME_COLS: &str = "id, title, version, meta_json, manifest_hash, total_size, file_count, \
                         cover_file, igdb_id, steam_appid, updated_at, save_only";

pub async fn list_games(pool: &SqlitePool) -> sqlx::Result<Vec<GameRow>> {
    sqlx::query_as(&format!(
        "SELECT {GAME_COLS} FROM games ORDER BY lower(title), id"
    ))
    .fetch_all(pool)
    .await
}

pub async fn get_game(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<GameRow>> {
    sqlx::query_as(&format!("SELECT {GAME_COLS} FROM games WHERE id = ?"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn game_exists(pool: &SqlitePool, id: &str) -> sqlx::Result<bool> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM games WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await?;
    Ok(n > 0)
}

/// Remove a game and what is stored about it by id (files, metadata, save paths, launch
/// choices). Save history, play time and achievements stay: they come back with the game.
pub async fn delete_game_records(pool: &SqlitePool, id: &str) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    for table in [
        "game_files",
        "game_metadata",
        "game_save_paths",
        "detected_save_paths",
        "game_launch",
        "launch_pins",
    ] {
        sqlx::query(&format!("DELETE FROM {table} WHERE game_id = ?"))
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("DELETE FROM games WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// A save-only game `from` taken over by the library game `to` (another id): its save history,
/// play time, achievements and wishes move to `to`, `from` is forgotten and kept as an alias of
/// `to`. The save head becomes the newer of the two heads; older revisions stay in the history.
pub async fn adopt_save_only(
    pool: &SqlitePool,
    from: &str,
    to: &str,
    now: i64,
) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    let head_of = "SELECT h.revision_id, s.created_at FROM save_heads h \
         JOIN save_states s ON s.game_id = h.game_id AND s.revision_id = h.revision_id \
         WHERE h.game_id = ?";
    let from_head: Option<(String, i64)> = sqlx::query_as(head_of)
        .bind(from)
        .fetch_optional(&mut *tx)
        .await?;
    let to_head: Option<(String, i64)> = sqlx::query_as(head_of)
        .bind(to)
        .fetch_optional(&mut *tx)
        .await?;
    let head = match (from_head, to_head) {
        (Some(f), Some(t)) => Some(if f.1 > t.1 { f.0 } else { t.0 }),
        (f, t) => f.or(t).map(|h| h.0),
    };
    for sql in [
        "UPDATE OR IGNORE save_states SET game_id = ?2 WHERE game_id = ?1",
        "UPDATE play_sessions SET game_id = ?2 WHERE game_id = ?1",
        "DELETE FROM now_playing WHERE game_id = ?1",
        "UPDATE OR IGNORE achievement_unlocks SET game_id = ?2 WHERE game_id = ?1",
        "DELETE FROM achievement_unlocks WHERE game_id = ?1",
        "UPDATE OR IGNORE game_stats SET game_id = ?2 WHERE game_id = ?1",
        "DELETE FROM game_stats WHERE game_id = ?1",
        "DELETE FROM achievement_schemas WHERE game_id = ?1",
        "DELETE FROM achievement_rarity WHERE game_id = ?1",
        "UPDATE wishlist SET game_id = ?2 WHERE game_id = ?1",
        "UPDATE game_aliases SET game_id = ?2 WHERE game_id = ?1",
        "DELETE FROM save_heads WHERE game_id IN (?1, ?2)",
    ] {
        sqlx::query(sql)
            .bind(from)
            .bind(to)
            .execute(&mut *tx)
            .await?;
    }
    if let Some(rev) = head {
        sqlx::query("INSERT INTO save_heads (game_id, revision_id) VALUES (?, ?)")
            .bind(to)
            .bind(rev)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query(
        "INSERT INTO game_aliases (old_id, game_id, created_at) VALUES (?, ?, ?) \
         ON CONFLICT(old_id) DO UPDATE SET game_id = excluded.game_id",
    )
    .bind(from)
    .bind(to)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    for table in [
        "game_files",
        "game_metadata",
        "game_save_paths",
        "detected_save_paths",
        "game_launch",
        "launch_pins",
    ] {
        sqlx::query(&format!("DELETE FROM {table} WHERE game_id = ?"))
            .bind(from)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("DELETE FROM games WHERE id = ? AND save_only = 1")
        .bind(from)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// Old ids of games taken over by another (see [`adopt_save_only`]), by the game they now are.
pub async fn aliases(pool: &SqlitePool) -> sqlx::Result<HashMap<String, Vec<String>>> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT old_id, game_id FROM game_aliases ORDER BY created_at, old_id")
            .fetch_all(pool)
            .await?;
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for (old, game) in rows {
        out.entry(game).or_default().push(old);
    }
    Ok(out)
}

/// Add a save-only game (see [`plume_core::api::NewSaveOnlyGame`]): no files, an empty
/// manifest. `false` when the id is taken.
pub async fn insert_save_only_game(
    pool: &SqlitePool,
    id: &str,
    title: &str,
    meta: &plume_core::meta::GameMeta,
    now: i64,
) -> anyhow::Result<bool> {
    let manifest = plume_core::manifest::GameManifest::new(id, None, Vec::new());
    let r = sqlx::query(
        "INSERT INTO games (id, title, version, meta_json, manifest_json, manifest_hash, \
         total_size, file_count, cover_file, igdb_id, steam_appid, added_at, updated_at, save_only) \
         VALUES (?, ?, NULL, ?, ?, ?, 0, 0, NULL, ?, ?, ?, ?, 1) ON CONFLICT(id) DO NOTHING",
    )
    .bind(id)
    .bind(title)
    .bind(serde_json::to_string(meta)?)
    .bind(serde_json::to_string(&manifest)?)
    .bind(&manifest.manifest_hash)
    .bind(meta.igdb_id.map(|v| v as i64))
    .bind(meta.steam_appid.map(|v| v as i64))
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(r.rows_affected() > 0)
}

pub async fn get_manifest_json(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT manifest_json FROM games WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn manifest_has_path(pool: &SqlitePool, id: &str, path: &str) -> sqlx::Result<bool> {
    let n: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM game_files WHERE game_id = ? AND path = ?")
            .bind(id)
            .bind(path)
            .fetch_one(pool)
            .await?;
    Ok(n > 0)
}

pub async fn cover_file(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<String>> {
    let v: Option<Option<String>> = sqlx::query_scalar("SELECT cover_file FROM games WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(v.flatten())
}

// ---------------------------------------------------------------- saves

#[derive(Debug, Clone, FromRow)]
pub struct SaveRow {
    pub game_id: String,
    pub revision_id: String,
    pub parent_rev: Option<String>,
    pub device_id: String,
    pub device_name: Option<String>,
    pub created_at: i64,
    pub blob_path: String,
    pub size_bytes: i64,
    pub content_size: i64,
    pub file_count: i64,
}

const SAVE_COLS: &str = "s.game_id, s.revision_id, s.parent_rev, s.device_id, s.device_name, \
                         s.created_at, s.blob_path, s.size_bytes, s.content_size, s.file_count";

impl From<SaveRow> for SaveRevision {
    fn from(r: SaveRow) -> Self {
        SaveRevision {
            game_id: r.game_id,
            revision_id: r.revision_id,
            parent_rev: r.parent_rev,
            device_id: r.device_id,
            device_name: r.device_name,
            created_at: r.created_at,
            size_bytes: r.size_bytes.max(0) as u64,
            content_size: r.content_size.max(0) as u64,
            file_count: r.file_count.max(0) as u64,
        }
    }
}

pub async fn save_head(pool: &SqlitePool, game_id: &str) -> sqlx::Result<Option<SaveRow>> {
    sqlx::query_as(&format!(
        "SELECT {SAVE_COLS} FROM save_states s \
         JOIN save_heads h ON h.game_id = s.game_id AND h.revision_id = s.revision_id \
         WHERE s.game_id = ?"
    ))
    .bind(game_id)
    .fetch_optional(pool)
    .await
}

pub async fn all_save_heads(pool: &SqlitePool) -> sqlx::Result<Vec<SaveRow>> {
    sqlx::query_as(&format!(
        "SELECT {SAVE_COLS} FROM save_states s \
         JOIN save_heads h ON h.game_id = s.game_id AND h.revision_id = s.revision_id"
    ))
    .fetch_all(pool)
    .await
}

pub async fn save_history(pool: &SqlitePool, game_id: &str) -> sqlx::Result<Vec<SaveRow>> {
    sqlx::query_as(&format!(
        "SELECT {SAVE_COLS} FROM save_states s WHERE s.game_id = ? \
         ORDER BY s.created_at DESC, s.rowid DESC"
    ))
    .bind(game_id)
    .fetch_all(pool)
    .await
}

pub async fn save_revision(
    pool: &SqlitePool,
    game_id: &str,
    revision: &str,
) -> sqlx::Result<Option<SaveRow>> {
    sqlx::query_as(&format!(
        "SELECT {SAVE_COLS} FROM save_states s WHERE s.game_id = ? AND s.revision_id = ?"
    ))
    .bind(game_id)
    .bind(revision)
    .fetch_optional(pool)
    .await
}

pub async fn insert_save(pool: &SqlitePool, row: &SaveRow) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO save_states (game_id, revision_id, parent_rev, device_id, device_name, \
         created_at, blob_path, size_bytes, content_size, file_count) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&row.game_id)
    .bind(&row.revision_id)
    .bind(&row.parent_rev)
    .bind(&row.device_id)
    .bind(&row.device_name)
    .bind(row.created_at)
    .bind(&row.blob_path)
    .bind(row.size_bytes)
    .bind(row.content_size)
    .bind(row.file_count)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn set_save_head(pool: &SqlitePool, game_id: &str, revision: &str) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO save_heads (game_id, revision_id) VALUES (?, ?) \
         ON CONFLICT(game_id) DO UPDATE SET revision_id = excluded.revision_id",
    )
    .bind(game_id)
    .bind(revision)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn delete_save(pool: &SqlitePool, game_id: &str, revision: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM save_states WHERE game_id = ? AND revision_id = ?")
        .bind(game_id)
        .bind(revision)
        .execute(pool)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------- wishlist

#[derive(Debug, Clone, FromRow)]
pub struct WishlistRow {
    pub id: i64,
    pub title: String,
    pub igdb_id: Option<i64>,
    pub steam_appid: Option<i64>,
    pub platform: Option<String>,
    pub status: String,
    pub game_id: Option<String>,
    pub notes: Option<String>,
    pub gog_id: Option<i64>,
    pub cover_url: Option<String>,
    pub store_url: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl From<WishlistRow> for WishlistItem {
    fn from(r: WishlistRow) -> Self {
        WishlistItem {
            id: r.id,
            title: r.title,
            igdb_id: r.igdb_id.map(|v| v as u64),
            steam_appid: r.steam_appid.map(|v| v as u64),
            platform: r.platform,
            status: WishlistStatus::parse(&r.status).unwrap_or(WishlistStatus::Wanted),
            game_id: r.game_id,
            notes: r.notes,
            gog_id: r.gog_id.map(|v| v as u64),
            cover_url: r.cover_url,
            store_url: r.store_url,
            progress: None,
            size: None,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

const WISH_COLS: &str = "id, title, igdb_id, steam_appid, platform, status, game_id, notes, \
                         gog_id, cover_url, store_url, created_at, updated_at";

pub async fn list_wishlist(pool: &SqlitePool) -> sqlx::Result<Vec<WishlistRow>> {
    sqlx::query_as(&format!("SELECT {WISH_COLS} FROM wishlist ORDER BY id"))
        .fetch_all(pool)
        .await
}

pub async fn get_wishlist(pool: &SqlitePool, id: i64) -> sqlx::Result<Option<WishlistRow>> {
    sqlx::query_as(&format!("SELECT {WISH_COLS} FROM wishlist WHERE id = ?"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn insert_wishlist(
    pool: &SqlitePool,
    item: &plume_core::api::NewWishlistItem,
    now: i64,
) -> sqlx::Result<i64> {
    let res = sqlx::query(
        "INSERT INTO wishlist (title, igdb_id, steam_appid, platform, status, notes, gog_id, \
         cover_url, store_url, created_at, updated_at) \
         VALUES (?, ?, ?, ?, 'wanted', ?, ?, ?, ?, ?, ?)",
    )
    .bind(item.title.trim())
    .bind(item.igdb_id.map(|v| v as i64))
    .bind(item.steam_appid.map(|v| v as i64))
    .bind(&item.platform)
    .bind(&item.notes)
    .bind(item.gog_id.map(|v| v as i64))
    .bind(&item.cover_url)
    .bind(&item.store_url)
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(res.last_insert_rowid())
}

pub async fn update_wishlist(pool: &SqlitePool, row: &WishlistRow) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE wishlist SET title = ?, status = ?, game_id = ?, notes = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&row.title)
    .bind(&row.status)
    .bind(&row.game_id)
    .bind(&row.notes)
    .bind(row.updated_at)
    .bind(row.id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn delete_wishlist(pool: &SqlitePool, id: i64) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM wishlist WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    delete_progress(pool, &progress_target_wishlist(id)).await?;
    Ok(())
}

// ---------------------------------------------------------------- acquisition progress

/// A report not refreshed for this long is no longer shown: the tool stopped reporting.
pub const PROGRESS_TTL_SECS: i64 = 30 * 60;

pub fn progress_target_wishlist(id: i64) -> String {
    format!("wishlist:{id}")
}

pub fn progress_target_game(id: &str) -> String {
    format!("game:{id}")
}

type ProgressTuple = (
    String,
    String,
    Option<f64>,
    Option<i64>,
    Option<String>,
    Option<String>,
    i64,
);

fn progress_from(t: ProgressTuple) -> Option<(String, plume_core::api::AcquisitionProgress)> {
    let (target, stage, percent, eta, detail, source, updated_at) = t;
    Some((
        target,
        plume_core::api::AcquisitionProgress {
            stage: plume_core::api::AcquisitionStage::parse(&stage)?,
            percent,
            eta_secs: eta.map(|v| v.max(0) as u64),
            detail,
            source,
            updated_at,
        },
    ))
}

/// Current (not stale) reports by target.
pub async fn list_progress(
    pool: &SqlitePool,
    now: i64,
) -> sqlx::Result<std::collections::HashMap<String, plume_core::api::AcquisitionProgress>> {
    let rows: Vec<ProgressTuple> = sqlx::query_as(
        "SELECT target, stage, percent, eta_secs, detail, source, updated_at \
         FROM acquisition_progress WHERE updated_at >= ?",
    )
    .bind(now - PROGRESS_TTL_SECS)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().filter_map(progress_from).collect())
}

pub async fn get_progress(
    pool: &SqlitePool,
    target: &str,
    now: i64,
) -> sqlx::Result<Option<plume_core::api::AcquisitionProgress>> {
    let row: Option<ProgressTuple> = sqlx::query_as(
        "SELECT target, stage, percent, eta_secs, detail, source, updated_at \
         FROM acquisition_progress WHERE target = ? AND updated_at >= ?",
    )
    .bind(target)
    .bind(now - PROGRESS_TTL_SECS)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(progress_from).map(|(_, p)| p))
}

pub async fn put_progress(
    pool: &SqlitePool,
    target: &str,
    p: &plume_core::api::AcquisitionProgress,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO acquisition_progress (target, stage, percent, eta_secs, detail, source, \
         updated_at) VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT(target) DO UPDATE SET \
         stage = excluded.stage, percent = excluded.percent, eta_secs = excluded.eta_secs, \
         detail = excluded.detail, source = excluded.source, updated_at = excluded.updated_at",
    )
    .bind(target)
    .bind(p.stage.as_str())
    .bind(p.percent)
    .bind(p.eta_secs.map(|v| v.min(i64::MAX as u64) as i64))
    .bind(&p.detail)
    .bind(&p.source)
    .bind(p.updated_at)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn delete_progress(pool: &SqlitePool, target: &str) -> sqlx::Result<bool> {
    let r = sqlx::query("DELETE FROM acquisition_progress WHERE target = ?")
        .bind(target)
        .execute(pool)
        .await?;
    Ok(r.rows_affected() > 0)
}

// ---------------------------------------------------------------- runtime webhooks

#[derive(Debug, Clone, FromRow)]
pub struct WebhookRow {
    pub name: String,
    pub url: String,
    pub events_json: String,
    pub secret: Option<String>,
}

impl WebhookRow {
    pub fn to_config(&self) -> crate::config::WebhookConfig {
        crate::config::WebhookConfig {
            url: self.url.clone(),
            events: serde_json::from_str(&self.events_json).unwrap_or_default(),
            secret: self.secret.clone(),
        }
    }
}

pub async fn list_webhooks(pool: &SqlitePool) -> sqlx::Result<Vec<WebhookRow>> {
    sqlx::query_as("SELECT name, url, events_json, secret FROM webhooks ORDER BY name")
        .fetch_all(pool)
        .await
}

pub async fn put_webhook(
    pool: &SqlitePool,
    name: &str,
    reg: &plume_core::api::WebhookRegistration,
    now: i64,
) -> sqlx::Result<()> {
    let events = serde_json::to_string(&reg.events).unwrap_or_else(|_| "[]".into());
    sqlx::query(
        "INSERT INTO webhooks (name, url, events_json, secret, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT(name) DO UPDATE SET url = excluded.url, \
         events_json = excluded.events_json, secret = excluded.secret, \
         updated_at = excluded.updated_at",
    )
    .bind(name)
    .bind(&reg.url)
    .bind(&events)
    .bind(&reg.secret)
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn delete_webhook(pool: &SqlitePool, name: &str) -> sqlx::Result<bool> {
    let r = sqlx::query("DELETE FROM webhooks WHERE name = ?")
        .bind(name)
        .execute(pool)
        .await?;
    Ok(r.rows_affected() > 0)
}

// ---------------------------------------------------------------- metadata / art

#[derive(Debug, Clone, Default, FromRow)]
pub struct MetaRow {
    pub game_id: String,
    pub metadata_json: Option<String>,
    pub art_json: String,
    pub pin_igdb_id: Option<i64>,
    pub pin_steam_appid: Option<i64>,
    pub pin_search: Option<String>,
    pub fetched_at: i64,
    pub attempted_at: i64,
}

const META_COLS: &str = "game_id, metadata_json, art_json, pin_igdb_id, pin_steam_appid, \
                         pin_search, fetched_at, attempted_at";

pub async fn all_metadata(pool: &SqlitePool) -> sqlx::Result<Vec<MetaRow>> {
    sqlx::query_as(&format!("SELECT {META_COLS} FROM game_metadata"))
        .fetch_all(pool)
        .await
}

pub async fn get_metadata(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<MetaRow>> {
    sqlx::query_as(&format!(
        "SELECT {META_COLS} FROM game_metadata WHERE game_id = ?"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn put_metadata(pool: &SqlitePool, r: &MetaRow) -> sqlx::Result<()> {
    sqlx::query(&format!(
        "INSERT INTO game_metadata ({META_COLS}) VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(game_id) DO UPDATE SET metadata_json = excluded.metadata_json, \
         art_json = excluded.art_json, pin_igdb_id = excluded.pin_igdb_id, \
         pin_steam_appid = excluded.pin_steam_appid, pin_search = excluded.pin_search, \
         fetched_at = excluded.fetched_at, attempted_at = excluded.attempted_at"
    ))
    .bind(&r.game_id)
    .bind(&r.metadata_json)
    .bind(&r.art_json)
    .bind(r.pin_igdb_id)
    .bind(r.pin_steam_appid)
    .bind(&r.pin_search)
    .bind(r.fetched_at)
    .bind(r.attempted_at)
    .execute(pool)
    .await?;
    Ok(())
}

/// Games that have no metadata attempt yet, whose last attempt found nothing more than
/// `retry_before` ago, or whose metadata is older than `stale_before`.
pub async fn games_needing_metadata(
    pool: &SqlitePool,
    stale_before: i64,
    retry_before: i64,
) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT g.id FROM games g LEFT JOIN game_metadata m ON m.game_id = g.id \
         WHERE m.game_id IS NULL \
            OR (m.metadata_json IS NULL AND m.attempted_at < ?) \
            OR (m.metadata_json IS NOT NULL AND m.attempted_at < ?) \
         ORDER BY g.id",
    )
    .bind(retry_before)
    .bind(stale_before)
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------- save paths

#[derive(Debug, Clone, Default, PartialEq, Eq, FromRow)]
pub struct SavePathRow {
    pub game_id: String,
    pub ludusavi_name: Option<String>,
    pub steam_appid: Option<i64>,
    pub windows_json: String,
    pub linux_json: String,
    pub macos_json: String,
    pub updated_at: i64,
}

const SP_COLS: &str =
    "game_id, ludusavi_name, steam_appid, windows_json, linux_json, macos_json, updated_at";

pub async fn all_save_path_rows(pool: &SqlitePool) -> sqlx::Result<Vec<SavePathRow>> {
    sqlx::query_as(&format!("SELECT {SP_COLS} FROM game_save_paths"))
        .fetch_all(pool)
        .await
}

pub async fn get_save_path_row(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<SavePathRow>> {
    sqlx::query_as(&format!(
        "SELECT {SP_COLS} FROM game_save_paths WHERE game_id = ?"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn put_save_path_row(pool: &SqlitePool, r: &SavePathRow) -> sqlx::Result<()> {
    sqlx::query(&format!(
        "INSERT INTO game_save_paths ({SP_COLS}) VALUES (?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(game_id) DO UPDATE SET ludusavi_name = excluded.ludusavi_name, \
         steam_appid = excluded.steam_appid, windows_json = excluded.windows_json, \
         linux_json = excluded.linux_json, macos_json = excluded.macos_json, \
         updated_at = excluded.updated_at"
    ))
    .bind(&r.game_id)
    .bind(&r.ludusavi_name)
    .bind(r.steam_appid)
    .bind(&r.windows_json)
    .bind(&r.linux_json)
    .bind(&r.macos_json)
    .bind(r.updated_at)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn delete_save_path_row(pool: &SqlitePool, id: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM game_save_paths WHERE game_id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn all_detected(pool: &SqlitePool) -> sqlx::Result<Vec<(String, String, String)>> {
    sqlx::query_as("SELECT game_id, platform, templates_json FROM detected_save_paths")
        .fetch_all(pool)
        .await
}

pub async fn detected_for(
    pool: &SqlitePool,
    id: &str,
) -> sqlx::Result<Vec<(String, String, String)>> {
    sqlx::query_as(
        "SELECT game_id, platform, templates_json FROM detected_save_paths WHERE game_id = ?",
    )
    .bind(id)
    .fetch_all(pool)
    .await
}

pub async fn put_detected(
    pool: &SqlitePool,
    id: &str,
    platform: &str,
    templates_json: &str,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO detected_save_paths (game_id, platform, templates_json, updated_at) \
         VALUES (?, ?, ?, ?) ON CONFLICT(game_id, platform) DO UPDATE SET \
         templates_json = excluded.templates_json, updated_at = excluded.updated_at",
    )
    .bind(id)
    .bind(platform)
    .bind(templates_json)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn delete_detected(pool: &SqlitePool, id: &str, platform: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM detected_save_paths WHERE game_id = ? AND platform = ?")
        .bind(id)
        .bind(platform)
        .execute(pool)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------- devices

/// Finished commands returned per device.
const RECENT_COMMANDS: i64 = 20;

#[derive(Debug, Clone, FromRow)]
pub struct DeviceRow {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub accepts_commands: bool,
    pub installed_json: String,
    pub free_bytes: Option<i64>,
    pub last_seen_at: i64,
}

#[derive(Debug, Clone, FromRow)]
pub struct CommandRow {
    pub id: i64,
    pub device_id: String,
    pub action: String,
    pub game_id: String,
    pub status: String,
    pub message: Option<String>,
    pub progress: Option<f64>,
    pub created_at: i64,
    pub updated_at: i64,
}

const DEVICE_COLS: &str =
    "id, name, platform, accepts_commands, installed_json, free_bytes, last_seen_at";
const COMMAND_COLS: &str =
    "id, device_id, action, game_id, status, message, progress, created_at, updated_at";
const OPEN_COMMAND: &str = "status IN ('pending', 'running')";

pub async fn list_devices(pool: &SqlitePool) -> sqlx::Result<Vec<DeviceRow>> {
    sqlx::query_as(&format!(
        "SELECT {DEVICE_COLS} FROM devices ORDER BY lower(name), id"
    ))
    .fetch_all(pool)
    .await
}

pub async fn get_device(pool: &SqlitePool, id: &str) -> sqlx::Result<Option<DeviceRow>> {
    sqlx::query_as(&format!("SELECT {DEVICE_COLS} FROM devices WHERE id = ?"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn upsert_device(pool: &SqlitePool, row: &DeviceRow) -> sqlx::Result<()> {
    sqlx::query(&format!(
        "INSERT INTO devices ({DEVICE_COLS}) VALUES (?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(id) DO UPDATE SET name = excluded.name, platform = excluded.platform, \
         accepts_commands = excluded.accepts_commands, installed_json = excluded.installed_json, \
         free_bytes = excluded.free_bytes, last_seen_at = excluded.last_seen_at"
    ))
    .bind(&row.id)
    .bind(&row.name)
    .bind(&row.platform)
    .bind(row.accepts_commands)
    .bind(&row.installed_json)
    .bind(row.free_bytes)
    .bind(row.last_seen_at)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn touch_device(pool: &SqlitePool, id: &str, now: i64) -> sqlx::Result<()> {
    sqlx::query("UPDATE devices SET last_seen_at = ? WHERE id = ?")
        .bind(now)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Delete a device and its commands; false if it did not exist.
pub async fn delete_device(pool: &SqlitePool, id: &str) -> sqlx::Result<bool> {
    sqlx::query("DELETE FROM device_commands WHERE device_id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    let r = sqlx::query("DELETE FROM devices WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(r.rows_affected() > 0)
}

/// Unfinished commands plus the most recent finished ones, oldest first.
pub async fn device_commands(pool: &SqlitePool, device_id: &str) -> sqlx::Result<Vec<CommandRow>> {
    sqlx::query_as(&format!(
        "SELECT {COMMAND_COLS} FROM device_commands WHERE device_id = ?1 AND ({OPEN_COMMAND} \
         OR id IN (SELECT id FROM device_commands WHERE device_id = ?1 AND NOT {OPEN_COMMAND} \
                   ORDER BY updated_at DESC, id DESC LIMIT ?2)) \
         ORDER BY id"
    ))
    .bind(device_id)
    .bind(RECENT_COMMANDS)
    .fetch_all(pool)
    .await
}

pub async fn get_command(
    pool: &SqlitePool,
    device_id: &str,
    id: i64,
) -> sqlx::Result<Option<CommandRow>> {
    sqlx::query_as(&format!(
        "SELECT {COMMAND_COLS} FROM device_commands WHERE device_id = ? AND id = ?"
    ))
    .bind(device_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// The pending or running command for this exact action and game, if any.
pub async fn open_command(
    pool: &SqlitePool,
    device_id: &str,
    action: &str,
    game_id: &str,
) -> sqlx::Result<Option<CommandRow>> {
    sqlx::query_as(&format!(
        "SELECT {COMMAND_COLS} FROM device_commands \
         WHERE device_id = ? AND action = ? AND game_id = ? AND {OPEN_COMMAND}"
    ))
    .bind(device_id)
    .bind(action)
    .bind(game_id)
    .fetch_optional(pool)
    .await
}

/// Cancel pending commands of a device: all of them, or those of one action on one game.
pub async fn cancel_pending_commands(
    pool: &SqlitePool,
    device_id: &str,
    only: Option<(&str, &str)>,
    message: &str,
    now: i64,
) -> sqlx::Result<()> {
    let filter = if only.is_some() {
        " AND action = ? AND game_id = ?"
    } else {
        ""
    };
    let sql = format!(
        "UPDATE device_commands SET status = 'cancelled', message = ?, updated_at = ? \
         WHERE device_id = ? AND status = 'pending'{filter}"
    );
    let mut q = sqlx::query(&sql).bind(message).bind(now).bind(device_id);
    if let Some((action, game_id)) = only {
        q = q.bind(action).bind(game_id);
    }
    q.execute(pool).await?;
    Ok(())
}

/// Insert a pending command and drop finished ones that are no longer shown.
pub async fn insert_command(
    pool: &SqlitePool,
    device_id: &str,
    action: &str,
    game_id: &str,
    now: i64,
) -> sqlx::Result<i64> {
    let id = sqlx::query(
        "INSERT INTO device_commands (device_id, action, game_id, status, created_at, updated_at) \
         VALUES (?, ?, ?, 'pending', ?, ?)",
    )
    .bind(device_id)
    .bind(action)
    .bind(game_id)
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?
    .last_insert_rowid();
    sqlx::query(&format!(
        "DELETE FROM device_commands WHERE device_id = ?1 AND NOT {OPEN_COMMAND} \
         AND id NOT IN (SELECT id FROM device_commands WHERE device_id = ?1 \
                        AND NOT {OPEN_COMMAND} ORDER BY updated_at DESC, id DESC LIMIT ?2)"
    ))
    .bind(device_id)
    .bind(RECENT_COMMANDS)
    .execute(pool)
    .await?;
    Ok(id)
}

pub async fn update_command(pool: &SqlitePool, row: &CommandRow) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE device_commands SET status = ?, message = ?, progress = ?, updated_at = ? \
         WHERE id = ?",
    )
    .bind(&row.status)
    .bind(&row.message)
    .bind(row.progress)
    .bind(row.updated_at)
    .bind(row.id)
    .execute(pool)
    .await?;
    Ok(())
}

// ---- Discover feedback -------------------------------------------------------------------

pub async fn list_discover_feedback(
    pool: &SqlitePool,
) -> sqlx::Result<Vec<plume_core::api::DiscoverFeedback>> {
    let rows: Vec<(String, String, String, String, i64)> = sqlx::query_as(
        "SELECT key, kind, title, genres_json, created_at FROM discover_feedback \
         ORDER BY created_at DESC, key",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(key, kind, title, genres, created_at)| {
            Some(plume_core::api::DiscoverFeedback {
                key,
                kind: plume_core::api::DiscoverFeedbackKind::parse(&kind)?,
                title,
                genres: serde_json::from_str(&genres).unwrap_or_default(),
                created_at,
            })
        })
        .collect())
}

pub async fn put_discover_feedback(
    pool: &SqlitePool,
    key: &str,
    req: &plume_core::api::DiscoverFeedbackRequest,
    now: i64,
) -> sqlx::Result<plume_core::api::DiscoverFeedback> {
    let genres = serde_json::to_string(&req.genres).unwrap_or_else(|_| "[]".into());
    sqlx::query(
        "INSERT INTO discover_feedback (key, kind, title, genres_json, created_at) \
         VALUES (?, ?, ?, ?, ?) ON CONFLICT(key) DO UPDATE SET kind = excluded.kind, \
         title = excluded.title, genres_json = excluded.genres_json, created_at = excluded.created_at",
    )
    .bind(key)
    .bind(req.kind.as_str())
    .bind(&req.title)
    .bind(&genres)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(plume_core::api::DiscoverFeedback {
        key: key.to_string(),
        kind: req.kind,
        title: req.title.clone(),
        genres: req.genres.clone(),
        created_at: now,
    })
}

/// `true` when something was removed.
pub async fn delete_discover_feedback(pool: &SqlitePool, key: &str) -> sqlx::Result<bool> {
    let r = sqlx::query("DELETE FROM discover_feedback WHERE key = ?")
        .bind(key)
        .execute(pool)
        .await?;
    Ok(r.rows_affected() > 0)
}
