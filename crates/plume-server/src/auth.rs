//! Bearer-token authentication middleware.

use std::collections::HashMap;

use axum::extract::{Query, Request, State};
use axum::http::header;
use axum::middleware::Next;
use axum::response::Response;
use sha2::{Digest, Sha256};

use crate::error::AppError;
use crate::AppState;

/// Constant-time token comparison (digests both sides so lengths are not leaked either).
pub fn token_matches(candidate: &str, tokens: &[String]) -> bool {
    let cand = Sha256::digest(candidate.as_bytes());
    let mut ok = 0u8;
    for t in tokens {
        let digest = Sha256::digest(t.as_bytes());
        let diff = cand
            .iter()
            .zip(digest.iter())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b));
        ok |= (diff == 0) as u8;
    }
    ok == 1
}

fn extract_token(req: &Request) -> Option<String> {
    if let Some(v) = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        let (scheme, rest) = v.split_once(' ')?;
        if scheme.eq_ignore_ascii_case("bearer") {
            return Some(rest.trim().to_string());
        }
        return None;
    }
    Query::<HashMap<String, String>>::try_from_uri(req.uri())
        .ok()
        .and_then(|q| q.0.get("token").cloned())
}

pub async fn require_auth(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, AppError> {
    let tokens = &state.config().tokens;
    if tokens.is_empty() {
        return Ok(next.run(req).await);
    }
    match extract_token(&req) {
        Some(t) if token_matches(&t, tokens) => Ok(next.run(req).await),
        _ => Err(AppError::Unauthorized),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching() {
        let toks = vec!["a".to_string(), "secret".to_string()];
        assert!(token_matches("secret", &toks));
        assert!(!token_matches("secre", &toks));
        assert!(!token_matches("", &toks));
        assert!(!token_matches("x", &[]));
    }
}
