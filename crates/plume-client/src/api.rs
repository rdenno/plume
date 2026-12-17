//! Typed HTTP client for the Plume server (`/api/v1`).

use std::time::Duration;

use plume_core::api::*;
use plume_core::manifest::GameManifest;
use reqwest::{Method, RequestBuilder, Response, StatusCode, Url};
use serde::de::DeserializeOwned;

use crate::config::Config;
use crate::error::{error_chain, Error, Result};

const JSON_TIMEOUT: Duration = Duration::from_secs(20);
const BUNDLE_TIMEOUT: Duration = Duration::from_secs(300);
/// Metadata match/refresh fetch from external providers synchronously.
const METADATA_TIMEOUT: Duration = Duration::from_secs(90);

/// Thin wrapper around `reqwest` that maps API errors to [`Error`] variants.
#[derive(Clone)]
pub(crate) struct ApiClient {
    http: reqwest::Client,
    base: Url,
    token: Option<String>,
    device_id: String,
    device_name: String,
}

pub(crate) fn map_send_error(e: reqwest::Error) -> Error {
    if e.is_connect() || e.is_timeout() {
        Error::Unreachable(error_chain(&e))
    } else {
        Error::Http(error_chain(&e))
    }
}

impl ApiClient {
    pub fn new(cfg: &Config) -> Result<Self> {
        let base = Url::parse(cfg.server_url.trim()).map_err(|e| {
            Error::Config(format!(
                "invalid server_url '{}': {e} (expected e.g. http://192.168.1.10:7878)",
                cfg.server_url
            ))
        })?;
        if !matches!(base.scheme(), "http" | "https") || base.cannot_be_a_base() {
            return Err(Error::Config(format!(
                "server_url '{}' must be an http(s) URL",
                cfg.server_url
            )));
        }
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .read_timeout(Duration::from_secs(30))
            .user_agent(concat!("plume-client/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| Error::Config(format!("cannot build HTTP client: {e}")))?;
        Ok(ApiClient {
            http,
            base,
            token: cfg.token.clone().filter(|t| !t.is_empty()),
            device_id: cfg.device_id.clone(),
            device_name: cfg.device_name.clone(),
        })
    }

    fn url(&self, segments: &[&str]) -> Result<Url> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|_| Error::Config("server_url cannot be used as a base URL".into()))?
            .pop_if_empty()
            .extend(segments);
        Ok(url)
    }

    fn req(&self, method: Method, url: Url) -> RequestBuilder {
        let b = self.http.request(method, url);
        match &self.token {
            Some(t) => b.bearer_auth(t),
            None => b,
        }
    }

    async fn send(&self, b: RequestBuilder) -> Result<Response> {
        let resp = b.send().await.map_err(map_send_error)?;
        check(resp).await
    }

    async fn get_json<T: DeserializeOwned>(&self, segments: &[&str]) -> Result<T> {
        let url = self.url(segments)?;
        let resp = self
            .send(self.req(Method::GET, url).timeout(JSON_TIMEOUT))
            .await?;
        resp.json::<T>()
            .await
            .map_err(|e| Error::Http(format!("invalid response from server: {}", error_chain(&e))))
    }

    pub async fn info(&self) -> Result<ServerInfo> {
        self.get_json(&["api", "v1", "info"]).await
    }

    pub async fn games(&self) -> Result<Vec<GameInfo>> {
        self.get_json(&["api", "v1", "games"]).await
    }

    pub async fn game(&self, id: &str) -> Result<GameInfo> {
        self.get_json(&["api", "v1", "games", id]).await
    }

    pub async fn manifest(&self, id: &str) -> Result<GameManifest> {
        self.get_json(&["api", "v1", "games", id, "manifest"]).await
    }

    /// Start (or resume with `range_from`) a download of one manifest file.
    pub async fn download(
        &self,
        id: &str,
        path: &str,
        range_from: Option<u64>,
    ) -> Result<Response> {
        let mut segs = vec!["api", "v1", "games", id, "files"];
        segs.extend(path.split('/'));
        let url = self.url(&segs)?;
        let mut b = self.req(Method::GET, url);
        if let Some(from) = range_from {
            b = b.header(reqwest::header::RANGE, format!("bytes={from}-"));
        }
        self.send(b).await
    }

    /// Fetch an image route; `None` on 404.
    async fn image(&self, segments: &[&str]) -> Result<Option<(String, Vec<u8>)>> {
        let url = self.url(segments)?;
        match self
            .send(self.req(Method::GET, url).timeout(BUNDLE_TIMEOUT))
            .await
        {
            Ok(resp) => {
                let ct = resp
                    .headers()
                    .get(reqwest::header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("application/octet-stream")
                    .to_string();
                let bytes = resp.bytes().await.map_err(map_send_error)?;
                Ok(Some((ct, bytes.to_vec())))
            }
            Err(Error::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub async fn cover(&self, id: &str) -> Result<Option<(String, Vec<u8>)>> {
        self.image(&["api", "v1", "games", id, "cover"]).await
    }

    pub async fn art(&self, id: &str, kind: &str) -> Result<Option<(String, Vec<u8>)>> {
        self.image(&["api", "v1", "games", id, "art", kind]).await
    }

    pub async fn metadata_search(&self, q: &str) -> Result<Vec<MetadataCandidate>> {
        let url = self.url(&["api", "v1", "metadata", "search"])?;
        let resp = self
            .send(
                self.req(Method::GET, url)
                    .query(&[("q", q)])
                    .timeout(METADATA_TIMEOUT),
            )
            .await?;
        json_body(resp).await
    }

    pub async fn metadata_match(&self, id: &str, req: &MetadataMatchRequest) -> Result<GameInfo> {
        let url = self.url(&["api", "v1", "games", id, "metadata", "match"])?;
        let resp = self
            .send(
                self.req(Method::POST, url)
                    .timeout(METADATA_TIMEOUT)
                    .json(req),
            )
            .await?;
        json_body(resp).await
    }

    pub async fn metadata_refresh(&self, id: &str) -> Result<GameInfo> {
        let url = self.url(&["api", "v1", "games", id, "metadata", "refresh"])?;
        let resp = self
            .send(self.req(Method::POST, url).timeout(METADATA_TIMEOUT))
            .await?;
        json_body(resp).await
    }

    /// Report save templates learned by watching a play session. Older servers without the
    /// route answer 404/405; that is not an error for the caller (returns `false`).
    pub async fn post_detected(&self, id: &str, body: &DetectedSavePaths) -> Result<bool> {
        let url = self.url(&["api", "v1", "games", id, "save-paths", "detected"])?;
        match self
            .send(self.req(Method::POST, url).timeout(JSON_TIMEOUT).json(body))
            .await
        {
            Ok(_) => Ok(true),
            Err(Error::NotFound(_)) => Ok(false),
            Err(Error::Api { status: 405, .. }) => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub async fn saves(&self, id: &str) -> Result<Vec<SaveRevision>> {
        self.get_json(&["api", "v1", "games", id, "saves"]).await
    }

    /// Current save head, or `None` when the game has no cloud saves.
    pub async fn latest_save(&self, id: &str) -> Result<Option<SaveRevision>> {
        match self
            .get_json::<SaveRevision>(&["api", "v1", "games", id, "saves", "latest"])
            .await
        {
            Ok(r) => Ok(Some(r)),
            Err(Error::NoSaves) => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub async fn get_bundle(&self, id: &str, rev: &str) -> Result<Vec<u8>> {
        let url = self.url(&["api", "v1", "games", id, "saves", rev])?;
        let resp = self
            .send(self.req(Method::GET, url).timeout(BUNDLE_TIMEOUT))
            .await?;
        Ok(resp.bytes().await.map_err(map_send_error)?.to_vec())
    }

    /// Upload a save bundle. A 409 surfaces as [`Error::Conflict`].
    pub async fn put_save(
        &self,
        id: &str,
        bundle: Vec<u8>,
        revision: &str,
        parent: Option<&str>,
        force: bool,
    ) -> Result<SaveUploadResponse> {
        let url = self.url(&["api", "v1", "games", id, "saves"])?;
        let mut b = self
            .req(Method::PUT, url)
            .timeout(BUNDLE_TIMEOUT)
            .header(reqwest::header::CONTENT_TYPE, "application/zstd")
            .header(HDR_REVISION, revision)
            .header(HDR_DEVICE_ID, &self.device_id)
            .header(HDR_DEVICE_NAME, &self.device_name)
            .body(bundle);
        if let Some(p) = parent {
            b = b.header(HDR_PARENT_REV, p);
        }
        if force {
            b = b.header(HDR_FORCE, "true");
        }
        let resp = self.send(b).await?;
        resp.json()
            .await
            .map_err(|e| Error::Http(format!("invalid upload response: {}", error_chain(&e))))
    }

    pub async fn wishlist(&self) -> Result<Vec<WishlistItem>> {
        self.get_json(&["api", "v1", "wishlist"]).await
    }

    pub async fn wishlist_add(&self, item: &NewWishlistItem) -> Result<WishlistItem> {
        let url = self.url(&["api", "v1", "wishlist"])?;
        let resp = self
            .send(self.req(Method::POST, url).timeout(JSON_TIMEOUT).json(item))
            .await?;
        resp.json().await.map_err(map_send_error)
    }

    pub async fn wishlist_remove(&self, id: i64) -> Result<()> {
        let id = id.to_string();
        let url = self.url(&["api", "v1", "wishlist", &id])?;
        self.send(self.req(Method::DELETE, url).timeout(JSON_TIMEOUT))
            .await?;
        Ok(())
    }

    pub async fn scan(&self) -> Result<ScanReport> {
        let url = self.url(&["api", "v1", "library", "scan"])?;
        let resp = self
            .send(
                self.req(Method::POST, url)
                    .timeout(Duration::from_secs(600)),
            )
            .await?;
        resp.json().await.map_err(map_send_error)
    }
}

async fn json_body<T: DeserializeOwned>(resp: Response) -> Result<T> {
    resp.json::<T>()
        .await
        .map_err(|e| Error::Http(format!("invalid response from server: {}", error_chain(&e))))
}

/// Map non-success responses to [`Error`]s using the server's JSON error body.
async fn check(resp: Response) -> Result<Response> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let text = resp.text().await.unwrap_or_default();
    Err(error_from_response(status, &text))
}

pub(crate) fn error_from_response(status: StatusCode, body: &str) -> Error {
    let api: Option<ApiError> = serde_json::from_str(body).ok();
    let code = api.as_ref().map(|a| a.code.clone()).unwrap_or_default();
    let message = api
        .as_ref()
        .map(|a| a.message.clone())
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| {
            status
                .canonical_reason()
                .unwrap_or("request failed")
                .to_string()
        });
    match status {
        StatusCode::UNAUTHORIZED => Error::Unauthorized,
        StatusCode::NOT_FOUND if code == "no_saves" => Error::NoSaves,
        StatusCode::NOT_FOUND => Error::NotFound(message),
        StatusCode::CONFLICT => Error::Conflict {
            head: api.and_then(|a| a.head).map(Box::new),
        },
        StatusCode::BAD_GATEWAY | StatusCode::SERVICE_UNAVAILABLE | StatusCode::GATEWAY_TIMEOUT => {
            Error::Unreachable(format!("server returned {status}"))
        }
        _ => Error::Api {
            status: status.as_u16(),
            code,
            message,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_error_bodies() {
        let e = error_from_response(
            StatusCode::CONFLICT,
            r#"{"code":"conflict","message":"x","head":{"game_id":"g","revision_id":"r","parent_rev":null,"device_id":"d","device_name":null,"created_at":1,"size_bytes":2,"content_size":3,"file_count":1}}"#,
        );
        match e {
            Error::Conflict { head: Some(h) } => assert_eq!(h.revision_id, "r"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            error_from_response(
                StatusCode::NOT_FOUND,
                r#"{"code":"no_saves","message":"m"}"#
            ),
            Error::NoSaves
        ));
        assert!(matches!(
            error_from_response(
                StatusCode::NOT_FOUND,
                r#"{"code":"not_found","message":"m"}"#
            ),
            Error::NotFound(_)
        ));
        assert!(matches!(
            error_from_response(StatusCode::UNAUTHORIZED, ""),
            Error::Unauthorized
        ));
        assert!(error_from_response(StatusCode::BAD_GATEWAY, "").is_unreachable());
        assert!(matches!(
            error_from_response(StatusCode::BAD_REQUEST, "garbage"),
            Error::Api { status: 400, .. }
        ));
    }

    #[test]
    fn rejects_bad_urls() {
        for bad in ["not a url", "ftp://x"] {
            let c = Config {
                server_url: bad.into(),
                ..Config::default()
            };
            assert!(ApiClient::new(&c).is_err(), "{bad}");
        }
    }

    #[test]
    fn file_urls_are_encoded() {
        let c = Config::default();
        let api = ApiClient::new(&c).unwrap();
        let mut segs = vec!["api", "v1", "games", "g", "files"];
        segs.extend("dir with space/a#b.txt".split('/'));
        let u = api.url(&segs).unwrap();
        assert_eq!(
            u.path(),
            "/api/v1/games/g/files/dir%20with%20space/a%23b.txt"
        );
    }
}
