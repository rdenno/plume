//! Optional: start Questarr's auto-search right after an import added games.
//!
//! Questarr only searches for wanted games on a timer (an hourly check, gated by the user's
//! Search interval), and its integration API keys cannot start a search. With a Questarr
//! username and password the bridge logs in like the web UI does and, shortly after an import
//! added at least one game:
//!
//! 1. clears the user's `lastAutoSearch` (`PATCH /api/settings`), so the interval gate opens, and
//! 2. starts the `auto-search` task (`POST /api/system/tasks/auto-search/run`).
//!
//! Triggers are debounced: several imports within `delay` cause one search. If the task is
//! already running (it may have started before the new games were added), it is retried.
//! These are Questarr's session routes, not its integration API, so a Questarr change can break
//! this; failures are logged and the normal timer still applies.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::bail;
use reqwest::StatusCode;
use serde::Serialize;
use tokio::sync::Mutex;

use crate::questarr::QuestarrClient;

/// Name of Questarr's auto-search task in `/api/system/tasks`.
pub const TASK: &str = "auto-search";
/// How often a trigger retries while Questarr's task is already running.
pub const MAX_ATTEMPTS: u32 = 10;

#[derive(Debug, Clone, Serialize)]
pub struct TriggerResult {
    pub at: i64,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Started {
    Yes,
    AlreadyRunning,
}

#[derive(Clone)]
pub struct SearchTrigger {
    questarr: QuestarrClient,
    username: String,
    password: String,
    delay: Duration,
    token: Arc<Mutex<Option<String>>>,
    generation: Arc<AtomicU64>,
    last: Arc<Mutex<Option<TriggerResult>>>,
}

impl SearchTrigger {
    pub fn new(
        questarr: QuestarrClient,
        username: String,
        password: String,
        delay: Duration,
    ) -> Self {
        Self {
            questarr,
            username,
            password,
            delay,
            token: Arc::default(),
            generation: Arc::default(),
            last: Arc::default(),
        }
    }

    /// Last trigger outcome, for `/healthz`.
    pub async fn last(&self) -> Option<TriggerResult> {
        self.last.lock().await.clone()
    }

    /// Log in once at startup so bad credentials show up in the log right away.
    pub async fn check_login(&self) {
        match self.session(true).await {
            Ok(_) => tracing::info!("questarr login ok; auto-search starts after imports"),
            Err(e) => {
                tracing::error!(error = %e, "questarr login failed (check QUESTARR_USERNAME / QUESTARR_PASSWORD); search after import will not work")
            }
        }
    }

    /// Request a search `delay` from now. A newer request replaces a pending one.
    pub fn trigger(&self) {
        let gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let this = self.clone();
        tokio::spawn(async move {
            for attempt in 1..=MAX_ATTEMPTS {
                tokio::time::sleep(this.delay).await;
                if this.generation.load(Ordering::SeqCst) != gen {
                    return; // a newer trigger takes over
                }
                let res = this.start().await;
                let (ok, detail, retry) = match &res {
                    Ok(Started::Yes) => (true, "auto-search started".to_string(), false),
                    Ok(Started::AlreadyRunning) if attempt < MAX_ATTEMPTS => (
                        true,
                        "auto-search already running; retrying".to_string(),
                        true,
                    ),
                    Ok(Started::AlreadyRunning) => (
                        false,
                        "auto-search kept running; gave up".to_string(),
                        false,
                    ),
                    Err(e) => (false, format!("{e:#}"), false),
                };
                if ok {
                    tracing::info!(attempt, detail, "search after import");
                } else {
                    tracing::warn!(
                        attempt,
                        detail,
                        "search after import failed; Questarr's own schedule still applies"
                    );
                }
                *this.last.lock().await = Some(TriggerResult {
                    at: chrono::Utc::now().timestamp(),
                    ok,
                    detail,
                });
                if !retry {
                    return;
                }
            }
        });
    }

    async fn session(&self, fresh: bool) -> anyhow::Result<String> {
        let mut t = self.token.lock().await;
        if fresh || t.is_none() {
            *t = Some(self.questarr.login(&self.username, &self.password).await?);
        }
        Ok(t.clone().unwrap_or_default())
    }

    /// Open the interval gate and start the task. Logs in again once if the session expired.
    async fn start(&self) -> anyhow::Result<Started> {
        let mut relogged = false;
        loop {
            let token = self.session(relogged).await?;
            let s = self.questarr.clear_last_auto_search(&token).await?;
            if s == StatusCode::UNAUTHORIZED && !relogged {
                relogged = true;
                continue;
            }
            if !s.is_success() {
                bail!("questarr: PATCH /api/settings returned HTTP {s}");
            }
            let s = self.questarr.run_task(&token, TASK).await?;
            if s == StatusCode::UNAUTHORIZED && !relogged {
                relogged = true;
                continue;
            }
            return match s {
                StatusCode::CONFLICT => Ok(Started::AlreadyRunning),
                s if s.is_success() => Ok(Started::Yes),
                s => bail!("questarr: POST /api/system/tasks/{TASK}/run returned HTTP {s}"),
            };
        }
    }
}
