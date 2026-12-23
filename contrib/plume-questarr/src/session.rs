//! A logged-in Questarr session (JWT), shared by setup, progress and update tracking.

use std::future::Future;
use std::sync::Arc;

use tokio::sync::Mutex;

use crate::questarr::{error_status, QuestarrClient};

#[derive(Clone)]
pub struct Session {
    pub client: QuestarrClient,
    username: String,
    password: String,
    token: Arc<Mutex<Option<String>>>,
}

impl Session {
    pub fn new(client: QuestarrClient, username: String, password: String) -> Self {
        Self {
            client,
            username,
            password,
            token: Arc::default(),
        }
    }

    pub fn username(&self) -> &str {
        &self.username
    }

    pub fn password(&self) -> &str {
        &self.password
    }

    async fn token(&self, fresh: bool) -> anyhow::Result<String> {
        let mut t = self.token.lock().await;
        if fresh || t.is_none() {
            *t = Some(self.client.login(&self.username, &self.password).await?);
        }
        Ok(t.clone().unwrap_or_default())
    }

    /// Run `f` with a token; on 401 log in again and retry once.
    pub async fn call<T, F, Fut>(&self, f: F) -> anyhow::Result<T>
    where
        F: Fn(QuestarrClient, String) -> Fut,
        Fut: Future<Output = anyhow::Result<T>>,
    {
        let tok = self.token(false).await?;
        match f(self.client.clone(), tok).await {
            Err(e) if error_status(&e) == Some(reqwest::StatusCode::UNAUTHORIZED) => {
                let tok = self.token(true).await?;
                f(self.client.clone(), tok).await
            }
            r => r,
        }
    }
}
