//! How far the running unpack job is.
//!
//! The extractors only say what they start ([`Watch::begin`]): the directory a step fills and
//! how much it should end up with. A task next to the job measures that directory every few
//! seconds, which works the same for the built-in extractors, external tools and installers
//! running under Wine. When a step cannot say its total (an installer), the size the game's
//! store gives ([`crate::sizes`]) stands in, marked as an estimate.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use plume_core::api::{GameSize, SizeKind, UnpackPhase, UnpackProgress};

use super::extract::tree_size;
use crate::AppState;

const MIN_EVERY: Duration = Duration::from_secs(2);
/// A new game's job can start before the scan has listed it, and its store ids may only be
/// learned while the job runs (metadata lookup): asked again after 1 s, 2 s, ... up to this.
const LOOKUP_EVERY: Duration = Duration::from_secs(15);
const LOOKUPS: usize = 40;

/// How much a step writes in the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Total {
    /// Listed in the archive.
    Exact(u64),
    /// Derived from the source file.
    About(u64),
    /// The whole game, whose size only its store knows. `packed` is the compressed size of the
    /// installer: the game cannot be smaller.
    Game {
        packed: u64,
    },
    Unknown,
}

#[derive(Debug, Clone)]
struct Step {
    seq: u64,
    dir: PathBuf,
    phase: UnpackPhase,
    total: Total,
}

/// What the extractors are doing; shared between a job and the task measuring it.
#[derive(Debug, Default)]
pub struct Watch(Mutex<Option<Step>>);

impl Watch {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Step>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A step starts filling `dir`.
    pub fn begin(&self, dir: &Path, phase: UnpackPhase, total: Total) {
        let mut g = self.lock();
        let seq = g.as_ref().map_or(0, |s| s.seq + 1);
        *g = Some(Step {
            seq,
            dir: dir.to_path_buf(),
            phase,
            total,
        });
    }
}

/// The expected size of a game whose installer is `packed` bytes; `None` when the store's
/// number cannot be right for it.
fn expected_total(size: &GameSize, packed: u64) -> Option<u64> {
    match size.kind {
        // GOG's number is a compressed size too, so the installer itself is as good a guess.
        SizeKind::Download => Some(size.bytes.max(packed)),
        _ if size.bytes >= packed => Some(size.bytes),
        // More than the base game is in there.
        _ => size
            .dlc_bytes
            .map(|d| size.bytes.saturating_add(d))
            .filter(|t| *t >= packed),
    }
}

/// 99 at most: the job is done when it says so, not when a guess is reached.
fn percent(done: u64, total: u64) -> Option<u8> {
    (total > 0).then(|| (done as u128 * 100 / total as u128).min(99) as u8)
}

fn report(step: &Step, done: u64, size: Option<&GameSize>) -> UnpackProgress {
    let (total, estimated) = match step.total {
        Total::Exact(n) => (Some(n), false),
        Total::About(n) => (Some(n), true),
        Total::Game { packed } => (size.and_then(|s| expected_total(s, packed)), true),
        Total::Unknown => (None, false),
    };
    UnpackProgress {
        phase: step.phase,
        percent: total.and_then(|t| percent(done, t)),
        estimated: estimated && total.is_some(),
        bytes_done: done,
        bytes_total: total,
    }
}

impl AppState {
    /// Measure the job of `slug` until dropped.
    pub(super) async fn watch_unpack(self, slug: String, watch: Arc<Watch>) {
        let size: OnceLock<GameSize> = OnceLock::new();
        futures::join!(
            self.find_size(&slug, &size),
            self.measure(&slug, &watch, &size)
        );
    }

    async fn find_size(&self, slug: &str, out: &OnceLock<GameSize>) {
        let mut wait = Duration::from_secs(1);
        for _ in 0..LOOKUPS {
            if let Some(s) = self.size_for_game(slug).await {
                let _ = out.set(s);
                return;
            }
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(LOOKUP_EVERY);
        }
    }

    async fn measure(&self, slug: &str, watch: &Watch, size: &OnceLock<GameSize>) {
        // The step measured last and the most it had: installers delete temporary files and
        // finished steps are moved away, but progress never goes back.
        let mut high = (u64::MAX, 0u64);
        loop {
            let step = watch.lock().clone();
            let started = Instant::now();
            if let Some(step) = step {
                let dir = step.dir.clone();
                let now = tokio::task::spawn_blocking(move || tree_size(&dir))
                    .await
                    .unwrap_or(0);
                if high.0 != step.seq {
                    high = (step.seq, 0);
                }
                high.1 = high.1.max(now);
                self.unpack()
                    .set_progress(slug, report(&step, high.1, size.get()));
            }
            // A tree with very many files on a slow disk is measured less often.
            tokio::time::sleep(MIN_EVERY.max(started.elapsed() * 10)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(kind: SizeKind, bytes: u64, dlc: Option<u64>) -> GameSize {
        GameSize {
            kind,
            bytes,
            download_bytes: None,
            dlc_bytes: dlc,
            checked_at: 0,
        }
    }

    fn step(total: Total) -> Step {
        Step {
            seq: 0,
            dir: PathBuf::new(),
            phase: UnpackPhase::Installing,
            total,
        }
    }

    #[test]
    fn the_store_size_is_the_yardstick_of_an_installer() {
        let s = size(SizeKind::Installed, 200, Some(60));
        let p = report(&step(Total::Game { packed: 90 }), 50, Some(&s));
        assert_eq!((p.percent, p.bytes_total), (Some(25), Some(200)));
        assert!(p.estimated);
        // Not known (yet): only what is on disk.
        let p = report(&step(Total::Game { packed: 90 }), 50, None);
        assert_eq!((p.percent, p.bytes_total, p.bytes_done), (None, None, 50));
        assert!(!p.estimated);
    }

    #[test]
    fn an_estimate_never_says_done() {
        let s = size(SizeKind::Stated, 100, None);
        let p = report(&step(Total::Game { packed: 10 }), 130, Some(&s));
        assert_eq!(p.percent, Some(99));
        assert_eq!(report(&step(Total::Exact(0)), 0, None).percent, None);
    }

    #[test]
    fn a_store_size_below_the_installers_own_is_not_used() {
        let s = |dlc| size(SizeKind::Installed, 100, dlc);
        assert_eq!(expected_total(&s(None), 100), Some(100));
        assert_eq!(expected_total(&s(None), 120), None);
        assert_eq!(expected_total(&s(Some(30)), 120), Some(130));
        assert_eq!(expected_total(&s(Some(10)), 120), None);
        let gog = size(SizeKind::Download, 100, None);
        assert_eq!(expected_total(&gog, 120), Some(120));
    }

    #[test]
    fn archives_know_their_size() {
        let p = report(&step(Total::Exact(400)), 100, None);
        assert_eq!((p.percent, p.estimated), (Some(25), false));
        assert!(report(&step(Total::About(400)), 100, None).estimated);
    }
}
