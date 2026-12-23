//! Configuration: flags / environment, optionally backed by a TOML file.
//! Precedence: flag > environment > TOML file > default.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{bail, Context};
use clap::Parser;
use serde::Deserialize;

#[derive(Debug, Parser, Default)]
#[command(
    name = "plume-questarr",
    version,
    about = "Bridge between Plume and Questarr"
)]
pub struct Args {
    /// Optional TOML config file (same keys as the long flags, with underscores).
    #[arg(long, env = "BRIDGE_CONFIG")]
    pub config: Option<PathBuf>,
    #[arg(long, env = "PLUME_URL")]
    pub plume_url: Option<String>,
    #[arg(long, env = "PLUME_TOKEN", hide_env_values = true)]
    pub plume_token: Option<String>,
    #[arg(long, env = "PLUME_WEBHOOK_SECRET", hide_env_values = true)]
    pub plume_webhook_secret: Option<String>,
    #[arg(long, env = "QUESTARR_URL")]
    pub questarr_url: Option<String>,
    #[arg(long, env = "QUESTARR_API_KEY", hide_env_values = true)]
    pub questarr_api_key: Option<String>,
    #[arg(long, env = "QUESTARR_WEBHOOK_SECRET", hide_env_values = true)]
    pub questarr_webhook_secret: Option<String>,
    #[arg(long, env = "BRIDGE_BIND")]
    pub bridge_bind: Option<String>,
    #[arg(long, env = "BRIDGE_STATE")]
    pub bridge_state: Option<PathBuf>,
    /// Minutes between reconciles (0 disables the periodic reconcile).
    #[arg(long, env = "RECONCILE_MINUTES")]
    pub reconcile_minutes: Option<u64>,
    /// Library scan delays after a completed download, e.g. "30s,2m,10m".
    #[arg(long, env = "SCAN_DELAYS")]
    pub scan_delays: Option<String>,
    /// Write "Sent to Questarr" notes on Plume wishlist items (default true).
    #[arg(long, env = "ANNOTATE_NOTES")]
    pub annotate_notes: Option<bool>,
    /// Questarr login. With both set, Questarr's auto-search starts right after an import adds games.
    #[arg(long, env = "QUESTARR_USERNAME")]
    pub questarr_username: Option<String>,
    #[arg(long, env = "QUESTARR_PASSWORD", hide_env_values = true)]
    pub questarr_password: Option<String>,
    /// Wait after an import before searching, so several imports cause one search (default 60s).
    #[arg(long, env = "SEARCH_AFTER_IMPORT_DELAY")]
    pub search_after_import_delay: Option<String>,
    /// URL at which Plume and Questarr reach this bridge (e.g. http://plume-questarr:7879).
    /// With it and the Questarr login, the bridge registers both webhooks itself.
    #[arg(long, env = "BRIDGE_PUBLIC_URL")]
    pub bridge_public_url: Option<String>,
    /// Create the Questarr account from QUESTARR_USERNAME/PASSWORD on a fresh Questarr (default true).
    #[arg(long, env = "QUESTARR_BOOTSTRAP")]
    pub questarr_bootstrap: Option<bool>,
    /// IGDB credentials for a fresh Questarr (its setup asks for them).
    #[arg(long, env = "QUESTARR_IGDB_CLIENT_ID")]
    pub questarr_igdb_client_id: Option<String>,
    #[arg(long, env = "QUESTARR_IGDB_CLIENT_SECRET", hide_env_values = true)]
    pub questarr_igdb_client_secret: Option<String>,
    /// Apply the Questarr settings Plume needs: post-processing on, library root (default true).
    #[arg(long, env = "QUESTARR_CONFIGURE")]
    pub questarr_configure: Option<bool>,
    /// Take a game the bridge sent out of Questarr again when it leaves the Plume wishlist
    /// (default true).
    #[arg(long, env = "REMOVE_UNWISHED")]
    pub remove_unwished: Option<bool>,
    /// Replace a download Plume cannot unpack: blacklist the release, delete it and search again
    /// (default true).
    #[arg(long, env = "REPLACE_UNPLAYABLE")]
    pub replace_unplayable: Option<bool>,
    /// Questarr's library root, as Questarr sees Plume's library (e.g. /games).
    #[arg(long, env = "QUESTARR_LIBRARY_ROOT")]
    pub questarr_library_root: Option<String>,
    /// Updates for games you have: off, notify or auto. Unset leaves Questarr's setting alone.
    #[arg(long, env = "UPDATES")]
    pub updates: Option<String>,
    /// Seconds between progress reports to Plume (default 20; 0 disables them).
    #[arg(long, env = "PROGRESS_SECONDS")]
    pub progress_seconds: Option<u64>,
    /// Prowlarr, to import its indexers into Questarr.
    #[arg(long, env = "PROWLARR_URL")]
    pub prowlarr_url: Option<String>,
    #[arg(long, env = "PROWLARR_API_KEY", hide_env_values = true)]
    pub prowlarr_api_key: Option<String>,
    /// FlareSolverr, as Prowlarr reaches it, to add it to Prowlarr as a proxy.
    #[arg(long, env = "FLARESOLVERR_URL")]
    pub flaresolverr_url: Option<String>,
    /// With a debrid download client (TorBox, Real-Debrid): the bridge picks releases for
    /// wishlist games, cached ones first, then by seeders, and replaces stuck downloads
    /// (default true; needs the Questarr login).
    #[arg(long, env = "DEBRID_PICK")]
    pub debrid_pick: Option<bool>,
    /// TorBox API key, so the picker can prefer releases TorBox has cached.
    #[arg(long, env = "TORBOX_API_KEY", hide_env_values = true)]
    pub torbox_api_key: Option<String>,
    /// Minutes without progress before a download the debrid service is fetching is replaced
    /// (default 20).
    #[arg(long, env = "STALL_MINUTES")]
    pub stall_minutes: Option<u64>,
    /// Minutes between release picker passes (default 5).
    #[arg(long, env = "PICK_MINUTES")]
    pub pick_minutes: Option<u64>,
    /// Let the picker take repacks (FitGirl, DODI, ...): only when Plume can install them
    /// (default false).
    #[arg(long, env = "ALLOW_REPACKS")]
    pub allow_repacks: Option<bool>,
}

/// What the bridge sets as Questarr's policy for newer versions of games you have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Updates {
    Off,
    Notify,
    Auto,
}

impl Updates {
    pub fn parse(s: &str) -> anyhow::Result<Self> {
        Ok(match s.trim().to_ascii_lowercase().as_str() {
            "off" => Self::Off,
            "notify" => Self::Notify,
            "auto" => Self::Auto,
            other => bail!("UPDATES must be off, notify or auto (got {other:?})"),
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Notify => "notify",
            Self::Auto => "auto",
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FileConfig {
    pub plume_url: Option<String>,
    pub plume_token: Option<String>,
    pub plume_webhook_secret: Option<String>,
    pub questarr_url: Option<String>,
    pub questarr_api_key: Option<String>,
    pub questarr_webhook_secret: Option<String>,
    pub bridge_bind: Option<String>,
    pub bridge_state: Option<PathBuf>,
    pub reconcile_minutes: Option<u64>,
    pub scan_delays: Option<String>,
    pub annotate_notes: Option<bool>,
    pub questarr_username: Option<String>,
    pub questarr_password: Option<String>,
    pub search_after_import_delay: Option<String>,
    pub bridge_public_url: Option<String>,
    pub questarr_bootstrap: Option<bool>,
    pub questarr_igdb_client_id: Option<String>,
    pub questarr_igdb_client_secret: Option<String>,
    pub questarr_configure: Option<bool>,
    pub remove_unwished: Option<bool>,
    pub replace_unplayable: Option<bool>,
    pub questarr_library_root: Option<String>,
    pub updates: Option<String>,
    pub progress_seconds: Option<u64>,
    pub prowlarr_url: Option<String>,
    pub prowlarr_api_key: Option<String>,
    pub flaresolverr_url: Option<String>,
    pub debrid_pick: Option<bool>,
    pub torbox_api_key: Option<String>,
    pub stall_minutes: Option<u64>,
    pub pick_minutes: Option<u64>,
    pub allow_repacks: Option<bool>,
}

#[derive(Clone)]
pub struct Config {
    pub plume_url: String,
    pub plume_token: Option<String>,
    pub plume_webhook_secret: Option<String>,
    pub questarr_url: String,
    /// None: the bridge creates (and remembers) a key itself, which needs the Questarr login.
    pub questarr_api_key: Option<String>,
    pub questarr_webhook_secret: Option<String>,
    pub bind: String,
    pub state_path: PathBuf,
    pub reconcile_interval: Option<Duration>,
    pub scan_delays: Vec<Duration>,
    pub annotate_notes: bool,
    /// Questarr username and password, for search after import. None disables it.
    pub questarr_login: Option<(String, String)>,
    pub search_delay: Duration,
    pub public_url: Option<String>,
    pub bootstrap: bool,
    pub questarr_igdb: Option<(String, String)>,
    pub configure: bool,
    pub remove_unwished: bool,
    pub replace_unplayable: bool,
    pub library_root: Option<String>,
    pub updates: Option<Updates>,
    pub progress_interval: Option<Duration>,
    /// Prowlarr URL and API key.
    pub prowlarr: Option<(String, String)>,
    pub flaresolverr_url: Option<String>,
    pub debrid_pick: bool,
    pub torbox_api_key: Option<String>,
    pub stall: Duration,
    pub pick_interval: Duration,
    pub allow_repacks: bool,
}

// Secrets must never reach logs, even through `{:?}`.
impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("plume_url", &self.plume_url)
            .field("questarr_url", &self.questarr_url)
            .field("bind", &self.bind)
            .field("state_path", &self.state_path)
            .field("reconcile_interval", &self.reconcile_interval)
            .field("scan_delays", &self.scan_delays)
            .field("annotate_notes", &self.annotate_notes)
            .field("search_after_import", &self.questarr_login.is_some())
            .field("search_delay", &self.search_delay)
            .field("public_url", &self.public_url)
            .field("configure", &self.configure)
            .field("remove_unwished", &self.remove_unwished)
            .field("replace_unplayable", &self.replace_unplayable)
            .field("library_root", &self.library_root)
            .field("updates", &self.updates)
            .field("progress_interval", &self.progress_interval)
            .field("prowlarr", &self.prowlarr.as_ref().map(|(u, _)| u))
            .field("flaresolverr_url", &self.flaresolverr_url)
            .field("debrid_pick", &self.debrid_pick)
            .field("torbox_cache_check", &self.torbox_api_key.is_some())
            .field("stall", &self.stall)
            .field("pick_interval", &self.pick_interval)
            .field("allow_repacks", &self.allow_repacks)
            .finish_non_exhaustive()
    }
}

/// Parse "30s,2m,10m" (units: ms, s, m, h; bare numbers are seconds).
pub fn parse_delays(s: &str) -> anyhow::Result<Vec<Duration>> {
    let mut out = Vec::new();
    for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        out.push(parse_duration(part)?);
    }
    Ok(out)
}

fn parse_duration(p: &str) -> anyhow::Result<Duration> {
    let (num, mul_ms): (&str, u64) = if let Some(n) = p.strip_suffix("ms") {
        (n, 1)
    } else if let Some(n) = p.strip_suffix('s') {
        (n, 1000)
    } else if let Some(n) = p.strip_suffix('m') {
        (n, 60_000)
    } else if let Some(n) = p.strip_suffix('h') {
        (n, 3_600_000)
    } else {
        (p, 1000)
    };
    let n: u64 = num
        .trim()
        .parse()
        .with_context(|| format!("invalid duration {p:?}"))?;
    Ok(Duration::from_millis(n.saturating_mul(mul_ms)))
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

impl Config {
    pub fn resolve(args: Args) -> anyhow::Result<Self> {
        let file = match &args.config {
            Some(p) => {
                let text = std::fs::read_to_string(p)
                    .with_context(|| format!("reading {}", p.display()))?;
                toml::from_str::<FileConfig>(&text)
                    .with_context(|| format!("parsing {}", p.display()))?
            }
            None => FileConfig::default(),
        };
        let plume_url = non_empty(args.plume_url.or(file.plume_url));
        let questarr_url = non_empty(args.questarr_url.or(file.questarr_url));
        let questarr_api_key = non_empty(args.questarr_api_key.or(file.questarr_api_key));
        let (Some(plume_url), Some(questarr_url)) = (plume_url, questarr_url) else {
            bail!("PLUME_URL and QUESTARR_URL are required");
        };
        let minutes = args
            .reconcile_minutes
            .or(file.reconcile_minutes)
            .unwrap_or(10);
        let delays = args
            .scan_delays
            .or(file.scan_delays)
            .unwrap_or_else(|| "30s,2m,10m".into());
        // Not trimmed like the other values: a password may start or end with a space.
        let username = non_empty(args.questarr_username.or(file.questarr_username));
        let password = args
            .questarr_password
            .or(file.questarr_password)
            .filter(|p| !p.is_empty());
        let questarr_login = match (username, password) {
            (Some(u), Some(p)) => Some((u, p)),
            (None, None) => None,
            _ => bail!("set both QUESTARR_USERNAME and QUESTARR_PASSWORD, or neither"),
        };
        if questarr_api_key.is_none() && questarr_login.is_none() {
            bail!(
                "set QUESTARR_USERNAME and QUESTARR_PASSWORD (the bridge then makes its own API \
                 key), or QUESTARR_API_KEY"
            );
        }
        let pair = |a: Option<String>, b: Option<String>, what: &str| -> anyhow::Result<_> {
            match (non_empty(a), non_empty(b)) {
                (Some(a), Some(b)) => Ok(Some((a, b))),
                (None, None) => Ok(None),
                _ => bail!("set both {what}, or neither"),
            }
        };
        let questarr_igdb = pair(
            args.questarr_igdb_client_id
                .or(file.questarr_igdb_client_id),
            args.questarr_igdb_client_secret
                .or(file.questarr_igdb_client_secret),
            "QUESTARR_IGDB_CLIENT_ID and QUESTARR_IGDB_CLIENT_SECRET",
        )?;
        let prowlarr = pair(
            args.prowlarr_url.or(file.prowlarr_url),
            args.prowlarr_api_key.or(file.prowlarr_api_key),
            "PROWLARR_URL and PROWLARR_API_KEY",
        )?;
        let updates = non_empty(args.updates.or(file.updates))
            .map(|u| Updates::parse(&u))
            .transpose()?;
        let progress_secs = args
            .progress_seconds
            .or(file.progress_seconds)
            .unwrap_or(20);
        let search_delay = parse_duration(
            &args
                .search_after_import_delay
                .or(file.search_after_import_delay)
                .unwrap_or_else(|| "60s".into()),
        )?;
        Ok(Config {
            plume_url,
            plume_token: non_empty(args.plume_token.or(file.plume_token)),
            plume_webhook_secret: non_empty(
                args.plume_webhook_secret.or(file.plume_webhook_secret),
            ),
            questarr_url,
            questarr_api_key,
            questarr_webhook_secret: non_empty(
                args.questarr_webhook_secret
                    .or(file.questarr_webhook_secret),
            ),
            bind: non_empty(args.bridge_bind.or(file.bridge_bind))
                .unwrap_or_else(|| "0.0.0.0:7879".into()),
            state_path: args
                .bridge_state
                .or(file.bridge_state)
                .unwrap_or_else(|| PathBuf::from("./plume-questarr-state.json")),
            reconcile_interval: (minutes > 0).then(|| Duration::from_secs(minutes * 60)),
            scan_delays: parse_delays(&delays)?,
            annotate_notes: args.annotate_notes.or(file.annotate_notes).unwrap_or(true),
            questarr_login,
            search_delay,
            public_url: non_empty(args.bridge_public_url.or(file.bridge_public_url))
                .map(|u| u.trim_end_matches('/').to_string()),
            bootstrap: args
                .questarr_bootstrap
                .or(file.questarr_bootstrap)
                .unwrap_or(true),
            questarr_igdb,
            configure: args
                .questarr_configure
                .or(file.questarr_configure)
                .unwrap_or(true),
            remove_unwished: args
                .remove_unwished
                .or(file.remove_unwished)
                .unwrap_or(true),
            replace_unplayable: args
                .replace_unplayable
                .or(file.replace_unplayable)
                .unwrap_or(true),
            library_root: non_empty(args.questarr_library_root.or(file.questarr_library_root)),
            updates,
            progress_interval: (progress_secs > 0).then(|| Duration::from_secs(progress_secs)),
            prowlarr: prowlarr.map(|(u, k)| (u.trim_end_matches('/').to_string(), k)),
            flaresolverr_url: non_empty(args.flaresolverr_url.or(file.flaresolverr_url)),
            debrid_pick: args.debrid_pick.or(file.debrid_pick).unwrap_or(true),
            torbox_api_key: non_empty(args.torbox_api_key.or(file.torbox_api_key)),
            stall: Duration::from_secs(
                args.stall_minutes
                    .or(file.stall_minutes)
                    .unwrap_or(20)
                    .max(1)
                    * 60,
            ),
            pick_interval: Duration::from_secs(
                args.pick_minutes.or(file.pick_minutes).unwrap_or(5).max(1) * 60,
            ),
            allow_repacks: args.allow_repacks.or(file.allow_repacks).unwrap_or(false),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays() {
        assert_eq!(
            parse_delays("30s, 2m,10m").unwrap(),
            vec![
                Duration::from_secs(30),
                Duration::from_secs(120),
                Duration::from_secs(600)
            ]
        );
        assert_eq!(
            parse_delays("50ms").unwrap(),
            vec![Duration::from_millis(50)]
        );
        assert_eq!(parse_delays("5").unwrap(), vec![Duration::from_secs(5)]);
        assert!(parse_delays("soon").is_err());
        assert!(parse_delays("").unwrap().is_empty());
    }

    #[test]
    fn resolve_defaults_and_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("c.toml");
        std::fs::write(&p, "plume_url='http://p'\nquestarr_url='http://q'\nquestarr_api_key='k'\nreconcile_minutes=0\n").unwrap();
        let c = Config::resolve(Args {
            config: Some(p),
            scan_delays: Some("1s".into()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(c.plume_url, "http://p");
        assert!(c.reconcile_interval.is_none());
        assert_eq!(c.scan_delays, vec![Duration::from_secs(1)]);
        assert_eq!(c.bind, "0.0.0.0:7879");
        assert!(c.annotate_notes);
        assert!(!format!("{c:?}").contains("api_key"));
        assert!(c.questarr_login.is_none());
        assert_eq!(c.search_delay, Duration::from_secs(60));
        assert!(Config::resolve(Args::default()).is_err());
    }

    #[test]
    fn questarr_login_needs_both_and_stays_out_of_debug() {
        let base = || Args {
            plume_url: Some("http://p".into()),
            questarr_url: Some("http://q".into()),
            questarr_api_key: Some("k".into()),
            ..Default::default()
        };
        let c = Config::resolve(Args {
            questarr_username: Some("me".into()),
            questarr_password: Some("hunter2".into()),
            search_after_import_delay: Some("5s".into()),
            ..base()
        })
        .unwrap();
        assert_eq!(c.questarr_login, Some(("me".into(), "hunter2".into())));
        assert_eq!(c.search_delay, Duration::from_secs(5));
        assert!(!format!("{c:?}").contains("hunter2"));
        assert!(Config::resolve(Args {
            questarr_username: Some("me".into()),
            ..base()
        })
        .is_err());
    }

    #[test]
    fn login_alone_is_enough_and_new_options_parse() {
        let c = Config::resolve(Args {
            plume_url: Some("http://p".into()),
            questarr_url: Some("http://q".into()),
            questarr_username: Some("me".into()),
            questarr_password: Some("pw".into()),
            bridge_public_url: Some("http://bridge:7879/".into()),
            updates: Some("Auto".into()),
            progress_seconds: Some(0),
            prowlarr_url: Some("http://prowlarr:9696/".into()),
            prowlarr_api_key: Some("pk".into()),
            ..Default::default()
        })
        .unwrap();
        assert!(c.questarr_api_key.is_none());
        assert_eq!(c.public_url.as_deref(), Some("http://bridge:7879"));
        assert_eq!(c.updates, Some(Updates::Auto));
        assert!(c.progress_interval.is_none());
        assert_eq!(
            c.prowlarr,
            Some(("http://prowlarr:9696".into(), "pk".into()))
        );
        assert!(c.bootstrap && c.configure && c.remove_unwished);
        assert!(!format!("{c:?}").contains("pk\""));
        // Neither a key nor a login: refused.
        assert!(Config::resolve(Args {
            plume_url: Some("http://p".into()),
            questarr_url: Some("http://q".into()),
            ..Default::default()
        })
        .is_err());
        assert!(Updates::parse("sometimes").is_err());
    }
}
