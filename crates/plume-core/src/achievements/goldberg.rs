//! Files written by Goldberg-style Steam API implementations (Goldberg, gbe_fork).
//!
//! Plume only reads and merges these files; it never installs or modifies the emulator.
//!
//! * Definitions: `<lib dir>/steam_settings/achievements.json`, a JSON array of
//!   `{"name", "displayName", "description", "hidden", "icon", "icongray"}` where display
//!   texts are strings or `{"english": ..., ...}` maps and icons are paths relative to
//!   `steam_settings/`. Stats: `steam_settings/stats.json` (`[{"name","type","default"}]`) or
//!   the older `stats.txt` (`name=type=default` per line).
//! * Progress: `<saves>/<appid>/achievements.json`, an object
//!   `{"<api name>": {"earned": true, "earned_time": <unix secs>}, ...}`. An achievement
//!   missing from the definitions is never recorded by the emulator.
//! * Save location: `%APPDATA%` (Windows), `$XDG_DATA_HOME` or `~/.local/share` (Linux), then
//!   `GSE Saves` (gbe_fork, renamable with `[user::saves] saves_folder_name` in
//!   `steam_settings/configs.user.ini`) or `Goldberg SteamEmu Saves` (original Goldberg).
//!   `[user::saves] local_save_path` (absolute or relative to the library) replaces the whole
//!   base; the original Goldberg's `local_save.txt` next to the library does the same.

use serde_json::{Map, Value};

use super::{prettify_key, AchievementDef, AchievementUnlock, StatDef, StatKind};

/// Default save folder names, newest emulator first.
pub const SAVE_FOLDER_NAMES: &[&str] = &["GSE Saves", "Goldberg SteamEmu Saves"];

/// A localized text: plain string, or a language map (English preferred).
fn text(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.clone()),
        Value::Object(m) => m
            .get("english")
            .and_then(Value::as_str)
            .or_else(|| m.values().find_map(Value::as_str))
            .map(str::to_string),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => matches!(s.trim(), "1" | "true" | "True" | "TRUE"),
        _ => false,
    }
}

fn number(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

/// Join an icon path from the definitions file onto `base` (the game-relative
/// `steam_settings` directory). URLs are kept as they are.
fn icon_path(raw: Option<String>, base: &str) -> Option<String> {
    let raw = raw?.trim().replace('\\', "/");
    if raw.is_empty() {
        return None;
    }
    if raw.starts_with("http://") || raw.starts_with("https://") {
        return Some(raw);
    }
    let rel = raw.trim_start_matches("./").trim_start_matches('/');
    if rel.split('/').any(|s| s == "..") {
        return None;
    }
    Some(if base.is_empty() {
        rel.to_string()
    } else {
        format!("{}/{rel}", base.trim_end_matches('/'))
    })
}

/// Parse `steam_settings/achievements.json`. `settings_dir` is the game-relative path of the
/// `steam_settings` directory, used to make icon paths game-relative.
pub fn parse_definitions(bytes: &[u8], settings_dir: &str) -> Result<Vec<AchievementDef>, String> {
    let v: Value =
        serde_json::from_slice(strip_bom(bytes)).map_err(|e| format!("achievements.json: {e}"))?;
    let arr = v
        .as_array()
        .ok_or_else(|| "achievements.json: expected an array".to_string())?;
    let mut out = Vec::new();
    for item in arr {
        let Some(key) = item.get("name").and_then(Value::as_str) else {
            continue; // the emulator discards entries without a name too
        };
        if key.is_empty() || out.iter().any(|d: &AchievementDef| d.key == key) {
            continue;
        }
        out.push(AchievementDef {
            key: key.to_string(),
            name: text(item.get("displayName"))
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| prettify_key(key)),
            description: text(item.get("description")).unwrap_or_default(),
            hidden: truthy(item.get("hidden")),
            icon: icon_path(text(item.get("icon")), settings_dir),
            icon_locked: icon_path(
                text(item.get("icongray")).or_else(|| text(item.get("icon_gray"))),
                settings_dir,
            ),
            global_percent: number(item.get("percent")).map(|p| p as f32),
        });
    }
    Ok(out)
}

fn stat_kind(s: &str) -> StatKind {
    match s.trim().to_lowercase().as_str() {
        "float" => StatKind::Float,
        "avgrate" | "avg_rate" | "avg" => StatKind::AvgRate,
        _ => StatKind::Int,
    }
}

/// Parse `steam_settings/stats.json` (array) or the older `stats.txt` (`name=type=default`).
pub fn parse_stat_definitions(bytes: &[u8]) -> Vec<StatDef> {
    let bytes = strip_bom(bytes);
    if let Ok(Value::Array(arr)) = serde_json::from_slice::<Value>(bytes) {
        return arr
            .iter()
            .filter_map(|item| {
                let key = item.get("name").and_then(Value::as_str)?;
                Some(StatDef {
                    key: key.to_string(),
                    kind: stat_kind(item.get("type").and_then(Value::as_str).unwrap_or("int")),
                    default: number(item.get("default")).unwrap_or(0.0),
                    min: number(item.get("min")),
                    max: number(item.get("max")),
                    increment_only: truthy(item.get("incrementonly"))
                        || truthy(item.get("increment_only")),
                })
            })
            .collect();
    }
    String::from_utf8_lossy(bytes)
        .lines()
        .filter_map(|l| {
            let mut parts = l.trim().splitn(3, '=');
            let key = parts.next()?.trim();
            if key.is_empty() || key.starts_with('#') {
                return None;
            }
            let kind = stat_kind(parts.next().unwrap_or("int"));
            let default = parts
                .next()
                .and_then(|d| d.trim().parse().ok())
                .unwrap_or(0.0);
            Some(StatDef {
                key: key.to_string(),
                kind,
                default,
                min: None,
                max: None,
                increment_only: false,
            })
        })
        .collect()
}

fn strip_bom(b: &[u8]) -> &[u8] {
    b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b)
}

/// Unlocked achievements in a progress file. An unlock with no time gets `unknown_time`
/// (callers pass the file's modification time).
pub fn parse_progress(bytes: &[u8], unknown_time: i64) -> Result<Vec<AchievementUnlock>, String> {
    let v: Value =
        serde_json::from_slice(strip_bom(bytes)).map_err(|e| format!("progress file: {e}"))?;
    let obj = v
        .as_object()
        .ok_or_else(|| "progress file: expected an object".to_string())?;
    let mut out: Vec<AchievementUnlock> = obj
        .iter()
        .filter(|(_, e)| truthy(e.get("earned")))
        .map(|(k, e)| {
            let t = number(e.get("earned_time"))
                .map(|t| t as i64)
                // gbe_fork writes UINT32_MAX / 0 for "unknown"
                .filter(|t| *t > 0 && *t < u32::MAX as i64)
                .unwrap_or(unknown_time);
            AchievementUnlock {
                key: k.clone(),
                unlocked_at: t,
            }
        })
        .collect();
    out.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(out)
}

/// Add `unlocks` to a progress file (creating it when `existing` is `None`). Only adds: a
/// local unlock is never removed or moved later, and unknown fields are kept. Returns the
/// new contents, or `None` when nothing changed. `defined` limits writes to keys the
/// emulator knows (it ignores the rest anyway).
pub fn merge_progress(
    existing: Option<&[u8]>,
    unlocks: &[AchievementUnlock],
    defined: Option<&[AchievementDef]>,
) -> Result<Option<Vec<u8>>, String> {
    let mut obj: Map<String, Value> = match existing {
        Some(b) if !strip_bom(b).iter().all(u8::is_ascii_whitespace) => {
            match serde_json::from_slice::<Value>(strip_bom(b))
                .map_err(|e| format!("progress file: {e}"))?
            {
                Value::Object(m) => m,
                _ => return Err("progress file: expected an object".into()),
            }
        }
        _ => Map::new(),
    };
    let mut changed = false;
    for u in unlocks {
        if let Some(defs) = defined {
            if !defs.iter().any(|d| d.key == u.key) {
                continue;
            }
        }
        let entry = obj
            .entry(u.key.clone())
            .or_insert_with(|| Value::Object(Map::new()));
        let Value::Object(e) = entry else {
            continue;
        };
        if truthy(e.get("earned")) {
            continue;
        }
        e.insert("earned".into(), Value::Bool(true));
        let t = u.unlocked_at.clamp(0, u32::MAX as i64 - 1);
        e.insert("earned_time".into(), Value::from(t));
        changed = true;
    }
    if !changed {
        return Ok(None);
    }
    serde_json::to_vec_pretty(&Value::Object(obj))
        .map(Some)
        .map_err(|e| e.to_string())
}

/// `[section] key=value` lookup in a small INI file (case-insensitive section and key).
pub fn ini_value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut in_section = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.starts_with(';') || line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            in_section = name.trim().eq_ignore_ascii_case(section);
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim().eq_ignore_ascii_case(key) {
                let v = v.trim();
                return (!v.is_empty()).then(|| v.to_string());
            }
        }
    }
    None
}

/// Save settings from `steam_settings/configs.user.ini` (gbe_fork).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SaveConfig {
    /// `[user::saves] local_save_path`: absolute, or relative to the library directory.
    pub local_save_path: Option<String>,
    /// `[user::saves] saves_folder_name` (default `GSE Saves`).
    pub saves_folder_name: Option<String>,
}

pub fn parse_save_config(configs_user_ini: &str) -> SaveConfig {
    SaveConfig {
        local_save_path: ini_value(configs_user_ini, "user::saves", "local_save_path"),
        saves_folder_name: ini_value(configs_user_ini, "user::saves", "saves_folder_name"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definitions_with_localized_text_and_icons() {
        let json = br#"[
          {"name":"ACH_A","displayName":"First","description":"Do it","hidden":"0",
           "icon":"images/a.jpg","icongray":"images/a_gray.jpg"},
          {"name":"ACH_B","displayName":{"english":"Second","german":"Zweite"},
           "description":{"german":"x"},"hidden":1,"icon":"https://cdn/x.jpg"},
          {"displayName":"no name"},
          {"name":"ACH_A","displayName":"dup"},
          {"name":"ACH_C","icon":"../escape.jpg"}
        ]"#;
        let d = parse_definitions(json, "bin/steam_settings").unwrap();
        assert_eq!(d.len(), 3);
        assert_eq!(d[0].name, "First");
        assert!(!d[0].hidden);
        assert_eq!(
            d[0].icon.as_deref(),
            Some("bin/steam_settings/images/a.jpg")
        );
        assert_eq!(
            d[0].icon_locked.as_deref(),
            Some("bin/steam_settings/images/a_gray.jpg")
        );
        assert_eq!(d[1].name, "Second");
        assert_eq!(d[1].description, "x");
        assert!(d[1].hidden);
        assert_eq!(d[1].icon.as_deref(), Some("https://cdn/x.jpg"));
        assert_eq!(d[2].name, "C");
        assert_eq!(d[2].icon, None);
        assert!(parse_definitions(b"{}", "").is_err());
    }

    #[test]
    fn stat_definitions_both_formats() {
        let json = br#"[{"name":"kills","type":"int","default":"0"},{"name":"acc","type":"float","default":"0.5"}]"#;
        let s = parse_stat_definitions(json);
        assert_eq!(s.len(), 2);
        assert_eq!(s[1].kind, StatKind::Float);
        assert_eq!(s[1].default, 0.5);
        let txt = b"kills=int=0\n# comment\nrate=avgrate=1\n";
        let s = parse_stat_definitions(txt);
        assert_eq!(s.len(), 2);
        assert_eq!(s[1].kind, StatKind::AvgRate);
    }

    #[test]
    fn progress_parse_and_merge() {
        let file = br#"{"ACH_A":{"earned":true,"earned_time":1700000000},
                        "ACH_B":{"earned":false,"earned_time":0,"progress":3},
                        "ACH_C":{"earned":true,"earned_time":0}}"#;
        let p = parse_progress(file, 42).unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].unlocked_at, 1700000000);
        assert_eq!(p[1].unlocked_at, 42);

        let add = vec![
            AchievementUnlock {
                key: "ACH_A".into(),
                unlocked_at: 5,
            },
            AchievementUnlock {
                key: "ACH_B".into(),
                unlocked_at: 1800000000,
            },
        ];
        let out = merge_progress(Some(file), &add, None).unwrap().unwrap();
        let v: Value = serde_json::from_slice(&out).unwrap();
        // existing unlock untouched
        assert_eq!(v["ACH_A"]["earned_time"], 1700000000);
        // newly earned, unknown fields kept
        assert_eq!(v["ACH_B"]["earned"], true);
        assert_eq!(v["ACH_B"]["earned_time"], 1800000000);
        assert_eq!(v["ACH_B"]["progress"], 3);
        // nothing new -> None
        assert!(merge_progress(Some(&out), &add, None).unwrap().is_none());
    }

    #[test]
    fn merge_into_missing_file_respects_definitions() {
        let defs = parse_definitions(br#"[{"name":"A"}]"#, "steam_settings").unwrap();
        let add = vec![
            AchievementUnlock {
                key: "A".into(),
                unlocked_at: 10,
            },
            AchievementUnlock {
                key: "UNKNOWN".into(),
                unlocked_at: 10,
            },
        ];
        let out = merge_progress(None, &add, Some(&defs)).unwrap().unwrap();
        let v: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["A"]["earned"], true);
        assert!(v.get("UNKNOWN").is_none());
        assert!(merge_progress(Some(b"  "), &[], None).unwrap().is_none());
    }

    #[test]
    fn save_config_from_ini() {
        let ini = "[user::general]\naccount_name=x\n\n[user::saves]\n# c\nlocal_save_path=./saves \nsaves_folder_name=\n";
        let c = parse_save_config(ini);
        assert_eq!(c.local_save_path.as_deref(), Some("./saves"));
        assert_eq!(c.saves_folder_name, None);
    }
}
