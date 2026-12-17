//! Minimal Questarr integration API client.

use std::time::Duration;

use anyhow::{bail, Context};
use serde::{Deserialize, Serialize};

#[derive(Clone)]
pub struct QuestarrClient {
    base: String,
    key: String,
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
            key,
            http,
        })
    }

    pub async fn ping(&self) -> anyhow::Result<Ping> {
        let r = self
            .http
            .get(format!("{}/api/integration/ping", self.base))
            .header("X-Api-Key", &self.key)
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
            .header("X-Api-Key", &self.key)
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
}
