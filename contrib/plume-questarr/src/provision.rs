//! Automatic setup, so connecting Plume and Questarr takes a username and password instead of
//! keys and secrets copied between web pages.
//!
//! With the Questarr login the bridge, at start and idempotently:
//!
//! 1. creates the Questarr account on a fresh Questarr (`QUESTARR_BOOTSTRAP`),
//! 2. creates its own Questarr API key (`library:write`) unless `QUESTARR_API_KEY` is set,
//! 3. registers its webhook in Questarr and in Plume (needs `BRIDGE_PUBLIC_URL`), signed with
//!    secrets it generated, so nothing is copied by hand,
//! 4. turns on the Questarr settings Plume relies on (`QUESTARR_CONFIGURE`): post-processing,
//!    the library root, and with `UPDATES=auto` the update policy and add-on folders,
//! 5. imports Prowlarr's indexers into Questarr and adds FlareSolverr to Prowlarr, when given.
//!
//! Each step reports to `/healthz`. A step that fails is logged and retried on the next start;
//! only an unreachable Questarr or a wrong login stops the run (it is retried with backoff).

use std::time::Duration;

use anyhow::Context;
use plume_core::api::{events, WebhookRegistration};
use serde::Serialize;
use serde_json::{json, Value};

use crate::config::Updates;
use crate::questarr::error_status;
use crate::App;

/// Questarr events the bridge handles.
pub const QUESTARR_EVENTS: &[&str] = &["download.completed", "download.failed", "import.failed"];
/// Name of the bridge's webhook in Questarr and in Plume.
pub const WEBHOOK_NAME: &str = "plume-questarr";
const API_KEY_NAME: &str = "Plume bridge";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Step {
    pub name: &'static str,
    /// `ok`, `changed`, `skipped` or `failed`.
    pub result: &'static str,
    pub detail: String,
}

impl Step {
    fn new(name: &'static str, result: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            result,
            detail: detail.into(),
        }
    }
}

/// Run the setup, retrying while Questarr cannot be reached or refuses the login.
pub async fn run_until_done(app: &App) {
    let mut wait = Duration::from_secs(5);
    loop {
        match run(app).await {
            Ok(steps) => {
                for s in &steps {
                    match s.result {
                        "failed" => {
                            tracing::warn!(step = s.name, detail = %s.detail, "setup step failed")
                        }
                        "changed" => tracing::info!(step = s.name, detail = %s.detail, "setup"),
                        _ => {
                            tracing::debug!(step = s.name, result = s.result, detail = %s.detail, "setup")
                        }
                    }
                }
                app.health.lock().await.setup = steps;
                return;
            }
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), retry_in = ?wait, "automatic setup cannot start yet");
                app.health.lock().await.setup =
                    vec![Step::new("questarr", "failed", format!("{e:#}"))];
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(Duration::from_secs(300));
            }
        }
    }
}

/// One pass. `Err` only when nothing could be done (Questarr down, bad login).
pub async fn run(app: &App) -> anyhow::Result<Vec<Step>> {
    let mut steps = Vec::new();
    let cfg = &app.cfg;
    // Plume's side needs no Questarr login.
    steps.push(plume_webhook(app).await);
    let Some(session) = &app.session else {
        steps.push(Step::new(
            "questarr",
            "skipped",
            "no QUESTARR_USERNAME/QUESTARR_PASSWORD: keys and the Questarr webhook are set up by hand",
        ));
        return Ok(steps);
    };

    if cfg.bootstrap {
        let has_users = session
            .client
            .has_users()
            .await
            .context("reaching Questarr")?;
        if has_users {
            steps.push(Step::new("questarr account", "ok", "exists"));
        } else {
            let igdb = cfg
                .questarr_igdb
                .as_ref()
                .map(|(a, b)| (a.as_str(), b.as_str()));
            session
                .client
                .setup(session.username(), session.password(), igdb)
                .await
                .context("creating the Questarr account")?;
            steps.push(Step::new(
                "questarr account",
                "changed",
                format!("created user {}", session.username()),
            ));
        }
    }
    // Fails fast on a wrong password.
    session
        .call(|_, _| async { Ok(()) })
        .await
        .context("logging in to Questarr")?;

    steps.push(api_key(app).await);
    steps.push(questarr_webhook(app).await);
    if cfg.configure {
        steps.push(questarr_settings(app).await);
    }
    if let Some((url, key)) = &cfg.prowlarr {
        steps.push(prowlarr_sync(app, url, key).await);
        if let Some(fs) = &cfg.flaresolverr_url {
            steps.push(flaresolverr(app, url, key, fs).await);
        }
    }
    Ok(steps)
}

fn failed(name: &'static str, e: anyhow::Error) -> Step {
    Step::new(name, "failed", format!("{e:#}"))
}

async fn plume_webhook(app: &App) -> Step {
    const NAME: &str = "plume webhook";
    let Some(public) = &app.cfg.public_url else {
        return Step::new(
            NAME,
            "skipped",
            "BRIDGE_PUBLIC_URL not set: add the [[webhooks]] entry to plume.toml by hand",
        );
    };
    let reg = WebhookRegistration {
        url: format!("{public}/plume"),
        events: vec![
            events::WISHLIST_ADDED.to_string(),
            events::WISHLIST_REMOVED.to_string(),
            events::LIBRARY_GAME_REMOVED.to_string(),
            events::LIBRARY_UNPACK_FAILED.to_string(),
        ],
        secret: Some(app.plume_secret()),
    };
    let result = app.plume.register_webhook(WEBHOOK_NAME, &reg).await;
    if result
        .as_ref()
        .is_err_and(|e| e.to_string().contains("HTTP 400"))
    {
        // A Plume older than `library.unpack_failed`: everything else still works.
        let mut older = reg.clone();
        older.events.retain(|e| e != events::LIBRARY_UNPACK_FAILED);
        if let Ok(true) = app.plume.register_webhook(WEBHOOK_NAME, &older).await {
            return Step::new(
                NAME,
                "ok",
                format!(
                    "{} (update Plume to replace downloads it cannot unpack)",
                    older.url
                ),
            );
        }
    }
    match result {
        Ok(true) => Step::new(NAME, "ok", reg.url),
        Ok(false) => Step::new(
            NAME,
            "failed",
            "this Plume server cannot register webhooks (update it, or add [[webhooks]] to plume.toml)",
        ),
        Err(e) => failed(NAME, e),
    }
}

async fn api_key(app: &App) -> Step {
    const NAME: &str = "questarr api key";
    if app.cfg.questarr_api_key.is_some() {
        return Step::new(NAME, "ok", "from QUESTARR_API_KEY");
    }
    if app.questarr.has_key() {
        match app.questarr.ping().await {
            Ok(p)
                if p.scope
                    .as_deref()
                    .is_none_or(crate::questarr::scope_can_import) =>
            {
                return Step::new(NAME, "ok", "made earlier by the bridge");
            }
            Ok(_) => {}
            // Revoked or expired: make a new one. Other errors (Questarr busy) keep the key.
            Err(e) if !e.to_string().contains("HTTP 401") => return failed(NAME, e),
            Err(_) => {}
        }
    }
    let Some(session) = &app.session else {
        return Step::new(NAME, "skipped", "no Questarr login");
    };
    let made = session
        .call(|c, t| async move { c.create_api_key(&t, API_KEY_NAME, "library:write").await })
        .await;
    match made {
        Ok(key) => {
            app.questarr.set_key(key.clone());
            let saved = app
                .secrets
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .set_api_key(Some(key));
            match saved {
                Ok(()) => Step::new(NAME, "changed", format!("created \"{API_KEY_NAME}\"")),
                Err(e) => failed(NAME, e.context("created, but saving it failed")),
            }
        }
        Err(e) => failed(NAME, e),
    }
}

async fn questarr_webhook(app: &App) -> Step {
    const NAME: &str = "questarr webhook";
    let Some(public) = &app.cfg.public_url else {
        return Step::new(
            NAME,
            "skipped",
            "BRIDGE_PUBLIC_URL not set: add the webhook in Questarr by hand",
        );
    };
    let Some(session) = &app.session else {
        return Step::new(NAME, "skipped", "no Questarr login");
    };
    let url = format!("{public}/questarr");
    let secret = app.questarr_secret();
    let result = session
        .call(|c, t| {
            let (url, secret) = (url.clone(), secret.clone());
            async move {
                let hooks = c.webhooks(&t).await?;
                // Ours by URL, or one a person made for Plume before.
                let existing = hooks.iter().find(|h| {
                    h.url.as_deref().map(|u| u.trim_end_matches('/'))
                        == Some(url.trim_end_matches('/'))
                        || [WEBHOOK_NAME, "plume", "plume bridge"]
                            .contains(&h.name.to_ascii_lowercase().as_str())
                });
                let up_to_date = existing.is_some_and(|h| {
                    h.enabled
                        && QUESTARR_EVENTS
                            .iter()
                            .all(|e| h.events.iter().any(|x| x == e))
                });
                c.put_webhook(
                    &t,
                    existing.map(|h| h.id.as_str()),
                    existing.map_or(WEBHOOK_NAME, |h| h.name.as_str()),
                    &url,
                    QUESTARR_EVENTS,
                    &secret,
                )
                .await?;
                Ok((existing.is_some(), up_to_date))
            }
        })
        .await;
    match result {
        Ok((true, true)) => Step::new(NAME, "ok", url),
        Ok((true, false)) => Step::new(NAME, "changed", format!("updated: {url}")),
        Ok((false, _)) => Step::new(NAME, "changed", format!("created: {url}")),
        Err(e) => failed(NAME, e),
    }
}

/// The import-config changes Plume needs, from Questarr's current config.
pub fn import_config_patch(
    current: &Value,
    library_root: Option<&str>,
    updates: Option<Updates>,
) -> serde_json::Map<String, Value> {
    let mut patch = serde_json::Map::new();
    if current["enablePostProcessing"] != json!(true) {
        patch.insert("enablePostProcessing".into(), json!(true));
    }
    if let Some(root) = library_root {
        if current["libraryRoot"].as_str() != Some(root) {
            patch.insert("libraryRoot".into(), json!(root));
        }
    }
    if updates == Some(Updates::Auto) {
        // Patches and DLC go to `<game>/update` and `<game>/dlc`, which Plume applies over
        // the game; a newer full release replaces the old one (kept in .questarr-replaced).
        if current["addonSubfolders"] != json!(true) {
            patch.insert("addonSubfolders".into(), json!(true));
        }
        if current["upgradeReplaceMode"].as_str() == Some("off") {
            patch.insert("upgradeReplaceMode".into(), json!("archive"));
        }
    }
    patch
}

async fn questarr_settings(app: &App) -> Step {
    const NAME: &str = "questarr settings";
    let Some(session) = &app.session else {
        return Step::new(NAME, "skipped", "no Questarr login");
    };
    let root = app.cfg.library_root.clone();
    let updates = app.cfg.updates;
    let result = session
        .call(|c, t| {
            let root = root.clone();
            async move {
                let mut changed = Vec::new();
                let current = c.get_json(&t, "/api/imports/config").await?;
                let patch = import_config_patch(&current, root.as_deref(), updates);
                if !patch.is_empty() {
                    changed.extend(patch.keys().cloned());
                    c.send_json(
                        &t,
                        reqwest::Method::PATCH,
                        "/api/imports/config",
                        &Value::Object(patch),
                    )
                    .await?;
                }
                if let Some(u) = updates {
                    let settings = c.get_json(&t, "/api/settings").await?;
                    if settings["upgradePolicy"].as_str() != Some(u.as_str()) {
                        c.send_json(
                            &t,
                            reqwest::Method::PATCH,
                            "/api/settings",
                            &json!({ "upgradePolicy": u.as_str() }),
                        )
                        .await?;
                        changed.push(format!("upgradePolicy={}", u.as_str()));
                    }
                }
                Ok(changed)
            }
        })
        .await;
    match result {
        Ok(c) if c.is_empty() => Step::new(NAME, "ok", "as Plume needs them"),
        Ok(c) => Step::new(NAME, "changed", c.join(", ")),
        Err(e) => failed(NAME, e),
    }
}

async fn prowlarr_sync(app: &App, url: &str, key: &str) -> Step {
    const NAME: &str = "prowlarr indexers";
    let Some(session) = &app.session else {
        return Step::new(NAME, "skipped", "no Questarr login");
    };
    let result = session
        .call(|c, t| async move {
            let saved = c.get_json(&t, "/api/indexers/prowlarr/settings").await?;
            if saved["url"].as_str().map(|u| u.trim_end_matches('/')) == Some(url) {
                return Ok(None);
            }
            let r = c
                .send_json(
                    &t,
                    reqwest::Method::POST,
                    "/api/indexers/prowlarr/sync",
                    &json!({
                        "url": url,
                        "apiKey": key,
                        "allowInsecureLan": url.starts_with("http://"),
                    }),
                )
                .await?;
            Ok(Some(r["message"].as_str().unwrap_or("synced").to_string()))
        })
        .await;
    match result {
        Ok(None) => Step::new(NAME, "ok", "Questarr already syncs from this Prowlarr"),
        Ok(Some(m)) => Step::new(NAME, "changed", m),
        Err(e) => failed(NAME, e),
    }
}

/// FlareSolverr as an indexer proxy in Prowlarr, used by indexers tagged `flaresolverr`.
async fn flaresolverr(app: &App, prowlarr: &str, key: &str, fs_url: &str) -> Step {
    const NAME: &str = "flaresolverr";
    let http = reqwest::Client::new();
    let get = |path: &str| {
        http.get(format!("{prowlarr}/api/v1/{path}"))
            .header("X-Api-Key", key)
    };
    let result: anyhow::Result<bool> = async {
        let proxies: Vec<Value> = get("indexerProxy")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        if proxies
            .iter()
            .any(|p| p["implementation"].as_str() == Some("FlareSolverr"))
        {
            return Ok(false);
        }
        let tags: Vec<Value> = get("tag").send().await?.error_for_status()?.json().await?;
        let tag = match tags
            .iter()
            .find(|t| t["label"].as_str() == Some("flaresolverr"))
        {
            Some(t) => t["id"].clone(),
            None => {
                let t: Value = http
                    .post(format!("{prowlarr}/api/v1/tag"))
                    .header("X-Api-Key", key)
                    .json(&json!({ "label": "flaresolverr" }))
                    .send()
                    .await?
                    .error_for_status()?
                    .json()
                    .await?;
                t["id"].clone()
            }
        };
        http.post(format!("{prowlarr}/api/v1/indexerProxy"))
            .header("X-Api-Key", key)
            .json(&json!({
                "name": "FlareSolverr",
                "implementation": "FlareSolverr",
                "configContract": "FlareSolverrSettings",
                "fields": [
                    { "name": "host", "value": fs_url },
                    { "name": "requestTimeout", "value": 60 },
                ],
                "tags": [tag],
            }))
            .send()
            .await?
            .error_for_status()?;
        Ok(true)
    }
    .await;
    let _ = app;
    match result {
        Ok(false) => Step::new(NAME, "ok", "Prowlarr already has it"),
        Ok(true) => Step::new(
            NAME,
            "changed",
            "added to Prowlarr; tag indexers behind Cloudflare with \"flaresolverr\"",
        ),
        Err(e) => failed(NAME, e),
    }
}

/// Status of a Questarr error, for callers that only care whether it was a 401.
pub fn is_unauthorized(e: &anyhow::Error) -> bool {
    error_status(e) == Some(reqwest::StatusCode::UNAUTHORIZED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_config_patch_only_changes_what_is_needed() {
        let ok = json!({
            "enablePostProcessing": true, "libraryRoot": "/games",
            "addonSubfolders": true, "upgradeReplaceMode": "delete",
        });
        assert!(import_config_patch(&ok, Some("/games"), Some(Updates::Auto)).is_empty());
        let fresh = json!({
            "enablePostProcessing": false, "libraryRoot": "/data",
            "addonSubfolders": false, "upgradeReplaceMode": "off",
        });
        let p = import_config_patch(&fresh, Some("/games"), Some(Updates::Auto));
        assert_eq!(p["enablePostProcessing"], json!(true));
        assert_eq!(p["libraryRoot"], json!("/games"));
        assert_eq!(p["addonSubfolders"], json!(true));
        assert_eq!(p["upgradeReplaceMode"], json!("archive"));
        // Without UPDATES=auto and a root, only post-processing.
        let p = import_config_patch(&fresh, None, Some(Updates::Notify));
        assert_eq!(p.keys().collect::<Vec<_>>(), vec!["enablePostProcessing"]);
    }
}
