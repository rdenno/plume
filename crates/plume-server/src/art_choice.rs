//! Art a person picked for a game, for one kind (`cover`, `hero`, `logo`, `header`): an
//! offered image, an image URL or an uploaded file. Kept on the server, so every device shows
//! it, in `<data_dir>/art-chosen/<game>/`, apart from downloaded art (a metadata refetch
//! replaces that), and served before any other art of the game.
//!
//! `choices.json` there records each pick (the URL it came from, if any, and when), which
//! gives the art revision clients use to know their cached copy is stale.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use plume_core::api::{ArtOption, GameInfo, ART_KINDS};
use serde::{Deserialize, Serialize};

use crate::metadata::sniff_ext;
use crate::AppState;

const EXTS: [&str; 3] = ["png", "jpg", "webp"];
/// Largest uploaded image.
pub const MAX_UPLOAD: usize = 25 << 20;
/// Most options offered per kind.
const MAX_OPTIONS: usize = 30;
/// How long an offered image has to answer to count as reachable.
const PROBE_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Choice {
    /// Where the image came from; `None` for an uploaded file.
    url: Option<String>,
    at: i64,
}

type Choices = BTreeMap<String, Choice>;

/// Entry recording the last reset (only its time matters).
const RESET: &str = "last_reset";

/// A time (ms) later than every recorded one.
fn next_at(c: &Choices) -> i64 {
    let last = c.values().map(|c| c.at + 1).max().unwrap_or(0);
    chrono::Utc::now().timestamp_millis().max(last)
}

fn dir(state: &AppState, id: &str) -> PathBuf {
    state.config().chosen_art_dir().join(id)
}

fn read_choices(dir: &Path) -> Choices {
    std::fs::read(dir.join("choices.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn write_choices(dir: &Path, c: &Choices) -> anyhow::Result<()> {
    let tmp = dir.join("choices.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(c)?)?;
    std::fs::rename(tmp, dir.join("choices.json"))?;
    Ok(())
}

/// The picked image file of `kind`, if one was picked.
pub fn path(state: &AppState, id: &str, kind: &str) -> Option<PathBuf> {
    let d = dir(state, id);
    EXTS.iter()
        .map(|e| d.join(format!("{kind}.{e}")))
        .find(|p| p.is_file())
}

/// When the game's picks last changed, in milliseconds (0: never).
pub fn rev(state: &AppState, id: &str) -> i64 {
    read_choices(&dir(state, id))
        .values()
        .map(|c| c.at)
        .max()
        .unwrap_or(0)
}

fn check_kind(kind: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        ART_KINDS.contains(&kind),
        "unknown art kind '{kind}' (valid: {})",
        ART_KINDS.join(", ")
    );
    Ok(())
}

/// Use `bytes` (a PNG, JPEG or WebP image) as the game's art of `kind`.
pub fn set(
    state: &AppState,
    id: &str,
    kind: &str,
    bytes: &[u8],
    from: Option<String>,
) -> anyhow::Result<()> {
    check_kind(kind)?;
    anyhow::ensure!(!bytes.is_empty(), "the image is empty");
    anyhow::ensure!(bytes.len() <= MAX_UPLOAD, "the image is larger than 25 MiB");
    let ext = sniff_ext(bytes).ok_or_else(|| anyhow::anyhow!("not a PNG, JPEG or WebP image"))?;
    let d = dir(state, id);
    std::fs::create_dir_all(&d)?;
    for e in EXTS {
        let _ = std::fs::remove_file(d.join(format!("{kind}.{e}")));
    }
    let tmp = d.join(format!("{kind}.tmp"));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, d.join(format!("{kind}.{ext}")))?;
    let mut c = read_choices(&d);
    let at = next_at(&c);
    c.insert(kind.to_string(), Choice { url: from, at });
    write_choices(&d, &c)
}

/// Download the image at `url` and use it as the game's art of `kind`.
pub async fn set_url(state: &AppState, id: &str, kind: &str, url: &str) -> anyhow::Result<()> {
    check_kind(kind)?;
    let u = reqwest::Url::parse(url.trim()).map_err(|_| anyhow::anyhow!("not a valid URL"))?;
    anyhow::ensure!(
        matches!(u.scheme(), "http" | "https"),
        "only http and https image URLs work"
    );
    let (bytes, _) = state
        .providers()
        .download_image(u.as_str())
        .await
        .map_err(|e| anyhow::anyhow!("could not download the image: {e:#}"))?;
    set(state, id, kind, &bytes, Some(u.to_string()))
}

/// Go back to the art Plume picks itself for `kind`.
pub fn reset(state: &AppState, id: &str, kind: &str) -> anyhow::Result<()> {
    check_kind(kind)?;
    let d = dir(state, id);
    for e in EXTS {
        let _ = std::fs::remove_file(d.join(format!("{kind}.{e}")));
    }
    let mut c = read_choices(&d);
    if c.remove(kind).is_some() {
        // Keep the revision moving: clients must drop the picked image they cached.
        let at = next_at(&c);
        c.insert(RESET.into(), Choice { url: None, at });
        write_choices(&d, &c)?;
    }
    Ok(())
}

/// Images offered for the game's art of `kind`: from IGDB, Steam and GOG when the game is
/// known there, only those that answer. The picked one (if offered) is marked.
pub async fn options(
    state: &AppState,
    info: &GameInfo,
    kind: &str,
) -> anyhow::Result<Vec<ArtOption>> {
    check_kind(kind)?;
    let md = info.metadata.as_ref();
    let igdb = md.and_then(|m| m.igdb_id).or(info.meta.igdb_id);
    let steam = md.and_then(|m| m.steam_appid).or(info.meta.steam_appid);
    let title = md
        .map(|m| m.title.clone())
        .unwrap_or_else(|| info.title.clone());
    let p = state.providers();

    let igdb_fut = async {
        match igdb {
            Some(id) if p.has_igdb() => p.igdb_by_id(id).await.ok().flatten(),
            _ => None,
        }
    };
    let steam_fut = async {
        match steam {
            Some(id) => p.steam_details(id).await.ok().flatten(),
            None => None,
        }
    };
    let gog_fut = async {
        match state.discover() {
            Some(d) => d.gog_item(&title).await,
            None => None,
        }
    };
    let (igdb_found, steam_found, gog_item) = futures::join!(igdb_fut, steam_fut, gog_fut);

    let mut urls: Vec<String> = Vec::new();
    if let Some(f) = &igdb_found {
        // IGDB has covers and artworks; artworks serve as wide images of every kind but logos.
        match kind {
            "cover" => urls.extend(f.art.cover.iter().cloned()),
            "hero" | "header" => urls.extend(f.art.hero.iter().cloned()),
            _ => {}
        }
    }
    if let Some(appid) = steam {
        urls.extend(steam_assets(&p.steam_art(appid), appid, kind));
    }
    if let Some(f) = &steam_found {
        if matches!(kind, "hero" | "header") {
            urls.extend(f.art.screenshots.iter().take(4).cloned());
        }
    }
    if let Some(g) = &gog_item {
        urls.extend(match kind {
            "cover" => g.cover_url.clone(),
            "hero" => g.hero_url.clone(),
            "header" => g.header_url.clone(),
            _ => None,
        });
    }
    let mut seen = HashSet::new();
    urls.retain(|u| seen.insert(u.clone()));
    urls.truncate(MAX_OPTIONS);

    let http = state.http();
    let checks = urls
        .iter()
        .map(|u| async move { reachable(http, u).await.then(|| u.clone()) });
    let ok: Vec<String> = futures::future::join_all(checks)
        .await
        .into_iter()
        .flatten()
        .collect();
    let chosen = read_choices(&dir(state, &info.id))
        .get(kind)
        .and_then(|c| c.url.clone());
    Ok(ok
        .into_iter()
        .map(|url| ArtOption {
            chosen: chosen.as_deref() == Some(url.as_str()),
            url,
        })
        .collect())
}

/// Steam's standard store assets of a kind (the CDN serves only those the game has).
fn steam_assets(base: &crate::metadata::ArtUrls, appid: u64, kind: &str) -> Vec<String> {
    let first = base.kind(kind).first().cloned();
    let Some(first) = first else {
        return Vec::new();
    };
    let root = first
        .rsplit_once('/')
        .map(|(r, _)| r.to_string())
        .unwrap_or_default();
    debug_assert!(root.ends_with(&appid.to_string()));
    let names: &[&str] = match kind {
        "cover" => &["library_600x900_2x.jpg", "library_600x900.jpg"],
        "hero" => &["library_hero_2x.jpg", "library_hero.jpg", "page_bg_raw.jpg"],
        "logo" => &["logo_2x.png", "logo.png"],
        "header" => &["header.jpg", "capsule_616x353.jpg"],
        _ => &[],
    };
    names.iter().map(|n| format!("{root}/{n}")).collect()
}

/// The URL answers with an image.
async fn reachable(http: &reqwest::Client, url: &str) -> bool {
    match http.get(url).timeout(PROBE_TIMEOUT).send().await {
        Ok(r) if r.status().is_success() => r
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_none_or(|t| t.starts_with("image/") || t.starts_with("application/octet-stream")),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_assets_per_kind() {
        let base = crate::metadata::ArtUrls {
            cover: vec![
                "https://cdn/store_item_assets/steam/apps/42/library_600x900_2x.jpg".into(),
            ],
            hero: vec!["https://cdn/store_item_assets/steam/apps/42/library_hero.jpg".into()],
            logo: vec!["https://cdn/store_item_assets/steam/apps/42/logo.png".into()],
            header: vec!["https://cdn/store_item_assets/steam/apps/42/header.jpg".into()],
            screenshots: vec![],
        };
        let c = steam_assets(&base, 42, "cover");
        assert_eq!(
            c[1],
            "https://cdn/store_item_assets/steam/apps/42/library_600x900.jpg"
        );
        assert_eq!(steam_assets(&base, 42, "logo").len(), 2);
        assert!(steam_assets(&base, 42, "nope").is_empty());
    }
}
