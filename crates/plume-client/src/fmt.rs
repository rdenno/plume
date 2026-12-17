//! Small human-readable formatting helpers shared by the CLI and apps.

/// `1536` -> `1.5 KiB`.
pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// `3700` -> `1h 1m`.
pub fn human_duration(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    }
}

/// Relative time such as `5 minutes ago` (`now` and `ts` in unix seconds).
pub fn relative_time(now: i64, ts: i64) -> String {
    let d = now - ts;
    if d < 0 {
        return "in the future".into();
    }
    let plural = |n: i64, unit: &str| format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
    match d {
        0..=44 => "just now".into(),
        45..=3599 => plural((d + 30) / 60, "minute"),
        3600..=86_399 => plural(d / 3600, "hour"),
        86_400..=2_591_999 => plural(d / 86_400, "day"),
        2_592_000..=31_535_999 => plural(d / 2_592_000, "month"),
        _ => plural(d / 31_536_000, "year"),
    }
}

/// Unix seconds -> `2025-01-31 14:05` (UTC).
pub fn format_timestamp(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|d| d.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| ts.to_string())
}

/// Price column text: `$19.99`, `-50% $9.99`, `Free` or `-`.
pub fn price_label(p: Option<&plume_core::api::Price>) -> String {
    match p {
        None => "-".into(),
        Some(p) if p.is_free => "Free".into(),
        Some(p) if p.discount_percent > 0 => {
            format!("-{}% {}", p.discount_percent, p.final_formatted)
        }
        Some(p) => p.final_formatted.clone(),
    }
}

/// Marks column text: `D` DRM-free, `O` owned, `W` wishlisted (space separated).
pub fn item_marks(i: &plume_core::api::DiscoverItem) -> String {
    let mut m = Vec::new();
    if i.drm_free {
        m.push("DRM-free");
    }
    if i.owned_game_id.is_some() {
        m.push("owned");
    }
    if i.wishlist_id.is_some() {
        m.push("wishlisted");
    }
    if m.is_empty() {
        "-".into()
    } else {
        m.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn price_and_marks() {
        use plume_core::api::Price;
        let mk = |d: u8, free: bool| Price {
            final_formatted: "$9.99".into(),
            base_formatted: Some("$19.99".into()),
            discount_percent: d,
            currency: None,
            is_free: free,
        };
        assert_eq!(price_label(None), "-");
        assert_eq!(price_label(Some(&mk(0, false))), "$9.99");
        assert_eq!(price_label(Some(&mk(50, false))), "-50% $9.99");
        assert_eq!(price_label(Some(&mk(0, true))), "Free");
    }

    #[test]
    fn bytes() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(1023), "1023 B");
        assert_eq!(human_bytes(1536), "1.5 KiB");
        assert_eq!(human_bytes(5 * 1024 * 1024 * 1024), "5.0 GiB");
    }

    #[test]
    fn durations() {
        assert_eq!(human_duration(5), "5s");
        assert_eq!(human_duration(125), "2m 5s");
        assert_eq!(human_duration(3700), "1h 1m");
    }

    #[test]
    fn relative() {
        assert_eq!(relative_time(1000, 990), "just now");
        assert_eq!(relative_time(1000, 1000 - 300), "5 minutes ago");
        assert_eq!(relative_time(100_000, 100_000 - 7200), "2 hours ago");
        assert_eq!(relative_time(1_000_000, 1_000_000 - 86_400), "1 day ago");
    }
}
