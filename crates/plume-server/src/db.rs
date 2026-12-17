//! SQLite access: pool setup, row types and queries (runtime-checked `sqlx` queries).

use std::time::Duration;

use anyhow::Context;
use plume_core::api::{GameInfo, SaveRevision, WishlistItem, WishlistStatus};
use plume_core::meta::GameMeta;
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
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .context("running migrations")?;
    Ok(pool)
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
}

const GAME_COLS: &str = "id, title, version, meta_json, manifest_hash, total_size, file_count, \
                         cover_file, igdb_id, steam_appid, updated_at";

impl GameRow {
    pub fn into_info(self, latest_save: Option<SaveRevision>) -> anyhow::Result<GameInfo> {
        let meta: GameMeta =
            serde_json::from_str(&self.meta_json).context("decoding stored game meta")?;
        Ok(GameInfo {
            id: self.id,
            title: self.title,
            version: self.version,
            total_size: self.total_size.max(0) as u64,
            file_count: self.file_count.max(0) as u64,
            manifest_hash: self.manifest_hash,
            has_cover: self.cover_file.is_some(),
            art: plume_core::api::GameArt {
                cover: self.cover_file.is_some(),
                ..Default::default()
            },
            metadata: None,
            save_paths: Default::default(),
            platforms: meta
                .platforms()
                .into_iter()
                .map(|p| p.as_str().to_string())
                .collect(),
            meta,
            latest_save,
            updated_at: self.updated_at,
        })
    }
}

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
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

const WISH_COLS: &str =
    "id, title, igdb_id, steam_appid, platform, status, game_id, notes, created_at, updated_at";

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
        "INSERT INTO wishlist (title, igdb_id, steam_appid, platform, status, notes, created_at, updated_at) \
         VALUES (?, ?, ?, ?, 'wanted', ?, ?, ?)",
    )
    .bind(item.title.trim())
    .bind(item.igdb_id.map(|v| v as i64))
    .bind(item.steam_appid.map(|v| v as i64))
    .bind(&item.platform)
    .bind(&item.notes)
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
    Ok(())
}
