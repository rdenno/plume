//! Linux compatibility ratings, like the Deck badge in Steam: ProtonDB's community tier and
//! Valve's Steam Deck review, looked up by Steam app id.
//!
//! Neither has a documented API. ProtonDB's summary endpoint and the store's Deck report are
//! what their own pages use; both are keyless. Ratings change slowly, so a lookup is kept for
//! `[compat] refresh_days` (14). A background pass looks up library games (a few per hour, a
//! short pause between requests); Discover pages look an item up when it is opened.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::Context;
use plume_core::api::LinuxCompat;
use sqlx::SqlitePool;

use crate::AppState;

const TIMEOUT: Duration = Duration::from_secs(10);
const GAP: Duration = Duration::from_millis(400);
/// Games looked up per background pass.
const BATCH: usize = 40;
const PASS_EVERY: Duration = Duration::from_secs(3600);

/// `resolved_category` of the store's Deck report.
pub fn deck_status(category: i64) -> &'static str {
    match category {
        1 => "unsupported",
        2 => "playable",
        3 => "verified",
        _ => "unknown",
    }
}

/// `#SteamDeckVerified_TestResult_ControllerGlyphsDoNotMatchDeckDevice` ->
/// `Controller glyphs do not match deck device`.
pub fn deck_note(loc_token: &str) -> String {
    let t = loc_token.trim_start_matches('#');
    let t = t.rsplit_once("TestResult_").map_or(t, |(_, r)| r);
    let mut out = String::new();
    for (i, c) in t.chars().enumerate() {
        if c == '_' {
            out.push(' ');
        } else if c.is_ascii_uppercase() && i > 0 {
            out.push(' ');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

struct Sources {
    protondb: String,
    store: String,
}

fn sources(state: &AppState) -> Sources {
    let c = &state.config().compat;
    let trim = |s: &str| s.trim_end_matches('/').to_string();
    Sources {
        protondb: trim(
            c.protondb_base_url
                .as_deref()
                .unwrap_or("https://www.protondb.com"),
        ),
        store: trim(
            c.steam_store_base_url
                .as_deref()
                .or(state.config().metadata.steam_store_base_url.as_deref())
                .unwrap_or("https://store.steampowered.com"),
        ),
    }
}

/// What a lookup learned; a source that did not answer leaves its fields unset.
struct Fetched {
    compat: LinuxCompat,
    proton: bool,
    deck: bool,
}

/// Look both sources up. `Err` when neither answered (nothing is stored then).
async fn fetch(state: &AppState, appid: u64) -> anyhow::Result<Fetched> {
    let src = sources(state);
    let http = state.http();
    let mut out = LinuxCompat {
        steam_appid: appid,
        checked_at: chrono::Utc::now().timestamp(),
        ..Default::default()
    };
    let (mut proton_ok, mut deck_ok) = (false, false);

    let proton = http
        .get(format!(
            "{}/api/v1/reports/summaries/{appid}.json",
            src.protondb
        ))
        .timeout(TIMEOUT)
        .send()
        .await;
    match proton {
        // No reports yet is an answer.
        Ok(r) if r.status() == reqwest::StatusCode::NOT_FOUND => {
            out.proton_tier = Some("pending".into());
            proton_ok = true;
        }
        Ok(r) if r.status().is_success() => {
            let v: serde_json::Value = r.json().await.unwrap_or_default();
            let s = |k: &str| v[k].as_str().map(str::to_string);
            out.proton_tier = s("tier");
            out.proton_trending = s("trendingTier");
            out.proton_confidence = s("confidence");
            out.proton_reports = v["total"].as_u64().map(|n| n.min(u32::MAX as u64) as u32);
            proton_ok = true;
        }
        Ok(r) => tracing::debug!(appid, status = %r.status(), "protondb lookup refused"),
        Err(e) => tracing::debug!(appid, error = %e, "protondb lookup failed"),
    }

    tokio::time::sleep(GAP).await;
    let deck = http
        .get(format!(
            "{}/saleaction/ajaxgetdeckappcompatibilityreport?nAppID={appid}&l=english",
            src.store
        ))
        .timeout(TIMEOUT)
        .send()
        .await;
    match deck {
        Ok(r) if r.status().is_success() => {
            let v: serde_json::Value = r.json().await.unwrap_or_default();
            let res = &v["results"];
            if res.is_object() {
                out.deck_status =
                    Some(deck_status(res["resolved_category"].as_i64().unwrap_or(0)).into());
                // display_type 4 is a passed check, 1 an aside; 2 and 3 are what to know.
                out.deck_notes = res["resolved_items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|i| matches!(i["display_type"].as_i64(), Some(2 | 3)))
                    .filter_map(|i| i["loc_token"].as_str().map(deck_note))
                    .collect();
            } else {
                // `{"success":1,"results":[]}`: never reviewed.
                out.deck_status = Some("unknown".into());
            }
            deck_ok = true;
        }
        Ok(r) => tracing::debug!(appid, status = %r.status(), "deck report refused"),
        Err(e) => tracing::debug!(appid, error = %e, "deck report failed"),
    }
    anyhow::ensure!(
        proton_ok || deck_ok,
        "neither ProtonDB nor the Steam store answered"
    );
    Ok(Fetched {
        compat: out,
        proton: proton_ok,
        deck: deck_ok,
    })
}

type Row = (
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<String>,
    String,
    i64,
);

fn from_row(r: Row) -> LinuxCompat {
    let (appid, tier, trending, confidence, reports, deck, notes, checked) = r;
    LinuxCompat {
        steam_appid: appid as u64,
        proton_tier: tier,
        proton_trending: trending,
        proton_confidence: confidence,
        proton_reports: reports.map(|n| n.max(0) as u32),
        deck_status: deck,
        deck_notes: serde_json::from_str(&notes).unwrap_or_default(),
        checked_at: checked,
    }
}

const COLS: &str = "steam_appid, proton_tier, proton_trending, proton_confidence, \
                    proton_reports, deck_status, deck_notes_json, checked_at";

pub async fn all(pool: &SqlitePool) -> sqlx::Result<HashMap<u64, LinuxCompat>> {
    let rows: Vec<Row> = sqlx::query_as(&format!("SELECT {COLS} FROM linux_compat"))
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(from_row)
        .map(|c| (c.steam_appid, c))
        .collect())
}

pub async fn get(pool: &SqlitePool, appid: u64) -> sqlx::Result<Option<LinuxCompat>> {
    let row: Option<Row> = sqlx::query_as(&format!(
        "SELECT {COLS} FROM linux_compat WHERE steam_appid = ?"
    ))
    .bind(appid as i64)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(from_row))
}

async fn put(pool: &SqlitePool, c: &LinuxCompat) -> sqlx::Result<()> {
    sqlx::query(&format!(
        "INSERT INTO linux_compat ({COLS}) VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(steam_appid) DO UPDATE SET proton_tier = excluded.proton_tier, \
         proton_trending = excluded.proton_trending, \
         proton_confidence = excluded.proton_confidence, \
         proton_reports = excluded.proton_reports, deck_status = excluded.deck_status, \
         deck_notes_json = excluded.deck_notes_json, checked_at = excluded.checked_at"
    ))
    .bind(c.steam_appid as i64)
    .bind(&c.proton_tier)
    .bind(&c.proton_trending)
    .bind(&c.proton_confidence)
    .bind(c.proton_reports.map(i64::from))
    .bind(&c.deck_status)
    .bind(serde_json::to_string(&c.deck_notes).unwrap_or_else(|_| "[]".into()))
    .bind(c.checked_at)
    .execute(pool)
    .await?;
    Ok(())
}

impl AppState {
    fn compat_stale(&self, c: &LinuxCompat, now: i64) -> bool {
        let days = self.config().compat.refresh_days.max(1) as i64;
        now - c.checked_at >= days * 86_400
    }

    /// Look `appid` up now and keep the result.
    pub async fn refresh_compat(&self, appid: u64) -> anyhow::Result<LinuxCompat> {
        let f = fetch(self, appid).await?;
        let mut c = f.compat;
        // A source that did not answer this time keeps what it said before.
        if let Some(old) = get(self.db(), appid).await? {
            if !f.proton {
                c.proton_tier = old.proton_tier;
                c.proton_trending = old.proton_trending;
                c.proton_confidence = old.proton_confidence;
                c.proton_reports = old.proton_reports;
            }
            if !f.deck {
                c.deck_status = old.deck_status;
                c.deck_notes = old.deck_notes;
            }
        }
        put(self.db(), &c).await.context("storing linux compat")?;
        Ok(c)
    }

    /// The kept rating, looked up first when missing or old (for a page being opened).
    /// `None` when compat is off or nothing could be learned.
    pub async fn compat_for(&self, appid: u64) -> Option<LinuxCompat> {
        if !self.config().compat.enabled {
            return None;
        }
        let kept = get(self.db(), appid).await.ok().flatten();
        let now = chrono::Utc::now().timestamp();
        match kept {
            Some(c) if !self.compat_stale(&c, now) => Some(c),
            kept => self.refresh_compat(appid).await.ok().or(kept),
        }
    }

    /// One background pass: library games with a Steam app id and no fresh rating.
    async fn compat_pass(&self) -> anyhow::Result<usize> {
        let games = crate::gameinfo::list(self).await?;
        let kept = all(self.db()).await?;
        let now = chrono::Utc::now().timestamp();
        let mut todo: Vec<u64> = games
            .iter()
            .filter_map(|g| g.meta.steam_appid)
            .filter(|id| kept.get(id).is_none_or(|c| self.compat_stale(c, now)))
            .collect();
        todo.sort_unstable();
        todo.dedup();
        let mut done = 0;
        for appid in todo.into_iter().take(BATCH) {
            match self.refresh_compat(appid).await {
                Ok(_) => done += 1,
                Err(e) => tracing::debug!(appid, error = %format!("{e:#}"), "compat lookup failed"),
            }
            tokio::time::sleep(GAP).await;
        }
        Ok(done)
    }

    pub(crate) fn spawn_compat_worker(&self) {
        if !self.config().compat.enabled {
            return;
        }
        let st = self.clone();
        tokio::spawn(async move {
            // After the startup scan and metadata have settled.
            tokio::time::sleep(Duration::from_secs(30)).await;
            loop {
                match st.compat_pass().await {
                    Ok(n) if n > 0 => tracing::info!(games = n, "linux compatibility looked up"),
                    Ok(_) => {}
                    Err(e) => tracing::warn!(error = %format!("{e:#}"), "linux compat pass failed"),
                }
                tokio::time::sleep(PASS_EVERY).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_and_notes() {
        assert_eq!(deck_status(3), "verified");
        assert_eq!(deck_status(2), "playable");
        assert_eq!(deck_status(1), "unsupported");
        assert_eq!(deck_status(0), "unknown");
        assert_eq!(
            deck_note("#SteamDeckVerified_TestResult_ControllerGlyphsDoNotMatchDeckDevice"),
            "Controller glyphs do not match deck device"
        );
        assert_eq!(
            deck_note("#SteamOS_TestResult_GameStartupFunctional"),
            "Game startup functional"
        );
    }
}
