//! Minimal Questarr integration API client.

use std::time::Duration;

use anyhow::{bail, Context};
use serde::{Deserialize, Serialize};

#[derive(Clone)]
pub struct QuestarrClient {
    base: String,
    /// Integration API key; set later when the bridge creates one itself.
    key: std::sync::Arc<std::sync::RwLock<String>>,
    http: reqwest::Client,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportGame {
    pub title: String,
    /// Echoed back verbatim in `results[]`; Questarr does not otherwise use it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportResult {
    Added,
    Existing,
    NotFound,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportEntry {
    #[serde(default)]
    pub external_id: Option<String>,
    #[serde(default)]
    pub title: String,
    pub result: ImportResult,
    /// Questarr's id of the game, when it was added.
    #[serde(default)]
    pub game_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ImportResponse {
    #[serde(default)]
    pub results: Vec<ImportEntry>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ping {
    pub service: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub scope: Option<String>,
}

impl QuestarrClient {
    pub fn new(base: &str, key: String) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(120)) // each new title is an IGDB lookup
            .connect_timeout(Duration::from_secs(5))
            .user_agent(concat!("plume-questarr/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            base: base.trim_end_matches('/').to_string(),
            key: std::sync::Arc::new(std::sync::RwLock::new(key)),
            http,
        })
    }

    fn key(&self) -> String {
        self.key.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn has_key(&self) -> bool {
        !self.key().is_empty()
    }

    pub fn set_key(&self, key: String) {
        *self.key.write().unwrap_or_else(|e| e.into_inner()) = key;
    }

    pub async fn ping(&self) -> anyhow::Result<Ping> {
        let r = self
            .http
            .get(format!("{}/api/integration/ping", self.base))
            .header("X-Api-Key", self.key())
            .send()
            .await
            .context("questarr: GET /ping")?;
        if !r.status().is_success() {
            bail!(
                "questarr: GET /ping returned HTTP {} (check QUESTARR_API_KEY)",
                r.status()
            );
        }
        Ok(r.json().await?)
    }

    /// `POST /api/integration/wishlist/import` (needs the `library:write` scope).
    pub async fn import_wishlist(
        &self,
        store: &str,
        games: &[ImportGame],
    ) -> anyhow::Result<ImportResponse> {
        let r = self
            .http
            .post(format!("{}/api/integration/wishlist/import", self.base))
            .header("X-Api-Key", self.key())
            .json(&serde_json::json!({ "store": store, "games": games }))
            .send()
            .await
            .context("questarr: POST /wishlist/import")?;
        let status = r.status();
        if !status.is_success() {
            let hint = if status == reqwest::StatusCode::FORBIDDEN {
                " (API key needs the library:write scope)"
            } else {
                ""
            };
            bail!("questarr: POST /wishlist/import returned HTTP {status}{hint}");
        }
        Ok(r.json().await?)
    }

    // ----- Session routes (JWT), used only by the optional search after import. -----
    // Integration API keys cannot reach these; a bearer JWT is exempt from Questarr's CSRF check.

    /// `POST /api/auth/login`; returns the session token (valid 7 days).
    pub async fn login(&self, username: &str, password: &str) -> anyhow::Result<String> {
        #[derive(Deserialize)]
        struct Login {
            token: String,
        }
        let r = self
            .http
            .post(format!("{}/api/auth/login", self.base))
            .json(&serde_json::json!({ "username": username, "password": password }))
            .send()
            .await
            .context("questarr: POST /api/auth/login")?;
        let status = r.status();
        if !status.is_success() {
            bail!("questarr: login returned HTTP {status}");
        }
        Ok(r.json::<Login>()
            .await
            .context("questarr: login response")?
            .token)
    }

    /// `PATCH /api/settings` with `lastAutoSearch: null`, so the next auto-search run is not held
    /// back by the user's Search interval. Returns the HTTP status for the caller to judge.
    pub async fn clear_last_auto_search(&self, token: &str) -> anyhow::Result<reqwest::StatusCode> {
        let r = self
            .http
            .patch(format!("{}/api/settings", self.base))
            .bearer_auth(token)
            .json(&serde_json::json!({ "lastAutoSearch": null }))
            .send()
            .await
            .context("questarr: PATCH /api/settings")?;
        Ok(r.status())
    }

    /// `POST /api/system/tasks/:name/run`: 202 started, 409 already running.
    pub async fn run_task(&self, token: &str, name: &str) -> anyhow::Result<reqwest::StatusCode> {
        let r = self
            .http
            .post(format!("{}/api/system/tasks/{name}/run", self.base))
            .bearer_auth(token)
            .send()
            .await
            .with_context(|| format!("questarr: POST /api/system/tasks/{name}/run"))?;
        Ok(r.status())
    }
}

/// Whether a key scope may call `POST /api/integration/wishlist/import`.
/// Questarr grants it to `library:write` and `all`; `admin` does not include it.
/// A Questarr game as `GET /api/games` lists it (only what the bridge reads).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QGame {
    pub id: String,
    pub title: String,
    pub igdb_id: Option<u64>,
    pub steam_app_id: Option<u64>,
    pub status: String,
    pub library_path: Option<String>,
    pub search_results_available: bool,
    pub update_search_results_available: bool,
    pub installed_version: Option<String>,
}

/// One of a game's downloads (`GET /api/games/{id}/downloads`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QGameDownload {
    /// Questarr's record id (not the download client's id, which is `download_hash`).
    pub id: String,
    pub downloader_id: String,
    pub download_hash: String,
    pub download_title: String,
    pub status: String,
    pub error_message: Option<String>,
    pub category: Option<String>,
    /// Milliseconds, or an ISO date: compared only for ordering.
    pub added_at: serde_json::Value,
}

/// A live download in a download client (`GET /api/downloads`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QLiveDownload {
    pub id: String,
    pub name: String,
    pub status: String,
    pub progress: f64,
    pub eta: Option<f64>,
    pub downloader_id: String,
    /// Bytes in all, and bytes done of the current phase.
    pub size: Option<f64>,
    pub downloaded: Option<f64>,
    /// What a debrid download is doing, filled in by the bridge: `On TorBox` while the service
    /// fetches it, `Copying from TorBox` while Questarr copies it here. See [`split_debrid`].
    #[serde(skip)]
    pub phase: Option<String>,
}

/// A release from a search for one game (`GET /api/search?query=…&gameId=…`), scored by
/// Questarr against that game.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QRelease {
    pub title: String,
    /// What Questarr fetches to grab it: a magnet, or an indexer URL that serves a .torrent
    /// or redirects to a magnet.
    pub link: String,
    /// Often the magnet itself (Prowlarr's public torrent indexers put it there).
    pub guid: Option<String>,
    pub download_type: Option<String>,
    pub seeders: Option<i64>,
    pub evaluation: Option<QEvaluation>,
}

/// Questarr's verdict on a release for a game.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QEvaluation {
    pub accepted: bool,
    pub score: f64,
    /// `exact`, `contains`, `ambiguous` or `none`.
    pub title_match: String,
    /// `main`, `update`, `dlc`, `extra` or `packs`.
    pub category: String,
    /// Why it was not accepted (`below_min_score`, ...).
    pub rejections: Vec<QRejection>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct QRejection {
    pub code: String,
}

/// A download client (`GET /api/downloaders`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct QDownloader {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    /// Free-form JSON; TorBox keeps `fetchMode` (`local` or `linkOnly`) in it.
    pub settings: Option<String>,
}

/// The service a download client fetches through when Questarr splits its bar in two halves
/// (the service fetching the torrent, then the copy to this server). TorBox in link-only mode
/// copies nothing, so it reports the service's own percentage.
pub fn debrid_service(d: &QDownloader) -> Option<&'static str> {
    match d.kind.as_str() {
        "realdebrid" => Some("Real-Debrid"),
        "torbox" => {
            let local = d
                .settings
                .as_deref()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
                .is_some_and(|v| v["fetchMode"] == "local");
            local.then_some("TorBox")
        }
        _ => None,
    }
}

/// Longer ETAs are a stalled torrent (TorBox reports 100 days with no peers), not an estimate.
const MAX_ETA_SECS: f64 = 30.0 * 86_400.0;

/// Turns Questarr's combined bar of debrid downloads into the phase it is in, each with its own
/// 0-100%: `0-50` is the service fetching the torrent, `50-99` the copy here. A torrent the
/// service already has cached starts at 50, which used to read as "half done" while nothing had
/// been copied yet. Also drops ETAs too long to mean anything.
pub fn split_debrid(live: &mut [QLiveDownload], clients: &[QDownloader]) {
    for l in live.iter_mut() {
        if l.eta.is_some_and(|e| e > MAX_ETA_SECS) {
            l.eta = None;
        }
        let Some(service) = clients
            .iter()
            .find(|c| c.id == l.downloader_id)
            .and_then(debrid_service)
        else {
            continue;
        };
        if !matches!(l.status.as_str(), "downloading" | "paused") {
            continue;
        }
        let p = l.progress.clamp(0.0, 100.0);
        // The service has every byte but not yet the files to hand out (TorBox: finished, not
        // yet `download_present`). Questarr then shows 50 with all bytes done and the
        // service's ETA, which for a finished torrent is its seeding time (about a day): not
        // a copy at 0 % with a day to go.
        let all_bytes = matches!((l.size, l.downloaded), (Some(s), Some(d)) if s > 0.0 && d >= s);
        if l.status == "downloading" && p == 50.0 && all_bytes {
            l.progress = 100.0;
            l.eta = None;
            l.phase = Some(format!("{service} is preparing the files"));
            continue;
        }
        // Questarr's fetch half tops out at 50 (round(p / 2)), its copy half starts there.
        if p < 50.0 {
            l.progress = p * 2.0;
            l.phase = Some(format!("On {service}"));
        } else {
            l.progress = ((p - 50.0) * 2.0).min(99.0);
            l.phase = Some(format!("Copying from {service}"));
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QWebhook {
    pub id: String,
    pub name: String,
    pub url: Option<String>,
    pub events: Vec<String>,
    pub enabled: bool,
}

/// Session (JWT) routes: what the web UI uses. Integration API keys cannot reach them; a
/// bearer JWT is exempt from Questarr's CSRF check.
impl QuestarrClient {
    fn session(&self, m: reqwest::Method, path: &str, token: &str) -> reqwest::RequestBuilder {
        self.http
            .request(m, format!("{}{path}", self.base))
            .bearer_auth(token)
    }

    async fn json_ok<T: serde::de::DeserializeOwned>(
        r: reqwest::RequestBuilder,
        what: &str,
    ) -> anyhow::Result<T> {
        let resp = r
            .send()
            .await
            .with_context(|| format!("questarr: {what}"))?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            let msg = serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| {
                    v["error"]
                        .as_str()
                        .or(v["message"].as_str())
                        .map(str::to_string)
                })
                .unwrap_or_default();
            bail!(StatusError {
                what: what.to_string(),
                status,
                msg
            });
        }
        resp.json()
            .await
            .with_context(|| format!("questarr: {what} response"))
    }

    /// `GET /api/auth/status`: false until the first account exists.
    pub async fn has_users(&self) -> anyhow::Result<bool> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct S {
            has_users: bool,
        }
        let s: S = Self::json_ok(
            self.http.get(format!("{}/api/auth/status", self.base)),
            "GET /api/auth/status",
        )
        .await?;
        Ok(s.has_users)
    }

    /// `POST /api/auth/setup`: create the first account (only allowed while there is none).
    pub async fn setup(
        &self,
        username: &str,
        password: &str,
        igdb: Option<(&str, &str)>,
    ) -> anyhow::Result<()> {
        let mut body = serde_json::json!({ "username": username, "password": password });
        if let Some((id, secret)) = igdb {
            body["igdbClientId"] = id.into();
            body["igdbClientSecret"] = secret.into();
        }
        let resp = self
            .http
            .post(format!("{}/api/auth/setup", self.base))
            .json(&body)
            .send()
            .await
            .context("questarr: POST /api/auth/setup")?;
        let status = resp.status();
        if !status.is_success() {
            let msg = resp
                .json::<serde_json::Value>()
                .await
                .ok()
                .and_then(|v| {
                    v["error"]
                        .as_str()
                        .or(v["message"].as_str())
                        .map(str::to_string)
                })
                .unwrap_or_default();
            bail!(StatusError {
                what: "POST /api/auth/setup".into(),
                status,
                msg,
            });
        }
        Ok(())
    }

    /// `POST /api/api-keys`: a new integration key; the raw key is only returned now.
    pub async fn create_api_key(
        &self,
        token: &str,
        name: &str,
        scope: &str,
    ) -> anyhow::Result<String> {
        #[derive(Deserialize)]
        struct K {
            key: String,
        }
        let k: K = Self::json_ok(
            self.session(reqwest::Method::POST, "/api/api-keys", token)
                .json(&serde_json::json!({ "name": name, "scope": scope })),
            "POST /api/api-keys",
        )
        .await?;
        Ok(k.key)
    }

    pub async fn webhooks(&self, token: &str) -> anyhow::Result<Vec<QWebhook>> {
        #[derive(Deserialize)]
        struct L {
            #[serde(default)]
            subscriptions: Vec<QWebhook>,
        }
        let l: L = Self::json_ok(
            self.session(reqwest::Method::GET, "/api/webhooks", token),
            "GET /api/webhooks",
        )
        .await?;
        Ok(l.subscriptions)
    }

    /// Create or (with `id`) update a webhook subscription with a secret we choose.
    pub async fn put_webhook(
        &self,
        token: &str,
        id: Option<&str>,
        name: &str,
        url: &str,
        events: &[&str],
        secret: &str,
    ) -> anyhow::Result<()> {
        let body = serde_json::json!({
            "name": name, "url": url, "events": events, "enabled": true, "secret": secret,
        });
        let r = match id {
            Some(id) => self
                .session(
                    reqwest::Method::PATCH,
                    &format!("/api/webhooks/{id}"),
                    token,
                )
                .json(&body),
            None => self
                .session(reqwest::Method::POST, "/api/webhooks", token)
                .json(&body),
        };
        let _: serde_json::Value = Self::json_ok(r, "PUT webhook").await?;
        Ok(())
    }

    pub async fn get_json(&self, token: &str, path: &str) -> anyhow::Result<serde_json::Value> {
        Self::json_ok(
            self.session(reqwest::Method::GET, path, token),
            &format!("GET {path}"),
        )
        .await
    }

    pub async fn send_json(
        &self,
        token: &str,
        method: reqwest::Method,
        path: &str,
        body: &serde_json::Value,
    ) -> anyhow::Result<serde_json::Value> {
        let what = format!("{method} {path}");
        Self::json_ok(self.session(method, path, token).json(body), &what).await
    }

    pub async fn games(&self, token: &str) -> anyhow::Result<Vec<QGame>> {
        Self::json_ok(
            self.session(reqwest::Method::GET, "/api/games", token),
            "GET /api/games",
        )
        .await
    }

    pub async fn game_downloads(
        &self,
        token: &str,
        game_id: &str,
    ) -> anyhow::Result<Vec<QGameDownload>> {
        Self::json_ok(
            self.session(
                reqwest::Method::GET,
                &format!("/api/games/{game_id}/downloads"),
                token,
            ),
            "GET /api/games/{id}/downloads",
        )
        .await
    }

    pub async fn live_downloads(&self, token: &str) -> anyhow::Result<Vec<QLiveDownload>> {
        #[derive(Deserialize)]
        struct L {
            #[serde(default)]
            downloads: Vec<QLiveDownload>,
        }
        let l: L = Self::json_ok(
            self.session(reqwest::Method::GET, "/api/downloads", token),
            "GET /api/downloads",
        )
        .await?;
        Ok(l.downloads)
    }

    pub async fn downloaders(&self, token: &str) -> anyhow::Result<Vec<QDownloader>> {
        Self::json_ok(
            self.session(reqwest::Method::GET, "/api/downloaders", token),
            "GET /api/downloaders",
        )
        .await
    }

    /// Search the indexers for a game, as the web UI's download dialog does: results come
    /// scored against the game, without its blacklisted releases.
    pub async fn search_releases(
        &self,
        token: &str,
        title: &str,
        game_id: &str,
    ) -> anyhow::Result<Vec<QRelease>> {
        #[derive(Deserialize)]
        struct R {
            #[serde(default)]
            items: Vec<QRelease>,
        }
        let r: R = Self::json_ok(
            self.session(reqwest::Method::GET, "/api/search", token)
                .query(&[("query", title), ("gameId", game_id)])
                .timeout(Duration::from_secs(180)),
            "GET /api/search",
        )
        .await?;
        Ok(r.items)
    }

    /// Grab a release for a game (`POST /api/downloads`): Questarr sends it to its download
    /// client, tracks the download and sets the game to downloading.
    pub async fn grab(&self, token: &str, game_id: &str, r: &QRelease) -> anyhow::Result<()> {
        let body = serde_json::json!({
            "url": r.link,
            "title": r.title,
            "gameId": game_id,
            "downloadType": r.download_type.as_deref().unwrap_or("torrent"),
            "releaseCategory": "main",
        });
        let v = self
            .send_json(token, reqwest::Method::POST, "/api/downloads", &body)
            .await?;
        if v["success"] == false {
            bail!(
                "questarr: the download client refused {:?}: {}",
                r.title,
                v["message"].as_str().unwrap_or("no reason given")
            );
        }
        Ok(())
    }

    /// Add `title` as a wanted game from Questarr's IGDB search, as its web UI does: the first
    /// result whose title is `title` (punctuation and case aside). For the titles Questarr's
    /// wishlist import misses: it takes only IGDB's first hit, which for "Doki Doki Literature
    /// Club!" is "Doki Doki Literature Club Plus!", then rejects it as another game.
    pub async fn add_wanted_from_search(
        &self,
        token: &str,
        title: &str,
    ) -> anyhow::Result<SearchAdd> {
        let hits: Vec<serde_json::Value> = Self::json_ok(
            self.session(reqwest::Method::GET, "/api/igdb/search", token)
                .query(&[("q", title), ("limit", "10")]),
            "GET /api/igdb/search",
        )
        .await?;
        let Some(body) = search_hit_to_add(&hits, title) else {
            return Ok(SearchAdd::NoMatch);
        };
        match self
            .send_json(token, reqwest::Method::POST, "/api/games", &body)
            .await
        {
            Ok(v) => Ok(SearchAdd::Added(
                v["id"].as_str().unwrap_or_default().to_string(),
            )),
            Err(e) if error_status(&e) == Some(reqwest::StatusCode::CONFLICT) => {
                Ok(SearchAdd::Existing)
            }
            Err(e) => Err(e),
        }
    }

    /// Release titles blacklisted for a game. Questarr's own auto-search leaves them out, but
    /// its search route (`/api/search`) still returns them.
    pub async fn game_blacklist(&self, token: &str, game_id: &str) -> anyhow::Result<Vec<String>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct E {
            #[serde(default)]
            release_title: String,
        }
        let path = format!("/api/games/{game_id}/blacklist");
        let l: Vec<E> = Self::json_ok(
            self.session(reqwest::Method::GET, &path, token),
            &format!("GET {path}"),
        )
        .await?;
        Ok(l.into_iter().map(|e| e.release_title).collect())
    }

    /// Never offer this release for the game again.
    pub async fn blacklist(&self, token: &str, game_id: &str, title: &str) -> anyhow::Result<()> {
        self.send_json(
            token,
            reqwest::Method::POST,
            &format!("/api/games/{game_id}/blacklist"),
            &serde_json::json!({ "releaseTitle": title }),
        )
        .await
        .map(drop)
    }

    /// Remove a download from its client (and the files it fetched).
    pub async fn remove_from_client(
        &self,
        token: &str,
        downloader_id: &str,
        client_id: &str,
    ) -> anyhow::Result<()> {
        let path = format!("/api/downloaders/{downloader_id}/downloads/{client_id}");
        Self::json_ok::<serde_json::Value>(
            self.session(reqwest::Method::DELETE, &path, token)
                .query(&[("deleteFiles", "true")]),
            &format!("DELETE {path}"),
        )
        .await
        .map(drop)
    }

    /// Forget a game's download record.
    pub async fn remove_game_download(
        &self,
        token: &str,
        game_id: &str,
        record_id: &str,
    ) -> anyhow::Result<()> {
        let path = format!("/api/games/{game_id}/downloads/{record_id}");
        Self::json_ok::<serde_json::Value>(
            self.session(reqwest::Method::DELETE, &path, token),
            &format!("DELETE {path}"),
        )
        .await
        .map(drop)
    }

    pub async fn set_game_status(
        &self,
        token: &str,
        game_id: &str,
        status: &str,
    ) -> anyhow::Result<()> {
        self.send_json(
            token,
            reqwest::Method::PATCH,
            &format!("/api/games/{game_id}/status"),
            &serde_json::json!({ "status": status }),
        )
        .await
        .map(drop)
    }

    /// The user's minimum seeders for automatic downloads (Settings, Download rules).
    pub async fn min_seeders(&self, token: &str) -> anyhow::Result<i64> {
        let s = self.get_json(token, "/api/settings").await?;
        let rules = match &s["downloadRules"] {
            serde_json::Value::String(text) => serde_json::from_str(text).unwrap_or_default(),
            v => v.clone(),
        };
        Ok(rules["minSeeders"].as_i64().unwrap_or(0))
    }
}

/// A non-success answer from Questarr, so callers can tell 401 (log in again) from the rest.
#[derive(Debug)]
pub struct StatusError {
    pub what: String,
    pub status: reqwest::StatusCode,
    pub msg: String,
}

impl std::fmt::Display for StatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "questarr: {} returned HTTP {}", self.what, self.status)?;
        if !self.msg.is_empty() {
            write!(f, ": {}", self.msg)?;
        }
        Ok(())
    }
}

impl std::error::Error for StatusError {}

/// What adding a game from Questarr's IGDB search did.
#[derive(Debug, PartialEq, Eq)]
pub enum SearchAdd {
    /// Added as wanted, with Questarr's id for it.
    Added(String),
    /// Questarr already has it.
    Existing,
    /// No result has the title.
    NoMatch,
}

/// The body that adds the first search result titled `title` as a wanted game: the result as
/// Questarr returned it, without the search-only fields.
pub fn search_hit_to_add(hits: &[serde_json::Value], title: &str) -> Option<serde_json::Value> {
    let key = plume_core::meta::normalize_title(title);
    if key.is_empty() {
        return None;
    }
    let hit = hits.iter().find(|h| {
        h["title"]
            .as_str()
            .is_some_and(|t| plume_core::meta::normalize_title(t) == key)
    })?;
    let mut body = hit.clone();
    let obj = body.as_object_mut()?;
    for k in ["id", "inCollection", "platformOptions"] {
        obj.remove(k);
    }
    obj.insert("status".into(), "wanted".into());
    Some(body)
}

/// The HTTP status of a Questarr error, if it was one.
pub fn error_status(e: &anyhow::Error) -> Option<reqwest::StatusCode> {
    e.downcast_ref::<StatusError>().map(|s| s.status)
}

pub fn scope_can_import(scope: &str) -> bool {
    scope == "all" || scope.split([',', ' ']).any(|s| s == "library:write")
}

#[cfg(test)]
mod tests {
    #[test]
    fn search_hits_by_exact_title() {
        let hits = vec![
            serde_json::json!({"id": "igdb-152122", "igdbId": 152122, "title": "Doki Doki Literature Club Plus!"}),
            serde_json::json!({"id": "igdb-55935", "igdbId": 55935, "title": "Doki Doki Literature Club!",
                               "platformOptions": [], "status": "released"}),
        ];
        let b = super::search_hit_to_add(&hits, "Doki Doki Literature Club!").unwrap();
        assert_eq!(b["igdbId"], 55935);
        assert_eq!(b["status"], "wanted");
        assert!(b.get("id").is_none() && b.get("platformOptions").is_none());
        assert!(super::search_hit_to_add(&hits, "Doki Doki").is_none());
    }

    use super::scope_can_import;

    #[test]
    fn import_scopes() {
        assert!(scope_can_import("library:write"));
        assert!(scope_can_import("all"));
        assert!(!scope_can_import("admin"));
        assert!(!scope_can_import("read"));
    }
}
