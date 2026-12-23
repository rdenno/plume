//! plume-questarr: an optional bridge that lets Plume and Questarr coexist.
//!
//! Neither project depends on the other; this process speaks the public HTTP APIs of both.

pub mod config;
pub mod picker;
pub mod plume;
pub mod progress;
pub mod provision;
pub mod questarr;
pub mod replace;
pub mod scans;
pub mod search;
pub mod secrets;
pub mod server;
pub mod session;
pub mod sig;
pub mod state;
pub mod sync;
pub mod torbox;
pub mod unwish;

use std::sync::Arc;

use tokio::sync::Mutex;

/// Prefix on every note the bridge writes, so it never overwrites a note a person wrote.
pub const NOTE_PREFIX: &str = "[plume-questarr] ";

/// Shared application state.
#[derive(Clone)]
pub struct App {
    pub cfg: Arc<config::Config>,
    pub plume: plume::PlumeClient,
    pub questarr: questarr::QuestarrClient,
    pub state: Arc<Mutex<state::StateStore>>,
    /// Serialises sync runs (webhook and periodic reconcile never overlap).
    pub sync_lock: Arc<Mutex<()>>,
    pub scans: scans::ScanScheduler,
    /// Set when Questarr credentials are configured (search after import).
    pub search: Option<search::SearchTrigger>,
    pub health: Arc<Mutex<server::Health>>,
    /// Webhook secrets (from the environment, or made and kept by the bridge).
    pub secrets: Arc<std::sync::RwLock<secrets::Secrets>>,
    /// Logged-in Questarr session, when the login is configured.
    pub session: Option<session::Session>,
    /// Plume games being deleted to be downloaded again ([`replace::replace_unplayable`]).
    pub replacing: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    /// Picks releases itself when downloads go through a debrid service ([`picker`]).
    pub picker: Option<picker::Picker>,
}

impl App {
    pub fn plume_secret(&self) -> String {
        self.secrets
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .plume_webhook_secret
            .clone()
    }

    pub fn questarr_secret(&self) -> String {
        self.secrets
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .questarr_webhook_secret
            .clone()
    }

    pub fn new(cfg: config::Config) -> anyhow::Result<Self> {
        let state = state::StateStore::load(cfg.state_path.clone())?;
        let secrets = secrets::Secrets::load(
            secrets::path_next_to(&cfg.state_path),
            cfg.plume_webhook_secret.clone(),
            cfg.questarr_webhook_secret.clone(),
        )?;
        let plume = plume::PlumeClient::new(&cfg.plume_url, cfg.plume_token.clone())?;
        // A key from the environment wins; else the one the bridge made earlier; else none yet.
        let key = cfg
            .questarr_api_key
            .clone()
            .or_else(|| secrets.stored_api_key().map(str::to_string))
            .unwrap_or_default();
        let questarr = questarr::QuestarrClient::new(&cfg.questarr_url, key)?;
        let session = cfg
            .questarr_login
            .as_ref()
            .map(|(u, p)| session::Session::new(questarr.clone(), u.clone(), p.clone()));
        let scans = scans::ScanScheduler::new(plume.clone(), cfg.scan_delays.clone());
        let search = cfg.questarr_login.as_ref().map(|(user, pass)| {
            search::SearchTrigger::new(
                questarr.clone(),
                user.clone(),
                pass.clone(),
                cfg.search_delay,
            )
        });
        let picker = (cfg.debrid_pick && session.is_some())
            .then(|| {
                picker::Picker::new(
                    cfg.torbox_api_key.clone(),
                    cfg.stall,
                    cfg.pick_interval,
                    cfg.allow_repacks,
                )
            })
            .transpose()?;
        Ok(Self {
            cfg: Arc::new(cfg),
            plume,
            questarr,
            state: Arc::new(Mutex::new(state)),
            sync_lock: Arc::new(Mutex::new(())),
            scans,
            search,
            health: Arc::new(Mutex::new(server::Health::default())),
            secrets: Arc::new(std::sync::RwLock::new(secrets)),
            session,
            replacing: Arc::default(),
            picker,
        })
    }
}
