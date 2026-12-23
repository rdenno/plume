//! Two-level (memory + SQLite) response cache with stale-while-revalidate and per-key
//! single-flight.
//!
//! * fresh entry: returned as is;
//! * stale entry (up to [`MAX_STALE`] old): returned immediately, refreshed in the background
//!   (at most one refresh per key at a time);
//! * missing entry: callers for the same key wait on one fetch (single-flight);
//! * a failed fetch is remembered for [`FAIL_COOLDOWN`] so a down provider is not hammered
//!   (and slow timeouts are not paid on every request).

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::Serialize;
use sqlx::SqlitePool;

/// Entries older than this past their expiry are not served stale any more.
pub const MAX_STALE: Duration = Duration::from_secs(7 * 24 * 3600);
pub const FAIL_COOLDOWN: Duration = Duration::from_secs(60);
const MEM_CAP: usize = 1000;

/// A fetched value and an optional shorter-than-default TTL (e.g. for partial results).
pub struct Fetched<T> {
    pub value: T,
    pub ttl: Option<Duration>,
}

impl<T> Fetched<T> {
    pub fn new(value: T) -> Self {
        Self { value, ttl: None }
    }
    pub fn with_ttl(value: T, ttl: Duration) -> Self {
        Self {
            value,
            ttl: Some(ttl),
        }
    }
}

/// Marker error: the thing asked for does not exist (not cached, not a provider failure).
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct NotFound(pub String);

#[derive(Clone)]
struct Entry {
    value: Arc<str>,
    expires_at: i64,
}

pub struct Cache {
    db: SqlitePool,
    mem: StdMutex<HashMap<String, Entry>>,
    locks: StdMutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    refreshing: StdMutex<HashSet<String>>,
    failed: StdMutex<HashMap<String, Instant>>,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

impl Cache {
    pub async fn new(db: SqlitePool) -> Arc<Self> {
        let cutoff = now() - MAX_STALE.as_secs() as i64;
        if let Err(e) = sqlx::query("DELETE FROM discover_cache WHERE expires_at < ?")
            .bind(cutoff)
            .execute(&db)
            .await
        {
            tracing::warn!(error = %e, "purging discover cache");
        }
        Arc::new(Self {
            db,
            mem: StdMutex::default(),
            locks: StdMutex::default(),
            refreshing: StdMutex::default(),
            failed: StdMutex::default(),
        })
    }

    /// Mark every entry as expired (it is then served stale and refreshed): at startup, so a
    /// new server version rebuilds pages cached by the old one, and in tests.
    pub async fn expire_all(&self) {
        let past = now() - 10;
        for e in self.mem.lock().unwrap().values_mut() {
            e.expires_at = past;
        }
        let _ = sqlx::query("UPDATE discover_cache SET expires_at = ?")
            .bind(past)
            .execute(&self.db)
            .await;
        self.failed.lock().unwrap().clear();
    }

    async fn lookup(&self, key: &str) -> Option<Entry> {
        if let Some(e) = self.mem.lock().unwrap().get(key) {
            return Some(e.clone());
        }
        let row: Option<(String, i64)> =
            sqlx::query_as("SELECT value, expires_at FROM discover_cache WHERE key = ?")
                .bind(key)
                .fetch_optional(&self.db)
                .await
                .ok()
                .flatten();
        let (value, expires_at) = row?;
        let e = Entry {
            value: value.into(),
            expires_at,
        };
        self.mem.lock().unwrap().insert(key.to_string(), e.clone());
        Some(e)
    }

    async fn store(&self, key: &str, json: String, ttl: Duration) {
        let fetched_at = now();
        let expires_at = fetched_at + ttl.as_secs() as i64;
        {
            let mut mem = self.mem.lock().unwrap();
            if mem.len() >= MEM_CAP {
                let cutoff = fetched_at - MAX_STALE.as_secs() as i64;
                mem.retain(|_, e| e.expires_at >= cutoff);
            }
            mem.insert(
                key.to_string(),
                Entry {
                    value: json.as_str().into(),
                    expires_at,
                },
            );
        }
        if let Err(e) = sqlx::query(
            "INSERT INTO discover_cache (key, value, fetched_at, expires_at) VALUES (?, ?, ?, ?) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, \
             fetched_at = excluded.fetched_at, expires_at = excluded.expires_at",
        )
        .bind(key)
        .bind(&json)
        .bind(fetched_at)
        .bind(expires_at)
        .execute(&self.db)
        .await
        {
            tracing::warn!(error = %e, key, "persisting discover cache entry");
        }
    }

    fn cooling_down(&self, key: &str) -> bool {
        let mut f = self.failed.lock().unwrap();
        match f.get(key) {
            Some(t) if t.elapsed() < FAIL_COOLDOWN => true,
            Some(_) => {
                f.remove(key);
                false
            }
            None => false,
        }
    }

    fn note_failure(&self, key: &str, err: &anyhow::Error) {
        if err.downcast_ref::<NotFound>().is_none() {
            self.failed
                .lock()
                .unwrap()
                .insert(key.to_string(), Instant::now());
        }
    }

    fn key_lock(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut l = self.locks.lock().unwrap();
        if l.len() > MEM_CAP {
            l.retain(|_, v| Arc::strong_count(v) > 1);
        }
        l.entry(key.to_string()).or_default().clone()
    }

    /// Get `key`, fetching (single-flight) when missing and refreshing in the background
    /// when stale.
    pub async fn get_or_fetch<T, F, Fut>(
        self: &Arc<Self>,
        key: &str,
        ttl: Duration,
        fetch: F,
    ) -> anyhow::Result<T>
    where
        T: Serialize + DeserializeOwned + Send + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = anyhow::Result<Fetched<T>>> + Send + 'static,
    {
        let decode = |e: &Entry| serde_json::from_str::<T>(&e.value).ok();
        if let Some(e) = self.lookup(key).await {
            let age_past_expiry = now() - e.expires_at;
            if age_past_expiry < 0 {
                if let Some(v) = decode(&e) {
                    return Ok(v);
                }
            } else if (age_past_expiry as u64) < MAX_STALE.as_secs() {
                if let Some(v) = decode(&e) {
                    self.spawn_refresh(key, ttl, fetch);
                    return Ok(v);
                }
            }
        }
        // Missing (or unusable): single-flight.
        let lock = self.key_lock(key);
        let _guard = lock.lock().await;
        if let Some(e) = self.lookup(key).await {
            if e.expires_at > now() {
                if let Some(v) = decode(&e) {
                    return Ok(v);
                }
            }
        }
        if self.cooling_down(key) {
            anyhow::bail!("provider recently failed; retrying shortly");
        }
        match fetch().await {
            Ok(f) => {
                if let Ok(json) = serde_json::to_string(&f.value) {
                    self.store(key, json, f.ttl.unwrap_or(ttl)).await;
                }
                Ok(f.value)
            }
            Err(e) => {
                self.note_failure(key, &e);
                Err(e)
            }
        }
    }

    fn spawn_refresh<T, F, Fut>(self: &Arc<Self>, key: &str, ttl: Duration, fetch: F)
    where
        T: Serialize + Send + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = anyhow::Result<Fetched<T>>> + Send + 'static,
    {
        if self.cooling_down(key) || !self.refreshing.lock().unwrap().insert(key.to_string()) {
            return;
        }
        let cache = self.clone();
        let key = key.to_string();
        tokio::spawn(async move {
            match fetch().await {
                Ok(f) => {
                    if let Ok(json) = serde_json::to_string(&f.value) {
                        cache.store(&key, json, f.ttl.unwrap_or(ttl)).await;
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %format!("{e:#}"), key, "discover background refresh failed");
                    cache.note_failure(&key, &e);
                }
            }
            cache.refreshing.lock().unwrap().remove(&key);
        });
    }
}
