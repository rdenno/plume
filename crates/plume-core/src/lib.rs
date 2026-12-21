//! `plume-core` — code shared by the Plume server and client.
//!
//! * [`manifest`]: file manifests and SHA-256 hashing for game builds.
//! * [`bundle`]: deterministic `tar.zst` save bundles and content-addressed revision ids.
//! * [`sync`]: the pre-launch / post-exit save sync decision state machine.
//! * [`savepath`]: Ludusavi-style save path placeholder expansion (native + Wine prefixes).
//! * [`api`]: HTTP API DTOs shared by both sides.
//! * [`meta`]: the `plume.toml` per-game metadata format.
//! * [`playtime`]: play sessions and the Steam-style totals derived from them.
//! * [`achievements`]: achievement/stat model, merge rules, SDK detection, Goldberg files.

pub mod achievements;
pub mod api;
pub mod bundle;
pub mod error;
pub mod hash;
pub mod launch_detect;
pub mod manifest;
pub mod meta;
pub mod playtime;
pub mod savepath;
pub mod sync;

pub use error::{Error, Result};

/// Version of the HTTP API implemented by this crate.
pub const API_VERSION: &str = "v1";
