//! The Galaxy SDK inside a game loads GOG's "GalaxyPeer" library from the directory the
//! communication service names. Plume downloads it from GOG's public component CDN (no
//! account involved), checks every file's SHA-256 and re-checks for updates once a day.

use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

pub(crate) const COMPONENT_BASE: &str = "https://cfg.gog.com/desktop-galaxy-peer/7/master";
const RECHECK_SECS: i64 = 24 * 3600;

/// Peer build for the game's OS (`windows` covers Proton too).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PeerPlatform {
    Windows,
    Mac,
}

impl PeerPlatform {
    fn as_str(self) -> &'static str {
        match self {
            PeerPlatform::Windows => "windows",
            PeerPlatform::Mac => "osx",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    #[serde(rename = "baseURI")]
    base_uri: String,
    files: Vec<ManifestFile>,
    #[serde(default)]
    force_update: bool,
    #[serde(default)]
    version: String,
}

#[derive(Debug, Deserialize)]
struct ManifestFile {
    path: String,
    resource: String,
    #[serde(default)]
    sha256: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Local {
    version: String,
    checked_at: i64,
}

fn safe_rel(p: &str) -> Option<PathBuf> {
    let p = p.replace('\\', "/");
    let path = PathBuf::from(p.trim_start_matches('/'));
    path.components()
        .all(|c| matches!(c, Component::Normal(_)))
        .then_some(path)
        .filter(|p| p.components().next().is_some())
}

fn other(e: impl std::fmt::Display) -> Error {
    Error::Other(format!("Galaxy peer: {e}"))
}

/// The single entry of a component resource zip.
fn unzip_single(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(other)?;
    let mut entry = zip.by_index(0).map_err(other)?;
    let mut out = Vec::with_capacity(entry.size() as usize);
    entry.read_to_end(&mut out).map_err(other)?;
    Ok(out)
}

/// Make sure the peer for `platform` is under `dir` (`<dir>/peer/...`). Returns `Ok(true)` when
/// a usable copy is present. A failed update keeps an older copy usable.
pub(crate) async fn ensure(
    http: &reqwest::Client,
    base_url: &str,
    dir: &Path,
    platform: PeerPlatform,
) -> Result<bool> {
    let marker = dir.join(format!(".peer-{}.json", platform.as_str()));
    let local: Local = std::fs::read(&marker)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let have = !local.version.is_empty() && dir.join("peer").is_dir();
    let now = chrono::Utc::now().timestamp();
    if have && now - local.checked_at < RECHECK_SECS {
        return Ok(true);
    }
    match update(http, base_url, dir, platform, &local).await {
        Ok(version) => {
            let m = Local {
                version,
                checked_at: now,
            };
            std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
            let json = serde_json::to_vec(&m).map_err(other)?;
            std::fs::write(&marker, json).map_err(|e| Error::io(&marker, e))?;
            Ok(true)
        }
        Err(e) if have => {
            tracing::info!("keeping the current Galaxy peer: {e}");
            Ok(true)
        }
        Err(e) => Err(e),
    }
}

async fn update(
    http: &reqwest::Client,
    base_url: &str,
    dir: &Path,
    platform: PeerPlatform,
    local: &Local,
) -> Result<String> {
    let url = format!(
        "{}/files-{}.json",
        base_url.trim_end_matches('/'),
        platform.as_str()
    );
    let manifest: Manifest = http
        .get(&url)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(other)?
        .error_for_status()
        .map_err(other)?
        .json()
        .await
        .map_err(other)?;
    if local.version == manifest.version && !manifest.force_update && dir.join("peer").is_dir() {
        return Ok(manifest.version);
    }
    // Download into a staging directory, then swap, so a half-done update never runs.
    let staging = dir.join(".peer-staging");
    let _ = std::fs::remove_dir_all(&staging);
    for f in &manifest.files {
        let Some(rel) = safe_rel(&f.path) else {
            return Err(other(format!("unsafe path {:?}", f.path)));
        };
        if !rel.starts_with("peer") {
            continue;
        }
        let res_url = format!("{}/{}", manifest.base_uri.trim_end_matches('/'), f.resource);
        let bytes = http
            .get(&res_url)
            .timeout(Duration::from_secs(300))
            .send()
            .await
            .map_err(other)?
            .error_for_status()
            .map_err(other)?
            .bytes()
            .await
            .map_err(other)?;
        let data = unzip_single(&bytes)?;
        if !f.sha256.is_empty()
            && !hex::encode(Sha256::digest(&data)).eq_ignore_ascii_case(&f.sha256)
        {
            return Err(other(format!("checksum mismatch for {}", f.path)));
        }
        let dest = staging.join(&rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
        }
        std::fs::write(&dest, data).map_err(|e| Error::io(&dest, e))?;
    }
    let src = staging.join("peer");
    if !src.is_dir() {
        return Err(other("the component manifest lists no peer files"));
    }
    let dst = dir.join("peer");
    let _ = std::fs::remove_dir_all(&dst);
    std::fs::rename(&src, &dst).map_err(|e| Error::io(&dst, e))?;
    let _ = std::fs::remove_dir_all(&staging);
    Ok(manifest.version)
}

/// The directory to hand to the SDK: `peer/msvc-<version>` for MSVC builds when present
/// (the layout GOG ships), else `peer/msvc-18` like Galaxy's own fallback, else `peer`.
pub(crate) fn location(dir: &Path, msvc_version: Option<&str>) -> PathBuf {
    let peer = dir.join("peer");
    let candidates = msvc_version
        .filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '.'))
        .map(|v| peer.join(format!("msvc-{v}")))
        .into_iter()
        .chain([peer.join("msvc-18")]);
    for c in candidates {
        if c.is_dir() {
            return c;
        }
    }
    peer
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_one(name: &str, data: &[u8]) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            z.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(data).unwrap();
            z.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn rejects_unsafe_paths() {
        assert!(safe_rel("peer/msvc-14/GalaxyPeer.dll").is_some());
        assert!(safe_rel("../x").is_none());
        assert!(safe_rel("/").is_none());
        assert!(safe_rel("peer/../../x").is_none());
    }

    #[test]
    fn picks_the_msvc_directory() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("peer/msvc-14")).unwrap();
        assert_eq!(
            location(t.path(), Some("14")),
            t.path().join("peer/msvc-14")
        );
        assert_eq!(location(t.path(), Some("19")), t.path().join("peer"));
        assert_eq!(location(t.path(), Some("../x")), t.path().join("peer"));
    }

    #[tokio::test]
    async fn downloads_verifies_and_caches() {
        use axum::routing::get;
        let dll = b"MZ fake peer".to_vec();
        let sha = hex::encode(Sha256::digest(&dll));
        let zipped = zip_one("GalaxyPeer.dll", &dll);
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let h = hits.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let manifest = serde_json::json!({
            "baseURI": format!("{base}/res"),
            "files": [
                {"path": "peer/msvc-14/GalaxyPeer.dll", "resource": "abc", "sha256": sha,
                 "hash": "", "size": dll.len()},
                {"path": "overlay/x.dll", "resource": "skip", "sha256": "", "hash": "", "size": 1}
            ],
            "forceUpdate": false, "version": "1.2.3", "symlinks": []
        });
        let app = axum::Router::new()
            .route(
                "/files-windows.json",
                get(move || {
                    h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let m = manifest.clone();
                    async move { axum::Json(m) }
                }),
            )
            .route("/res/abc", get(move || async move { zipped.clone() }));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let t = tempfile::tempdir().unwrap();
        let http = reqwest::Client::new();
        assert!(ensure(&http, &base, t.path(), PeerPlatform::Windows)
            .await
            .unwrap());
        assert_eq!(
            std::fs::read(t.path().join("peer/msvc-14/GalaxyPeer.dll")).unwrap(),
            dll
        );
        assert!(!t.path().join("overlay").exists());
        // Second call within a day does not touch the network.
        assert!(ensure(&http, &base, t.path(), PeerPlatform::Windows)
            .await
            .unwrap());
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        // Unreachable CDN without a copy is an error.
        let t2 = tempfile::tempdir().unwrap();
        assert!(ensure(
            &http,
            "http://127.0.0.1:9",
            t2.path(),
            PeerPlatform::Windows
        )
        .await
        .is_err());
    }
}
