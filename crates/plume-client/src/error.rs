//! Error type shared by the whole client library.

use std::error::Error as StdError;
use std::path::PathBuf;

use plume_core::api::SaveRevision;

/// Everything that can go wrong in the client.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Invalid or unusable client configuration.
    #[error("configuration error: {0}")]
    Config(String),
    /// Filesystem error with the offending path.
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The server could not be reached (connection refused, DNS failure, timeout, 502/503/504).
    /// This is the error that triggers the "launch offline?" dialog.
    #[error("Plume server unreachable: {0}")]
    Unreachable(String),
    /// Any other transport-level failure (broken body stream, TLS error, ...).
    #[error("network error: {0}")]
    Http(String),
    /// 401: missing or wrong token.
    #[error("unauthorized: the server rejected the access token (run `plume login` again)")]
    Unauthorized,
    /// 404 for a game, revision, wishlist item or file.
    #[error("not found: {0}")]
    NotFound(String),
    /// 404 `no_saves`: the game has no cloud saves yet.
    #[error("no cloud saves exist for this game yet")]
    NoSaves,
    /// 409 on save upload: the server head moved. Carries the server's current head.
    #[error("save conflict: the cloud save changed since this device last synced")]
    Conflict { head: Option<Box<SaveRevision>> },
    /// Any other non-success API response.
    #[error("server error {status} ({code}): {message}")]
    Api {
        status: u16,
        code: String,
        message: String,
    },
    /// 409 `not_ready`: the server has not finished unpacking this game (`status` is
    /// `pending`, `unpacking`, `failed` or `unsupported`).
    #[error("game is not ready ({0}): {1}")]
    NotReady(String, String),
    /// Android: installing or testing Windows support failed.
    #[error("{0}")]
    WindowsSupport(String),
    /// The game is not installed on this device.
    #[error("game '{0}' is not installed (run `plume install {0}`)")]
    NotInstalled(String),
    /// Another install/verify/play/sync is already running for this game.
    #[error("game '{0}' is busy: another operation is already running")]
    Busy(String),
    /// The game declares no launch target usable on this platform.
    #[error("{0}")]
    NoLaunchTarget(String),
    /// `umu-run` (or the configured replacement) was not found.
    #[error("`{0}` was not found in PATH; install umu-launcher or set `umu_run` in the config")]
    UmuMissing(String),
    /// The game process could not be started.
    #[error("failed to launch game: {0}")]
    LaunchFailed(String),
    /// Error bubbled up from `plume-core` (hashing, bundles, unsafe paths, ...).
    #[error(transparent)]
    Core(#[from] plume_core::Error),
    /// Anything else with a human readable message.
    #[error("{0}")]
    Other(String),
}

impl Error {
    /// Build an [`Error::Io`].
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Error::Io {
            path: path.into(),
            source,
        }
    }

    /// True when the server could not be reached at all.
    pub fn is_unreachable(&self) -> bool {
        matches!(self, Error::Unreachable(_))
    }
}

/// Result alias used across the crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Render an error together with its `source()` chain (reqwest hides the cause otherwise).
pub(crate) fn error_chain(e: &dyn StdError) -> String {
    let mut s = e.to_string();
    let mut cur = e.source();
    while let Some(c) = cur {
        let t = c.to_string();
        if !s.contains(&t) {
            s.push_str(": ");
            s.push_str(&t);
        }
        cur = c.source();
    }
    s
}
