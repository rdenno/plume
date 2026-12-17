//! The save sync decision state machine (design doc §4.3).
//!
//! The protocol is a Git-style fast-forward check without exposing Git concepts:
//! the client remembers `last_synced_rev` (the revision it last pulled or pushed) and
//! compares it with the current local revision and the server's head revision.

use serde::{Deserialize, Serialize};

use crate::bundle::EMPTY_REV;

/// What the server reported for the game's save head.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemoteState {
    /// The server could not be reached (or returned a transport error).
    Unreachable,
    /// The server has no saves for this game yet.
    NoSaves,
    /// The server's current head revision.
    Head { revision: String },
}

/// Inputs to [`decide`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncInput {
    /// Revision of the save files currently on disk ([`EMPTY_REV`] if there are none).
    pub local_rev: String,
    /// Revision last pulled from or pushed to the server, if this device ever synced.
    pub last_synced_rev: Option<String>,
    pub remote: RemoteState,
}

/// What to do before launching (or when syncing manually).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum SyncDecision {
    /// Server unreachable: ask "Launch offline?".
    OfflineWarning,
    /// Local and remote agree (or both empty). Just record the revision as synced.
    UpToDate { revision: String },
    /// Download and apply the remote revision.
    Pull { remote_rev: String },
    /// Upload local saves with `parent_rev` set to `parent`.
    Push {
        local_rev: String,
        parent: Option<String>,
    },
    /// Both sides changed since the last sync: ask the user Keep Local / Use Cloud.
    Conflict {
        local_rev: String,
        remote_rev: String,
    },
}

impl SyncDecision {
    pub fn is_conflict(&self) -> bool {
        matches!(self, SyncDecision::Conflict { .. })
    }
}

/// Decide what to do. See the table in the design document; additionally:
///
/// * A device that has never synced and has no local saves pulls (fresh install).
/// * A device that has never synced but has local saves that differ from the server is a
///   conflict (we cannot know which is newer) unless the server has no saves.
/// * An empty local save set is never pushed over a non-empty remote: it always pulls
///   (restoring saves), so a wiped prefix or a fresh install can never destroy progress.
pub fn decide(input: &SyncInput) -> SyncDecision {
    let local = input.local_rev.as_str();
    let last = input.last_synced_rev.as_deref();

    let remote = match &input.remote {
        RemoteState::Unreachable => return SyncDecision::OfflineWarning,
        RemoteState::NoSaves => {
            return if local == EMPTY_REV {
                SyncDecision::UpToDate {
                    revision: EMPTY_REV.to_string(),
                }
            } else {
                SyncDecision::Push {
                    local_rev: local.to_string(),
                    parent: None,
                }
            };
        }
        RemoteState::Head { revision } => revision.as_str(),
    };

    if local == remote {
        return SyncDecision::UpToDate {
            revision: local.to_string(),
        };
    }

    if local == EMPTY_REV {
        return SyncDecision::Pull {
            remote_rev: remote.to_string(),
        };
    }

    match last {
        None => SyncDecision::Conflict {
            local_rev: local.to_string(),
            remote_rev: remote.to_string(),
        },
        Some(last) => {
            let local_changed = local != last;
            let remote_changed = remote != last;
            match (local_changed, remote_changed) {
                (false, true) => SyncDecision::Pull {
                    remote_rev: remote.to_string(),
                },
                (true, false) => SyncDecision::Push {
                    local_rev: local.to_string(),
                    parent: Some(last.to_string()),
                },
                // (false,false) means local == remote == last, handled above.
                _ => SyncDecision::Conflict {
                    local_rev: local.to_string(),
                    remote_rev: remote.to_string(),
                },
            }
        }
    }
}

/// Post-exit: should we upload? Returns the parent revision to send if `new_rev` differs
/// from `last_synced_rev` and is not empty.
pub fn post_exit_upload(new_rev: &str, last_synced_rev: Option<&str>) -> Option<Option<String>> {
    if Some(new_rev) == last_synced_rev {
        return None;
    }
    if new_rev == EMPTY_REV {
        return None;
    }
    Some(last_synced_rev.map(str::to_string))
}

/// The user's answer to a conflict dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictChoice {
    KeepLocal,
    UseCloud,
    Cancel,
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aaaa";
    const B: &str = "bbbb";
    const C: &str = "cccc";

    fn d(local: &str, last: Option<&str>, remote: RemoteState) -> SyncDecision {
        decide(&SyncInput {
            local_rev: local.into(),
            last_synced_rev: last.map(Into::into),
            remote,
        })
    }
    fn head(r: &str) -> RemoteState {
        RemoteState::Head { revision: r.into() }
    }

    #[test]
    fn table() {
        assert_eq!(
            d(A, Some(A), RemoteState::Unreachable),
            SyncDecision::OfflineWarning
        );
        assert_eq!(
            d(A, Some(B), head(A)),
            SyncDecision::UpToDate { revision: A.into() }
        );
        assert_eq!(
            d(A, Some(A), head(B)),
            SyncDecision::Pull {
                remote_rev: B.into()
            }
        );
        assert_eq!(
            d(B, Some(A), head(A)),
            SyncDecision::Push {
                local_rev: B.into(),
                parent: Some(A.into())
            }
        );
        assert_eq!(
            d(B, Some(A), head(C)),
            SyncDecision::Conflict {
                local_rev: B.into(),
                remote_rev: C.into()
            }
        );
    }

    #[test]
    fn first_sync_cases() {
        assert_eq!(
            d(EMPTY_REV, None, head(A)),
            SyncDecision::Pull {
                remote_rev: A.into()
            }
        );
        assert!(d(B, None, head(A)).is_conflict());
        assert_eq!(
            d(B, None, RemoteState::NoSaves),
            SyncDecision::Push {
                local_rev: B.into(),
                parent: None
            }
        );
        assert_eq!(
            d(EMPTY_REV, None, RemoteState::NoSaves),
            SyncDecision::UpToDate {
                revision: EMPTY_REV.into()
            }
        );
    }

    #[test]
    fn deleted_local_saves_do_not_clobber_remote() {
        assert_eq!(
            d(EMPTY_REV, Some(A), head(A)),
            SyncDecision::Pull {
                remote_rev: A.into()
            }
        );
        assert_eq!(
            d(EMPTY_REV, Some(A), head(B)),
            SyncDecision::Pull {
                remote_rev: B.into()
            }
        );
    }

    #[test]
    fn post_exit() {
        assert_eq!(post_exit_upload(A, Some(A)), None);
        assert_eq!(post_exit_upload(B, Some(A)), Some(Some(A.into())));
        assert_eq!(post_exit_upload(B, None), Some(None));
        assert_eq!(post_exit_upload(EMPTY_REV, Some(A)), None);
    }
}
