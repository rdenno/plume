use std::collections::HashMap;
use std::sync::atomic::AtomicU64;
use std::sync::Mutex;

use plume_client::{Config, Plume};
use plume_core::sync::ConflictChoice;
use tokio::sync::oneshot;

/// The answer to a pending UI prompt.
#[derive(Debug, Clone, Copy)]
pub enum PromptAnswer {
    Conflict(ConflictChoice),
    Offline(bool),
}

pub struct AppState {
    /// `Err` holds a startup failure message (e.g. unreadable config).
    pub plume: Result<Plume, String>,
    pub pending: Mutex<HashMap<String, oneshot::Sender<PromptAnswer>>>,
    pub request_seq: AtomicU64,
    pub covers: Mutex<HashMap<String, String>>,
}

impl AppState {
    pub fn load() -> Self {
        let plume = Config::load()
            .and_then(Plume::new)
            .map_err(|e| format!("failed to load Plume config: {e}"));
        Self {
            plume,
            pending: Mutex::new(HashMap::new()),
            request_seq: AtomicU64::new(1),
            covers: Mutex::new(HashMap::new()),
        }
    }

    pub fn plume(&self) -> Result<Plume, String> {
        self.plume.clone()
    }
}
