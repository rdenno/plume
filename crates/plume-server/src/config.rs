//! Server configuration (TOML file, overridable by CLI flags / env vars in the binary).

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

/// A webhook receiver.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookConfig {
    pub url: String,
    /// Event names to deliver; empty = all events.
    #[serde(default)]
    pub events: Vec<String>,
    /// Optional HMAC-SHA256 secret used for the `x-plume-signature` header.
    #[serde(default)]
    pub secret: Option<String>,
}

impl WebhookConfig {
    pub fn wants(&self, event: &str) -> bool {
        self.events.is_empty() || self.events.iter().any(|e| e == event)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub bind: SocketAddr,
    pub library_dir: PathBuf,
    /// Holds `plume.db` and `saves/<game_id>/<rev>.tar.zst`.
    pub data_dir: PathBuf,
    /// Accepted API tokens. Empty disables authentication.
    pub tokens: Vec<String>,
    /// Seconds between background rescans; 0 disables them.
    pub scan_interval_secs: u64,
    /// Maximum uncompressed save content per upload (also the compressed body limit).
    pub max_save_bytes: u64,
    /// Revisions kept per game (the head is always kept).
    pub save_retention: usize,
    pub webhooks: Vec<WebhookConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bind: SocketAddr::from(([0, 0, 0, 0], 7878)),
            library_dir: PathBuf::from("./games"),
            data_dir: PathBuf::from("./data"),
            tokens: Vec::new(),
            scan_interval_secs: 300,
            max_save_bytes: 512 * 1024 * 1024,
            save_retention: 50,
            webhooks: Vec::new(),
        }
    }
}

impl Config {
    /// Defaults with the given library and data directories. Binds to an ephemeral loopback
    /// port and disables periodic scans, which suits tests and embedding.
    pub fn for_dirs(library: impl Into<PathBuf>, data: impl Into<PathBuf>) -> Self {
        Self {
            bind: SocketAddr::from(([127, 0, 0, 1], 0)),
            library_dir: library.into(),
            data_dir: data.into(),
            scan_interval_secs: 0,
            ..Self::default()
        }
    }

    /// Parse a TOML config file.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading config {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("parsing config {}", path.display()))
    }

    pub fn parse(text: &str) -> anyhow::Result<Self> {
        Ok(toml::from_str(text)?)
    }

    pub fn auth_required(&self) -> bool {
        !self.tokens.is_empty()
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("plume.db")
    }

    pub fn saves_dir(&self) -> PathBuf {
        self.data_dir.join("saves")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_contract_example() {
        let c = Config::parse(
            r#"
            bind = "0.0.0.0:7878"
            library_dir = "/games"
            data_dir = "/data"
            tokens = ["change-me"]
            scan_interval_secs = 60
            [[webhooks]]
            url = "http://x/plume"
            events = ["wishlist.added"]
            secret = "s"
            "#,
        )
        .unwrap();
        assert_eq!(c.tokens, vec!["change-me"]);
        assert_eq!(c.save_retention, 50);
        assert!(c.webhooks[0].wants("wishlist.added"));
        assert!(!c.webhooks[0].wants("save.uploaded"));
    }
}
