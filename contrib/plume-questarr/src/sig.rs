//! Signature schemes of both projects.
//!
//! * Plume: `sha256=<hex hmac-sha256(secret, body)>`
//! * Questarr: `sha256=<hex hmac-sha256(secret, "<timestamp>.<body>")>` plus a freshness window.
//!
//! Verification uses `Mac::verify_slice`, which compares in constant time.

use hmac::{Hmac, Mac};
use sha2::Sha256;

/// Maximum accepted age (and future skew) of a Questarr timestamp, in seconds.
pub const MAX_SKEW_SECS: i64 = 300;

fn mac(secret: &str, parts: &[&[u8]]) -> Hmac<Sha256> {
    let mut m =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    for p in parts {
        m.update(p);
    }
    m
}

fn check(secret: &str, parts: &[&[u8]], header: &str) -> bool {
    let Some(hexsig) = header.trim().strip_prefix("sha256=") else {
        return false;
    };
    let Ok(sig) = hex::decode(hexsig) else {
        return false;
    };
    mac(secret, parts).verify_slice(&sig).is_ok()
}

/// `sha256=<hex>` over the raw body (Plume).
pub fn plume_sign(secret: &str, body: &[u8]) -> String {
    format!(
        "sha256={}",
        hex::encode(mac(secret, &[body]).finalize().into_bytes())
    )
}

pub fn plume_verify(secret: &str, body: &[u8], header: &str) -> bool {
    check(secret, &[body], header)
}

/// `sha256=<hex>` over `"<ts>.<body>"` (Questarr).
pub fn questarr_sign(secret: &str, timestamp: &str, body: &[u8]) -> String {
    format!(
        "sha256={}",
        hex::encode(
            mac(secret, &[timestamp.as_bytes(), b".", body])
                .finalize()
                .into_bytes()
        )
    )
}

/// Verify signature and timestamp freshness against `now` (unix seconds).
pub fn questarr_verify(secret: &str, timestamp: &str, body: &[u8], header: &str, now: i64) -> bool {
    let Ok(ts) = timestamp.trim().parse::<i64>() else {
        return false;
    };
    if (now - ts).abs() > MAX_SKEW_SECS {
        return false;
    }
    check(secret, &[timestamp.as_bytes(), b".", body], header)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plume_roundtrip() {
        let s = plume_sign("k", b"{}");
        assert!(plume_verify("k", b"{}", &s));
        assert!(!plume_verify("k2", b"{}", &s));
        assert!(!plume_verify("k", b"{ }", &s));
        assert!(!plume_verify("k", b"{}", "sha256=zz"));
        assert!(!plume_verify("k", b"{}", &s.replace("sha256=", "")));
    }

    #[test]
    fn plume_known_vector() {
        // HMAC-SHA256(key="key", "The quick brown fox jumps over the lazy dog")
        assert_eq!(
            plume_sign("key", b"The quick brown fox jumps over the lazy dog"),
            "sha256=f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"
        );
    }

    #[test]
    fn questarr_roundtrip_and_freshness() {
        let now = 1_763_128_702;
        let ts = now.to_string();
        let s = questarr_sign("sec", &ts, b"body");
        assert!(questarr_verify("sec", &ts, b"body", &s, now));
        assert!(questarr_verify("sec", &ts, b"body", &s, now + 299));
        assert!(!questarr_verify("sec", &ts, b"body", &s, now + 301));
        assert!(!questarr_verify("sec", &ts, b"body", &s, now - 301));
        assert!(!questarr_verify("sec", &ts, b"bodY", &s, now));
        assert!(!questarr_verify("bad", &ts, b"body", &s, now));
        assert!(!questarr_verify("sec", "abc", b"body", &s, now));
        // The timestamp is part of the signed message.
        assert!(!questarr_verify(
            "sec",
            &(now + 1).to_string(),
            b"body",
            &s,
            now
        ));
    }
}
