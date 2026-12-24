use std::collections::{HashMap, VecDeque};
use std::sync::atomic::AtomicU64;
use std::sync::Mutex;

use plume_client::Plume;
use plume_core::sync::ConflictChoice;
use tokio::sync::{oneshot, Notify};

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
    pub art: Mutex<ArtCache>,
    /// Wakes the remote management task (after settings changed).
    pub sync_now: Notify,
    /// Installs running in this app, with their title and latest progress, so a page opened
    /// (or reloaded) in the middle of one can show it.
    pub installs: Mutex<HashMap<String, ActiveInstall>>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ActiveInstall {
    pub game_id: String,
    pub title: String,
    pub verify: bool,
    pub progress: Option<plume_client::InstallProgress>,
}

impl AppState {
    #[cfg_attr(target_os = "android", allow(dead_code))]
    pub fn load() -> Self {
        // `Plume::load` remembers the config file, so `set_config` (Settings) writes back to it.
        // `Plume::new` keeps changes in memory only: the token was lost on every restart.
        Self::with(Plume::load().map_err(|e| format!("failed to load Plume config: {e}")))
    }

    /// Android: config and state live in the app's private directory, games in
    /// `Download/Plume` where compatibility apps can reach them.
    #[cfg(target_os = "android")]
    pub fn load_android(app: &tauri::AppHandle) -> Self {
        use tauri::Manager;
        let open = || -> Result<Plume, String> {
            let paths = app.path();
            let err = |e: tauri::Error| e.to_string();
            let config_file = paths
                .app_config_dir()
                .map_err(err)?
                .join("plume/config.toml");
            let data_dir = paths.app_data_dir().map_err(err)?.join("plume");
            // On Android the "home" directory is the root of shared storage.
            let library_dir = paths.home_dir().map_err(err)?.join("Download/Plume");
            Plume::open_or_create(config_file, || plume_client::Config {
                device_name: crate::android::DEFAULT_DEVICE_NAME.into(),
                library_dir,
                prefixes_dir: data_dir.join("prefixes"),
                data_dir,
                ..plume_client::Config::default()
            })
            .map_err(|e| format!("failed to load Plume config: {e}"))
        };
        Self::with(open())
    }

    fn with(plume: Result<Plume, String>) -> Self {
        Self {
            plume,
            pending: Mutex::new(HashMap::new()),
            request_seq: AtomicU64::new(1),
            art: Mutex::new(ArtCache::new(256, 96 * 1024 * 1024)),
            sync_now: Notify::new(),
            installs: Mutex::new(HashMap::new()),
        }
    }

    pub fn plume(&self) -> Result<Plume, String> {
        self.plume.clone()
    }
}

/// Bounded LRU cache of art data URLs keyed by `(game id, kind)`. Evicts the least recently
/// used entries once either the entry count or the total byte size exceeds its limit.
pub struct ArtCache {
    map: HashMap<(String, String), String>,
    order: VecDeque<(String, String)>,
    bytes: usize,
    max_entries: usize,
    max_bytes: usize,
}

impl ArtCache {
    pub fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            max_entries,
            max_bytes,
        }
    }

    fn touch(&mut self, key: &(String, String)) {
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
        }
        self.order.push_back(key.clone());
    }

    pub fn get(&mut self, id: &str, kind: &str) -> Option<String> {
        let key = (id.to_string(), kind.to_string());
        let hit = self.map.get(&key).cloned();
        if hit.is_some() {
            self.touch(&key);
        }
        hit
    }

    pub fn insert(&mut self, id: &str, kind: &str, url: String) {
        let key = (id.to_string(), kind.to_string());
        if let Some(old) = self.map.insert(key.clone(), url.clone()) {
            self.bytes -= old.len();
        }
        self.bytes += url.len();
        self.touch(&key);
        while (self.map.len() > self.max_entries || self.bytes > self.max_bytes)
            && self.map.len() > 1
        {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(v) = self.map.remove(&oldest) {
                self.bytes -= v.len();
            }
        }
    }

    /// Drops all cached art of one game (after its metadata changed).
    pub fn remove_game(&mut self, id: &str) {
        self.order.retain(|(g, _)| g != id);
        self.map.retain(|(g, _), v| {
            let keep = g != id;
            if !keep {
                self.bytes -= v.len();
            }
            keep
        });
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
        self.bytes = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_least_recently_used() {
        let mut c = ArtCache::new(2, 1024);
        c.insert("a", "cover", "1".into());
        c.insert("b", "cover", "2".into());
        assert!(c.get("a", "cover").is_some()); // a is now most recent
        c.insert("c", "cover", "3".into());
        assert!(c.get("b", "cover").is_none());
        assert!(c.get("a", "cover").is_some());
        assert!(c.get("c", "cover").is_some());
    }

    #[test]
    fn bounded_by_bytes_and_removes_game() {
        let mut c = ArtCache::new(10, 10);
        c.insert("a", "cover", "xxxxxx".into());
        c.insert("a", "hero", "yyyyyy".into());
        assert!(c.get("a", "cover").is_none());
        c.remove_game("a");
        assert!(c.get("a", "hero").is_none());
        assert_eq!(c.bytes, 0);
    }
}
