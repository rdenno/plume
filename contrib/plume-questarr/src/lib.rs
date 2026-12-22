//! plume-questarr: an optional bridge that lets Plume and Questarr coexist.
//!
//! Neither project depends on the other; this process speaks the public HTTP APIs of both.

pub mod config;
pub mod plume;
pub mod questarr;
pub mod scans;
pub mod search;
pub mod server;
pub mod sig;
pub mod state;
pub mod sync;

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
}

impl App {
    pub fn new(cfg: config::Config) -> anyhow::Result<Self> {
        let state = state::StateStore::load(cfg.state_path.clone())?;
        let plume = plume::PlumeClient::new(&cfg.plume_url, cfg.plume_token.clone())?;
        let questarr =
            questarr::QuestarrClient::new(&cfg.questarr_url, cfg.questarr_api_key.clone())?;
        let scans = scans::ScanScheduler::new(plume.clone(), cfg.scan_delays.clone());
        let search = cfg.questarr_login.as_ref().map(|(user, pass)| {
            search::SearchTrigger::new(
                questarr.clone(),
                user.clone(),
                pass.clone(),
                cfg.search_delay,
            )
        });
        Ok(Self {
            cfg: Arc::new(cfg),
            plume,
            questarr,
            state: Arc::new(Mutex::new(state)),
            sync_lock: Arc::new(Mutex::new(())),
            scans,
            search,
            health: Arc::new(Mutex::new(server::Health::default())),
        })
    }
}
