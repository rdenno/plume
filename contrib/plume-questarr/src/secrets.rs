//! Secrets the bridge makes for itself: the webhook signing secrets and, when it creates one,
//! the Questarr API key. Kept next to the state file so they survive restarts.
//!
//! A value set in the environment always wins and is never written here.

use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Stored {
    pub questarr_api_key: Option<String>,
    pub plume_webhook_secret: Option<String>,
    pub questarr_webhook_secret: Option<String>,
}

#[derive(Clone)]
pub struct Secrets {
    path: PathBuf,
    stored: Stored,
    pub plume_webhook_secret: String,
    pub questarr_webhook_secret: String,
}

// Never print secrets.
impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Secrets")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// 64 hex characters from the OS random source.
pub fn generate() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

pub fn path_next_to(state: &Path) -> PathBuf {
    state.with_file_name("plume-questarr-secrets.json")
}

impl Secrets {
    /// Load the file, fill in what the environment gives, generate missing webhook secrets.
    pub fn load(
        path: PathBuf,
        env_plume: Option<String>,
        env_questarr: Option<String>,
    ) -> anyhow::Result<Self> {
        let mut stored: Stored = match std::fs::read(&path) {
            Ok(b) if !b.is_empty() => {
                serde_json::from_slice(&b).with_context(|| format!("parsing {}", path.display()))?
            }
            Ok(_) => Stored::default(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Stored::default(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let mut dirty = false;
        let mut pick = |env: Option<String>, slot: &mut Option<String>| -> String {
            if let Some(v) = env {
                return v;
            }
            if let Some(v) = slot.clone() {
                return v;
            }
            let v = generate();
            *slot = Some(v.clone());
            dirty = true;
            v
        };
        let plume = pick(env_plume, &mut stored.plume_webhook_secret);
        let questarr = pick(env_questarr, &mut stored.questarr_webhook_secret);
        let s = Self {
            path,
            stored,
            plume_webhook_secret: plume,
            questarr_webhook_secret: questarr,
        };
        if dirty {
            s.save()?;
        }
        Ok(s)
    }

    pub fn stored_api_key(&self) -> Option<&str> {
        self.stored.questarr_api_key.as_deref()
    }

    pub fn set_api_key(&mut self, key: Option<String>) -> anyhow::Result<()> {
        self.stored.questarr_api_key = key;
        self.save()
    }

    fn save(&self) -> anyhow::Result<()> {
        if let Some(dir) = self.path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&self.stored)?)
            .with_context(|| format!("writing {}", tmp.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("writing {}", self.path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_once_then_reused_and_env_wins() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.json");
        let a = Secrets::load(p.clone(), None, None).unwrap();
        assert_eq!(a.plume_webhook_secret.len(), 64);
        assert_ne!(a.plume_webhook_secret, a.questarr_webhook_secret);
        let b = Secrets::load(p.clone(), None, None).unwrap();
        assert_eq!(a.plume_webhook_secret, b.plume_webhook_secret);
        let c = Secrets::load(p.clone(), Some("from-env".into()), None).unwrap();
        assert_eq!(c.plume_webhook_secret, "from-env");
        assert_eq!(c.questarr_webhook_secret, a.questarr_webhook_secret);
        let mut d = c.clone();
        d.set_api_key(Some("k".into())).unwrap();
        let e = Secrets::load(p, None, None).unwrap();
        assert_eq!(e.stored_api_key(), Some("k"));
        // The env value was not written to the file.
        assert_eq!(e.plume_webhook_secret, a.plume_webhook_secret);
    }
}
