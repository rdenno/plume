//! `plume` — command line client for a Plume server.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use clap::{Parser, Subcommand};
use dialoguer::{Confirm, Select};
use indicatif::{ProgressBar, ProgressStyle};
use plume_client::fmt::{format_timestamp, human_bytes, human_duration, item_marks, relative_time};
use plume_client::plume_core::achievements::{AchievementSdk, AchievementSummary, SchemaOrigin};
use plume_client::{
    default_launcher, BrowseQuery, CommandAction, CommandStatus, Config, ConflictChoice,
    ConflictInfo, Device, DeviceCommand, DiscoverItem, Error, FixedUi, GameInfo, GameView,
    InstallPhase, InstallProgress, LaunchPin, LaunchSource, MetadataMatchRequest, MetadataSource,
    NewSaveOnlyGame, NewWishlistItem, Platform, PlayOptions, Plume, ProgressSink, SavePathSource,
    SaveSide, SteamLauncher, SyncOutcome, SyncUi, UnpackStatus,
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
    /// Sync saves with the server now (an installed game, or a save-only game).
    Sync { id: String },
    /// Keep the saves of games installed some other way (a Steam copy, say).
    #[command(name = "save-only")]
    SaveOnly {
        #[command(subcommand)]
        action: SaveOnlyCmd,
    },
    /// Show the cloud save history of a game.
    Saves { id: String },
    /// Play time across devices: one game in detail, or every game you played.
    Playtime { id: Option<String> },
    /// Achievements of a game: definitions, unlocks and where they come from.
    Achievements {
        id: String,
        /// Also list hidden achievements that are still locked.
        #[arg(long)]
        all: bool,
    },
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
    /// List your devices and install or uninstall games on them.
    Devices {
        #[command(subcommand)]
        action: Option<DevicesCmd>,
    },
    /// Stay running: report this device to the server and, with `remote_manage` on, execute
    /// the installs and uninstalls queued for it.
    Agent {
        /// Seconds between checks.
        #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u64).range(5..=80))]
        interval: u64,
        /// Check once and exit.
        #[arg(long)]
        once: bool,
    },
    /// Browse the store: games you don't own, new releases, top rated; add to the wishlist.
    Discover {
        /// Show only this section of the front page (e.g. `trending`, `top_rated`).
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
enum DevicesCmd {
    /// Show devices, their installed games and commands.
    List,
    /// Queue an install on a device (by id or name).
    Install { device: String, game: String },
    /// Queue an uninstall on a device. Saves and prefixes are never deleted.
    Uninstall { device: String, game: String },
    /// Cancel a command the device has not started.
    Cancel { device: String, command: i64 },
    /// Remove a device from the server.
    Forget { device: String },
}

#[derive(Subcommand)]
enum SaveOnlyCmd {
    /// Add a game whose saves Plume should keep; then sync it with `plume sync <id>`.
    Add {
        title: String,
        /// Steam app id: finds the save locations and Steam's install of it.
        #[arg(long)]
        steam_appid: Option<u64>,
        /// IGDB game id, for the metadata match.
        #[arg(long)]
        igdb: Option<u64>,
    },
    /// Forget a save-only game. Its cloud saves stay on the server.
    #[command(alias = "rm")]
    Remove { id: String },
}

#[derive(Subcommand)]
enum DiscoverCmd {
    /// Search or list a category.
    Browse {
        #[arg(long)]
        category: Option<String>,
        /// trending, new, upcoming, rating or title.
        #[arg(long)]
        sort: Option<String>,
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
    if let Cmd::Agent { interval, once } = cli.command {
        return agent(&path, interval, once).await;
    }
    let plume = Plume::open(&path)?;
    let ui: Arc<dyn SyncUi> = if cli.yes {
        Arc::new(FixedUi::non_interactive())
    } else {
        Arc::new(CliUi)
    };
    match cli.command {
        Cmd::Login { .. } | Cmd::Config { .. } | Cmd::Agent { .. } => unreachable!(),
        Cmd::Devices { action } => devices(&plume, action.unwrap_or(DevicesCmd::List)).await,
        Cmd::Games => games(&plume).await,
        Cmd::Info { id } => info(&plume, &id).await,
        Cmd::Playtime { id } => playtime_cmd(&plume, id.as_deref()).await,
        Cmd::Achievements { id, all } => achievements_cmd(&plume, &id, all).await,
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
            if !report.achievements_unlocked.is_empty() {
                println!(
                    "Achievements unlocked: {}",
                    report.achievements_unlocked.join(", ")
                );
            }
            Ok(())
        }
        Cmd::Sync { id } => {
            let outcome = plume.sync_saves(&id, ui).await?;
            println!("{}", describe_outcome(&outcome));
            Ok(())
        }
        Cmd::SaveOnly { action } => save_only(&plume, action).await,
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
        if let Some(p) = &src.progress {
            let phase = format!("{:?}", p.phase).to_lowercase();
            return match p.percent {
                Some(n) if p.estimated => format!("{phase}: about {n}%"),
                Some(n) => format!("{phase}: {n}%"),
                None => phase,
            };
        }
        return match &src.message {
            Some(m) if !m.is_empty() => format!("{label}: {m}"),
            _ => label,
        };
    }
    match &g.install {
        None if g.info.save_only => match &g.save_sync {
            Some(r) if r.pending_upload => "saves only (save pending)".into(),
            Some(r) => match r.last_synced_at {
                Some(t) => format!("saves only, synced {}", relative_time(now(), t)),
                None => "saves only".into(),
            },
            None => "saves only".into(),
        },
        None => "-".into(),
        Some(_) if g.removed_from_server => "removed from server (uninstall only)".into(),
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
    let pt = &i.playtime;
    if pt.sessions > 0 || !pt.now_playing.is_empty() {
        println!(
            "  playtime:   {} total, {} in the last two weeks{}",
            human_duration(pt.total_secs),
            human_duration(pt.last_two_weeks_secs),
            pt.last_played_at
                .map(|t| format!(", last played {}", relative_time(now(), t)))
                .unwrap_or_default()
        );
        for np in &pt.now_playing {
            println!(
                "  playing:    now on {}",
                np.device_name.as_deref().unwrap_or(&np.device_id)
            );
        }
    } else {
        println!("  playtime:   never played");
    }
    println!("  achievements: {}", describe_achievements(&i.achievements));
    match &g.install {
        Some(r) => {
            println!(
                "  installed:  {} ({})",
                r.install_dir.display(),
                game_state(&g)
            );
        }
        None if i.save_only => println!(
            "  installed:  saves only: installed some other way; sync with `plume sync {}`",
            i.id
        ),
        None => println!("  installed:  no"),
    }
    Ok(())
}

async fn save_only(plume: &Plume, cmd: SaveOnlyCmd) -> Result<(), Error> {
    match cmd {
        SaveOnlyCmd::Add {
            title,
            steam_appid,
            igdb,
        } => {
            let g = plume
                .save_only_add(NewSaveOnlyGame {
                    title,
                    steam_appid,
                    igdb_id: igdb,
                })
                .await?;
            println!("Added {} as {} (saves only).", g.title, g.id);
            println!("  save paths: {}", describe_save_set(&g));
            println!("Sync its saves on this device with `plume sync {}`.", g.id);
        }
        SaveOnlyCmd::Remove { id } => {
            plume.save_only_remove(&id).await?;
            println!("Removed {id}. Its cloud saves stay on the server.");
        }
    }
    Ok(())
}

fn sdk_name(sdk: AchievementSdk) -> &'static str {
    match sdk {
        AchievementSdk::None => "none",
        AchievementSdk::Goldberg => "Steam API emulator (steam_settings)",
        AchievementSdk::Galaxy => "GOG Galaxy SDK",
        AchievementSdk::Steam => "Steamworks (not capturable without a Steam API emulator)",
        AchievementSdk::Epic => "Epic Online Services (not capturable)",
    }
}

fn describe_achievements(a: &AchievementSummary) -> String {
    match (a.sdk, a.total) {
        (AchievementSdk::None, 0) => "none".into(),
        (sdk, 0) if sdk.capturable() => format!(
            "{} - no definitions yet (see docs/ACHIEVEMENTS.md)",
            sdk_name(sdk)
        ),
        (sdk, 0) => sdk_name(sdk).to_string(),
        (sdk, total) => format!(
            "{}/{} unlocked ({}{})",
            a.unlocked,
            total,
            sdk_name(sdk),
            a.schema_origin
                .filter(|o| *o == SchemaOrigin::Steam)
                .map(|_| ", names guessed from Steam")
                .unwrap_or_default()
        ),
    }
}

async fn playtime_cmd(plume: &Plume, id: Option<&str>) -> Result<(), Error> {
    let Some(id) = id else {
        let mut games: Vec<GameView> = plume
            .list_games()
            .await?
            .into_iter()
            .filter(|g| g.info.playtime.sessions > 0)
            .collect();
        games.sort_by_key(|g| std::cmp::Reverse(g.info.playtime.total_secs));
        if games.is_empty() {
            println!("No play time recorded yet.");
        }
        for g in games {
            let pt = &g.info.playtime;
            println!(
                "{:<40} {:>10} total  {:>10} two weeks  {}",
                g.info.title,
                human_duration(pt.total_secs),
                human_duration(pt.last_two_weeks_secs),
                pt.last_played_at
                    .map(|t| relative_time(now(), t))
                    .unwrap_or_default()
            );
        }
        return Ok(());
    };
    let p = plume.playtime(id).await?;
    let s = &p.summary;
    println!(
        "{}: {} total, {} in the last two weeks, {} session(s)",
        id,
        human_duration(s.total_secs),
        human_duration(s.last_two_weeks_secs),
        s.sessions
    );
    for np in &s.now_playing {
        println!(
            "Playing now on {} ({} so far)",
            np.device_name.as_deref().unwrap_or(&np.device_id),
            human_duration(np.secs)
        );
    }
    if !p.by_device.is_empty() {
        println!("By device:");
        for d in &p.by_device {
            println!(
                "  {:<30} {:>10}  {}",
                d.device_name.as_deref().unwrap_or(&d.device_id),
                human_duration(d.total_secs),
                d.last_played_at
                    .map(|t| format!("last {}", relative_time(now(), t)))
                    .unwrap_or_default()
            );
        }
    }
    if !p.by_platform.is_empty() {
        let parts: Vec<String> = p
            .by_platform
            .iter()
            .map(|(k, v)| format!("{k} {}", human_duration(*v)))
            .collect();
        println!("By platform: {}", parts.join(", "));
    }
    if !p.recent.is_empty() {
        println!("Recent sessions:");
        for r in p.recent.iter().take(10) {
            println!(
                "  {}  {:>10}  {}",
                format_timestamp(r.started_at),
                human_duration(r.secs),
                r.device_name.as_deref().unwrap_or(&r.device_id)
            );
        }
    }
    Ok(())
}

async fn achievements_cmd(plume: &Plume, id: &str, all: bool) -> Result<(), Error> {
    let g = plume.achievements(id).await?;
    let Some(schema) = g.schema.as_ref().filter(|s| !s.achievements.is_empty()) else {
        println!("{id}: {}", sdk_name(g.sdk));
        if g.sdk.capturable() {
            println!(
                "No achievement definitions yet. For GOG builds, put them in \
                 .plume/achievements.json in the game's library folder (docs/ACHIEVEMENTS.md)."
            );
        }
        if !g.state.unlocks.is_empty() {
            println!("{} unlock(s) recorded.", g.state.unlocks.len());
        }
        return Ok(());
    };
    let unlocked = schema
        .achievements
        .iter()
        .filter(|a| g.state.is_unlocked(&a.key))
        .count();
    println!(
        "{id}: {unlocked}/{} unlocked - {} (definitions: {})",
        schema.achievements.len(),
        sdk_name(g.sdk),
        schema.origin.as_str()
    );
    let mut hidden = 0;
    for a in &schema.achievements {
        let u = g.state.unlock(&a.key);
        if a.hidden && u.is_none() && !all {
            hidden += 1;
            continue;
        }
        let mark = if u.is_some() { "[x]" } else { "[ ]" };
        let when = u
            .map(|u| {
                if u.unlocked_at > 0 {
                    format!("  {}", format_timestamp(u.unlocked_at))
                } else {
                    "  (time unknown)".into()
                }
            })
            .unwrap_or_default();
        let rarity = a
            .global_percent
            .map(|p| format!("  {p:.1}% of Steam players"))
            .unwrap_or_default();
        println!("{mark} {}{when}{rarity}", a.name);
        if !a.description.is_empty() {
            println!("      {}", a.description);
        }
    }
    if hidden > 0 {
        println!("... and {hidden} hidden achievement(s) (--all to show)");
    }
    for s in &schema.stats {
        if let Some(v) = g.state.stat(&s.key) {
            println!("stat {} = {v}", s.key);
        }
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
            if p.exists() || matches_any(p) {
                ""
            } else {
                "  (not created yet)"
            }
        );
    }
    Ok(())
}

/// Whether a resolved save path with wildcards (`Profile*.sav`) matches anything.
fn matches_any(p: &std::path::Path) -> bool {
    let s = p.to_string_lossy();
    s.contains(['*', '?', '[']) && glob::glob(&s).is_ok_and(|mut found| found.any(|f| f.is_ok()))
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

/// Find a device by exact id, else by name (case-insensitive, must be unambiguous).
async fn find_device(plume: &Plume, wanted: &str) -> Result<Device, Error> {
    let devices = plume.devices().await?;
    if let Some(d) = devices.iter().find(|d| d.id == wanted) {
        return Ok(d.clone());
    }
    let mut named = devices
        .iter()
        .filter(|d| d.name.eq_ignore_ascii_case(wanted));
    match (named.next(), named.next()) {
        (Some(d), None) => Ok(d.clone()),
        (Some(_), Some(_)) => Err(Error::Other(format!(
            "several devices are named '{wanted}'; use the id from `plume devices`"
        ))),
        (None, _) => Err(Error::NotFound(format!("device '{wanted}'"))),
    }
}

fn describe_command(c: &DeviceCommand) -> String {
    let mut s = format!(
        "#{} {} {}: {}",
        c.id,
        c.action.as_str(),
        c.game_id,
        c.status.as_str()
    );
    if c.status == CommandStatus::Running {
        if let Some(p) = c.progress {
            s.push_str(&format!(" {:.0}%", p * 100.0));
        }
    }
    if let Some(m) = c.message.as_deref().filter(|m| !m.is_empty()) {
        s.push_str(&format!(" ({m})"));
    }
    s
}

async fn devices(plume: &Plume, cmd: DevicesCmd) -> Result<(), Error> {
    match cmd {
        DevicesCmd::List => {
            let devices = plume.devices().await?;
            if devices.is_empty() {
                println!("No devices yet. Run `plume agent` or the desktop app on a device.");
                return Ok(());
            }
            let this = plume.config().device_id;
            for d in devices {
                println!(
                    "{}{}  [{}]",
                    d.name,
                    if d.id == this { " (this device)" } else { "" },
                    d.id
                );
                println!(
                    "  {}, {}, remote management {}{}",
                    d.platform.as_str(),
                    if d.online {
                        "online".to_string()
                    } else {
                        format!("last seen {}", relative_time(now(), d.last_seen_at))
                    },
                    if d.accepts_commands { "on" } else { "off" },
                    d.free_bytes
                        .map_or(String::new(), |b| format!(", {} free", human_bytes(b))),
                );
                if d.installed.is_empty() {
                    println!("  installed: nothing");
                } else {
                    println!("  installed:");
                    for g in &d.installed {
                        println!("    {}  {}", g.game_id, human_bytes(g.size_bytes));
                    }
                }
                if !d.commands.is_empty() {
                    println!("  commands:");
                    for c in &d.commands {
                        println!("    {}", describe_command(c));
                    }
                }
            }
        }
        DevicesCmd::Install { device, game } => {
            queue(plume, &device, CommandAction::Install, &game).await?;
        }
        DevicesCmd::Uninstall { device, game } => {
            queue(plume, &device, CommandAction::Uninstall, &game).await?;
        }
        DevicesCmd::Cancel { device, command } => {
            let d = find_device(plume, &device).await?;
            plume.cancel_device_command(&d.id, command).await?;
            println!("Cancelled command #{command}.");
        }
        DevicesCmd::Forget { device } => {
            let d = find_device(plume, &device).await?;
            plume.forget_device(&d.id).await?;
            println!("Forgot {}.", d.name);
        }
    }
    Ok(())
}

async fn queue(
    plume: &Plume,
    device: &str,
    action: CommandAction,
    game: &str,
) -> Result<(), Error> {
    let d = find_device(plume, device).await?;
    let c = plume.send_device_command(&d.id, action, game).await?;
    println!("{}: {}", d.name, describe_command(&c));
    if !d.online {
        println!(
            "{} is offline; it will run when the device is back.",
            d.name
        );
    }
    Ok(())
}

/// Prints one line per command; download progress is reported to the server.
struct AgentProgress;

impl ProgressSink for AgentProgress {
    fn on_progress(&self, _p: &InstallProgress) {}
    fn on_command(&self, c: &DeviceCommand) {
        println!("{}", describe_command(c));
    }
}

async fn agent(path: &Path, interval: u64, once: bool) -> Result<(), Error> {
    let cfg = Config::load_from(path)?;
    eprintln!("Reporting '{}' to {}.", cfg.device_name, cfg.server_url);
    if !cfg.remote_manage {
        eprintln!(
            "Remote management is off, so nothing will be installed or removed. \
             Turn it on with `plume config set remote_manage true`."
        );
    }
    loop {
        // Reopened every pass, so config changes apply without a restart.
        let result = match Plume::open(path) {
            Ok(plume) => plume.device_sync(Arc::new(AgentProgress)).await,
            Err(e) => Err(e),
        };
        match result {
            Ok(_) if once => return Ok(()),
            Ok(_) => {}
            Err(e) if once => return Err(e),
            Err(e @ (Error::Unauthorized | Error::Config(_))) => return Err(e),
            Err(e) => eprintln!("warning: {e}"),
        }
        tokio::time::sleep(std::time::Duration::from_secs(interval)).await;
    }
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
    let save_only = plume.save_only_synced();
    if installed.is_empty() && save_only.is_empty() {
        println!("No games installed.");
        return Ok(());
    }
    let remote = plume.list_games().await;
    if let Err(e) = &remote {
        eprintln!("note: server not reachable ({e}); showing local state only");
    }
    let remote = remote.unwrap_or_default();
    let synced = |pending: bool, at: Option<i64>| match (pending, at) {
        (true, _) => "pending upload".to_string(),
        (false, Some(t)) => format!("synced {}", relative_time(now(), t)),
        (false, None) => "never synced".into(),
    };
    let mut rows: Vec<Vec<String>> = installed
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
                synced(r.pending_upload, r.last_synced_at),
                if update { "yes".into() } else { "no".into() },
            ]
        })
        .collect();
    // Installed some other way: only their saves are Plume's.
    rows.extend(save_only.iter().map(|r| {
        vec![
            r.game_id.clone(),
            r.title.clone(),
            "saves only".into(),
            "-".into(),
            "-".into(),
            "-".into(),
            synced(r.pending_upload, r.last_synced_at),
            "-".into(),
        ]
    }));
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
                item_marks(i),
            ]
        })
        .collect()
}

const ITEM_HEADERS: [&str; 4] = ["KEY", "TITLE", "YEAR", "MARKS"];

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
            println!("  marks:      {}", item_marks(i));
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
        if let Some(newest) = c.since_sync.first() {
            eprintln!(
                "  Since this device last synced, other devices saved {} time(s), most recently {} \
                 ({}). The local saves carry on from before that: keep them only if you played \
                 more here.",
                c.since_sync.len(),
                newest.device_name.as_deref().unwrap_or("another device"),
                relative_time(now(), newest.created_at),
            );
        }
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

    fn on_achievement(&self, n: &plume_client::AchievementNotice) {
        if n.total > 0 {
            eprintln!(
                "Achievement unlocked: {} ({}/{})",
                n.name, n.unlocked, n.total
            );
        } else {
            eprintln!("Achievement unlocked: {}", n.name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_save_only_commands() {
        let cli = Cli::try_parse_from([
            "plume",
            "save-only",
            "add",
            "Hades II",
            "--steam-appid",
            "1145350",
        ])
        .unwrap();
        match cli.command {
            Cmd::SaveOnly {
                action:
                    SaveOnlyCmd::Add {
                        title,
                        steam_appid,
                        igdb,
                    },
            } => {
                assert_eq!(title, "Hades II");
                assert_eq!(steam_appid, Some(1145350));
                assert_eq!(igdb, None);
            }
            _ => panic!("not save-only add"),
        }
        for args in [
            ["plume", "save-only", "remove", "hades-ii"],
            ["plume", "save-only", "rm", "hades-ii"],
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            assert!(
                matches!(cli.command, Cmd::SaveOnly { action: SaveOnlyCmd::Remove { id } } if id == "hades-ii")
            );
        }
        assert!(Cli::try_parse_from(["plume", "save-only", "add"]).is_err());
    }
}
