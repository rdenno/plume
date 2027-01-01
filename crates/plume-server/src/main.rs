use std::net::SocketAddr;
use std::path::PathBuf;

use clap::Parser;
use plume_server::Config;
use tracing_subscriber::EnvFilter;

/// Plume: self-hosted DRM-free game distribution server.
#[derive(Debug, Parser)]
#[command(name = "plume-server", version, about)]
struct Cli {
    /// TOML config file.
    #[arg(long, env = "PLUME_CONFIG")]
    config: Option<PathBuf>,
    /// Address to listen on [default: 0.0.0.0:7878].
    #[arg(long, env = "PLUME_BIND")]
    bind: Option<SocketAddr>,
    /// Game library directory [default: ./games].
    #[arg(long, env = "PLUME_LIBRARY")]
    library: Option<PathBuf>,
    /// Data directory (database and saves) [default: ./data].
    #[arg(long, env = "PLUME_DATA_DIR")]
    data_dir: Option<PathBuf>,
    /// API token (repeatable; env var is comma separated). None = auth disabled.
    #[arg(long = "token", env = "PLUME_TOKENS", value_delimiter = ',')]
    tokens: Vec<String>,
    /// IGDB (Twitch) client id; enables IGDB metadata together with the secret.
    #[arg(long, env = "PLUME_IGDB_CLIENT_ID")]
    igdb_client_id: Option<String>,
    /// IGDB (Twitch) client secret.
    #[arg(long, env = "PLUME_IGDB_CLIENT_SECRET", hide_env_values = true)]
    igdb_client_secret: Option<String>,
    /// Fetch online metadata and art (overrides `[metadata] enabled`).
    #[arg(long, env = "PLUME_METADATA")]
    metadata: Option<bool>,
    /// Download the Ludusavi manifest (overrides `[ludusavi] enabled`).
    #[arg(long, env = "PLUME_LUDUSAVI")]
    ludusavi: Option<bool>,
    /// Enable the Discover store pages (overrides `[discover] enabled`).
    #[arg(long, env = "PLUME_DISCOVER")]
    discover: Option<bool>,
    /// Let Plume delete games and leftover folders in the library (overrides `manage_library`).
    #[arg(long, env = "PLUME_MANAGE_LIBRARY")]
    manage_library: Option<bool>,
    /// A folder the dashboard may pick game update files from (overrides `imports_dir`).
    #[arg(long, env = "PLUME_IMPORTS")]
    imports: Option<PathBuf>,
}

fn load_config(cli: Cli) -> anyhow::Result<Config> {
    let mut config = match &cli.config {
        Some(path) => Config::load(path)?,
        None => Config::default(),
    };
    if let Some(v) = cli.bind {
        config.bind = v;
    }
    if let Some(v) = cli.library {
        config.library_dir = v;
    }
    if let Some(v) = cli.data_dir {
        config.data_dir = v;
    }
    let tokens: Vec<String> = cli.tokens.into_iter().filter(|t| !t.is_empty()).collect();
    if !tokens.is_empty() {
        config.tokens = tokens;
    }
    if let Some(v) = cli.igdb_client_id.filter(|v| !v.is_empty()) {
        config.metadata.igdb_client_id = Some(v);
    }
    if let Some(v) = cli.igdb_client_secret.filter(|v| !v.is_empty()) {
        config.metadata.igdb_client_secret = Some(v);
    }
    if let Some(v) = cli.metadata {
        config.metadata.enabled = v;
    }
    if let Some(v) = cli.ludusavi {
        config.ludusavi.enabled = v;
    }
    if let Some(v) = cli.discover {
        config.discover.enabled = v;
    }
    if let Some(v) = cli.manage_library {
        config.manage_library = v;
    }
    if let Some(v) = cli.imports.filter(|p| !p.as_os_str().is_empty()) {
        config.imports_dir = Some(v);
    }
    Ok(config)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn,tower_http=info")),
        )
        .init();
    let config = load_config(Cli::parse())?;
    plume_server::serve(config).await
}
