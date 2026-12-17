//! `plume` — command line client for a Plume server.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use clap::{Parser, Subcommand};
use dialoguer::{Confirm, Select};
use indicatif::{ProgressBar, ProgressStyle};
use plume_client::fmt::{
    format_timestamp, human_bytes, human_duration, item_marks, price_label, relative_time,
};
use plume_client::{
    default_launcher, BrowseQuery, Config, ConflictChoice, ConflictInfo, DiscoverItem, Error,
    FixedUi, GameInfo, GameView, InstallPhase, InstallProgress, LaunchPin, LaunchSource,
    MetadataMatchRequest, MetadataSource, NewWishlistItem, Platform, PlayOptions, Plume,
    ProgressSink, SavePathSource, SaveSide, SteamLauncher, SyncOutcome, SyncUi, UnpackStatus,
};

#[derive(Parser)]
#[command(
    name = "plume",
    version,
    about = "Plume game launcher and save sync client"
)]
struct Cli {
    /// Use this config file instead of the default location.
    #[arg(long, global = true, env = "PLUME_CLIENT_CONFIG")]
    config: Option<PathBuf>,
    /// Non-interactive: launch when offline, abort on save conflicts.
    #[arg(short, long, global = true)]
    yes: bool,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Point this device at a Plume server.
    Login {
        url: String,
        #[arg(long)]
        token: Option<String>,
        #[arg(long)]
        device_name: Option<String>,
    },
    /// Show or change the client configuration.
    Config {
        #[command(subcommand)]
        action: ConfigCmd,
    },
    /// List the games in the library.
    Games,
    /// Show details of one game.
    Info { id: String },
    /// Install or update a game.
    Install { id: String },
    /// Re-hash installed files and repair anything corrupt or missing.
    Verify { id: String },
    /// Remove an installed game.
    Uninstall {
        id: String,
        /// Also delete the Wine/Proton prefix.
        #[arg(long)]
        prefix: bool,
    },
    /// Sync saves, launch the game and sync again when it exits.
    Play {
        id: String,
        #[arg(long)]
        skip_sync: bool,
        /// Sync and print the launch command without starting the game.
        #[arg(long)]
        dry_run: bool,
    },
    /// Sync saves with the server now.
    Sync { id: String },
    /// Show the cloud save history of a game.
    Saves { id: String },
    /// Show where a game's saves are (source, templates, resolved folders on this device).
    #[command(name = "saves-paths", alias = "paths")]
    SavesPaths { id: String },
    /// Game metadata (IGDB / Steam): search, pin a match, refresh.
    Meta {
        #[command(subcommand)]
        action: MetaCmd,
    },
    /// Add Plume games to Steam (Big Picture / Steam Deck game mode).
    Steam {
        #[command(subcommand)]
        action: SteamCmd,
    },
    /// Show installed games and sync state.
    Status,
    /// Manage the wishlist.
    Wishlist {
        #[command(subcommand)]
        action: Option<WishlistCmd>,
    },
    /// Ask the server to rescan its library.
    Scan,
    /// Browse the store: games you don't own, deals, new releases; add to the wishlist.
    Discover {
        /// Show only this section of the front page (e.g. `trending`, `deals`).
        #[arg(long)]
        section: Option<String>,
        #[command(subcommand)]
        action: Option<DiscoverCmd>,
    },
    /// Show, pin or unpin the launch executable of a game.
    Launch {
        id: String,
        /// Pin this executable (path relative to the game root).
        #[arg(long, conflicts_with = "unpin")]
        pin: Option<String>,
        /// Remove the pinned executable.
        #[arg(long)]
        unpin: bool,
        /// windows, linux or macos (default: this platform).
        #[arg(long)]
        platform: Option<String>,
        /// Arguments for the pinned executable (after `--`).
        #[arg(last = true)]
        args: Vec<String>,
    },
}

#[derive(Subcommand)]
enum DiscoverCmd {
    /// Search or list a category.
    Browse {
        #[arg(long)]
        category: Option<String>,
        /// trending, new, upcoming, rating, discount, price or title.
        #[arg(long)]
        sort: Option<String>,
        /// Only discounted games.
        #[arg(long)]
        sale: bool,
        /// Only DRM-free games.
        #[arg(long)]
        drm_free: bool,
        #[arg(long)]
        page: Option<u32>,
        /// Search words.
        query: Vec<String>,
    },
    /// Show the store page of an item (key such as `gog:1207658924`).
    Show { key: String },
    /// Add an item to the wishlist.
    Want { key: String },
    /// List categories.
    Categories,
}

#[derive(Subcommand)]
enum ConfigCmd {
    Show,
    Set { key: String, value: String },
}

#[derive(Subcommand)]
enum MetaCmd {
    /// Search the metadata providers.
    Search { query: String },
    /// Pin the metadata match of a game.
    #[command(group(clap::ArgGroup::new("by").required(true).args(["igdb", "steam", "search"])))]
    Match {
        id: String,
        /// IGDB game id.
        #[arg(long)]
        igdb: Option<u64>,
        /// Steam app id.
        #[arg(long)]
        steam: Option<u64>,
        /// Re-run matching with this title.
        #[arg(long)]
        search: Option<String>,
    },
    /// Refetch metadata and art.
    Refresh { id: String },
}

#[derive(Subcommand)]
enum SteamCmd {
    /// Show the Steam installation, users and whether Steam is running.
    Status,
    /// Add shortcuts for the given games (or --all installed games).
    Add {
        ids: Vec<String>,
        #[arg(long, conflicts_with = "ids")]
        all: bool,
        /// Launch through the `plume` CLI instead of the desktop app.
        #[arg(long)]
        cli: bool,
    },
    /// Remove the shortcuts Plume added.
    Remove {
        ids: Vec<String>,
        #[arg(long, conflicts_with = "ids")]
        all: bool,
    },
}

#[derive(Subcommand)]
enum WishlistCmd {
    List,
    Add {
        title: String,
        #[arg(long)]
        igdb: Option<u64>,
        #[arg(long)]
        steam: Option<u64>,
        #[arg(long)]
        platform: Option<String>,
    },
    Rm {
        id: i64,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn config_path(cli: &Cli) -> PathBuf {
    cli.config.clone().unwrap_or_else(Config::default_path)
}

async fn run(cli: Cli) -> Result<(), Error> {
    let path = config_path(&cli);
    match &cli.command {
        Cmd::Login {
            url,
            token,
            device_name,
        } => return login(&path, url, token.clone(), device_name.clone()).await,
        Cmd::Config { action } => return config_cmd(&path, action),
        _ => {}
    }
    let plume = Plume::open(&path)?;
    let ui: Arc<dyn SyncUi> = if cli.yes {
        Arc::new(FixedUi::non_interactive())
    } else {
        Arc::new(CliUi)
    };
    match cli.command {
        Cmd::Login { .. } | Cmd::Config { .. } => unreachable!(),
        Cmd::Games => games(&plume).await,
        Cmd::Info { id } => info(&plume, &id).await,
        Cmd::Install { id } => {
            let bar = Arc::new(CliProgress::new("Installing"));
            let r = plume.install(&id, bar.clone()).await;
            bar.finish();
            let r = r?;
            println!(
                "Installed {id}: {} file(s) downloaded ({}), {} up to date, {} removed.",
                r.downloaded_files,
                human_bytes(r.downloaded_bytes),
                r.up_to_date_files,
                r.removed_files
            );
            Ok(())
        }
        Cmd::Verify { id } => {
            let bar = Arc::new(CliProgress::new("Verifying"));
            let r = plume.verify(&id, bar.clone()).await;
            bar.finish();
            let r = r?;
            if r.downloaded_files == 0 && r.removed_files == 0 {
                println!("{id}: all {} file(s) verified.", r.up_to_date_files);
            } else {
                println!(
                    "{id}: repaired {} file(s) ({}), removed {}.",
                    r.downloaded_files,
                    human_bytes(r.downloaded_bytes),
                    r.removed_files
                );
            }
            Ok(())
        }
        Cmd::Uninstall { id, prefix } => {
            plume.uninstall(&id, prefix).await?;
            println!("Uninstalled {id}.");
            Ok(())
        }
        Cmd::Play {
            id,
            skip_sync,
            dry_run,
        } => {
            let report = plume
                .play(&id, ui, PlayOptions { skip_sync, dry_run })
                .await?;
            println!("Save sync: {}", describe_outcome(&report.pre_sync));
            if report.pre_sync == SyncOutcome::Cancelled {
                println!("Launch cancelled.");
                return Ok(());
            }
            if dry_run {
                println!("Would run: {}", shell_join(&report.command));
                return Ok(());
            }
            println!(
                "Game exited ({}) after {}.",
                report
                    .exit_code
                    .map_or("no exit code".to_string(), |c| format!("code {c}")),
                human_duration(report.played_secs)
            );
            if let Some(post) = &report.post_sync {
                println!("Save upload: {}", describe_outcome(post));
            }
            Ok(())
        }
        Cmd::Sync { id } => {
            let outcome = plume.sync_saves(&id, ui).await?;
            println!("{}", describe_outcome(&outcome));
            Ok(())
        }
        Cmd::Saves { id } => saves(&plume, &id).await,
        Cmd::SavesPaths { id } => saves_paths(&plume, &id).await,
        Cmd::Meta { action } => meta(&plume, action).await,
        Cmd::Steam { action } => steam(&plume, action).await,
        Cmd::Status => status(&plume).await,
        Cmd::Wishlist { action } => wishlist(&plume, action.unwrap_or(WishlistCmd::List)).await,
        Cmd::Discover { section, action } => discover(&plume, section, action).await,
        Cmd::Launch {
            id,
            pin,
            unpin,
            platform,
            args,
        } => launch_cmd(&plume, &id, pin, unpin, platform, args).await,
        Cmd::Scan => {
            let r = plume.scan_library().await?;
            println!(
                "Scan finished in {} ms: {} added, {} updated, {} removed, {} unchanged.",
                r.duration_ms,
                r.added.len(),
                r.updated.len(),
                r.removed.len(),
                r.unchanged
            );
            for e in r.errors {
                eprintln!("  warning: {e}");
            }
            Ok(())
        }
    }
}

async fn login(
    path: &Path,
    url: &str,
    token: Option<String>,
    device_name: Option<String>,
) -> Result<(), Error> {
    let mut cfg = Config::load_from(path)?;
    cfg.set_key("server_url", url)?;
    if token.is_some() {
        cfg.token = token;
    }
    if let Some(n) = device_name {
        cfg.device_name = n;
    }
    let plume = Plume::new(cfg.clone())?;
    let info = plume.server_info().await?;
    if info.auth_required && cfg.token.is_none() {
        return Err(Error::Config(
            "the server requires an access token; pass --token <token>".into(),
        ));
    }
    plume.list_games().await?; // verifies the token
    cfg.save_to(path)?;
    println!(
        "Logged in to {} ({} {}) as '{}'. Config saved to {}.",
        cfg.server_url,
        info.name,
        info.version,
        cfg.device_name,
        path.display()
    );
    Ok(())
}

fn config_cmd(path: &Path, action: &ConfigCmd) -> Result<(), Error> {
    let mut cfg = Config::load_from(path)?;
    match action {
        ConfigCmd::Show => {
            if cfg.token.is_some() {
                cfg.token = Some("********".into());
            }
            println!("# {}", path.display());
            print!(
                "{}",
                toml::to_string_pretty(&cfg).map_err(|e| Error::Config(e.to_string()))?
            );
        }
        ConfigCmd::Set { key, value } => {
            cfg.set_key(key, value)?;
            cfg.save_to(path)?;
            println!("{key} updated.");
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Tables
// ---------------------------------------------------------------------------------------

fn print_table(headers: &[&str], rows: &[Vec<String>]) {
    let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            widths[i] = widths[i].max(c.chars().count());
        }
    }
    let line = |cells: Vec<&str>| {
        let parts: Vec<String> = cells
            .iter()
            .enumerate()
            .map(|(i, c)| format!("{:<w$}", c, w = widths[i]))
            .collect();
        println!("{}", parts.join("  ").trim_end());
    };
    line(headers.to_vec());
    let rules: Vec<String> = widths.iter().map(|w| "-".repeat(*w)).collect();
    line(rules.iter().map(String::as_str).collect());
    for r in rows {
        line(r.iter().map(String::as_str).collect());
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn game_state(g: &GameView) -> String {
    let src = &g.info.source;
    if src.status != UnpackStatus::Ready {
        let label = format!("{:?}", src.status).to_lowercase();
        return match &src.message {
            Some(m) if !m.is_empty() => format!("{label}: {m}"),
            _ => label,
        };
    }
    match &g.install {
        None => "-".into(),
        Some(_) if g.update_available => "update available".into(),
        Some(_) if g.pending_upload => "installed (save pending)".into(),
        Some(_) => "installed".into(),
    }
}

async fn games(plume: &Plume) -> Result<(), Error> {
    let games = plume.list_games().await?;
    if games.is_empty() {
        println!("The library is empty.");
        return Ok(());
    }
    let rows: Vec<Vec<String>> = games
        .iter()
        .map(|g| {
            vec![
                g.info.id.clone(),
                g.info.title.clone(),
                g.info.version.clone().unwrap_or_else(|| "-".into()),
                human_bytes(g.info.total_size),
                g.info.platforms.join(","),
                game_state(g),
            ]
        })
        .collect();
    print_table(
        &["ID", "TITLE", "VERSION", "SIZE", "PLATFORMS", "STATE"],
        &rows,
    );
    Ok(())
}

async fn info(plume: &Plume, id: &str) -> Result<(), Error> {
    let g = plume.game(id).await?;
    let i = &g.info;
    println!("{} ({})", i.title, i.id);
    if let Some(d) = &i.meta.description {
        println!("{d}");
    }
    println!("  version:    {}", i.version.as_deref().unwrap_or("-"));
    println!(
        "  size:       {} in {} file(s)",
        human_bytes(i.total_size),
        i.file_count
    );
    println!("  platforms:  {}", i.platforms.join(", "));
    if let Some(dev) = &i.meta.developer {
        println!("  developer:  {dev}");
    }
    if !i.meta.genres.is_empty() {
        println!("  genres:     {}", i.meta.genres.join(", "));
    }
    if let Some(y) = i.meta.release_year {
        println!("  released:   {y}");
    }
    if let Some(p) = &i.meta.publisher {
        println!("  publisher:  {p}");
    }
    print_metadata(i);
    println!("  save paths: {}", describe_save_set(i));
    match &i.latest_save {
        Some(s) => println!(
            "  cloud save: {} by {} ({})",
            &s.revision_id[..8.min(s.revision_id.len())],
            s.device_name.as_deref().unwrap_or("unknown device"),
            relative_time(now(), s.created_at)
        ),
        None => println!("  cloud save: none"),
    }
    match &g.install {
        Some(r) => {
            println!(
                "  installed:  {} ({})",
                r.install_dir.display(),
                game_state(&g)
            );
            println!("  playtime:   {}", human_duration(r.playtime_secs));
        }
        None => println!("  installed:  no"),
    }
    Ok(())
}

fn source_name(s: SavePathSource) -> &'static str {
    match s {
        SavePathSource::Manifest => "plume.toml",
        SavePathSource::Ludusavi => "Ludusavi match",
        SavePathSource::Detected => "detected from play sessions",
        SavePathSource::None => "unknown (will be detected on first play)",
    }
}

fn describe_save_set(i: &GameInfo) -> String {
    let n = i.save_paths.windows.len() + i.save_paths.linux.len() + i.save_paths.macos.len();
    if i.meta.saves.disabled {
        return "disabled in plume.toml".into();
    }
    if n == 0 && i.save_paths.source == SavePathSource::None {
        return source_name(SavePathSource::None).into();
    }
    format!("{} ({n} template(s))", source_name(i.save_paths.source))
}

fn print_metadata(i: &GameInfo) {
    let Some(m) = &i.metadata else { return };
    let src = match m.source {
        MetadataSource::Igdb => "IGDB",
        MetadataSource::Steam => "Steam",
        MetadataSource::Manual => "manual",
    };
    println!("  metadata:   {} ({src})", m.title);
    if let Some(sum) = &m.summary {
        let one_line: String = sum.split_whitespace().collect::<Vec<_>>().join(" ");
        let cut: String = one_line.chars().take(300).collect();
        println!(
            "  summary:    {cut}{}",
            if one_line.chars().count() > 300 {
                "..."
            } else {
                ""
            }
        );
    }
    if let Some(r) = m.rating {
        println!("  rating:     {r:.0}/100");
    }
    if i.meta.genres.is_empty() && !m.genres.is_empty() {
        println!("  genres:     {}", m.genres.join(", "));
    }
    let mut art = Vec::new();
    for (name, have) in [
        ("cover", i.art.cover),
        ("hero", i.art.hero),
        ("logo", i.art.logo),
        ("header", i.art.header),
    ] {
        if have {
            art.push(name);
        }
    }
    if !art.is_empty() {
        println!("  art:        {}", art.join(", "));
    }
}

async fn saves_paths(plume: &Plume, id: &str) -> Result<(), Error> {
    let r = plume.save_paths(id).await?;
    println!(
        "{id}: save paths for {} on this device — source: {}",
        r.platform.as_str(),
        source_name(r.source)
    );
    if r.templates.is_empty() {
        println!("  (none known yet; Plume detects them automatically after the first play)");
        return Ok(());
    }
    println!("  templates:");
    for t in &r.templates {
        println!("    {t}");
    }
    println!("  resolved:");
    for p in &r.roots {
        println!(
            "    {}{}",
            p.display(),
            if p.exists() {
                ""
            } else {
                "  (not created yet)"
            }
        );
    }
    Ok(())
}

async fn meta(plume: &Plume, cmd: MetaCmd) -> Result<(), Error> {
    match cmd {
        MetaCmd::Search { query } => {
            let c = plume.metadata_search(&query).await?;
            if c.is_empty() {
                println!("No results.");
                return Ok(());
            }
            let rows: Vec<Vec<String>> = c
                .iter()
                .map(|m| {
                    vec![
                        format!("{:?}", m.source).to_lowercase(),
                        m.title.clone(),
                        m.release_year.map_or("-".into(), |y| y.to_string()),
                        m.igdb_id.map_or("-".into(), |v| v.to_string()),
                        m.steam_appid.map_or("-".into(), |v| v.to_string()),
                    ]
                })
                .collect();
            print_table(&["SOURCE", "TITLE", "YEAR", "IGDB", "STEAM"], &rows);
        }
        MetaCmd::Match {
            id,
            igdb,
            steam,
            search,
        } => {
            let info = plume
                .metadata_match(
                    &id,
                    MetadataMatchRequest {
                        igdb_id: igdb,
                        steam_appid: steam,
                        search,
                    },
                )
                .await?;
            println!("Matched {}:", info.id);
            print_metadata(&info);
        }
        MetaCmd::Refresh { id } => {
            let info = plume.metadata_refresh(&id).await?;
            println!("Refreshed {}:", info.id);
            print_metadata(&info);
        }
    }
    Ok(())
}

async fn steam_targets(plume: &Plume, ids: Vec<String>, all: bool) -> Result<Vec<String>, Error> {
    if all {
        let v: Vec<String> = plume.installed().into_iter().map(|r| r.game_id).collect();
        if v.is_empty() {
            return Err(Error::Other("no games are installed".into()));
        }
        return Ok(v);
    }
    if ids.is_empty() {
        return Err(Error::Other(
            "give one or more game ids, or --all for every installed game".into(),
        ));
    }
    Ok(ids)
}

async fn steam(plume: &Plume, cmd: SteamCmd) -> Result<(), Error> {
    match cmd {
        SteamCmd::Status => {
            let s = plume.steam_status();
            match &s.steam_root {
                Some(r) => println!("Steam:   {}", r.display()),
                None => println!("Steam:   not found"),
            }
            println!(
                "Users:   {}",
                if s.users.is_empty() {
                    "-".into()
                } else {
                    s.users.join(", ")
                }
            );
            println!("Running: {}", if s.running { "yes" } else { "no" });
        }
        SteamCmd::Add { ids, all, cli } => {
            let ids = steam_targets(plume, ids, all).await?;
            let launcher = if cli {
                SteamLauncher::Cli {
                    exe: std::env::current_exe().map_err(|e| Error::Other(e.to_string()))?,
                }
            } else {
                default_launcher()
            };
            let (SteamLauncher::Desktop { exe } | SteamLauncher::Cli { exe }) = &launcher;
            println!("Launcher: {}", exe.display());
            let results = plume.steam_add_shortcuts(&ids, launcher.clone()).await?;
            for r in &results {
                println!(
                    "  {} -> app id {} (user {}){}",
                    r.game_id,
                    r.app_id,
                    r.user,
                    if r.art_written.is_empty() {
                        String::new()
                    } else {
                        format!(", art: {}", r.art_written.join(" "))
                    }
                );
            }
            println!("Added {} shortcut(s).", results.len());
            if plume.steam_status().running {
                println!("Steam is running: restart Steam to see the new shortcuts.");
            }
        }
        SteamCmd::Remove { ids, all } => {
            let ids: Vec<String> = if all {
                let mut v: Vec<String> = plume.installed().into_iter().map(|r| r.game_id).collect();
                if let Ok(games) = plume.list_games().await {
                    v.extend(games.into_iter().map(|g| g.info.id));
                }
                v.sort();
                v.dedup();
                v
            } else if ids.is_empty() {
                return Err(Error::Other("give one or more game ids, or --all".into()));
            } else {
                ids
            };
            let n = plume.steam_remove_shortcuts(&ids).await?;
            println!("Removed {n} shortcut(s).");
            if n > 0 && plume.steam_status().running {
                println!("Steam is running: restart Steam to apply the change.");
            }
        }
    }
    Ok(())
}

async fn saves(plume: &Plume, id: &str) -> Result<(), Error> {
    let revs = plume.save_history(id).await?;
    if revs.is_empty() {
        println!("No cloud saves for {id} yet.");
        return Ok(());
    }
    let head = revs.first().map(|r| r.revision_id.clone());
    let rows: Vec<Vec<String>> = revs
        .iter()
        .map(|r| {
            vec![
                format!(
                    "{}{}",
                    &r.revision_id[..8.min(r.revision_id.len())],
                    if Some(&r.revision_id) == head.as_ref() {
                        " *"
                    } else {
                        ""
                    }
                ),
                relative_time(now(), r.created_at),
                r.device_name.clone().unwrap_or_else(|| "-".into()),
                human_bytes(r.content_size),
                r.file_count.to_string(),
            ]
        })
        .collect();
    print_table(&["REVISION", "WHEN", "DEVICE", "SIZE", "FILES"], &rows);
    println!("(* = current cloud head)");
    Ok(())
}

async fn status(plume: &Plume) -> Result<(), Error> {
    let installed = plume.installed();
    if installed.is_empty() {
        println!("No games installed.");
        return Ok(());
    }
    let remote = plume.list_games().await;
    if let Err(e) = &remote {
        eprintln!("note: server not reachable ({e}); showing local state only");
    }
    let remote = remote.unwrap_or_default();
    let rows: Vec<Vec<String>> = installed
        .iter()
        .map(|r| {
            let update = remote
                .iter()
                .find(|g| g.info.id == r.game_id)
                .is_some_and(|g| g.update_available);
            vec![
                r.game_id.clone(),
                r.title.clone(),
                r.version.clone().unwrap_or_else(|| "-".into()),
                human_bytes(r.size_bytes),
                human_duration(r.playtime_secs),
                r.last_played_at
                    .map_or("never".into(), |t| relative_time(now(), t)),
                match (r.pending_upload, r.last_synced_at) {
                    (true, _) => "pending upload".into(),
                    (false, Some(t)) => format!("synced {}", relative_time(now(), t)),
                    (false, None) => "never synced".into(),
                },
                if update { "yes".into() } else { "no".into() },
            ]
        })
        .collect();
    print_table(
        &[
            "ID",
            "TITLE",
            "VERSION",
            "SIZE",
            "PLAYED",
            "LAST PLAYED",
            "SAVES",
            "UPDATE",
        ],
        &rows,
    );
    Ok(())
}

async fn wishlist(plume: &Plume, cmd: WishlistCmd) -> Result<(), Error> {
    match cmd {
        WishlistCmd::List => {
            let items = plume.wishlist().await?;
            if items.is_empty() {
                println!("The wishlist is empty.");
                return Ok(());
            }
            let rows: Vec<Vec<String>> = items
                .iter()
                .map(|w| {
                    vec![
                        w.id.to_string(),
                        w.title.clone(),
                        w.platform.clone().unwrap_or_else(|| "-".into()),
                        w.status.as_str().to_string(),
                        w.game_id.clone().unwrap_or_else(|| "-".into()),
                    ]
                })
                .collect();
            print_table(&["ID", "TITLE", "PLATFORM", "STATUS", "GAME"], &rows);
        }
        WishlistCmd::Add {
            title,
            igdb,
            steam,
            platform,
        } => {
            let item = plume
                .wishlist_add(NewWishlistItem {
                    title,
                    igdb_id: igdb,
                    steam_appid: steam,
                    platform,
                    notes: None,
                    ..Default::default()
                })
                .await?;
            println!("Added '{}' to the wishlist (#{}).", item.title, item.id);
        }
        WishlistCmd::Rm { id } => {
            plume.wishlist_remove(id).await?;
            println!("Removed wishlist item #{id}.");
        }
    }
    Ok(())
}

fn item_rows(items: &[DiscoverItem]) -> Vec<Vec<String>> {
    items
        .iter()
        .map(|i| {
            vec![
                i.key.clone(),
                i.title.clone(),
                i.release_year.map(|y| y.to_string()).unwrap_or_else(|| {
                    if i.coming_soon {
                        "soon".into()
                    } else {
                        "-".into()
                    }
                }),
                price_label(i.price.as_ref()),
                item_marks(i),
            ]
        })
        .collect()
}

const ITEM_HEADERS: [&str; 5] = ["KEY", "TITLE", "YEAR", "PRICE", "MARKS"];

async fn discover(
    plume: &Plume,
    section: Option<String>,
    action: Option<DiscoverCmd>,
) -> Result<(), Error> {
    match action {
        None => {
            let home = plume.discover_home().await?;
            let mut shown = false;
            for s in home
                .sections
                .iter()
                .filter(|s| section.as_deref().is_none_or(|w| w == s.id))
            {
                shown = true;
                println!("== {} ({}) ==", s.title, s.id);
                print_table(&ITEM_HEADERS, &item_rows(&s.items));
                println!();
            }
            if !shown {
                match section {
                    Some(w) => {
                        let ids: Vec<&str> = home.sections.iter().map(|s| s.id.as_str()).collect();
                        println!("No section '{w}'. Available: {}", ids.join(", "));
                    }
                    None => println!("Nothing to show (is Discover enabled on the server?)."),
                }
            }
        }
        Some(DiscoverCmd::Browse {
            category,
            sort,
            sale,
            drm_free,
            page,
            query,
        }) => {
            let q = (!query.is_empty()).then(|| query.join(" "));
            let page = plume
                .discover_browse(BrowseQuery {
                    category,
                    sort,
                    q,
                    page,
                    drm_free_only: drm_free.then_some(true),
                    on_sale: sale.then_some(true),
                })
                .await?;
            if page.items.is_empty() {
                println!("No results.");
                return Ok(());
            }
            print_table(&ITEM_HEADERS, &item_rows(&page.items));
            println!(
                "page {}{}{}",
                page.page,
                page.total_pages
                    .map(|t| format!(" of {t}"))
                    .unwrap_or_default(),
                page.total_results
                    .map(|t| format!(" ({t} results)"))
                    .unwrap_or_default()
            );
        }
        Some(DiscoverCmd::Show { key }) => {
            let d = plume.discover_item(&key).await?;
            let i = &d.item;
            println!("{} ({})", i.title, i.key);
            println!(
                "  price:      {}   marks: {}",
                price_label(i.price.as_ref()),
                item_marks(i)
            );
            if let Some(date) = &i.release_date {
                println!("  released:   {date}");
            }
            if !i.genres.is_empty() {
                println!("  genres:     {}", i.genres.join(", "));
            }
            if !i.platforms.is_empty() {
                println!("  platforms:  {}", i.platforms.join(", "));
            }
            if !d.developers.is_empty() {
                println!("  developer:  {}", d.developers.join(", "));
            }
            if let Some(r) = i.rating {
                println!("  rating:     {r:.0}/100");
            }
            for l in &i.stores {
                println!("  {}: {}", l.store, l.url);
            }
            if let Some(desc) = &d.description {
                println!("\n{desc}");
            }
            if !d.similar.is_empty() {
                println!("\nSimilar:");
                print_table(&ITEM_HEADERS, &item_rows(&d.similar));
            }
        }
        Some(DiscoverCmd::Want { key }) => {
            let w = plume.discover_wishlist(&key).await?;
            println!("'{}' is on the wishlist (#{}).", w.title, w.id);
        }
        Some(DiscoverCmd::Categories) => {
            let cats = plume.discover_categories().await?;
            let rows: Vec<Vec<String>> = cats
                .iter()
                .map(|c| vec![c.id.clone(), c.name.clone(), c.kind.clone()])
                .collect();
            print_table(&["ID", "NAME", "KIND"], &rows);
        }
    }
    Ok(())
}

fn parse_platform(s: Option<&str>) -> Result<Platform, Error> {
    match s.map(str::to_lowercase).as_deref() {
        None => Ok(Platform::current()),
        Some("windows") | Some("win") => Ok(Platform::Windows),
        Some("linux") => Ok(Platform::Linux),
        Some("macos") | Some("mac") => Ok(Platform::Macos),
        Some(o) => Err(Error::Other(format!(
            "unknown platform '{o}' (windows, linux or macos)"
        ))),
    }
}

async fn launch_cmd(
    plume: &Plume,
    id: &str,
    pin: Option<String>,
    unpin: bool,
    platform: Option<String>,
    args: Vec<String>,
) -> Result<(), Error> {
    if let Some(exe) = pin {
        let platform = parse_platform(platform.as_deref())?;
        let g = plume
            .pin_launch(
                id,
                LaunchPin {
                    platform,
                    exe: exe.clone(),
                    args,
                    working_dir: None,
                },
            )
            .await?;
        println!("Pinned {exe} for {} ({platform:?}).", g.title);
        return Ok(());
    }
    if unpin {
        let platform = parse_platform(platform.as_deref())?;
        let g = plume.unpin_launch(id, platform).await?;
        println!("Unpinned {} ({platform:?}).", g.title);
        return Ok(());
    }
    let g = plume.game(id).await?;
    let cands = plume.launch_candidates(id).await?;
    let ls = &g.info.launch_sources;
    let cur =
        |p: Platform, t: &Option<plume_client::plume_core::meta::LaunchTarget>, s: LaunchSource| {
            match t {
                Some(t) => println!("  {p:?}: {} [{}]", t.exe, format!("{s:?}").to_lowercase()),
                None => println!("  {p:?}: -"),
            }
        };
    println!("Current launch target for {}:", g.info.title);
    cur(Platform::Windows, &g.info.meta.launch.windows, ls.windows);
    cur(Platform::Linux, &g.info.meta.launch.linux, ls.linux);
    cur(Platform::Macos, &g.info.meta.launch.macos, ls.macos);
    if cands.is_empty() {
        println!("\nNo launch candidates found.");
    } else {
        println!();
        let rows: Vec<Vec<String>> = cands
            .iter()
            .map(|c| {
                vec![
                    format!("{:?}", c.platform).to_lowercase(),
                    c.exe.clone(),
                    format!("{:.0}", c.score),
                    format!("{:?}", c.source).to_lowercase(),
                    c.reason.clone(),
                ]
            })
            .collect();
        print_table(&["PLATFORM", "EXE", "SCORE", "SOURCE", "REASON"], &rows);
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Output helpers
// ---------------------------------------------------------------------------------------

fn describe_outcome(o: &SyncOutcome) -> String {
    let short = |r: &str| r[..8.min(r.len())].to_string();
    match o {
        SyncOutcome::UpToDate => "saves are up to date".into(),
        SyncOutcome::Pulled { revision } => format!("downloaded cloud save {}", short(revision)),
        SyncOutcome::Pushed { revision } => format!("uploaded save {}", short(revision)),
        SyncOutcome::KeptLocal { revision } => {
            format!("kept local save, uploaded as {}", short(revision))
        }
        SyncOutcome::UsedCloud { revision } => {
            format!("used cloud save {} (local save backed up)", short(revision))
        }
        SyncOutcome::Offline => "server unreachable, continuing offline".into(),
        SyncOutcome::Cancelled => "cancelled".into(),
        SyncOutcome::PendingUpload => "could not upload; the save will be synced next time".into(),
        SyncOutcome::NoSavePaths => "no save locations known for this game".into(),
    }
}

fn shell_join(argv: &[String]) -> String {
    argv.iter()
        .map(|a| {
            if a.is_empty() || a.contains(|c: char| c.is_whitespace() || "\"'$\\".contains(c)) {
                format!("'{}'", a.replace('\'', "'\\''"))
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// indicatif-backed install/verify progress.
struct CliProgress {
    label: &'static str,
    bar: Mutex<Option<ProgressBar>>,
}

impl CliProgress {
    fn new(label: &'static str) -> Self {
        CliProgress {
            label,
            bar: Mutex::new(None),
        }
    }

    fn finish(&self) {
        if let Some(b) = self.bar.lock().unwrap_or_else(|e| e.into_inner()).take() {
            b.finish_and_clear();
        }
    }
}

impl ProgressSink for CliProgress {
    fn on_progress(&self, p: &InstallProgress) {
        let mut guard = self.bar.lock().unwrap_or_else(|e| e.into_inner());
        let bar = guard.get_or_insert_with(|| {
            let b = ProgressBar::new_spinner();
            b.enable_steady_tick(std::time::Duration::from_millis(120));
            b
        });
        match p.phase {
            InstallPhase::Planning => {
                bar.set_style(
                    ProgressStyle::with_template("{spinner} {msg}")
                        .unwrap_or_else(|_| ProgressStyle::default_spinner()),
                );
                bar.set_message(format!(
                    "{}: checking local files ({}/{})",
                    self.label, p.files_done, p.files_total
                ));
            }
            InstallPhase::Downloading => {
                if p.bytes_total > 0 {
                    bar.set_style(
                        ProgressStyle::with_template(
                            "{msg}\n[{bar:40.cyan/blue}] {bytes}/{total_bytes} {bytes_per_sec} eta {eta}",
                        )
                        .unwrap_or_else(|_| ProgressStyle::default_bar())
                        .progress_chars("=> "),
                    );
                    bar.set_length(p.bytes_total);
                    bar.set_position(p.bytes_done);
                }
                bar.set_message(format!(
                    "{}: file {}/{} {}",
                    self.label,
                    (p.files_done + 1).min(p.files_total),
                    p.files_total,
                    p.current_file.as_deref().unwrap_or("")
                ));
            }
            InstallPhase::Finalizing => bar.set_message(format!("{}: finalizing", self.label)),
            InstallPhase::Done => {}
        }
    }
}

// ---------------------------------------------------------------------------------------
// Interactive sync prompts
// ---------------------------------------------------------------------------------------

/// dialoguer-backed [`SyncUi`]. Without a terminal it answers conservatively
/// (do not launch offline, cancel conflicts).
struct CliUi;

fn interactive() -> bool {
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

fn describe_side(s: &SaveSide) -> String {
    format!(
        "{} file(s), {}, modified {}{}",
        s.file_count,
        human_bytes(s.size_bytes),
        s.modified_at.map_or("unknown".into(), |t| format!(
            "{} ({})",
            format_timestamp(t),
            relative_time(now(), t)
        )),
        s.device_name
            .as_ref()
            .map(|d| format!(" on {d}"))
            .unwrap_or_default()
    )
}

#[async_trait]
impl SyncUi for CliUi {
    async fn confirm_offline(&self, _game_id: &str, _title: &str) -> bool {
        if !interactive() {
            eprintln!("Couldn't reach Plume server to verify latest save. Not launching (use --yes to launch anyway).");
            return false;
        }
        tokio::task::spawn_blocking(|| {
            Confirm::new()
                .with_prompt(
                    "Couldn't reach Plume server to verify latest save. Launch anyway? \
                     (Risk of offline divergence.)",
                )
                .default(false)
                .interact()
                .unwrap_or(false)
        })
        .await
        .unwrap_or(false)
    }

    async fn resolve_conflict(&self, c: &ConflictInfo) -> ConflictChoice {
        eprintln!(
            "\nSave conflict for {}: both this device and the cloud changed.",
            c.title
        );
        eprintln!("  Local: {}", describe_side(&c.local));
        eprintln!("  Cloud: {}", describe_side(&c.cloud));
        if !interactive() {
            eprintln!("Cannot ask without a terminal; aborting.");
            return ConflictChoice::Cancel;
        }
        tokio::task::spawn_blocking(|| {
            let items = [
                "Keep local (overwrite cloud; cloud save is backed up)",
                "Use cloud (overwrite local; local save is backed up)",
                "Cancel",
            ];
            match Select::new()
                .with_prompt("Which save do you want to keep?")
                .items(&items)
                .default(2)
                .interact()
            {
                Ok(0) => ConflictChoice::KeepLocal,
                Ok(1) => ConflictChoice::UseCloud,
                _ => ConflictChoice::Cancel,
            }
        })
        .await
        .unwrap_or(ConflictChoice::Cancel)
    }

    fn on_status(&self, _game_id: &str, message: &str) {
        eprintln!("{message}");
    }
}
