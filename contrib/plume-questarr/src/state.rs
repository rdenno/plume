//! Persistent record of what has been sent to Questarr (JSON file, atomic writes).

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::Context;
use serde::{Deserialize, Serialize};

/// A not_found item is retried at most once per day.
pub const NOT_FOUND_RETRY_SECS: i64 = 24 * 3600;
/// A sent item that is gone from Questarr is sent again at most once per hour.
pub const GONE_RETRY_SECS: i64 = 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Added,
    Existing,
    NotFound,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub title: String,
    pub outcome: Outcome,
    /// Unix seconds of the last attempt.
    pub last_attempt: i64,
    pub attempts: u32,
    /// Questarr's id for the game, when its import returned one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub questarr_id: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    items: BTreeMap<String, Entry>,
}

#[derive(Debug)]
pub struct StateStore {
    path: PathBuf,
    items: BTreeMap<String, Entry>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub added: usize,
    pub existing: usize,
    pub not_found: usize,
}

impl StateStore {
    pub fn load(path: PathBuf) -> anyhow::Result<Self> {
        let items = match std::fs::read(&path) {
            Ok(b) if b.is_empty() => BTreeMap::new(),
            Ok(b) => {
                serde_json::from_slice::<File>(&b)
                    .with_context(|| format!("parsing state file {}", path.display()))?
                    .items
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        Ok(Self { path, items })
    }

    /// Should this Plume item (id) be sent now?
    pub fn needs_send(&self, plume_id: i64, now: i64) -> bool {
        match self.items.get(&plume_id.to_string()) {
            None => true,
            Some(e) => match e.outcome {
                Outcome::Added | Outcome::Existing => false,
                Outcome::NotFound => now - e.last_attempt >= NOT_FOUND_RETRY_SECS,
            },
        }
    }

    pub fn get(&self, plume_id: i64) -> Option<&Entry> {
        self.items.get(&plume_id.to_string())
    }

    pub fn record(&mut self, plume_id: i64, title: &str, outcome: Outcome, now: i64) {
        let key = plume_id.to_string();
        let prev = self.items.get(&key);
        let attempts = prev.map_or(0, |e| e.attempts) + 1;
        let questarr_id = prev.and_then(|e| e.questarr_id.clone());
        self.items.insert(
            key,
            Entry {
                title: title.to_string(),
                outcome,
                last_attempt: now,
                attempts,
                questarr_id,
            },
        );
    }

    pub fn set_questarr_id(&mut self, plume_id: i64, questarr_id: String) {
        if let Some(e) = self.items.get_mut(&plume_id.to_string()) {
            e.questarr_id = Some(questarr_id);
        }
    }

    /// The item was sent but Questarr no longer has the game (removed there): send it again,
    /// at most once per [`GONE_RETRY_SECS`]. Returns whether it will be re-sent.
    pub fn resend_if_gone(&mut self, plume_id: i64, now: i64) -> bool {
        match self.items.get(&plume_id.to_string()) {
            Some(e)
                if matches!(e.outcome, Outcome::Added | Outcome::Existing)
                    && now - e.last_attempt >= GONE_RETRY_SECS =>
            {
                self.items.remove(&plume_id.to_string());
                true
            }
            _ => false,
        }
    }

    /// Drops the record of an item (it left the Plume wishlist).
    pub fn forget(&mut self, plume_id: i64) {
        self.items.remove(&plume_id.to_string());
    }

    /// A copy of all entries, by Plume item id.
    pub fn snapshot(&self) -> BTreeMap<String, Entry> {
        self.items.clone()
    }

    pub fn counts(&self) -> Counts {
        let mut c = Counts::default();
        for e in self.items.values() {
            match e.outcome {
                Outcome::Added => c.added += 1,
                Outcome::Existing => c.existing += 1,
                Outcome::NotFound => c.not_found += 1,
            }
        }
        c
    }

    /// Atomic write: temp file in the same directory, then rename.
    pub fn save(&self) -> anyhow::Result<()> {
        let json = serde_json::to_vec_pretty(&File {
            items: self.items.clone(),
        })?;
        let mut tmp = self.path.clone().into_os_string();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        if let Some(dir) = self.path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&tmp, json).with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("renaming to {}", self.path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persistence_and_retry_rules() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.json");
        let mut s = StateStore::load(path.clone()).unwrap();
        assert!(s.needs_send(1, 100));
        s.record(1, "A", Outcome::Added, 100);
        s.record(2, "B", Outcome::NotFound, 100);
        s.record(3, "C", Outcome::Existing, 100);
        s.save().unwrap();
        assert!(!dir.path().join("s.json.tmp").exists());

        let s = StateStore::load(path).unwrap();
        assert!(!s.needs_send(1, 10_000_000));
        assert!(!s.needs_send(3, 10_000_000));
        assert!(!s.needs_send(2, 100 + NOT_FOUND_RETRY_SECS - 1));
        assert!(s.needs_send(2, 100 + NOT_FOUND_RETRY_SECS));
        assert_eq!(
            s.counts(),
            Counts {
                added: 1,
                existing: 1,
                not_found: 1
            }
        );
    }

    #[test]
    fn gone_items_are_resent_at_most_hourly() {
        let mut s = StateStore::load(PathBuf::from("/nonexistent/x.json")).unwrap();
        s.record(1, "A", Outcome::Added, 100);
        assert!(!s.resend_if_gone(1, 100 + 60));
        assert!(s.resend_if_gone(1, 100 + GONE_RETRY_SECS));
        assert!(s.needs_send(1, 100 + GONE_RETRY_SECS));
        s.record(2, "B", Outcome::NotFound, 100);
        assert!(!s.resend_if_gone(2, 100 + GONE_RETRY_SECS));
    }

    #[test]
    fn attempts_increment() {
        let mut s = StateStore::load(PathBuf::from("/nonexistent/x.json")).unwrap();
        s.record(5, "X", Outcome::NotFound, 1);
        s.record(5, "X", Outcome::Added, 2);
        assert_eq!(s.get(5).unwrap().attempts, 2);
        assert_eq!(s.get(5).unwrap().outcome, Outcome::Added);
    }
}
