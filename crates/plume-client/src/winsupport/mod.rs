//! Windows support on Android: the runtime Plume downloads on request (Proton and FEXCore),
//! the Wine prefixes built from it, and the on-device self test.
//!
//! Nothing here ships inside the APK. Everything lives below `<data_dir>/windows`, which on
//! Android is the app's private storage; running programs from there needs the launcher to
//! target API 28 (see `docs/ANDROID.md`).
//!
//! This does not launch games yet: there is no display, Direct3D, audio or input.

mod components;
mod download;
mod prefix;
mod selftest;
mod unpack;

pub use components::{Archive, Component, COMPONENTS, FEXCORE, PROTON};
pub use prefix::{create_prefix, wine_env};
pub use selftest::{run_self_test, Report, Stage, StageState, PROBE_RESULT};

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

const MARKER: &str = ".plume-component.json";
/// Room left free beyond what an install or a test is expected to take.
const SPARE_SPACE: u64 = 200_000_000;

fn at(path: &Path) -> impl FnOnce(std::io::Error) -> Error + '_ {
    move |e| Error::io(path, e)
}

/// Written next to an unpacked component, after everything else.
#[derive(Debug, Serialize, Deserialize)]
struct Marker {
    version: String,
    sha256: String,
    /// Sizes of the component's key files as unpacked.
    files: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentState {
    Missing,
    /// Part of the download is on disk and will be resumed.
    Partial,
    Installed,
    /// An older version is installed than this Plume expects.
    Outdated,
    /// Installed, but files are missing or changed.
    Broken,
}

#[derive(Debug, Clone, Serialize)]
pub struct ComponentStatus {
    pub id: &'static str,
    pub name: &'static str,
    pub version: &'static str,
    pub installed_version: Option<String>,
    pub state: ComponentState,
    pub download_bytes: u64,
    /// How much of the download is already here.
    pub downloaded_bytes: u64,
    pub unpacked_bytes: u64,
    pub url: &'static str,
    pub sha256: &'static str,
    pub license: &'static str,
    pub source: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    /// This build can run the components (they are ARM64 only).
    pub supported: bool,
    pub installed: bool,
    pub update_available: bool,
    /// Anything of Windows support is on disk, so there is something to remove.
    pub present: bool,
    /// Still to download.
    pub download_bytes: u64,
    /// Free space an install needs.
    pub required_bytes: u64,
    pub free_bytes: Option<u64>,
    pub components: Vec<ComponentStatus>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Download,
    Unpack,
}

#[derive(Debug, Clone, Serialize)]
pub struct Progress {
    pub component: &'static str,
    pub name: &'static str,
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
}

#[derive(Debug, Clone)]
pub struct WindowsSupport {
    root: PathBuf,
    components: &'static [Component],
}

impl WindowsSupport {
    pub fn new(data_dir: &Path) -> Self {
        Self::with_components(data_dir, &COMPONENTS)
    }

    /// For tests: the same machinery over other pins.
    pub fn with_components(data_dir: &Path, components: &'static [Component]) -> Self {
        Self {
            root: data_dir.join("windows"),
            components,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Where a component is unpacked.
    pub fn component_dir(&self, id: &str) -> PathBuf {
        self.root.join("runtime").join(id)
    }

    fn download_path(&self, component: &Component) -> PathBuf {
        self.root.join("downloads").join(component.file_name())
    }

    /// The last self test report.
    pub fn report_path(&self) -> PathBuf {
        self.root.join("report.txt")
    }

    fn marker(&self, id: &str) -> Option<Marker> {
        let text = fs::read_to_string(self.component_dir(id).join(MARKER)).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn state_of(&self, component: &Component) -> (ComponentState, Option<String>) {
        let Some(marker) = self.marker(component.id) else {
            let partial = download::downloaded_bytes(&self.download_path(component)) > 0;
            let state = if partial {
                ComponentState::Partial
            } else {
                ComponentState::Missing
            };
            return (state, None);
        };
        let dir = self.component_dir(component.id);
        let intact = component.key_files.iter().all(|file| {
            let size = fs::metadata(dir.join(file)).map(|m| m.len()).ok();
            size.is_some() && size == marker.files.get(*file).copied()
        });
        let state = if marker.version != component.version || marker.sha256 != component.sha256 {
            ComponentState::Outdated
        } else if intact {
            ComponentState::Installed
        } else {
            ComponentState::Broken
        };
        (state, Some(marker.version))
    }

    fn free_bytes(&self) -> Option<u64> {
        let existing = self.root.ancestors().find(|p| p.exists())?;
        fs4::available_space(existing).ok()
    }

    pub fn status(&self) -> Status {
        let components: Vec<ComponentStatus> = self
            .components
            .iter()
            .map(|c| {
                let (state, installed_version) = self.state_of(c);
                let downloaded = if state == ComponentState::Installed {
                    0
                } else {
                    download::downloaded_bytes(&self.download_path(c)).min(c.size)
                };
                ComponentStatus {
                    id: c.id,
                    name: c.name,
                    version: c.version,
                    installed_version,
                    state,
                    download_bytes: c.size,
                    downloaded_bytes: downloaded,
                    unpacked_bytes: c.unpacked_size,
                    url: c.url,
                    sha256: c.sha256,
                    license: c.license,
                    source: c.source,
                }
            })
            .collect();
        let todo = || {
            components
                .iter()
                .filter(|c| c.state != ComponentState::Installed)
        };
        let download_bytes = todo()
            .map(|c| c.download_bytes - c.downloaded_bytes)
            .sum::<u64>();
        let unpacked: u64 = todo().map(|c| c.unpacked_bytes).sum();
        Status {
            supported: cfg!(target_arch = "aarch64"),
            installed: todo().next().is_none(),
            update_available: components
                .iter()
                .any(|c| c.state == ComponentState::Outdated),
            present: self.root.exists(),
            download_bytes,
            required_bytes: if unpacked == 0 {
                0
            } else {
                download_bytes + unpacked + SPARE_SPACE
            },
            free_bytes: self.free_bytes(),
            components,
        }
    }

    /// Downloads and unpacks every component that is not already installed at the pinned
    /// version. Safe to call again after a failure or cancel: downloads resume.
    pub async fn install(
        &self,
        cancel: std::sync::Arc<AtomicBool>,
        progress: std::sync::Arc<dyn Fn(Progress) + Send + Sync>,
    ) -> Result<()> {
        let status = self.status();
        if let Some(free) = status.free_bytes {
            if free < status.required_bytes {
                return Err(Error::WindowsSupport(format!(
                    "Not enough free space: Windows support needs {} MB and {} MB are free.",
                    status.required_bytes / 1_000_000,
                    free / 1_000_000
                )));
            }
        }
        fs::create_dir_all(&self.root).map_err(at(&self.root))?;
        let client = reqwest::Client::builder()
            .user_agent(concat!("plume/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| Error::WindowsSupport(e.to_string()))?;
        for component in self.components {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::WindowsSupport("Cancelled.".into()));
            }
            if self.state_of(component).0 == ComponentState::Installed {
                continue;
            }
            let archive = self.download_path(component);
            let report = |phase, done| {
                progress(Progress {
                    component: component.id,
                    name: component.name,
                    phase,
                    done,
                    total: component.size,
                })
            };
            let request = download::Request {
                url: component.url,
                size: component.size,
                sha256: component.sha256,
                dest: &archive,
            };
            download::fetch(&client, &request, &cancel, &|done| {
                report(Phase::Download, done)
            })
            .await?;

            let (this, cancel, progress) = (self.clone(), cancel.clone(), progress.clone());
            tokio::task::spawn_blocking(move || {
                this.unpack_component(component, &cancel, &|done| {
                    progress(Progress {
                        component: component.id,
                        name: component.name,
                        phase: Phase::Unpack,
                        done,
                        total: component.size,
                    })
                })
            })
            .await
            .map_err(|e| Error::WindowsSupport(format!("Unpacking stopped: {e}")))??;
        }
        Ok(())
    }

    fn unpack_component(
        &self,
        component: &Component,
        cancel: &AtomicBool,
        progress: &dyn Fn(u64),
    ) -> Result<()> {
        let archive = self.download_path(component);
        let dir = self.component_dir(component.id);
        let staging = self.component_dir(&format!("{}.new", component.id));
        remove_tree(&staging)?;
        unpack::unpack(
            &archive,
            component.archive,
            &staging,
            &unpack::without_junk,
            cancel,
            progress,
        )?;
        let mut files = BTreeMap::new();
        for file in component.key_files {
            let size = fs::metadata(staging.join(file)).map_err(|_| {
                Error::WindowsSupport(format!("{} does not contain {file}", component.name))
            })?;
            files.insert(file.to_string(), size.len());
        }
        let marker = Marker {
            version: component.version.into(),
            sha256: component.sha256.into(),
            files,
        };
        let text = serde_json::to_string_pretty(&marker)
            .map_err(|e| Error::WindowsSupport(e.to_string()))?;
        let marker_path = staging.join(MARKER);
        fs::write(&marker_path, text).map_err(at(&marker_path))?;
        remove_tree(&dir)?;
        fs::rename(&staging, &dir).map_err(at(&dir))?;
        fs::remove_file(&archive).map_err(at(&archive))
    }

    /// Removes the runtime, downloads, test prefix and report. Games and their saves are not
    /// kept here and are not touched.
    pub fn remove(&self) -> Result<()> {
        remove_tree(&self.root)
    }
}

/// `remove_dir_all` that accepts a missing directory. It removes links and never follows them,
/// which matters for a Wine prefix: its `z:` drive links to the whole filesystem.
fn remove_tree(path: &Path) -> Result<()> {
    match fs::remove_dir_all(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Error::io(path, e)),
        _ => Ok(()),
    }
}

#[cfg(all(test, unix))]
mod tests;
