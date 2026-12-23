//! Minimal Plume API client (wishlist + scan).

use std::time::Duration;

use anyhow::{bail, Context};
use plume_core::api::{
    AcquisitionProgress, GameInfo, ScanReport, ServerInfo, WebhookRegistration, WishlistItem,
    WishlistStatus,
};
use serde_json::json;

#[derive(Clone)]
pub struct PlumeClient {
    base: String,
    token: Option<String>,
    http: reqwest::Client,
}

impl PlumeClient {
    pub fn new(base: &str, token: Option<String>) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(5))
            .user_agent(concat!("plume-questarr/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            base: base.trim_end_matches('/').to_string(),
            token,
            http,
        })
    }

    fn req(&self, m: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let r = self.http.request(m, format!("{}/api/v1{path}", self.base));
        match &self.token {
            Some(t) => r.bearer_auth(t),
            None => r,
        }
    }

    async fn send(
        &self,
        r: reqwest::RequestBuilder,
        what: &str,
    ) -> anyhow::Result<reqwest::Response> {
        let resp = r.send().await.with_context(|| format!("plume: {what}"))?;
        let status = resp.status();
        if !status.is_success() {
            bail!("plume: {what} returned HTTP {status}");
        }
        Ok(resp)
    }

    pub async fn info(&self) -> anyhow::Result<ServerInfo> {
        let r = self
            .send(self.req(reqwest::Method::GET, "/info"), "GET /info")
            .await?;
        Ok(r.json().await?)
    }

    pub async fn wishlist(&self) -> anyhow::Result<Vec<WishlistItem>> {
        let r = self
            .send(self.req(reqwest::Method::GET, "/wishlist"), "GET /wishlist")
            .await?;
        Ok(r.json().await?)
    }

    /// PATCH status and/or notes.
    pub async fn patch(
        &self,
        id: i64,
        status: Option<WishlistStatus>,
        notes: Option<&str>,
    ) -> anyhow::Result<()> {
        let mut body = serde_json::Map::new();
        if let Some(s) = status {
            body.insert("status".into(), json!(s.as_str()));
        }
        if let Some(n) = notes {
            body.insert("notes".into(), json!(n));
        }
        self.send(
            self.req(reqwest::Method::PATCH, &format!("/wishlist/{id}"))
                .json(&body),
            "PATCH /wishlist/{id}",
        )
        .await?;
        Ok(())
    }

    pub async fn scan(&self) -> anyhow::Result<ScanReport> {
        let r = self
            .send(
                self.req(reqwest::Method::POST, "/library/scan"),
                "POST /library/scan",
            )
            .await?;
        Ok(r.json().await?)
    }

    /// `DELETE /games/{id}`: delete a game's files from the library (needs `manage_library`).
    pub async fn delete_game(&self, id: &str) -> anyhow::Result<()> {
        self.send(
            self.req(reqwest::Method::DELETE, &format!("/games/{id}")),
            "DELETE /games/{id}",
        )
        .await?;
        Ok(())
    }

    pub async fn games(&self) -> anyhow::Result<Vec<GameInfo>> {
        let r = self
            .send(self.req(reqwest::Method::GET, "/games"), "GET /games")
            .await?;
        Ok(r.json().await?)
    }

    /// `PUT /webhooks/{name}`. `Ok(false)` when this Plume is too old to have the route.
    pub async fn register_webhook(
        &self,
        name: &str,
        reg: &WebhookRegistration,
    ) -> anyhow::Result<bool> {
        let resp = self
            .req(reqwest::Method::PUT, &format!("/webhooks/{name}"))
            .json(reg)
            .send()
            .await
            .context("plume: PUT /webhooks/{name}")?;
        match resp.status() {
            s if s.is_success() => Ok(true),
            reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::METHOD_NOT_ALLOWED => Ok(false),
            s => bail!("plume: PUT /webhooks/{name} returned HTTP {s}"),
        }
    }

    /// Report progress for `wishlist/{id}` or `games/{id}`; `None` clears it.
    pub async fn put_progress(
        &self,
        target: &str,
        p: Option<&AcquisitionProgress>,
    ) -> anyhow::Result<()> {
        let path = format!("/{target}/progress");
        let r = match p {
            Some(p) => self.req(reqwest::Method::PUT, &path).json(p),
            None => self.req(reqwest::Method::DELETE, &path),
        };
        self.send(r, "PUT progress").await?;
        Ok(())
    }
}
