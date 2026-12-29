//! Locate and auto-install `umu-launcher` (`umu-run`) on Linux.
//!
//! When `cfg.umu_run` is left at its default (`"umu-run"`) and no copy is found in `PATH`,
//! Plume downloads the official self-contained Python zipapp from GitHub Releases into
//! `<data_dir>/bin/umu-run`. Custom `umu_run` overrides are never overwritten or replaced.

use std::io::Read;
use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::error::{Error, Result};
use crate::launch;

pub(crate) const DEFAULT_CMD: &str = "umu-run";
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const RELEASES_API: &str =
    "https://api.github.com/repos/Open-Wine-Components/umu-launcher/releases/latest";
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const USER_AGENT: &str = concat!("plume-client/", env!("CARGO_PKG_VERSION"));

#[cfg(target_os = "linux")]
static INSTALL_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Debug, Deserialize)]
struct Release {
    #[allow(dead_code)]
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct Asset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn other(e: impl std::fmt::Display) -> Error {
    Error::Other(format!("umu-launcher: {e}"))
}

/// Where Plume installs its managed `umu-run` zipapp when none is on `PATH`.
pub fn managed_path(cfg: &Config) -> PathBuf {
    cfg.data_dir.join("bin").join(DEFAULT_CMD)
}

/// Resolve an already-installed `umu-run` executable without hitting the network.
///
/// Prefers `cfg.umu_run` (on `PATH` or as an explicit path); falls back to the managed copy
/// under `<data_dir>/bin/umu-run` only when `cfg.umu_run` is still the default `"umu-run"`.
pub fn resolve(cfg: &Config) -> Option<String> {
    resolve_with(cfg, launch::program_exists)
}

fn resolve_with(cfg: &Config, has_program: impl Fn(&str) -> bool) -> Option<String> {
    if has_program(&cfg.umu_run) {
        return Some(cfg.umu_run.clone());
    }
    if cfg.umu_run == DEFAULT_CMD {
        let p = managed_path(cfg);
        if p.is_file() {
            return Some(p.to_string_lossy().into_owned());
        }
    }
    None
}

/// Whether `umu`'s downloaded Steam Linux Runtime (`~/.local/share/umu/steamrt*`) exists.
#[cfg(target_os = "linux")]
pub fn runtime_ready() -> bool {
    let Some(data) = dirs::data_dir() else {
        return false;
    };
    let Ok(entries) = std::fs::read_dir(data.join("umu")) else {
        return false;
    };
    entries.flatten().any(|e| {
        e.path().is_dir()
            && e.file_name()
                .to_str()
                .is_some_and(|n| n.starts_with("steamrt"))
    })
}

/// Whether `prefix` has already been initialized by Wine/Proton.
pub fn prefix_ready(prefix: &Path) -> bool {
    prefix.join("drive_c").is_dir()
}

/// Status message to show before spawning `umu-run` on a first-time setup, or `None` when
/// both the runtime and game prefix already exist.
#[cfg(target_os = "linux")]
pub fn first_run_message(prefix: &Path) -> Option<&'static str> {
    if !runtime_ready() {
        Some("Setting up Proton runtime (first launch may take a couple of minutes)...")
    } else if !prefix_ready(prefix) {
        Some("Preparing game prefix (first launch may take ~30s)...")
    } else {
        None
    }
}

#[cfg(not(target_os = "linux"))]
pub fn first_run_message(prefix: &Path) -> Option<&'static str> {
    if !prefix_ready(prefix) {
        Some("Preparing game prefix (first launch may take ~30s)...")
    } else {
        None
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn find_zipapp_asset(release: &Release) -> Option<&Asset> {
    release
        .assets
        .iter()
        .find(|a| a.name.starts_with("umu-launcher-") && a.name.ends_with("-zipapp.tar"))
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn verify_sha256(bytes: &[u8], digest: Option<&str>) -> Result<()> {
    let Some(raw) = digest else {
        return Ok(());
    };
    let expected = raw.strip_prefix("sha256:").unwrap_or(raw).trim();
    if expected.is_empty() {
        return Ok(());
    }
    let actual = hex::encode(Sha256::digest(bytes));
    if !actual.eq_ignore_ascii_case(expected) {
        return Err(other(format!(
            "checksum mismatch (expected {expected}, got {actual})"
        )));
    }
    Ok(())
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn extract_zipapp(tar_bytes: &[u8]) -> Result<Vec<u8>> {
    let mut archive = tar::Archive::new(std::io::Cursor::new(tar_bytes));
    let entries = archive.entries().map_err(other)?;
    for entry in entries {
        let mut entry = entry.map_err(other)?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let is_umu = {
            let path = entry.path().map_err(other)?;
            path.file_name().and_then(|n| n.to_str()) == Some(DEFAULT_CMD)
        };
        if !is_umu {
            continue;
        }
        let mut data = Vec::new();
        entry.read_to_end(&mut data).map_err(other)?;
        if !data.starts_with(b"#!") {
            return Err(other(
                "downloaded umu-run is not an executable script/zipapp",
            ));
        }
        return Ok(data);
    }
    Err(other("umu-run was not found in the downloaded archive"))
}

/// Ensure a runnable `umu-run` is available and return its program string.
///
/// On Linux, when `cfg.umu_run` is `"umu-run"` and none is found on `PATH` or in
/// `<data_dir>/bin/umu-run`, downloads the latest official zipapp from GitHub Releases.
#[cfg(target_os = "linux")]
pub async fn ensure(
    http: &reqwest::Client,
    cfg: &Config,
    on_status: impl Fn(&str),
) -> Result<String> {
    if let Some(found) = resolve(cfg) {
        return Ok(found);
    }
    if cfg.umu_run != DEFAULT_CMD {
        return Err(Error::UmuMissing(cfg.umu_run.clone()));
    }
    let _guard = INSTALL_LOCK.lock().await;
    // Another task may have finished installing while we waited on the lock.
    if let Some(found) = resolve(cfg) {
        return Ok(found);
    }
    if !launch::program_exists("python3") {
        return Err(other(
            "python3 is required to run umu-launcher; install python3 or set `umu_run` in config",
        ));
    }
    on_status("Downloading umu-launcher...");
    let dest = managed_path(cfg);
    let data = download_latest(http).await?;
    write_executable(&dest, &data)?;
    Ok(dest.to_string_lossy().into_owned())
}

#[cfg(not(target_os = "linux"))]
pub async fn ensure(
    _http: &reqwest::Client,
    cfg: &Config,
    _on_status: impl Fn(&str),
) -> Result<String> {
    resolve(cfg).ok_or_else(|| Error::UmuMissing(cfg.umu_run.clone()))
}

#[cfg(target_os = "linux")]
async fn download_latest(http: &reqwest::Client) -> Result<Vec<u8>> {
    let release: Release = http
        .get(RELEASES_API)
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(other)?
        .error_for_status()
        .map_err(other)?
        .json()
        .await
        .map_err(other)?;
    let asset =
        find_zipapp_asset(&release).ok_or_else(|| other("no zipapp asset in latest release"))?;
    let archive_bytes = http
        .get(&asset.browser_download_url)
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .timeout(Duration::from_secs(120))
        .send()
        .await
        .map_err(other)?
        .error_for_status()
        .map_err(other)?
        .bytes()
        .await
        .map_err(other)?;
    verify_sha256(&archive_bytes, asset.digest.as_deref())?;
    let bytes = archive_bytes.to_vec();
    tokio::task::spawn_blocking(move || extract_zipapp(&bytes))
        .await
        .map_err(other)?
}

#[cfg(target_os = "linux")]
fn write_executable(dest: &Path, data: &[u8]) -> Result<()> {
    let parent = dest
        .parent()
        .ok_or_else(|| other("managed umu-run path has no parent directory"))?;
    std::fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
    let tmp = parent.join(".umu-run.tmp");
    if let Err(e) = std::fs::write(&tmp, data) {
        let _ = std::fs::remove_file(&tmp);
        return Err(Error::io(&tmp, e));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let res = std::fs::metadata(&tmp).and_then(|md| {
            let mut perms = md.permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&tmp, perms)
        });
        if let Err(e) = res {
            let _ = std::fs::remove_file(&tmp);
            return Err(Error::io(&tmp, e));
        }
    }
    if let Err(e) = std::fs::rename(&tmp, dest) {
        let _ = std::fs::remove_file(&tmp);
        return Err(Error::io(dest, e));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tar_with(name: &str, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut b = tar::Builder::new(&mut out);
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            b.append_data(&mut header, name, data).unwrap();
            b.finish().unwrap();
        }
        out
    }

    #[test]
    fn picks_zipapp_asset() {
        let r = Release {
            tag_name: "1.4.4".into(),
            assets: vec![
                Asset {
                    name: "umu-launcher-1.4.4.fc44.x86_64.rpm".into(),
                    browser_download_url: "https://example.invalid/rpm".into(),
                    digest: None,
                },
                Asset {
                    name: "umu-launcher-1.4.4-zipapp.tar".into(),
                    browser_download_url: "https://example.invalid/zipapp".into(),
                    digest: Some("sha256:abcd".into()),
                },
            ],
        };
        let a = find_zipapp_asset(&r).unwrap();
        assert_eq!(a.name, "umu-launcher-1.4.4-zipapp.tar");
    }

    #[test]
    fn verifies_optional_sha256() {
        let data = b"hello";
        let good = hex::encode(Sha256::digest(data));
        assert!(verify_sha256(data, None).is_ok());
        assert!(verify_sha256(data, Some(&format!("sha256:{good}"))).is_ok());
        assert!(verify_sha256(data, Some(&good.to_ascii_uppercase())).is_ok());
        assert!(verify_sha256(data, Some("sha256:0000")).is_err());
    }

    #[test]
    fn extracts_zipapp_and_validates_shebang() {
        let ok = tar_with("umu/umu-run", b"#!/usr/bin/env python3\nZIP");
        assert_eq!(extract_zipapp(&ok).unwrap(), b"#!/usr/bin/env python3\nZIP");
        let bad = tar_with("umu/umu-run", b"not-a-script");
        assert!(extract_zipapp(&bad).is_err());
        let missing = tar_with("umu/other", b"#!/bin/sh\n");
        assert!(extract_zipapp(&missing).is_err());
    }

    #[test]
    fn resolve_checks_managed_copy_only_for_default() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config {
            data_dir: dir.path().to_path_buf(),
            umu_run: DEFAULT_CMD.into(),
            ..Config::default()
        };
        let managed = managed_path(&cfg);
        std::fs::create_dir_all(managed.parent().unwrap()).unwrap();
        std::fs::write(&managed, b"#!/usr/bin/env python3\n").unwrap();
        // PATH copy wins when present.
        assert_eq!(resolve_with(&cfg, |_| true), Some(DEFAULT_CMD.into()));
        // Managed copy is used when absent from PATH.
        assert_eq!(
            resolve_with(&cfg, |_| false),
            Some(managed.to_string_lossy().into_owned())
        );

        // Explicit custom override never falls back to the managed copy.
        cfg.umu_run = "/nonexistent/custom-umu-run".into();
        assert_eq!(resolve_with(&cfg, |_| false), None);
    }
}
