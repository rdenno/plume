//! Play time: sessions reported by clients and the Steam-style totals derived from them.
//!
//! Every device records each play session it ran (start, end, seconds actually played) and
//! uploads it. Sessions carry a client-generated id, so uploads are idempotent and a device
//! that was offline can upload its queue later without any risk of conflicts: the server keeps
//! an append-only log and derives everything else from it with [`summarize`].
//!
//! The derived numbers mirror Steam: total time, time in the last two weeks, last played, and
//! a per-device / per-platform breakdown.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Length of Steam's "last two weeks" window.
pub const TWO_WEEKS_SECS: i64 = 14 * 24 * 3600;

/// A heartbeat older than this means the device stopped playing (crashed, lost power or
/// network) without saying so.
pub const NOW_PLAYING_STALE_SECS: i64 = 180;

/// How the game ran: the build's platform plus the compatibility layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlayPlatform {
    Windows,
    Linux,
    Macos,
    /// A Windows build under Wine/Proton on Linux.
    Proton,
}

impl PlayPlatform {
    pub fn as_str(self) -> &'static str {
        match self {
            PlayPlatform::Windows => "windows",
            PlayPlatform::Linux => "linux",
            PlayPlatform::Macos => "macos",
            PlayPlatform::Proton => "proton",
        }
    }

    pub fn parse(s: &str) -> Option<PlayPlatform> {
        match s {
            "windows" => Some(PlayPlatform::Windows),
            "linux" => Some(PlayPlatform::Linux),
            "macos" => Some(PlayPlatform::Macos),
            "proton" => Some(PlayPlatform::Proton),
            _ => None,
        }
    }
}

/// One play session (`POST /api/v1/games/{id}/playtime/sessions`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaySession {
    /// Client-generated UUID; the server ignores a session id it already has.
    pub id: String,
    pub device_id: String,
    #[serde(default)]
    pub device_name: Option<String>,
    pub platform: PlayPlatform,
    /// Unix seconds.
    pub started_at: i64,
    /// Unix seconds.
    pub ended_at: i64,
    /// Seconds actually played. Can be less than `ended_at - started_at` (the machine slept).
    pub secs: u64,
}

impl PlaySession {
    /// Clamp obviously wrong values from a client (negative spans, secs longer than the span).
    pub fn sanitized(mut self) -> PlaySession {
        if self.ended_at < self.started_at {
            self.ended_at = self.started_at;
        }
        let span = (self.ended_at - self.started_at) as u64;
        // A little slack for clock rounding between the monotonic and wall clocks.
        self.secs = self.secs.min(span + 60);
        self
    }

    /// Seconds of this session inside `[from, ∞)`, assuming time was spread evenly over the
    /// session (sleep periods are unknown).
    pub fn secs_since(&self, from: i64) -> u64 {
        if self.ended_at <= from {
            return 0;
        }
        if self.started_at >= from {
            return self.secs;
        }
        let span = (self.ended_at - self.started_at).max(1) as f64;
        let inside = (self.ended_at - from) as f64;
        ((self.secs as f64) * (inside / span)).round() as u64
    }
}

/// A device that is playing right now (`PUT /api/v1/games/{id}/playtime/now`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NowPlaying {
    /// Id the session will have when it is uploaded.
    pub session_id: String,
    pub device_id: String,
    #[serde(default)]
    pub device_name: Option<String>,
    pub platform: PlayPlatform,
    pub started_at: i64,
    /// Seconds played so far.
    pub secs: u64,
    /// Unix seconds of the last heartbeat (set by the server).
    #[serde(default)]
    pub heartbeat_at: i64,
}

/// Play time of one device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevicePlaytime {
    pub device_id: String,
    pub device_name: Option<String>,
    pub total_secs: u64,
    pub last_played_at: Option<i64>,
}

/// Compact totals, embedded in every `GameInfo`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaytimeSummary {
    pub total_secs: u64,
    pub last_two_weeks_secs: u64,
    /// Unix seconds of the end of the most recent session.
    pub last_played_at: Option<i64>,
    pub sessions: u64,
    /// Devices playing right now (fresh heartbeats only).
    pub now_playing: Vec<NowPlaying>,
}

/// Full breakdown (`GET /api/v1/games/{id}/playtime`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Playtime {
    #[serde(flatten)]
    pub summary: PlaytimeSummary,
    pub by_device: Vec<DevicePlaytime>,
    /// Seconds per [`PlayPlatform`] name.
    pub by_platform: BTreeMap<String, u64>,
    /// Most recent sessions first (at most 50).
    pub recent: Vec<PlaySession>,
}

/// Derive totals from a session log. `now_playing` heartbeats older than
/// [`NOW_PLAYING_STALE_SECS`] are dropped. Time of sessions that are still running is not
/// counted until they are uploaded (Steam behaves the same way).
pub fn summarize(sessions: &[PlaySession], now_playing: &[NowPlaying], now: i64) -> Playtime {
    let cutoff = now - TWO_WEEKS_SECS;
    let mut out = Playtime::default();
    let mut devices: BTreeMap<&str, DevicePlaytime> = BTreeMap::new();
    for s in sessions {
        out.summary.total_secs += s.secs;
        out.summary.last_two_weeks_secs += s.secs_since(cutoff);
        out.summary.sessions += 1;
        out.summary.last_played_at = out.summary.last_played_at.max(Some(s.ended_at));
        *out.by_platform
            .entry(s.platform.as_str().to_string())
            .or_default() += s.secs;
        let d = devices
            .entry(s.device_id.as_str())
            .or_insert_with(|| DevicePlaytime {
                device_id: s.device_id.clone(),
                device_name: None,
                total_secs: 0,
                last_played_at: None,
            });
        d.total_secs += s.secs;
        // The name of the device's newest session wins (devices can be renamed).
        if s.device_name.is_some() && Some(s.ended_at) >= d.last_played_at {
            d.device_name = s.device_name.clone();
        }
        d.last_played_at = d.last_played_at.max(Some(s.ended_at));
    }
    out.by_device = devices.into_values().collect();
    out.by_device.sort_by(|a, b| {
        b.total_secs
            .cmp(&a.total_secs)
            .then(a.device_id.cmp(&b.device_id))
    });
    let mut recent: Vec<PlaySession> = sessions.to_vec();
    recent.sort_by(|a, b| b.ended_at.cmp(&a.ended_at).then(a.id.cmp(&b.id)));
    recent.truncate(50);
    out.recent = recent;
    out.summary.now_playing = now_playing
        .iter()
        .filter(|n| now - n.heartbeat_at <= NOW_PLAYING_STALE_SECS)
        .cloned()
        .collect();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(id: &str, dev: &str, start: i64, end: i64, secs: u64) -> PlaySession {
        PlaySession {
            id: id.into(),
            device_id: dev.into(),
            device_name: Some(format!("{dev}-name")),
            platform: PlayPlatform::Proton,
            started_at: start,
            ended_at: end,
            secs,
        }
    }

    #[test]
    fn totals_two_weeks_and_devices() {
        let now = 100 * 86400;
        let old = s("a", "deck", now - 30 * 86400, now - 30 * 86400 + 3600, 3600);
        let recent = s("b", "pc", now - 86400, now - 86400 + 1800, 1800);
        // Straddles the cutoff: half the span is inside the window.
        let cutoff = now - TWO_WEEKS_SECS;
        let straddle = s("c", "deck", cutoff - 1000, cutoff + 1000, 2000);
        let p = summarize(&[old, recent, straddle], &[], now);
        assert_eq!(p.summary.total_secs, 3600 + 1800 + 2000);
        assert_eq!(p.summary.last_two_weeks_secs, 1800 + 1000);
        assert_eq!(p.summary.sessions, 3);
        assert_eq!(p.summary.last_played_at, Some(now - 86400 + 1800));
        assert_eq!(p.by_device.len(), 2);
        assert_eq!(p.by_device[0].device_id, "deck");
        assert_eq!(p.by_device[0].total_secs, 5600);
        assert_eq!(p.by_platform["proton"], 7400);
        assert_eq!(p.recent[0].id, "b");
    }

    #[test]
    fn stale_now_playing_is_dropped() {
        let np = |hb| NowPlaying {
            session_id: "x".into(),
            device_id: "d".into(),
            device_name: None,
            platform: PlayPlatform::Linux,
            started_at: 0,
            secs: 10,
            heartbeat_at: hb,
        };
        let p = summarize(
            &[],
            &[np(1000), np(1000 - NOW_PLAYING_STALE_SECS - 1)],
            1000,
        );
        assert_eq!(p.summary.now_playing.len(), 1);
    }

    #[test]
    fn sanitize_clamps() {
        let x = s("a", "d", 100, 50, 999).sanitized();
        assert_eq!(x.ended_at, 100);
        assert_eq!(x.secs, 60);
        let y = s("a", "d", 0, 100, 5000).sanitized();
        assert_eq!(y.secs, 160);
    }

    #[test]
    fn platform_names_round_trip() {
        for p in [
            PlayPlatform::Windows,
            PlayPlatform::Linux,
            PlayPlatform::Macos,
            PlayPlatform::Proton,
        ] {
            assert_eq!(PlayPlatform::parse(p.as_str()), Some(p));
            let json = serde_json::to_string(&p).unwrap();
            assert_eq!(json, format!("\"{}\"", p.as_str()));
        }
    }
}
