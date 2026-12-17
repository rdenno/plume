//! Per-game metadata: `/games/<slug>/plume.toml`.
//!
//! ```toml
//! title = "Celeste"
//! version = "1.4.0.0"
//! developer = "Maddy Makes Games"
//! release_year = 2018
//! genres = ["Platformer"]
//! igdb_id = 26226
//! steam_appid = 504230
//!
//! [launch.windows]
//! exe = "Celeste.exe"
//! args = []
//!
//! [launch.linux]          # optional native build
//! exe = "Celeste"
//!
//! [compat]
//! umu_game_id = "umu-504230"   # defaults to "umu-<steam_appid>" or "umu-default"
//! proton = "GE-Proton"          # PROTONPATH passed to umu-launcher
//!
//! [saves]
//! ludusavi = "Celeste"          # look up paths in the Ludusavi manifest
//! windows = ["<base>/Saves"]    # explicit templates (take priority)
//! linux = ["<xdgData>/Celeste/Saves"]
//! ```

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

pub const META_FILE: &str = "plume.toml";
pub const META_DIR: &str = ".plume";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameMeta {
    pub title: Option<String>,
    pub version: Option<String>,
    pub description: Option<String>,
    pub developer: Option<String>,
    pub publisher: Option<String>,
    pub release_year: Option<i32>,
    pub genres: Vec<String>,
    pub igdb_id: Option<u64>,
    pub steam_appid: Option<u64>,
    pub launch: LaunchConfig,
    pub compat: CompatConfig,
    pub saves: SaveConfig,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchConfig {
    pub windows: Option<LaunchTarget>,
    pub linux: Option<LaunchTarget>,
    pub macos: Option<LaunchTarget>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchTarget {
    /// Executable path relative to the install directory (`/`-separated).
    pub exe: String,
    pub args: Vec<String>,
    /// Working directory relative to the install directory (defaults to the exe's dir).
    pub working_dir: Option<String>,
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompatConfig {
    /// `GAMEID` for umu-launcher (protonfixes database id).
    pub umu_game_id: Option<String>,
    /// `PROTONPATH` for umu-launcher, e.g. `GE-Proton` or `GE-Proton9-20`.
    pub proton: Option<String>,
    /// `STORE` for umu-launcher (e.g. `gog`, `egs`, `none`).
    pub store: Option<String>,
    /// Extra environment variables when running through Proton.
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SaveConfig {
    /// Force a specific Ludusavi entry name. Normally unnecessary: the server matches games
    /// automatically by Steam id, title and install directory.
    pub ludusavi: Option<String>,
    /// Explicit Windows save path templates (also used under Wine/Proton).
    pub windows: Vec<String>,
    /// Explicit native Linux save path templates.
    pub linux: Vec<String>,
    /// Explicit native macOS save path templates.
    pub macos: Vec<String>,
    /// Also sync paths Ludusavi tags as `config`.
    pub include_config: bool,
    /// Disable cloud saves for this game entirely.
    pub disabled: bool,
}

/// Target platforms Plume understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Windows,
    Linux,
    Macos,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "windows") {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::Macos
        } else {
            Platform::Linux
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Platform::Windows => "windows",
            Platform::Linux => "linux",
            Platform::Macos => "macos",
        }
    }
}

impl GameMeta {
    pub fn parse(text: &str) -> Result<Self> {
        toml::from_str(text).map_err(|e| Error::InvalidMetadata(e.to_string()))
    }

    pub fn launch_target(&self, platform: Platform) -> Option<&LaunchTarget> {
        match platform {
            Platform::Windows => self.launch.windows.as_ref(),
            Platform::Linux => self.launch.linux.as_ref(),
            Platform::Macos => self.launch.macos.as_ref(),
        }
    }

    /// Platforms with a declared launch target.
    pub fn platforms(&self) -> Vec<Platform> {
        let mut v = Vec::new();
        if self.launch.windows.is_some() {
            v.push(Platform::Windows);
        }
        if self.launch.linux.is_some() {
            v.push(Platform::Linux);
        }
        if self.launch.macos.is_some() {
            v.push(Platform::Macos);
        }
        v
    }

    /// `GAMEID` to pass to umu-launcher.
    pub fn umu_game_id(&self) -> String {
        if let Some(id) = &self.compat.umu_game_id {
            return id.clone();
        }
        match self.steam_appid {
            Some(id) => format!("umu-{id}"),
            None => "umu-default".to_string(),
        }
    }
}

/// Turn a directory name into a display title: `hollow-knight` -> `Hollow Knight`.
pub fn title_from_slug(slug: &str) -> String {
    slug.split(['-', '_', ' '])
        .filter(|s| !s.is_empty())
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Is `slug` a valid game id (directory name)? Lowercase ASCII letters, digits, `-`, `_`, `.`.
pub fn is_valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 128
        && !slug.starts_with('.')
        && slug.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_' || b == b'.'
        })
}

/// Normalise a title for fuzzy matching (wishlist fulfilment): lowercase alphanumerics only.
pub fn normalize_title(t: &str) -> String {
    t.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_example() {
        let m = GameMeta::parse(
            r#"
            title = "Celeste"
            steam_appid = 504230
            [launch.windows]
            exe = "Celeste.exe"
            [saves]
            windows = ["<base>/Saves"]
            "#,
        )
        .unwrap();
        assert_eq!(m.title.as_deref(), Some("Celeste"));
        assert_eq!(
            m.launch_target(Platform::Windows).unwrap().exe,
            "Celeste.exe"
        );
        assert_eq!(m.umu_game_id(), "umu-504230");
        assert_eq!(m.platforms(), vec![Platform::Windows]);
    }

    #[test]
    fn slugs() {
        assert_eq!(title_from_slug("hollow-knight"), "Hollow Knight");
        assert!(is_valid_slug("hollow-knight"));
        assert!(!is_valid_slug("../etc"));
        assert!(!is_valid_slug("Upper"));
        assert_eq!(
            normalize_title("Hollow Knight: Silksong!"),
            "hollowknightsilksong"
        );
    }
}
