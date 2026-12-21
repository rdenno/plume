//! Steam's public, keyless achievement data:
//! `ISteamUserStats/GetGlobalAchievementPercentagesForApp/v2/?gameid=<appid>`.
//!
//! It lists every achievement's API name and the share of players who unlocked it. Plume
//! uses it for Steam-style rarity, and, when nothing better exists, as a guessed schema
//! (names only) for GOG Galaxy builds.

use serde_json::Value;

use super::{prettify_key, AchievementDef, AchievementSchema, SchemaOrigin};

/// `(api name, percent)` pairs from a `GetGlobalAchievementPercentagesForApp` response.
/// Accepts `percent` as a number or a string (Valve has served both).
pub fn parse_global_percentages(bytes: &[u8]) -> Result<Vec<(String, f32)>, String> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let list = v
        .get("achievementpercentages")
        .and_then(|a| a.get("achievements"))
        .and_then(Value::as_array)
        .ok_or_else(|| "no achievementpercentages.achievements".to_string())?;
    Ok(list
        .iter()
        .filter_map(|a| {
            let name = a.get("name")?.as_str()?.to_string();
            let pct = match a.get("percent")? {
                Value::Number(n) => n.as_f64()?,
                Value::String(s) => s.trim().parse().ok()?,
                _ => return None,
            };
            Some((name, pct as f32))
        })
        .collect())
}

/// A names-only schema from the percentages list ([`SchemaOrigin::Steam`]).
pub fn guessed_schema(percentages: &[(String, f32)]) -> AchievementSchema {
    AchievementSchema {
        origin: SchemaOrigin::Steam,
        achievements: percentages
            .iter()
            .map(|(k, p)| AchievementDef {
                key: k.clone(),
                name: prettify_key(k),
                description: String::new(),
                hidden: false,
                icon: None,
                icon_locked: None,
                global_percent: Some(*p),
            })
            .collect(),
        stats: Vec::new(),
    }
}

/// Fill `global_percent` of `schema` from the percentages list (by API name).
pub fn apply_percentages(schema: &mut AchievementSchema, percentages: &[(String, f32)]) {
    for a in &mut schema.achievements {
        if let Some((_, p)) = percentages.iter().find(|(k, _)| *k == a.key) {
            a.global_percent = Some(*p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_numbers_and_strings() {
        let body = br#"{"achievementpercentages":{"achievements":[
            {"name":"ACH_WIN_ONE_GAME","percent":65.5},
            {"name":"ACH_HARD","percent":"3.1"},
            {"name":"BROKEN"}]}}"#;
        let p = parse_global_percentages(body).unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(p[1], ("ACH_HARD".to_string(), 3.1));
        let s = guessed_schema(&p);
        assert_eq!(s.origin, SchemaOrigin::Steam);
        assert_eq!(s.achievements[0].name, "Win One Game");
        assert!(parse_global_percentages(b"{}").is_err());
    }

    #[test]
    fn applies_percentages_by_key() {
        let mut s = guessed_schema(&[("A".into(), 1.0)]);
        s.achievements[0].global_percent = None;
        apply_percentages(&mut s, &[("A".into(), 12.5), ("B".into(), 2.0)]);
        assert_eq!(s.achievements[0].global_percent, Some(12.5));
    }
}
