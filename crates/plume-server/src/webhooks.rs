//! Fire-and-forget webhook delivery with HMAC signatures and retries.

use std::sync::Arc;
use std::time::Duration;

use hmac::{Hmac, Mac};
use plume_core::api::{WebhookPayload, HDR_EVENT, HDR_SIGNATURE};
use sha2::Sha256;

use crate::config::WebhookConfig;

const ATTEMPTS: usize = 3;
const BACKOFF: [Duration; ATTEMPTS - 1] = [Duration::from_millis(500), Duration::from_secs(2)];
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct Webhooks {
    hooks: Arc<Vec<WebhookConfig>>,
    client: reqwest::Client,
}

/// `sha256=<hex>` HMAC-SHA256 of `body`.
pub fn sign(secret: &str, body: &[u8]) -> String {
    // HMAC accepts keys of any length, so this cannot fail.
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(body);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

impl Webhooks {
    pub fn new(hooks: Vec<WebhookConfig>) -> Self {
        let client = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .user_agent(concat!("plume-server/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();
        Self {
            hooks: Arc::new(hooks),
            client,
        }
    }

    /// Queue delivery of `event` to every interested receiver. Never blocks or fails.
    pub fn fire(&self, event: &str, data: serde_json::Value) {
        let targets: Vec<&WebhookConfig> = self.hooks.iter().filter(|h| h.wants(event)).collect();
        if targets.is_empty() {
            return;
        }
        let payload = WebhookPayload {
            event: event.to_string(),
            timestamp: chrono::Utc::now().timestamp(),
            data,
        };
        let body = match serde_json::to_vec(&payload) {
            Ok(b) => bytes::Bytes::from(b),
            Err(e) => {
                tracing::error!(error = %e, event, "serializing webhook payload");
                return;
            }
        };
        for hook in targets {
            let client = self.client.clone();
            let hook = hook.clone();
            let body = body.clone();
            let event = event.to_string();
            tokio::spawn(async move { deliver(client, hook, event, body).await });
        }
    }
}

async fn deliver(client: reqwest::Client, hook: WebhookConfig, event: String, body: bytes::Bytes) {
    for attempt in 0..ATTEMPTS {
        let mut req = client
            .post(&hook.url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(HDR_EVENT, &event)
            .body(body.clone());
        if let Some(secret) = &hook.secret {
            req = req.header(HDR_SIGNATURE, sign(secret, &body));
        }
        match req.send().await {
            Ok(resp) if resp.status().is_success() => {
                tracing::debug!(url = %hook.url, event, "webhook delivered");
                return;
            }
            Ok(resp) => {
                tracing::warn!(url = %hook.url, event, status = %resp.status(), attempt = attempt + 1, "webhook rejected")
            }
            Err(e) => {
                tracing::warn!(url = %hook.url, event, error = %e, attempt = attempt + 1, "webhook failed")
            }
        }
        if let Some(delay) = BACKOFF.get(attempt) {
            tokio::time::sleep(*delay).await;
        }
    }
    tracing::error!(url = %hook.url, event, "webhook delivery gave up");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_format() {
        // RFC 4231 test case 2.
        assert_eq!(
            sign("Jefe", b"what do ya want for nothing?"),
            "sha256=5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
