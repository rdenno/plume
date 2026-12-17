//! Delayed Plume library scans after a Questarr download completes.
//!
//! Questarr imports files into its library folder only after the download finishes, so a single
//! immediate scan would usually be too early. We scan at several delays instead. A new completion
//! for the same game replaces (restarts) the schedule for that game; delays are measured from the
//! event, so overlapping schedules are coalesced rather than multiplied.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::task::JoinHandle;

use crate::plume::PlumeClient;

#[derive(Clone)]
pub struct ScanScheduler {
    plume: PlumeClient,
    delays: Arc<Vec<Duration>>,
    jobs: Arc<Mutex<HashMap<String, JoinHandle<()>>>>,
}

impl ScanScheduler {
    pub fn new(plume: PlumeClient, delays: Vec<Duration>) -> Self {
        Self {
            plume,
            delays: Arc::new(delays),
            jobs: Arc::default(),
        }
    }

    /// Number of games with a scan schedule still running.
    pub fn pending(&self) -> usize {
        let mut jobs = self.jobs.lock().unwrap();
        jobs.retain(|_, h| !h.is_finished());
        jobs.len()
    }

    pub fn schedule(&self, key: &str) {
        let plume = self.plume.clone();
        let delays = self.delays.clone();
        let jobs = self.jobs.clone();
        let k = key.to_string();
        let handle = tokio::spawn(async move {
            let start = tokio::time::Instant::now();
            for d in delays.iter() {
                tokio::time::sleep_until(start + *d).await;
                match plume.scan().await {
                    Ok(r) => tracing::info!(
                        game = %k,
                        delay = ?d,
                        added = r.added.len(),
                        fulfilled = r.wishlist_fulfilled.len(),
                        "plume library scan"
                    ),
                    Err(e) => tracing::warn!(error = %e, game = %k, "plume library scan failed"),
                }
            }
        });
        let mut jobs = jobs.lock().unwrap();
        if let Some(old) = jobs.insert(key.to_string(), handle) {
            old.abort();
            tracing::debug!(game = key, "restarted scan schedule");
        }
    }
}
