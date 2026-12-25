//! Expected game sizes, known before anything is downloaded: shown on Discover pages and the
//! wishlist, and the yardstick for unpack progress when the source does not say how much it
//! holds.
//!
//! Sources, best first:
//! 1. Steam's depots through `api.steamcmd.net` (what Steam itself installs, to the byte). A
//!    community service: when it is down, the next source answers.
//! 2. The "Storage: N GB" line of the Steam store's system requirements.
//! 3. For games not on Steam, the size of GOG's Windows installer.
//!
//! Sizes are kept for `[sizes] refresh_days` (30). Lists only show sizes already kept, so
//! browsing sends no requests; opening a store page looks one up, and a background pass covers
//! the wishlist.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use anyhow::Context;
use plume_core::api::{DiscoverItem, GameSize, SizeKind, WishlistStatus};
use serde_json::Value;
use sqlx::SqlitePool;
use tokio::sync::Notify;

use crate::discover::html::html_to_text;
use crate::AppState;

const TIMEOUT: Duration = Duration::from_secs(8);
const GAP: Duration = Duration::from_millis(400);
/// Wishlist items looked up per background pass.
const BATCH: usize = 40;
const PASS_EVERY: Duration = Duration::from_secs(3600);
/// How long steamcmd.net is left alone after it failed.
const STEAMCMD_PAUSE_SECS: i64 = 600;
/// An unknown size, or one from a second-best source, is looked up again after this long.
const RETRY_SECS: i64 = 86_400;

/// Worker wake-up and the steamcmd.net pause; lives in `AppState`.
#[derive(Default)]
pub struct Shared {
    notify: Notify,
    steamcmd_paused_until: AtomicI64,
}

impl Shared {
    /// Look new wishlist items up now.
    pub fn wake(&self) {
        self.notify.notify_one();
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

// ---- parsing -------------------------------------------------------------------------------

/// A number that Steam's app info writes as a string.
fn num(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.parse().ok())
}

/// Installed size, download size and DLC size of an app's depots
/// (`data.<appid>` of `api.steamcmd.net/v1/info/<appid>`): what a Windows PC in English gets.
/// `None` without a public Windows build.
pub fn parse_depots(app: &Value) -> Option<(u64, Option<u64>, Option<u64>)> {
    let (mut size, mut download, mut dlc) = (0u64, 0u64, 0u64);
    for (id, d) in app["depots"].as_object()? {
        // `branches`, `baselanguages`, ... sit next to the numbered depots; a shared depot
        // (DirectX, Visual C++) belongs to another app.
        if id.parse::<u64>().is_err() || !d["depotfromapp"].is_null() {
            continue;
        }
        let cfg = &d["config"];
        let text = |k: &str| cfg[k].as_str().unwrap_or_default();
        let os = text("oslist");
        if !os.is_empty() && !os.split(',').any(|o| o.trim() == "windows") {
            continue;
        }
        let lang = text("language");
        if !lang.is_empty() && lang != "english" {
            continue;
        }
        if num(&cfg["lowviolence"]) == Some(1) {
            continue;
        }
        let public = &d["manifests"]["public"];
        let Some(bytes) = num(&public["size"]) else {
            continue;
        };
        if d["dlcappid"].is_null() {
            size = size.saturating_add(bytes);
            download = download.saturating_add(num(&public["download"]).unwrap_or(0));
        } else {
            dlc = dlc.saturating_add(bytes);
        }
    }
    let some = |n: u64| (n > 0).then_some(n);
    some(size).map(|s| (s, some(download), some(dlc)))
}

/// Disk space in a store page's requirements (`pc_requirements`, HTML):
/// `Storage: 60 GB available space`, `Hard Drive: 1,5 GB`.
pub fn parse_stated(html: &str) -> Option<u64> {
    let text = html_to_text(html).to_lowercase();
    [
        "storage:",
        "hard drive:",
        "hard disk space:",
        "hard disk:",
        "disk space:",
    ]
    .iter()
    .find_map(|label| {
        let at = text.find(label)? + label.len();
        parse_amount(text[at..].lines().next()?)
    })
}

/// The first `<number> <KB|MB|GB|TB>` of a line.
fn parse_amount(line: &str) -> Option<u64> {
    let start = line.find(|c: char| c.is_ascii_digit())?;
    let rest = &line[start..];
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
        .unwrap_or(rest.len());
    let raw = rest[..end].trim_end_matches(['.', ',']);
    // "1,500 MB" groups thousands; "1,5 GB" is a decimal comma.
    let n: f64 = match raw.rsplit_once(',') {
        Some((_, tail)) if tail.len() == 3 => raw.replace(',', ""),
        _ => raw.replace(',', "."),
    }
    .parse()
    .ok()?;
    let unit = rest[end..].trim_start();
    let scale = [("tb", 40), ("gb", 30), ("mb", 20), ("kb", 10)]
        .iter()
        .find(|(u, _)| unit.starts_with(u))
        .map(|(_, shift)| 1u64 << shift)?;
    let bytes = n * scale as f64;
    (bytes >= 1.0).then_some(bytes as u64)
}

/// Size of GOG's Windows installer (`products/<id>?expand=downloads`), English if there is one.
pub fn parse_gog(product: &Value) -> Option<u64> {
    let windows: Vec<&Value> = product["downloads"]["installers"]
        .as_array()?
        .iter()
        .filter(|i| i["os"].as_str() == Some("windows"))
        .collect();
    windows
        .iter()
        .find(|i| i["language"].as_str() == Some("en"))
        .or(windows.first())
        .and_then(|i| num(&i["total_size"]))
        .filter(|n| *n > 0)
}

// ---- lookups -------------------------------------------------------------------------------

/// An answer about one store id. `size` is `None` when the store does not know.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Kept {
    size: Option<GameSize>,
    partial: bool,
    checked_at: i64,
}

impl Kept {
    fn stale(&self, refresh_days: u64, now: i64) -> bool {
        let keep = if self.partial || self.size.is_none() {
            RETRY_SECS
        } else {
            refresh_days.max(1) as i64 * 86_400
        };
        now - self.checked_at >= keep
    }
}

async fn get_json(state: &AppState, url: String) -> anyhow::Result<Value> {
    let r = state
        .http()
        .get(&url)
        .timeout(TIMEOUT)
        .send()
        .await
        .with_context(|| format!("GET {url}"))?;
    anyhow::ensure!(r.status().is_success(), "{url} returned {}", r.status());
    r.json().await.with_context(|| format!("decoding {url}"))
}

fn base(options: [Option<&str>; 3]) -> String {
    let url = options.into_iter().flatten().next().unwrap_or_default();
    url.trim_end_matches('/').to_string()
}

fn sized(kind: SizeKind, bytes: u64, checked_at: i64) -> GameSize {
    GameSize {
        kind,
        bytes,
        download_bytes: None,
        dlc_bytes: None,
        checked_at,
    }
}

/// Steam's depots; `Err` when the service does not answer (or is being left alone).
async fn fetch_depots(state: &AppState, appid: u64) -> anyhow::Result<Option<GameSize>> {
    let paused = &state.sizes().steamcmd_paused_until;
    anyhow::ensure!(
        now() >= paused.load(Ordering::Relaxed),
        "steamcmd.net failed recently"
    );
    let cfg = &state.config().sizes;
    let url = format!(
        "{}/v1/info/{appid}",
        base([
            cfg.steamcmd_base_url.as_deref(),
            Some("https://api.steamcmd.net"),
            None,
        ])
    );
    let v = match get_json(state, url).await {
        Ok(v) => v,
        Err(e) => {
            paused.store(now() + STEAMCMD_PAUSE_SECS, Ordering::Relaxed);
            return Err(e);
        }
    };
    Ok(
        parse_depots(&v["data"][appid.to_string()]).map(|(bytes, download, dlc)| GameSize {
            download_bytes: download,
            dlc_bytes: dlc,
            ..sized(SizeKind::Installed, bytes, now())
        }),
    )
}

/// The store page's disk space requirement.
async fn fetch_stated(state: &AppState, appid: u64) -> anyhow::Result<Option<GameSize>> {
    let url = format!(
        "{}/api/appdetails?appids={appid}&l=en",
        base([
            state.config().sizes.steam_store_base_url.as_deref(),
            state.config().metadata.steam_store_base_url.as_deref(),
            Some("https://store.steampowered.com"),
        ])
    );
    let v = get_json(state, url).await?;
    // An empty array instead of an object when the page lists none.
    let req = &v[appid.to_string()]["data"]["pc_requirements"];
    Ok(["minimum", "recommended"]
        .iter()
        .find_map(|k| parse_stated(req[*k].as_str()?))
        .map(|b| sized(SizeKind::Stated, b, now())))
}

async fn fetch_steam(state: &AppState, appid: u64) -> anyhow::Result<Kept> {
    let depots = fetch_depots(state, appid).await;
    if let Err(e) = &depots {
        tracing::debug!(appid, error = %format!("{e:#}"), "steam depot sizes unavailable");
    }
    let partial = depots.is_err();
    let size = match depots.ok().flatten() {
        Some(s) => Some(s),
        None => fetch_stated(state, appid).await?,
    };
    Ok(Kept {
        size,
        partial,
        checked_at: now(),
    })
}

async fn fetch_gog(state: &AppState, id: u64) -> anyhow::Result<Kept> {
    let url = format!(
        "{}/products/{id}?expand=downloads",
        base([
            state.config().sizes.gog_api_base_url.as_deref(),
            state.config().discover.gog_api_base_url.as_deref(),
            Some(crate::discover::gog::DEFAULT_API),
        ])
    );
    let v = get_json(state, url).await?;
    Ok(Kept {
        size: parse_gog(&v).map(|b| sized(SizeKind::Download, b, now())),
        partial: false,
        checked_at: now(),
    })
}

// ---- persistence ---------------------------------------------------------------------------

type Row = (
    String,
    Option<String>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    i64,
    i64,
);

const COLS: &str = "key, kind, bytes, download_bytes, dlc_bytes, partial, checked_at";

fn from_row(r: Row) -> (String, Kept) {
    let (key, kind, bytes, download, dlc, partial, checked_at) = r;
    let size = kind
        .as_deref()
        .and_then(SizeKind::parse)
        .zip(bytes)
        .map(|(kind, bytes)| GameSize {
            download_bytes: download.map(|n| n as u64),
            dlc_bytes: dlc.map(|n| n as u64),
            ..sized(kind, bytes as u64, checked_at)
        });
    let kept = Kept {
        size,
        partial: partial != 0,
        checked_at,
    };
    (key, kept)
}

fn steam_key(id: u64) -> String {
    format!("steam:{id}")
}

fn gog_key(id: u64) -> String {
    format!("gog:{id}")
}

/// Every size kept, for lists.
#[derive(Debug, Default)]
pub struct Sizes(HashMap<String, GameSize>);

impl Sizes {
    /// The size by Steam app id, else by GOG id.
    pub fn get(&self, steam_appid: Option<u64>, gog_id: Option<u64>) -> Option<GameSize> {
        [steam_appid.map(steam_key), gog_id.map(gog_key)]
            .into_iter()
            .flatten()
            .find_map(|k| self.0.get(&k).cloned())
    }

    pub fn apply(&self, items: &mut [DiscoverItem]) {
        for i in items {
            i.size = self.get(i.steam_appid, i.gog_id);
        }
    }
}

pub async fn all(pool: &SqlitePool) -> sqlx::Result<Sizes> {
    let rows: Vec<Row> = sqlx::query_as(&format!(
        "SELECT {COLS} FROM game_sizes WHERE bytes IS NOT NULL"
    ))
    .fetch_all(pool)
    .await?;
    Ok(Sizes(
        rows.into_iter()
            .map(from_row)
            .filter_map(|(k, v)| Some((k, v.size?)))
            .collect(),
    ))
}

async fn get(pool: &SqlitePool, key: &str) -> sqlx::Result<Option<Kept>> {
    let row: Option<Row> = sqlx::query_as(&format!("SELECT {COLS} FROM game_sizes WHERE key = ?"))
        .bind(key)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|r| from_row(r).1))
}

async fn put(pool: &SqlitePool, key: &str, k: &Kept) -> sqlx::Result<()> {
    let s = k.size.as_ref();
    sqlx::query(&format!(
        "INSERT OR REPLACE INTO game_sizes ({COLS}) VALUES (?, ?, ?, ?, ?, ?, ?)"
    ))
    .bind(key)
    .bind(s.map(|s| s.kind.as_str()))
    .bind(s.map(|s| s.bytes as i64))
    .bind(s.and_then(|s| s.download_bytes).map(|n| n as i64))
    .bind(s.and_then(|s| s.dlc_bytes).map(|n| n as i64))
    .bind(k.partial as i64)
    .bind(k.checked_at)
    .execute(pool)
    .await?;
    Ok(())
}

// ---- service -------------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum StoreId {
    Steam(u64),
    Gog(u64),
}

impl AppState {
    /// One store's answer: the kept one while fresh, else a new lookup.
    async fn size_by(&self, id: StoreId) -> Option<GameSize> {
        let key = match id {
            StoreId::Steam(i) => steam_key(i),
            StoreId::Gog(i) => gog_key(i),
        };
        let kept = get(self.db(), &key).await.ok().flatten();
        if let Some(k) = &kept {
            if !k.stale(self.config().sizes.refresh_days, now()) {
                return k.size.clone();
            }
        }
        let fetched = match id {
            StoreId::Steam(i) => fetch_steam(self, i).await,
            StoreId::Gog(i) => fetch_gog(self, i).await,
        };
        let old = kept.and_then(|k| k.size);
        let mut new = match fetched {
            Ok(n) => n,
            Err(e) => {
                tracing::debug!(key, error = %format!("{e:#}"), "size lookup failed");
                return old;
            }
        };
        // With the depots out of reach, sizes they gave earlier beat the store page's estimate.
        if new.partial {
            if let Some(o) = old.filter(|o| o.kind == SizeKind::Installed) {
                new.size = Some(o);
            }
        }
        if let Err(e) = put(self.db(), &key, &new).await {
            tracing::warn!(key, error = %e, "storing a game size failed");
        }
        new.size
    }

    /// The expected size of a game: by Steam app id, else by GOG id. Looked up when not kept or
    /// old. `None` when sizes are off or no store knows.
    pub async fn size_for(
        &self,
        steam_appid: Option<u64>,
        gog_id: Option<u64>,
    ) -> Option<GameSize> {
        if !self.config().sizes.enabled {
            return None;
        }
        if let Some(id) = steam_appid {
            if let Some(s) = self.size_by(StoreId::Steam(id)).await {
                return Some(s);
            }
        }
        self.size_by(StoreId::Gog(gog_id?)).await
    }

    /// The expected size of a library game, by its own ids or those of the wish it came from.
    pub(crate) async fn size_for_game(&self, game_id: &str) -> Option<GameSize> {
        let game = crate::gameinfo::get(self, game_id).await.ok().flatten()?;
        let launch = crate::launch::get_launch_row(self.db(), game_id)
            .await
            .ok()
            .flatten();
        let mut steam = game.meta.steam_appid;
        let mut gog = launch.and_then(|l| l.gog_id).map(|v| v as u64);
        if steam.is_none() && gog.is_none() {
            let key = crate::discover::loose_key(&game.title);
            let wishes = crate::db::list_wishlist(self.db()).await.ok()?;
            let wish = wishes.into_iter().find(|w| {
                w.game_id.as_deref() == Some(game_id)
                    || (!key.is_empty() && crate::discover::loose_key(&w.title) == key)
            })?;
            steam = wish.steam_appid.map(|v| v as u64);
            gog = wish.gog_id.map(|v| v as u64);
        }
        self.size_for(steam, gog).await
    }

    /// One background pass: wishlist items without a fresh size.
    pub async fn size_pass(&self) -> anyhow::Result<usize> {
        let days = self.config().sizes.refresh_days;
        let mut done = 0;
        let mut wanted: Vec<(Option<u64>, Option<u64>)> = Vec::new();
        for w in crate::db::list_wishlist(self.db()).await? {
            if w.status == WishlistStatus::Available.as_str() {
                continue;
            }
            wanted.push((w.steam_appid.map(|v| v as u64), w.gog_id.map(|v| v as u64)));
        }
        // Save-only games show their expected size too.
        for g in crate::db::list_games(self.db()).await? {
            if !g.save_only {
                continue;
            }
            let md: Option<plume_core::api::GameMetadata> =
                crate::db::get_metadata(self.db(), &g.id)
                    .await?
                    .and_then(|m| m.metadata_json)
                    .and_then(|j| serde_json::from_str(&j).ok());
            let steam = g
                .steam_appid
                .map(|v| v as u64)
                .or(md.and_then(|m| m.steam_appid));
            wanted.push((steam, None));
        }
        for (steam, gog) in wanted {
            let Some(key) = steam.map(steam_key).or(gog.map(gog_key)) else {
                continue;
            };
            let kept = get(self.db(), &key).await?;
            if kept.is_some_and(|k| !k.stale(days, now())) {
                continue;
            }
            self.size_for(steam, gog).await;
            done += 1;
            if done >= BATCH {
                break;
            }
            tokio::time::sleep(GAP).await;
        }
        Ok(done)
    }

    pub(crate) fn spawn_size_worker(&self) {
        if !self.config().sizes.enabled {
            return;
        }
        let st = self.clone();
        tokio::spawn(async move {
            // After the startup scan and metadata have settled.
            tokio::time::sleep(Duration::from_secs(30)).await;
            loop {
                match st.size_pass().await {
                    Ok(n) if n > 0 => tracing::info!(games = n, "game sizes looked up"),
                    Ok(_) => {}
                    Err(e) => tracing::warn!(error = %format!("{e:#}"), "game size pass failed"),
                }
                let _ = tokio::time::timeout(PASS_EVERY, st.sizes().notify.notified()).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const GB: u64 = 1 << 30;

    #[test]
    fn depots_count_the_english_windows_build() {
        let depot = |size: u64, extra: Value| {
            let mut d = json!({"manifests": {"public": {
                "size": size.to_string(), "download": (size / 2).to_string()}}});
            for (k, v) in extra.as_object().unwrap() {
                d[k] = v.clone();
            }
            d
        };
        let app = json!({"depots": {
            "101": depot(50 * GB, json!({})),
            "102": depot(2 * GB, json!({"config": {"oslist": "windows", "language": ""}})),
            "103": depot(GB, json!({"config": {"language": "english"}})),
            "104": depot(3 * GB, json!({"config": {"language": "german"}})),
            "105": depot(40 * GB, json!({"config": {"oslist": "macos,linux"}})),
            "106": depot(15 * GB, json!({"dlcappid": "999"})),
            "107": depot(GB, json!({"config": {"lowviolence": "1"}})),
            "228989": depot(GB, json!({"depotfromapp": "228980", "sharedinstall": "1"})),
            "108": {"encryptedmanifests": {}},
            "branches": {"public": {"buildid": "1"}},
            "baselanguages": "english"
        }});
        assert_eq!(
            parse_depots(&app),
            Some((53 * GB, Some(53 * GB / 2), Some(15 * GB)))
        );
        assert_eq!(parse_depots(&json!({})), None);
        assert_eq!(
            parse_depots(&json!({"depots": {"1": {"config": {"oslist": "linux"},
                "manifests": {"public": {"size": "5"}}}}})),
            None
        );
    }

    #[test]
    fn stated_storage() {
        let html = "<strong>Minimum:</strong><br><ul class=\"bb_ul\"><li><strong>Memory:</strong> \
                    12 GB RAM<br></li><li><strong>Storage:</strong> 60 GB available space<br></li></ul>";
        assert_eq!(parse_stated(html), Some(60 * GB));
        let old = "<strong>Hard Drive:</strong> 1,5 GB HD space<br>";
        assert_eq!(parse_stated(old), Some(3 * GB / 2));
        assert_eq!(
            parse_stated("<li><strong>Storage:</strong> 1,500 MB available space</li>"),
            Some(1500 << 20)
        );
        assert_eq!(parse_stated("<strong>Memory:</strong> 8 GB RAM<br>"), None);
        assert_eq!(parse_stated("<strong>Storage:</strong> SSD required"), None);
    }

    #[test]
    fn gog_installers() {
        let v = json!({"downloads": {"installers": [
            {"os": "linux", "language": "en", "total_size": 5},
            {"os": "windows", "language": "de", "total_size": 7},
            {"os": "windows", "language": "en", "total_size": 9}
        ]}});
        assert_eq!(parse_gog(&v), Some(9));
        // A pack has no installer of its own.
        assert_eq!(parse_gog(&json!({"downloads": {"installers": []}})), None);
    }

    #[test]
    fn staleness() {
        let k = |size: bool, partial| Kept {
            size: size.then(|| sized(SizeKind::Installed, 1, 0)),
            partial,
            checked_at: 0,
        };
        let day = 86_400;
        assert!(!k(true, false).stale(30, 29 * day));
        assert!(k(true, false).stale(30, 30 * day));
        // Unknown and second-best answers are asked for again the next day.
        assert!(k(false, false).stale(30, day));
        assert!(k(true, true).stale(30, day));
    }
}
