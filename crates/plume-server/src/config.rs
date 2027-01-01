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
    /// A new or changed game folder is listed only once nothing in it changed for this many
    /// seconds, and a listed game whose folder disappeared is removed only after it stayed away
    /// that long: an import still copying is never published half-done. 0 = at once.
    pub settle_secs: u64,
    /// Let Plume change the library: delete a game from the dashboard, and remove a folder an
    /// import or a delete left with no game files in it. The library must be mounted writable.
    pub manage_library: bool,
    /// A folder the dashboard may pick update files from, besides the library (where game
    /// updates are downloaded or copied to, say). Read-only is fine.
    pub imports_dir: Option<PathBuf>,
    /// Updating a game's files from the dashboard.
    pub updates: UpdatesConfig,
    /// Maximum uncompressed save content per upload (also the compressed body limit).
    pub max_save_bytes: u64,
    /// Revisions kept per game (the head is always kept).
    pub save_retention: usize,
    pub webhooks: Vec<WebhookConfig>,
    /// Online metadata and artwork (IGDB / Steam).
    pub metadata: MetadataConfig,
    /// Ludusavi save-path manifest.
    pub ludusavi: LudusaviConfig,
    /// Store browsing (GOG / Steam).
    pub discover: DiscoverConfig,
    /// Archive / installer unpacking.
    pub unpack: UnpackConfig,
    /// Achievement definitions and rarity.
    pub achievements: AchievementsConfig,
    /// ProtonDB / Steam Deck ratings.
    pub compat: CompatConfig,
    /// Expected game sizes.
    pub sizes: SizesConfig,
}

/// `[updates]`: replacing a game's files from the dashboard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdatesConfig {
    /// Days the previous files are kept after an update, for "Restore previous version".
    /// Devices do not install an update on their own while they are kept (unless it was
    /// marked as tested).
    pub backup_days: u64,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self { backup_days: 3 }
    }
}

/// `[sizes]`: how big a game is before it is downloaded, by Steam app id or GOG id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SizesConfig {
    pub enabled: bool,
    /// Days before a size is looked up again.
    pub refresh_days: u64,
    /// Steam depot sizes. `None` = `https://api.steamcmd.net`.
    pub steamcmd_base_url: Option<String>,
    /// Override for tests. `None` = `[metadata] steam_store_base_url`, else
    /// `https://store.steampowered.com`.
    pub steam_store_base_url: Option<String>,
    /// Override for tests. `None` = `[discover] gog_api_base_url`, else `https://api.gog.com`.
    pub gog_api_base_url: Option<String>,
}

impl Default for SizesConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            refresh_days: 30,
            steamcmd_base_url: None,
            steam_store_base_url: None,
            gog_api_base_url: None,
        }
    }
}

/// `[compat]`: Linux compatibility ratings (ProtonDB tier, Steam Deck review) by Steam app id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompatConfig {
    pub enabled: bool,
    /// Days before a rating is looked up again.
    pub refresh_days: u64,
    /// Override for tests / mirrors. `None` = `https://www.protondb.com`.
    pub protondb_base_url: Option<String>,
    /// Override for tests. `None` = `[metadata] steam_store_base_url`, else
    /// `https://store.steampowered.com`.
    pub steam_store_base_url: Option<String>,
}

impl Default for CompatConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            refresh_days: 14,
            protondb_base_url: None,
            steam_store_base_url: None,
        }
    }
}

/// `[achievements]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AchievementsConfig {
    /// Fetch Steam's public global unlock percentages (keyless) for games with a Steam app
    /// id: shown as rarity, and used as a names-only schema for GOG Galaxy builds that have
    /// no other definitions.
    pub steam_rarity: bool,
    /// Days before percentages are refetched.
    pub refresh_days: u64,
    /// Override for tests / mirrors. `None` = `https://api.steampowered.com`.
    pub steam_api_base_url: Option<String>,
}

impl Default for AchievementsConfig {
    fn default() -> Self {
        Self {
            steam_rarity: true,
            refresh_days: 7,
            steam_api_base_url: None,
        }
    }
}

/// `[metadata]`: online metadata and artwork providers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MetadataConfig {
    pub enabled: bool,
    /// Twitch application credentials for IGDB (env `PLUME_IGDB_CLIENT_ID` / `_SECRET`).
    pub igdb_client_id: Option<String>,
    pub igdb_client_secret: Option<String>,
    /// Use the keyless Steam store as a provider / fallback.
    pub steam: bool,
    /// Days before metadata is refetched.
    pub refresh_days: u64,
    /// Pause after each enrichment job, in milliseconds (politeness towards providers).
    pub request_delay_ms: u64,
    /// Overrides for tests / mirrors. `None` = the public endpoints.
    pub igdb_base_url: Option<String>,
    pub twitch_token_url: Option<String>,
    pub igdb_image_base_url: Option<String>,
    pub steam_store_base_url: Option<String>,
    pub steam_cdn_base_url: Option<String>,
    /// `api.steampowered.com` (Discover art paths). Defaults to `steam_store_base_url` when only
    /// that is overridden, so a mirror or test server answers both.
    pub steam_api_base_url: Option<String>,
}

impl Default for MetadataConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            igdb_client_id: None,
            igdb_client_secret: None,
            steam: true,
            refresh_days: 30,
            request_delay_ms: 250,
            igdb_base_url: None,
            twitch_token_url: None,
            igdb_image_base_url: None,
            steam_store_base_url: None,
            steam_cdn_base_url: None,
            steam_api_base_url: None,
        }
    }
}

impl MetadataConfig {
    pub fn igdb_configured(&self) -> bool {
        matches!((&self.igdb_client_id, &self.igdb_client_secret), (Some(a), Some(b)) if !a.is_empty() && !b.is_empty())
    }
}

/// `[discover]`: store browsing for games you do not own (keyless GOG and Steam endpoints).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscoverConfig {
    pub enabled: bool,
    pub country: String,
    pub locale: String,
    pub gog: bool,
    pub steam: bool,
    /// Leave out adult-only games (GOG's `nsfw` / `hentai` tags). Mainstream mature games
    /// are not affected.
    pub hide_adult: bool,
    /// Overrides for tests / mirrors. `None` = the public endpoints. Steam endpoints reuse
    /// `[metadata] steam_store_base_url` / `steam_cdn_base_url`.
    pub gog_catalog_base_url: Option<String>,
    pub gog_api_base_url: Option<String>,
}

impl Default for DiscoverConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            country: "US".to_string(),
            locale: "en-US".to_string(),
            gog: true,
            steam: true,
            hide_adult: true,
            gog_catalog_base_url: None,
            gog_api_base_url: None,
        }
    }
}

pub const LUDUSAVI_MANIFEST_URL: &str =
    "https://raw.githubusercontent.com/mtkennerly/ludusavi-manifest/master/data/manifest.yaml";

/// `[ludusavi]`: where save locations come from when `plume.toml` does not say.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LudusaviConfig {
    /// Download and refresh the manifest. A manifest already at
    /// `<data_dir>/ludusavi/manifest.yaml` is used even when this is off.
    pub enabled: bool,
    pub url: String,
    /// Hours between refreshes (conditional requests); 0 = only at startup.
    pub refresh_hours: u64,
}

impl Default for LudusaviConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            url: LUDUSAVI_MANIFEST_URL.to_string(),
            refresh_hours: 168,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bind: SocketAddr::from(([0, 0, 0, 0], 7878)),
            library_dir: PathBuf::from("./games"),
            data_dir: PathBuf::from("./data"),
            tokens: Vec::new(),
            scan_interval_secs: 300,
            settle_secs: 120,
            manage_library: false,
            imports_dir: None,
            updates: UpdatesConfig::default(),
            max_save_bytes: 512 * 1024 * 1024,
            save_retention: 50,
            webhooks: Vec::new(),
            metadata: MetadataConfig::default(),
            ludusavi: LudusaviConfig::default(),
            discover: DiscoverConfig::default(),
            unpack: UnpackConfig::default(),
            achievements: AchievementsConfig::default(),
            compat: CompatConfig::default(),
            sizes: SizesConfig::default(),
        }
    }
}

/// `[unpack]`: turn archives and installers dropped in the library into games.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UnpackConfig {
    pub enabled: bool,
    /// Where unpacked games live. Default `<data_dir>/unpacked`.
    pub dir: Option<PathBuf>,
    /// Delete the archive/installer files once a game unpacked successfully.
    pub delete_source_after: bool,
    /// Cap on the total extracted size of one game.
    #[serde(alias = "max_bytes")]
    pub max_unpack_bytes: u64,
    /// External tools: program names (looked up on `PATH`) or absolute paths.
    pub innoextract: String,
    pub sevenzip: String,
    pub unrar: String,
    /// Run repack installers (FitGirl, DODI, ...) to build their game: under Wine, except on a
    /// Windows server. Off by default: it runs a downloaded program on the server.
    pub run_installers: bool,
    pub wine: String,
    /// Wraps Wine in a virtual display (installers open windows even when silent). Not used
    /// when `DISPLAY` is set.
    pub xvfb_run: String,
    /// How long one installer may run.
    pub installer_timeout_secs: u64,
    /// Give up on an installer that has written nothing for this long: it is almost always
    /// showing an error box nobody can click. 0 = never.
    pub installer_stall_secs: u64,
}

impl Default for UnpackConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            dir: None,
            delete_source_after: false,
            max_unpack_bytes: 512 * 1024 * 1024 * 1024,
            innoextract: "innoextract".into(),
            sevenzip: "7z".into(),
            unrar: "unrar".into(),
            run_installers: false,
            wine: "wine".into(),
            xvfb_run: "xvfb-run".into(),
            installer_timeout_secs: 4 * 3600,
            installer_stall_secs: 30 * 60,
        }
    }
}

impl Config {
    /// Defaults with the given library and data directories. Binds to an ephemeral loopback
    /// port, disables periodic scans, online metadata and the Ludusavi download, which suits
    /// tests and embedding (nothing touches the network).
    pub fn for_dirs(library: impl Into<PathBuf>, data: impl Into<PathBuf>) -> Self {
        Self {
            bind: SocketAddr::from(([127, 0, 0, 1], 0)),
            library_dir: library.into(),
            data_dir: data.into(),
            scan_interval_secs: 0,
            settle_secs: 0,
            metadata: MetadataConfig {
                enabled: false,
                request_delay_ms: 0,
                ..MetadataConfig::default()
            },
            ludusavi: LudusaviConfig {
                enabled: false,
                ..LudusaviConfig::default()
            },
            discover: DiscoverConfig {
                enabled: false,
                ..DiscoverConfig::default()
            },
            achievements: AchievementsConfig {
                steam_rarity: false,
                ..AchievementsConfig::default()
            },
            compat: CompatConfig {
                enabled: false,
                ..CompatConfig::default()
            },
            sizes: SizesConfig {
                enabled: false,
                ..SizesConfig::default()
            },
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

    pub fn art_dir(&self) -> PathBuf {
        self.data_dir.join("art")
    }

    /// Art picked for games (kept apart from downloaded art, which a refetch replaces).
    pub fn chosen_art_dir(&self) -> PathBuf {
        self.data_dir.join("art-chosen")
    }

    /// Root of unpacked games (`<unpack dir>/<slug>`).
    pub fn unpack_dir(&self) -> PathBuf {
        self.unpack
            .dir
            .clone()
            .unwrap_or_else(|| self.data_dir.join("unpacked"))
    }

    /// Where game updates stage their files and keep previous versions: a hidden folder in
    /// the library, so the old files move there instead of being copied.
    pub fn updates_dir(&self) -> PathBuf {
        self.library_dir.join(".plume-updates")
    }

    pub fn ludusavi_dir(&self) -> PathBuf {
        self.data_dir.join("ludusavi")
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
