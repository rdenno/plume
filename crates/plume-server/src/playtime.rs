//! Play time storage: the session log, now-playing heartbeats and per-game totals.

use std::collections::HashMap;

use plume_core::playtime::{
    summarize, NowPlaying, PlayPlatform, PlaySession, Playtime, PlaytimeSummary,
    NOW_PLAYING_STALE_SECS, TWO_WEEKS_SECS,
};
use sqlx::{FromRow, SqlitePool};

#[derive(FromRow)]
struct SessionRow {
    id: String,
    device_id: String,
    device_name: Option<String>,
    platform: String,
    started_at: i64,
    ended_at: i64,
    secs: i64,
}

impl SessionRow {
    fn into_session(self) -> Option<PlaySession> {
        Some(PlaySession {
            id: self.id,
            device_id: self.device_id,
            device_name: self.device_name,
            platform: PlayPlatform::parse(&self.platform)?,
            started_at: self.started_at,
            ended_at: self.ended_at,
            secs: self.secs.max(0) as u64,
        })
    }
}

#[derive(FromRow)]
struct NowRow {
    game_id: String,
    device_id: String,
    device_name: Option<String>,
    platform: String,
    session_id: String,
    started_at: i64,
    secs: i64,
    heartbeat_at: i64,
}

impl NowRow {
    fn into_now(self) -> Option<(String, NowPlaying)> {
        Some((
            self.game_id,
            NowPlaying {
                session_id: self.session_id,
                device_id: self.device_id,
                device_name: self.device_name,
                platform: PlayPlatform::parse(&self.platform)?,
                started_at: self.started_at,
                secs: self.secs.max(0) as u64,
                heartbeat_at: self.heartbeat_at,
            },
        ))
    }
}

/// Store sessions; ids already present are ignored. Returns the sessions that were new.
pub async fn insert_sessions(
    pool: &SqlitePool,
    game_id: &str,
    sessions: Vec<PlaySession>,
    now: i64,
) -> sqlx::Result<Vec<PlaySession>> {
    let mut tx = pool.begin().await?;
    let mut added = Vec::new();
    for s in sessions {
        let s = s.sanitized();
        let r = sqlx::query(
            "INSERT INTO play_sessions (id, game_id, device_id, device_name, platform, \
             started_at, ended_at, secs, received_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(id) DO NOTHING",
        )
        .bind(&s.id)
        .bind(game_id)
        .bind(&s.device_id)
        .bind(&s.device_name)
        .bind(s.platform.as_str())
        .bind(s.started_at)
        .bind(s.ended_at)
        .bind(s.secs as i64)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        if r.rows_affected() > 0 {
            // The session is over: its device is no longer playing this game.
            sqlx::query(
                "DELETE FROM now_playing WHERE game_id = ? AND device_id = ? AND session_id = ?",
            )
            .bind(game_id)
            .bind(&s.device_id)
            .bind(&s.id)
            .execute(&mut *tx)
            .await?;
            added.push(s);
        }
    }
    tx.commit().await?;
    Ok(added)
}

pub async fn put_now_playing(
    pool: &SqlitePool,
    game_id: &str,
    np: &NowPlaying,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO now_playing (game_id, device_id, device_name, platform, session_id, \
         started_at, secs, heartbeat_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(game_id, device_id) DO UPDATE SET device_name = excluded.device_name, \
         platform = excluded.platform, session_id = excluded.session_id, \
         started_at = excluded.started_at, secs = excluded.secs, \
         heartbeat_at = excluded.heartbeat_at",
    )
    .bind(game_id)
    .bind(&np.device_id)
    .bind(&np.device_name)
    .bind(np.platform.as_str())
    .bind(&np.session_id)
    .bind(np.started_at)
    .bind(np.secs as i64)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn clear_now_playing(
    pool: &SqlitePool,
    game_id: &str,
    device_id: &str,
) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM now_playing WHERE game_id = ? AND device_id = ?")
        .bind(game_id)
        .bind(device_id)
        .execute(pool)
        .await?;
    Ok(())
}

async fn now_rows(pool: &SqlitePool, game_id: Option<&str>, now: i64) -> sqlx::Result<Vec<NowRow>> {
    sqlx::query_as(
        "SELECT game_id, device_id, device_name, platform, session_id, started_at, secs, \
         heartbeat_at FROM now_playing WHERE heartbeat_at >= ? AND (? IS NULL OR game_id = ?) \
         ORDER BY heartbeat_at DESC",
    )
    .bind(now - NOW_PLAYING_STALE_SECS)
    .bind(game_id)
    .bind(game_id)
    .fetch_all(pool)
    .await
}

/// Full breakdown for one game.
pub async fn playtime(pool: &SqlitePool, game_id: &str, now: i64) -> sqlx::Result<Playtime> {
    let rows: Vec<SessionRow> = sqlx::query_as(
        "SELECT id, device_id, device_name, platform, started_at, ended_at, secs \
         FROM play_sessions WHERE game_id = ? ORDER BY ended_at",
    )
    .bind(game_id)
    .fetch_all(pool)
    .await?;
    let sessions: Vec<PlaySession> = rows
        .into_iter()
        .filter_map(SessionRow::into_session)
        .collect();
    let now_playing: Vec<NowPlaying> = now_rows(pool, Some(game_id), now)
        .await?
        .into_iter()
        .filter_map(NowRow::into_now)
        .map(|(_, n)| n)
        .collect();
    Ok(summarize(&sessions, &now_playing, now))
}

#[derive(FromRow)]
struct SummaryRow {
    game_id: String,
    total: i64,
    sessions: i64,
    last_played: Option<i64>,
    full_recent: i64,
}

#[derive(FromRow)]
struct StraddleRow {
    game_id: String,
    started_at: i64,
    ended_at: i64,
    secs: i64,
}

/// Summaries of every game with any play time (for game lists), computed in SQL.
pub async fn all_summaries(
    pool: &SqlitePool,
    now: i64,
) -> sqlx::Result<HashMap<String, PlaytimeSummary>> {
    let cutoff = now - TWO_WEEKS_SECS;
    let rows: Vec<SummaryRow> = sqlx::query_as(
        "SELECT game_id, SUM(secs) AS total, COUNT(*) AS sessions, MAX(ended_at) AS last_played, \
         SUM(CASE WHEN started_at >= ? THEN secs ELSE 0 END) AS full_recent \
         FROM play_sessions GROUP BY game_id",
    )
    .bind(cutoff)
    .fetch_all(pool)
    .await?;
    let mut out: HashMap<String, PlaytimeSummary> = rows
        .into_iter()
        .map(|r| {
            (
                r.game_id,
                PlaytimeSummary {
                    total_secs: r.total.max(0) as u64,
                    last_two_weeks_secs: r.full_recent.max(0) as u64,
                    last_played_at: r.last_played,
                    sessions: r.sessions.max(0) as u64,
                    now_playing: Vec::new(),
                },
            )
        })
        .collect();
    // Sessions that straddle the cutoff count proportionally (same rule as `summarize`).
    let straddle: Vec<StraddleRow> = sqlx::query_as(
        "SELECT game_id, started_at, ended_at, secs FROM play_sessions \
         WHERE started_at < ? AND ended_at > ?",
    )
    .bind(cutoff)
    .bind(cutoff)
    .fetch_all(pool)
    .await?;
    for r in straddle {
        let s = PlaySession {
            id: String::new(),
            device_id: String::new(),
            device_name: None,
            platform: PlayPlatform::Linux,
            started_at: r.started_at,
            ended_at: r.ended_at,
            secs: r.secs.max(0) as u64,
        };
        if let Some(sum) = out.get_mut(&r.game_id) {
            sum.last_two_weeks_secs += s.secs_since(cutoff);
        }
    }
    for (game, np) in now_rows(pool, None, now)
        .await?
        .into_iter()
        .filter_map(NowRow::into_now)
    {
        out.entry(game).or_default().now_playing.push(np);
    }
    Ok(out)
}

/// Summary of one game (cheap variant of [`playtime`]).
pub async fn summary(pool: &SqlitePool, game_id: &str, now: i64) -> sqlx::Result<PlaytimeSummary> {
    Ok(playtime(pool, game_id, now).await?.summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pool() -> SqlitePool {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        pool
    }

    fn sess(id: &str, start: i64, end: i64, secs: u64) -> PlaySession {
        PlaySession {
            id: id.into(),
            device_id: "dev".into(),
            device_name: Some("Deck".into()),
            platform: PlayPlatform::Proton,
            started_at: start,
            ended_at: end,
            secs,
        }
    }

    #[tokio::test]
    async fn sql_summary_matches_summarize() {
        let pool = pool().await;
        let now = 200 * 86400;
        let cutoff = now - TWO_WEEKS_SECS;
        let list = vec![
            sess("a", now - 40 * 86400, now - 40 * 86400 + 600, 600),
            sess("b", cutoff - 500, cutoff + 1500, 2000),
            sess("c", now - 3600, now - 600, 3000),
        ];
        let added = insert_sessions(&pool, "g", list.clone(), now)
            .await
            .unwrap();
        assert_eq!(added.len(), 3);
        // idempotent
        assert!(insert_sessions(&pool, "g", list, now)
            .await
            .unwrap()
            .is_empty());
        let all = all_summaries(&pool, now).await.unwrap();
        let full = playtime(&pool, "g", now).await.unwrap();
        assert_eq!(all["g"], full.summary);
        assert_eq!(full.summary.total_secs, 5600);
        assert_eq!(full.summary.last_two_weeks_secs, 1500 + 3000);
    }

    #[tokio::test]
    async fn now_playing_lifecycle() {
        let pool = pool().await;
        let np = NowPlaying {
            session_id: "s1".into(),
            device_id: "dev".into(),
            device_name: Some("Deck".into()),
            platform: PlayPlatform::Linux,
            started_at: 100,
            secs: 60,
            heartbeat_at: 0,
        };
        put_now_playing(&pool, "g", &np, 1000).await.unwrap();
        assert_eq!(
            summary(&pool, "g", 1010).await.unwrap().now_playing.len(),
            1
        );
        // stale
        assert!(summary(&pool, "g", 1000 + NOW_PLAYING_STALE_SECS + 1)
            .await
            .unwrap()
            .now_playing
            .is_empty());
        // uploading the session ends it
        insert_sessions(&pool, "g", vec![sess("s1", 100, 200, 100)], 1020)
            .await
            .unwrap();
        assert!(summary(&pool, "g", 1030)
            .await
            .unwrap()
            .now_playing
            .is_empty());
        put_now_playing(&pool, "g", &np, 1040).await.unwrap();
        clear_now_playing(&pool, "g", "dev").await.unwrap();
        assert!(summary(&pool, "g", 1050)
            .await
            .unwrap()
            .now_playing
            .is_empty());
    }
}
