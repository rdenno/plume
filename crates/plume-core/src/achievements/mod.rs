//! Achievements and stats: the store-agnostic model, merge rules and SDK detection.
//!
//! Games only report achievements through a store SDK compiled into them. Plume never adds or
//! replaces SDK libraries; it can capture achievements in two situations:
//!
//! * **Goldberg-style Steam API implementations** that the user installed themselves
//!   (`steam_settings/` next to `steam_api*.dll`). They write unlocks to a JSON file that
//!   Plume reads ([`goldberg`]).
//! * **GOG Galaxy SDK builds** (`Galaxy64.dll`): the Plume client answers the SDK in place of
//!   the GOG Galaxy service on `127.0.0.1:9977`, with no GOG account. The SDK needs the
//!   game's achievement keys up front, so this only works when Plume has a schema for the
//!   game (see [`SchemaOrigin`]).
//!
//! Achievement progress from all devices merges without conflicts: an achievement is unlocked
//! once any device unlocked it (earliest time wins), increment-only stats keep their maximum
//! and other stats keep the most recently written value ([`merge_state`]).

pub mod goldberg;
pub mod steam;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The achievement SDK a game build ships with, from the file list.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum AchievementSdk {
    /// No achievement SDK: the game has nothing to report.
    #[default]
    None,
    /// A Steam API implementation configured by the user (`steam_settings/`). Supported.
    Goldberg,
    /// GOG Galaxy SDK. Supported when Plume has the game's achievement keys.
    Galaxy,
    /// Steamworks only (`steam_api*.dll`, no `steam_settings/`). Not supported: the calls go to
    /// a Steam client.
    Steam,
    /// Epic Online Services only. Not supported.
    Epic,
}

impl AchievementSdk {
    pub fn as_str(self) -> &'static str {
        match self {
            AchievementSdk::None => "none",
            AchievementSdk::Goldberg => "goldberg",
            AchievementSdk::Galaxy => "galaxy",
            AchievementSdk::Steam => "steam",
            AchievementSdk::Epic => "epic",
        }
    }

    pub fn parse(s: &str) -> AchievementSdk {
        match s {
            "goldberg" => AchievementSdk::Goldberg,
            "galaxy" => AchievementSdk::Galaxy,
            "steam" => AchievementSdk::Steam,
            "epic" => AchievementSdk::Epic,
            _ => AchievementSdk::None,
        }
    }

    /// Plume can capture achievements from this SDK (possibly needing a schema).
    pub fn capturable(self) -> bool {
        matches!(self, AchievementSdk::Goldberg | AchievementSdk::Galaxy)
    }
}

/// Result of [`detect_sdk`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SdkDetection {
    /// The SDK Plume will use (Goldberg > Galaxy > Steam > Epic).
    pub sdk: AchievementSdk,
    /// Every SDK found, sorted.
    pub found: Vec<AchievementSdk>,
    /// Game-relative directories that contain a `steam_settings/` folder (the directory of the
    /// Steam API library), shortest first. Empty unless Goldberg was found.
    pub goldberg_dirs: Vec<String>,
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn parent(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..i])
}

const STEAM_LIBS: &[&str] = &[
    "steam_api.dll",
    "steam_api64.dll",
    "libsteam_api.so",
    "libsteam_api.dylib",
    "steamclient.dll",
    "steamclient64.dll",
    "steamclient.so",
];
const GALAXY_LIBS: &[&str] = &[
    "galaxy.dll",
    "galaxy64.dll",
    "libgalaxy.so",
    "libgalaxy64.so",
    "libgalaxy.dylib",
];
const EPIC_LIBS: &[&str] = &[
    "eossdk-win64-shipping.dll",
    "eossdk-win32-shipping.dll",
    "libeossdk-linux-shipping.so",
    "libeossdk-mac-shipping.dylib",
];

/// Detect achievement SDKs from a game's file list (game-relative, `/`-separated paths).
/// Pure: no disk access.
pub fn detect_sdk<'a>(paths: impl IntoIterator<Item = &'a str>) -> SdkDetection {
    let mut steam_dirs: Vec<String> = Vec::new();
    let mut settings_dirs: Vec<String> = Vec::new();
    let mut settings_with_defs: Vec<String> = Vec::new();
    let mut found: Vec<AchievementSdk> = Vec::new();
    for p in paths {
        let lower = p.to_lowercase();
        let name = file_name(&lower);
        if STEAM_LIBS.contains(&name) {
            steam_dirs.push(parent(&lower).to_string());
        } else if GALAXY_LIBS.contains(&name) || lower.contains("galaxy.framework/") {
            found.push(AchievementSdk::Galaxy);
        } else if EPIC_LIBS.contains(&name) {
            found.push(AchievementSdk::Epic);
        }
        // `<dir>/steam_settings/<anything>`
        let mut segs: Vec<&str> = p.split('/').collect();
        segs.pop();
        if let Some(pos) = segs
            .iter()
            .rposition(|s| s.eq_ignore_ascii_case("steam_settings"))
        {
            let dir = segs[..pos].join("/");
            if lower.ends_with("steam_settings/achievements.json") {
                settings_with_defs.push(dir.clone());
            }
            settings_dirs.push(dir);
        }
    }
    let mut goldberg: Vec<String> = settings_dirs
        .into_iter()
        .filter(|d| {
            let dl = d.to_lowercase();
            steam_dirs.contains(&dl) || settings_with_defs.contains(d)
        })
        .collect();
    goldberg.sort_by(|a, b| a.len().cmp(&b.len()).then(a.cmp(b)));
    goldberg.dedup();
    if !goldberg.is_empty() {
        found.push(AchievementSdk::Goldberg);
    } else if !steam_dirs.is_empty() {
        found.push(AchievementSdk::Steam);
    }
    found.sort();
    found.dedup();
    let sdk = [
        AchievementSdk::Goldberg,
        AchievementSdk::Galaxy,
        AchievementSdk::Steam,
        AchievementSdk::Epic,
    ]
    .into_iter()
    .find(|s| found.contains(s))
    .unwrap_or_default();
    SdkDetection {
        sdk,
        found,
        goldberg_dirs: goldberg,
    }
}

/// One achievement definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AchievementDef {
    /// API name the game uses (`ACH_WIN_ONE_GAME`).
    pub key: String,
    /// Display name (the key, prettified, when unknown).
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Hidden until unlocked.
    #[serde(default)]
    pub hidden: bool,
    /// Unlocked icon: a game-relative path or an `http(s)` URL.
    #[serde(default)]
    pub icon: Option<String>,
    /// Locked (gray) icon.
    #[serde(default)]
    pub icon_locked: Option<String>,
    /// Share of Steam players who unlocked it (0-100), when known.
    #[serde(default)]
    pub global_percent: Option<f32>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatKind {
    #[default]
    Int,
    Float,
    AvgRate,
}

/// One stat definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatDef {
    pub key: String,
    #[serde(default)]
    pub kind: StatKind,
    #[serde(default)]
    pub default: f64,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    /// The value only ever grows (merge keeps the maximum).
    #[serde(default)]
    pub increment_only: bool,
}

/// Where a schema came from, most trusted first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SchemaOrigin {
    /// `.plume/achievements.json` (+ `stats.json`) in the game's library folder.
    Override,
    /// `steam_settings/` inside the game files on the server.
    #[default]
    Library,
    /// `steam_settings/` found in a client's install directory and uploaded.
    Client,
    /// Only the API names, guessed from Steam's public global achievement list. Correct for
    /// Goldberg setups; for GOG builds it only works if the developer used the same keys on
    /// both stores.
    Steam,
}

impl SchemaOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            SchemaOrigin::Override => "override",
            SchemaOrigin::Library => "library",
            SchemaOrigin::Client => "client",
            SchemaOrigin::Steam => "steam",
        }
    }

    pub fn parse(s: &str) -> Option<SchemaOrigin> {
        match s {
            "override" => Some(SchemaOrigin::Override),
            "library" => Some(SchemaOrigin::Library),
            "client" => Some(SchemaOrigin::Client),
            "steam" => Some(SchemaOrigin::Steam),
            _ => None,
        }
    }
}

/// Achievement and stat definitions of a game.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AchievementSchema {
    pub origin: SchemaOrigin,
    pub achievements: Vec<AchievementDef>,
    pub stats: Vec<StatDef>,
}

impl AchievementSchema {
    pub fn achievement(&self, key: &str) -> Option<&AchievementDef> {
        self.achievements.iter().find(|a| a.key == key)
    }

    pub fn stat(&self, key: &str) -> Option<&StatDef> {
        self.stats.iter().find(|s| s.key == key)
    }

    pub fn is_empty(&self) -> bool {
        self.achievements.is_empty() && self.stats.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AchievementUnlock {
    pub key: String,
    /// Unix seconds (0 = unknown).
    pub unlocked_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatValue {
    pub key: String,
    pub value: f64,
    /// Unix seconds of the write (decides between devices for non-increment-only stats).
    pub updated_at: i64,
}

/// A player's achievement progress for one game.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AchievementState {
    pub unlocks: Vec<AchievementUnlock>,
    pub stats: Vec<StatValue>,
}

impl AchievementState {
    pub fn is_unlocked(&self, key: &str) -> bool {
        self.unlocks.iter().any(|u| u.key == key)
    }

    pub fn unlock(&self, key: &str) -> Option<&AchievementUnlock> {
        self.unlocks.iter().find(|u| u.key == key)
    }

    pub fn stat(&self, key: &str) -> Option<f64> {
        self.stats.iter().find(|s| s.key == key).map(|s| s.value)
    }

    pub fn is_empty(&self) -> bool {
        self.unlocks.is_empty() && self.stats.is_empty()
    }
}

/// Merge two progress states. Commutative and idempotent, so devices can sync in any order:
/// * unlocks are a union; when both sides unlocked, the earliest known time wins;
/// * increment-only stats (per `schema`) keep the maximum;
/// * other stats keep the value with the newest `updated_at` (ties: the larger value).
///
/// Clearing an achievement therefore only works on one device at a time; Steam has the same
/// trade-off for offline play.
pub fn merge_state(
    a: &AchievementState,
    b: &AchievementState,
    schema: Option<&AchievementSchema>,
) -> AchievementState {
    let mut unlocks: BTreeMap<&str, i64> = BTreeMap::new();
    for u in a.unlocks.iter().chain(&b.unlocks) {
        unlocks
            .entry(u.key.as_str())
            .and_modify(|t| *t = earliest(*t, u.unlocked_at))
            .or_insert(u.unlocked_at);
    }
    let mut stats: BTreeMap<&str, StatValue> = BTreeMap::new();
    for s in a.stats.iter().chain(&b.stats) {
        let inc_only = schema
            .and_then(|sc| sc.stat(&s.key))
            .is_some_and(|d| d.increment_only);
        match stats.get_mut(s.key.as_str()) {
            None => {
                stats.insert(s.key.as_str(), s.clone());
            }
            Some(cur) => {
                let take = if inc_only {
                    s.value > cur.value
                } else {
                    (s.updated_at, OrdF64(s.value)) > (cur.updated_at, OrdF64(cur.value))
                };
                if take {
                    *cur = s.clone();
                } else if inc_only && s.value == cur.value {
                    cur.updated_at = cur.updated_at.max(s.updated_at);
                }
            }
        }
    }
    AchievementState {
        unlocks: unlocks
            .into_iter()
            .map(|(k, t)| AchievementUnlock {
                key: k.to_string(),
                unlocked_at: t,
            })
            .collect(),
        stats: stats.into_values().collect(),
    }
}

/// Earliest known time; 0 means unknown and loses to any real time.
fn earliest(a: i64, b: i64) -> i64 {
    match (a, b) {
        (0, x) | (x, 0) => x,
        (x, y) => x.min(y),
    }
}

#[derive(PartialEq, PartialOrd)]
struct OrdF64(f64);

/// Achievement data of a game (`GET /api/v1/games/{id}/achievements`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameAchievements {
    pub sdk: AchievementSdk,
    pub schema: Option<AchievementSchema>,
    pub state: AchievementState,
}

/// Progress a client captured (`POST /api/v1/games/{id}/achievements`). The server merges it
/// and returns the merged [`GameAchievements`] for the client to write back.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AchievementSync {
    pub source: AchievementSdk,
    pub state: AchievementState,
    /// Definitions found in the client's install (only stored when the server has none or a
    /// weaker one).
    pub schema: Option<AchievementSchema>,
}

/// Compact counts, embedded in every `GameInfo`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AchievementSummary {
    pub sdk: AchievementSdk,
    /// Number of defined achievements (0 without a schema).
    pub total: u32,
    pub unlocked: u32,
    pub schema_origin: Option<SchemaOrigin>,
    pub last_unlocked_at: Option<i64>,
}

impl AchievementSummary {
    pub fn new(
        sdk: AchievementSdk,
        schema: Option<&AchievementSchema>,
        state: &AchievementState,
    ) -> AchievementSummary {
        let total = schema.map_or(0, |s| s.achievements.len()) as u32;
        let unlocked = match schema {
            Some(s) if !s.achievements.is_empty() => s
                .achievements
                .iter()
                .filter(|a| state.is_unlocked(&a.key))
                .count() as u32,
            _ => state.unlocks.len() as u32,
        };
        AchievementSummary {
            sdk,
            total,
            unlocked,
            schema_origin: schema.map(|s| s.origin),
            last_unlocked_at: state
                .unlocks
                .iter()
                .map(|u| u.unlocked_at)
                .filter(|t| *t > 0)
                .max(),
        }
    }
}

/// `ACH_WIN_ONE_GAME` → `Win One Game` (for schemas that only know API names).
pub fn prettify_key(key: &str) -> String {
    let mut k = key;
    for p in ["ACHIEVEMENT_", "ACH_", "achievement_", "ach_"] {
        if let Some(rest) = k.strip_prefix(p) {
            if !rest.is_empty() {
                k = rest;
            }
            break;
        }
    }
    let words: Vec<String> = k
        .split(|c: char| c == '_' || c == '-' || c == ' ' || c == '.')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let lower = w.to_lowercase();
            let mut cs = lower.chars();
            match cs.next() {
                Some(f) => f.to_uppercase().collect::<String>() + cs.as_str(),
                None => String::new(),
            }
        })
        .collect();
    if words.is_empty() {
        key.to_string()
    } else {
        words.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(unlocks: &[(&str, i64)], stats: &[(&str, f64, i64)]) -> AchievementState {
        AchievementState {
            unlocks: unlocks
                .iter()
                .map(|(k, t)| AchievementUnlock {
                    key: k.to_string(),
                    unlocked_at: *t,
                })
                .collect(),
            stats: stats
                .iter()
                .map(|(k, v, t)| StatValue {
                    key: k.to_string(),
                    value: *v,
                    updated_at: *t,
                })
                .collect(),
        }
    }

    #[test]
    fn detects_goldberg_next_to_steam_api() {
        let files = [
            "Game.exe",
            "Game_Data/Plugins/x86_64/steam_api64.dll",
            "Game_Data/Plugins/x86_64/steam_settings/achievements.json",
            "Game_Data/Plugins/x86_64/steam_settings/images/a.jpg",
            "Galaxy64.dll",
        ];
        let d = detect_sdk(files);
        assert_eq!(d.sdk, AchievementSdk::Goldberg);
        assert_eq!(
            d.goldberg_dirs,
            vec!["Game_Data/Plugins/x86_64".to_string()]
        );
        assert_eq!(
            d.found,
            vec![AchievementSdk::Goldberg, AchievementSdk::Galaxy]
        );
    }

    #[test]
    fn detects_root_level_goldberg() {
        let d = detect_sdk(["steam_api.dll", "steam_settings/steam_appid.txt", "a.exe"]);
        assert_eq!(d.sdk, AchievementSdk::Goldberg);
        assert_eq!(d.goldberg_dirs, vec![String::new()]);
    }

    #[test]
    fn galaxy_beats_plain_steam() {
        let d = detect_sdk(["bin/Galaxy64.dll", "bin/steam_api64.dll", "bin/game.exe"]);
        assert_eq!(d.sdk, AchievementSdk::Galaxy);
        assert_eq!(d.found, vec![AchievementSdk::Galaxy, AchievementSdk::Steam]);
        assert!(d.goldberg_dirs.is_empty());
    }

    #[test]
    fn steam_epic_and_none() {
        assert_eq!(detect_sdk(["steam_api64.dll"]).sdk, AchievementSdk::Steam);
        assert_eq!(
            detect_sdk(["Engine/Binaries/EOSSDK-Win64-Shipping.dll"]).sdk,
            AchievementSdk::Epic
        );
        assert_eq!(
            detect_sdk(["game.exe", "data.pak"]).sdk,
            AchievementSdk::None
        );
        // steam_settings without a Steam library or definitions is not enough.
        assert_eq!(
            detect_sdk(["mods/steam_settings/readme.txt"]).sdk,
            AchievementSdk::None
        );
    }

    #[test]
    fn merge_unions_unlocks_with_earliest_time() {
        let a = st(&[("A", 100), ("B", 0)], &[]);
        let b = st(&[("A", 50), ("B", 70), ("C", 10)], &[]);
        let m = merge_state(&a, &b, None);
        assert_eq!(m, merge_state(&b, &a, None));
        assert_eq!(m.unlock("A").unwrap().unlocked_at, 50);
        assert_eq!(m.unlock("B").unwrap().unlocked_at, 70);
        assert!(m.is_unlocked("C"));
        assert_eq!(merge_state(&m, &m, None), m);
    }

    #[test]
    fn merge_stats_by_rule() {
        let schema = AchievementSchema {
            stats: vec![StatDef {
                key: "kills".into(),
                kind: StatKind::Int,
                default: 0.0,
                min: None,
                max: None,
                increment_only: true,
            }],
            ..Default::default()
        };
        let a = st(&[], &[("kills", 10.0, 500), ("volume", 0.2, 500)]);
        let b = st(&[], &[("kills", 7.0, 900), ("volume", 0.8, 400)]);
        let m = merge_state(&a, &b, Some(&schema));
        assert_eq!(m, merge_state(&b, &a, Some(&schema)));
        assert_eq!(m.stat("kills"), Some(10.0));
        assert_eq!(m.stat("volume"), Some(0.2));
    }

    #[test]
    fn summary_counts_defined_achievements() {
        let schema = AchievementSchema {
            achievements: ["A", "B", "C"]
                .iter()
                .map(|k| AchievementDef {
                    key: k.to_string(),
                    name: k.to_string(),
                    description: String::new(),
                    hidden: false,
                    icon: None,
                    icon_locked: None,
                    global_percent: None,
                })
                .collect(),
            ..Default::default()
        };
        let s = AchievementSummary::new(
            AchievementSdk::Goldberg,
            Some(&schema),
            &st(&[("A", 5), ("Z", 9)], &[]),
        );
        assert_eq!((s.total, s.unlocked), (3, 1));
        assert_eq!(s.last_unlocked_at, Some(9));
        let s = AchievementSummary::new(AchievementSdk::Goldberg, None, &st(&[("A", 5)], &[]));
        assert_eq!((s.total, s.unlocked), (0, 1));
    }

    #[test]
    fn prettify() {
        assert_eq!(prettify_key("ACH_WIN_ONE_GAME"), "Win One Game");
        assert_eq!(prettify_key("Achievement_0"), "Achievement 0");
        assert_eq!(prettify_key("beatTheGame"), "Beatthegame");
        assert_eq!(prettify_key("ACH_"), "Ach");
    }
}
