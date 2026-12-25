//! Client configuration (`config.toml`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Client configuration. Missing fields in the file fall back to defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Base URL of the Plume server, e.g. `http://192.168.1.10:7878`.
    pub server_url: String,
    /// Bearer token, if the server requires one.
    pub token: Option<String>,
    /// Stable identifier of this device (UUID, generated on first run).
    pub device_id: String,
    /// Human readable device name (defaults to the hostname).
    pub device_name: String,
    /// Where games are installed (`<library_dir>/<game id>/`).
    pub library_dir: PathBuf,
    /// Wine/Proton prefixes (`<prefixes_dir>/<game id>/`).
    pub prefixes_dir: PathBuf,
    /// Holds `state.json` and `save-backups/`.
    pub data_dir: PathBuf,
    /// umu-launcher executable used to run Windows builds on Linux.
    pub umu_run: String,
    /// `PROTONPATH` override (default `GE-Proton`).
    pub default_proton: Option<String>,
    /// Optional offline fallback: a local Ludusavi `manifest.yaml`, consulted only when
    /// neither `plume.toml` nor the server (its own Ludusavi match / detected paths, cached
    /// in `state.json`) knows where a game keeps its saves. Normally unnecessary.
    pub ludusavi_manifest: Option<PathBuf>,
    /// Parallel file downloads during install.
    pub download_concurrency: usize,
    /// Opt in to remote management: other devices signed in to the same server may queue
    /// installs and uninstalls that this device executes. Off by default.
    pub remote_manage: bool,
    /// Answer the GOG Galaxy SDK of GOG builds locally (on `127.0.0.1:9977`) to capture
    /// achievements. Needs achievement definitions on the server and downloads GOG's
    /// "GalaxyPeer" library from GOG's public CDN (no account).
    pub galaxy_stand_in: bool,
    /// Where the GalaxyPeer component manifest is downloaded from.
    pub galaxy_peer_url: String,
    /// Android: what runs Windows games. `None` or `"builtin"` is the runtime built into Plume
    /// (Winlator); otherwise the id of an installed app from [`crate::android::COMPAT_APPS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub android_compat_app: Option<String>,
    /// Android: the container games are started in when the chosen app is a Winlator fork (the
    /// built-in runtime manages its own).
    pub winlator_container: u32,
    /// How the desktop launcher updates itself from GitHub releases. Not used on Android.
    pub app_updates: AppUpdates,
    /// Desktop: closing the window keeps Plume running in the system tray, where it keeps
    /// syncing saves; Quit in the tray menu ends it.
    pub run_in_tray: bool,
    /// Desktop: while Plume runs, sync saves in the background (see
    /// [`crate::Plume::auto_sync_pass`]): uploads once save files settle, downloads only where
    /// nothing can be overwritten.
    pub auto_sync_saves: bool,
    /// Overrides the user's home directory when expanding save path templates.
    /// Intended for tests and sandboxes.
    #[doc(hidden)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_override: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        let data_dir = default_data_dir();
        Config {
            server_url: "http://localhost:7878".into(),
            token: None,
            device_id: uuid::Uuid::new_v4().to_string(),
            device_name: hostname(),
            library_dir: data_dir.join("games"),
            prefixes_dir: data_dir.join("prefixes"),
            data_dir,
            umu_run: "umu-run".into(),
            default_proton: None,
            ludusavi_manifest: None,
            download_concurrency: 4,
            remote_manage: false,
            galaxy_stand_in: true,
            galaxy_peer_url: crate::galaxy::peer::COMPONENT_BASE.into(),
            android_compat_app: None,
            winlator_container: 1,
            app_updates: AppUpdates::default(),
            run_in_tray: true,
            auto_sync_saves: true,
            home_override: None,
        }
    }
}

fn parse_bool(value: &str) -> Result<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "on" | "yes" | "1" => Ok(true),
        "false" | "off" | "no" | "0" => Ok(false),
        _ => Err(Error::Config(format!("'{value}' is not true or false"))),
    }
}

/// How the desktop launcher updates itself (`app_updates` in `config.toml`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppUpdates {
    /// Download new versions in the background; install when Plume closes or on request.
    #[default]
    Auto,
    /// Say that a new version is available; download and install only when confirmed.
    Ask,
    /// Never check.
    Off,
}

impl std::str::FromStr for AppUpdates {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" | "automatic" | "on" => Ok(Self::Auto),
            "ask" => Ok(Self::Ask),
            "off" | "never" => Ok(Self::Off),
            _ => Err(Error::Config(format!("'{s}' is not auto, ask or off"))),
        }
    }
}

fn default_data_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("plume")
}

/// Best-effort hostname without extra dependencies.
fn hostname() -> String {
    for var in ["HOSTNAME", "COMPUTERNAME", "HOST"] {
        if let Ok(v) = std::env::var(var) {
            let v = v.trim().to_string();
            if !v.is_empty() {
                return v;
            }
        }
    }
    if let Ok(v) = std::fs::read_to_string("/etc/hostname") {
        let v = v.trim().to_string();
        if !v.is_empty() {
            return v;
        }
    }
    "unknown-device".into()
}

impl Config {
    /// `dirs::config_dir()/plume/config.toml`.
    pub fn default_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("plume")
            .join("config.toml")
    }

    /// Load from [`Config::default_path`], creating a default file when absent.
    pub fn load() -> Result<Config> {
        Self::load_from(&Self::default_path())
    }

    /// Load from `path`. A missing file (or a file without `device_id`) is completed with
    /// defaults and written back so the generated device id stays stable.
    pub fn load_from(path: &Path) -> Result<Config> {
        Self::load_or_create(path, Config::default)
    }

    /// Like [`Config::load_from`], writing `default()` instead of [`Config::default`] when the
    /// file is absent (Android supplies its own directories).
    pub fn load_or_create(path: &Path, default: impl FnOnce() -> Config) -> Result<Config> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let table: toml::Table = toml::from_str(&text)
                    .map_err(|e| Error::Config(format!("{}: {e}", path.display())))?;
                let had_device_id = table.contains_key("device_id");
                let mut cfg: Config = table
                    .try_into()
                    .map_err(|e| Error::Config(format!("{}: {e}", path.display())))?;
                cfg.normalize();
                if !had_device_id {
                    cfg.save_to(path)?;
                }
                Ok(cfg)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let cfg = default();
                cfg.save_to(path)?;
                Ok(cfg)
            }
            Err(e) => Err(Error::io(path, e)),
        }
    }

    /// Persist to [`Config::default_path`].
    pub fn save(&self) -> Result<()> {
        self.save_to(&Self::default_path())
    }

    /// Persist to `path` (atomically, creating parent directories).
    pub fn save_to(&self, path: &Path) -> Result<()> {
        let text = toml::to_string_pretty(self).map_err(|e| Error::Config(e.to_string()))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text).map_err(|e| Error::io(&tmp, e))?;
        std::fs::rename(&tmp, path).map_err(|e| Error::io(path, e))
    }

    /// Home directory used for `<home>` in save templates.
    pub fn home_dir(&self) -> PathBuf {
        self.home_override
            .clone()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    /// Set one key by name (used by `plume config set`).
    pub fn set_key(&mut self, key: &str, value: &str) -> Result<()> {
        let opt = |v: &str| {
            let v = v.trim();
            if v.is_empty() || v == "none" {
                None
            } else {
                Some(v.to_string())
            }
        };
        match key {
            "server_url" => self.server_url = value.trim().trim_end_matches('/').to_string(),
            "token" => self.token = opt(value),
            "device_name" => self.device_name = value.trim().to_string(),
            "library_dir" => self.library_dir = value.into(),
            "prefixes_dir" => self.prefixes_dir = value.into(),
            "data_dir" => self.data_dir = value.into(),
            "umu_run" => self.umu_run = value.trim().to_string(),
            "default_proton" => self.default_proton = opt(value),
            "ludusavi_manifest" => self.ludusavi_manifest = opt(value).map(PathBuf::from),
            "download_concurrency" => {
                let n: usize = value
                    .trim()
                    .parse()
                    .map_err(|_| Error::Config(format!("'{value}' is not a number")))?;
                if n == 0 {
                    return Err(Error::Config("download_concurrency must be >= 1".into()));
                }
                self.download_concurrency = n;
            }
            "remote_manage" => self.remote_manage = parse_bool(value)?,
            "run_in_tray" => self.run_in_tray = parse_bool(value)?,
            "auto_sync_saves" => self.auto_sync_saves = parse_bool(value)?,
            "galaxy_stand_in" => {
                self.galaxy_stand_in = match value.trim().to_ascii_lowercase().as_str() {
                    "true" | "1" | "yes" | "on" => true,
                    "false" | "0" | "no" | "off" => false,
                    _ => return Err(Error::Config(format!("'{value}' is not true or false"))),
                }
            }
            "app_updates" => self.app_updates = value.parse()?,
            _ => {
                return Err(Error::Config(format!(
                    "unknown config key '{key}' (valid: server_url, token, device_name, \
                     library_dir, prefixes_dir, data_dir, umu_run, default_proton, \
                     ludusavi_manifest, download_concurrency, remote_manage, \
                     galaxy_stand_in, app_updates, run_in_tray, auto_sync_saves)"
                )))
            }
        }
        Ok(())
    }

    fn normalize(&mut self) {
        self.server_url = self.server_url.trim().trim_end_matches('/').to_string();
        if self.download_concurrency == 0 {
            self.download_concurrency = 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_defaults_and_keeps_device_id_stable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/config.toml");
        let a = Config::load_from(&path).unwrap();
        let b = Config::load_from(&path).unwrap();
        assert_eq!(a.device_id, b.device_id);
        assert_eq!(a, b);
    }

    #[test]
    fn partial_file_gets_device_id_persisted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "server_url = \"http://x:1/\"\n").unwrap();
        let a = Config::load_from(&path).unwrap();
        assert_eq!(a.server_url, "http://x:1");
        let b = Config::load_from(&path).unwrap();
        assert_eq!(a.device_id, b.device_id);
    }

    #[test]
    fn set_key_validates() {
        let mut c = Config::default();
        c.set_key("download_concurrency", "8").unwrap();
        assert_eq!(c.download_concurrency, 8);
        c.set_key("galaxy_stand_in", "off").unwrap();
        assert!(!c.galaxy_stand_in);
        assert!(c.set_key("galaxy_stand_in", "maybe").is_err());
        assert!(c.set_key("download_concurrency", "0").is_err());
        assert!(c.set_key("bogus", "x").is_err());
        c.set_key("token", "none").unwrap();
        assert!(c.token.is_none());
        assert!(!c.remote_manage, "remote management is opt-in");
        c.set_key("remote_manage", "on").unwrap();
        assert!(c.remote_manage);
        assert!(c.set_key("remote_manage", "maybe").is_err());
        assert_eq!(
            c.app_updates,
            AppUpdates::Auto,
            "self-updates default to automatic"
        );
        c.set_key("app_updates", "Ask").unwrap();
        assert_eq!(c.app_updates, AppUpdates::Ask);
        assert!(c.set_key("app_updates", "sometimes").is_err());
    }

    #[test]
    fn app_updates_in_toml() {
        let c: Config = toml::from_str("app_updates = \"off\"").unwrap();
        assert_eq!(c.app_updates, AppUpdates::Off);
        let c: Config = toml::from_str("").unwrap();
        assert_eq!(c.app_updates, AppUpdates::Auto);
    }
}
