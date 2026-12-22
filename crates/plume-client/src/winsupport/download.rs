//! Resumable downloads that are only accepted when size and SHA-256 match the pin.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures::StreamExt;
use reqwest::{header, StatusCode};
use sha2::{Digest, Sha256};

use super::at;
use crate::error::{Error, Result};

/// A connection that sends nothing for this long has stalled; the next attempt resumes it.
const STALL: Duration = Duration::from_secs(60);

pub struct Request<'a> {
    pub url: &'a str,
    pub size: u64,
    pub sha256: &'a str,
    /// Where the verified file ends up. Partial data lives next to it in `<name>.part`.
    pub dest: &'a Path,
}

fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

/// Bytes of `dest` that are already on disk (complete or partial).
pub fn downloaded_bytes(dest: &Path) -> u64 {
    fs::metadata(dest)
        .or_else(|_| fs::metadata(part_path(dest)))
        .map(|m| m.len())
        .unwrap_or(0)
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path).map_err(at(path))?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf).map_err(at(path))?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hex::encode(hash.finalize()))
}

fn matches(path: &Path, request: &Request) -> Result<bool> {
    let len = fs::metadata(path).map_err(at(path))?.len();
    Ok(len == request.size && sha256_file(path)? == request.sha256)
}

fn cancelled() -> Error {
    Error::WindowsSupport("Cancelled. What was downloaded is kept and resumes next time.".into())
}

/// Downloads `request` unless a verified copy is already there. `progress` gets the number of
/// bytes on disk.
pub async fn fetch(
    client: &reqwest::Client,
    request: &Request<'_>,
    cancel: &AtomicBool,
    progress: &(dyn Fn(u64) + Send + Sync),
) -> Result<()> {
    if request.dest.exists() {
        if matches(request.dest, request)? {
            progress(request.size);
            return Ok(());
        }
        fs::remove_file(request.dest).map_err(at(request.dest))?;
    }
    if let Some(dir) = request.dest.parent() {
        fs::create_dir_all(dir).map_err(at(dir))?;
    }
    let part = part_path(request.dest);
    let mut have = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if have > request.size {
        fs::remove_file(&part).map_err(at(&part))?;
        have = 0;
    }

    if have < request.size {
        let mut get = client.get(request.url);
        if have > 0 {
            get = get.header(header::RANGE, format!("bytes={have}-"));
        }
        let response = tokio::time::timeout(STALL, get.send())
            .await
            .map_err(|_| Error::WindowsSupport("The download server did not answer.".into()))?
            .map_err(|e| Error::WindowsSupport(format!("Download failed: {e}")))?;
        let append = match response.status() {
            StatusCode::PARTIAL_CONTENT => {
                let expected = format!("bytes {have}-");
                let range = response
                    .headers()
                    .get(header::CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok());
                if !range.is_some_and(|r| r.starts_with(&expected)) {
                    return Err(Error::WindowsSupport(
                        "The server resumed the download at the wrong place. Try again.".into(),
                    ));
                }
                true
            }
            // The server ignored the range: start over.
            StatusCode::OK => {
                have = 0;
                false
            }
            status => {
                return Err(Error::WindowsSupport(format!(
                    "The download server answered {status} for {}",
                    request.url
                )))
            }
        };
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .append(append)
            .truncate(!append)
            .open(&part)
            .map_err(at(&part))?;
        progress(have);
        let mut stream = response.bytes_stream();
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(cancelled());
            }
            let chunk = tokio::time::timeout(STALL, stream.next())
                .await
                .map_err(|_| {
                    Error::WindowsSupport("The download stalled. Try again to resume it.".into())
                })?;
            let Some(chunk) = chunk else { break };
            let chunk = chunk.map_err(|e| {
                Error::WindowsSupport(format!("Download interrupted: {e}. Try again to resume."))
            })?;
            have += chunk.len() as u64;
            if have > request.size {
                drop(file);
                let _ = fs::remove_file(&part);
                return Err(Error::WindowsSupport(
                    "The server sent more than the expected file, so it was thrown away.".into(),
                ));
            }
            file.write_all(&chunk).map_err(at(&part))?;
            progress(have);
        }
        file.sync_all().map_err(at(&part))?;
        if have < request.size {
            return Err(Error::WindowsSupport(
                "The download ended early. Try again to resume it.".into(),
            ));
        }
    }

    if !matches(&part, request)? {
        fs::remove_file(&part).map_err(at(&part))?;
        return Err(Error::WindowsSupport(format!(
            "{} does not match the checksum Plume expects, so it was deleted. The file at the \
             server may have changed; check for a Plume update.",
            request.url
        )));
    }
    fs::rename(&part, request.dest).map_err(at(request.dest))
}
