//! TorBox's cache check: which torrents TorBox already has, so they arrive at once instead of
//! waiting on peers. Questarr keeps its TorBox key encrypted and never hands it out, so the
//! bridge needs its own (`TORBOX_API_KEY`).

use std::collections::HashSet;
use std::time::Duration;

use anyhow::{bail, Context};

const API: &str = "https://api.torbox.app/v1/api";

#[derive(Clone)]
pub struct TorBox {
    http: reqwest::Client,
    key: String,
    base: String,
}

impl TorBox {
    pub fn new(key: String) -> anyhow::Result<Self> {
        Self::with_base(key, API)
    }

    pub fn with_base(key: String, base: &str) -> anyhow::Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()?,
            key,
            base: base.trim_end_matches('/').to_string(),
        })
    }

    /// The infohashes (lowercase hex) among `hashes` that TorBox has cached.
    pub async fn cached(&self, hashes: &[String]) -> anyhow::Result<HashSet<String>> {
        let mut out = HashSet::new();
        // TorBox takes a comma-separated list; keep the URL a sane length.
        for chunk in hashes.chunks(50) {
            let resp = self
                .http
                .get(format!("{}/torrents/checkcached", self.base))
                .bearer_auth(&self.key)
                .query(&[
                    ("hash", chunk.join(",").as_str()),
                    ("format", "object"),
                    ("list_files", "false"),
                ])
                .send()
                .await
                .context("torbox: checkcached")?;
            let status = resp.status();
            if !status.is_success() {
                bail!("torbox: checkcached returned HTTP {status}");
            }
            let v: serde_json::Value = resp.json().await.context("torbox: checkcached response")?;
            out.extend(cached_hashes(&v));
        }
        Ok(out)
    }
}

/// The hashes in a `checkcached` answer: `data` is an object keyed by hash (or a list of
/// entries with a `hash`, depending on `format`), and null or empty when nothing is cached.
fn cached_hashes(v: &serde_json::Value) -> Vec<String> {
    match &v["data"] {
        serde_json::Value::Object(m) => m.keys().map(|k| k.to_ascii_lowercase()).collect(),
        serde_json::Value::Array(a) => a
            .iter()
            .filter_map(|e| e["hash"].as_str())
            .map(str::to_ascii_lowercase)
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::cached_hashes;
    use serde_json::json;

    #[test]
    fn reads_both_answer_formats() {
        let obj = json!({"success": true, "data": {"ABC": {"name": "x"}, "def": {}}});
        let mut got = cached_hashes(&obj);
        got.sort();
        assert_eq!(got, vec!["abc", "def"]);
        let list = json!({"data": [{"hash": "AA"}, {"name": "no hash"}]});
        assert_eq!(cached_hashes(&list), vec!["aa"]);
        assert!(cached_hashes(&json!({"data": null})).is_empty());
    }
}
