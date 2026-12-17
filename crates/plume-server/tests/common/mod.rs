#![allow(dead_code)]

use std::path::{Path, PathBuf};

use plume_core::bundle::{create_bundle, SaveRoot};
use plume_server::{build_app, AppState, Config};
use tempfile::TempDir;

pub struct TestServer {
    pub base: String,
    pub state: AppState,
    pub library: PathBuf,
    pub client: reqwest::Client,
    _tmp: TempDir,
}

impl TestServer {
    pub async fn start() -> Self {
        Self::start_with(|_| {}).await
    }

    pub async fn start_with(tweak: impl FnOnce(&mut Config)) -> Self {
        Self::start_prepared(|_| {}, tweak).await
    }

    /// `prepare` runs on the library dir before the initial scan.
    pub async fn start_prepared(
        prepare: impl FnOnce(&Path),
        tweak: impl FnOnce(&mut Config),
    ) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let library = tmp.path().join("library");
        std::fs::create_dir_all(&library).unwrap();
        prepare(&library);
        let mut config = Config::for_dirs(&library, tmp.path().join("data"));
        tweak(&mut config);
        let (app, state) = build_app(config).await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Self {
            base: format!("http://{addr}"),
            state,
            library,
            client: reqwest::Client::new(),
            _tmp: tmp,
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}/api/v1{}", self.base, path)
    }

    pub fn get(&self, path: &str) -> reqwest::RequestBuilder {
        self.client.get(self.url(path))
    }
}

pub fn write_game(library: &Path, slug: &str, files: &[(&str, &[u8])], meta: Option<&str>) {
    let dir = library.join(slug);
    for (rel, data) in files {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }
    std::fs::create_dir_all(&dir).unwrap();
    if let Some(m) = meta {
        std::fs::write(dir.join("plume.toml"), m).unwrap();
    }
}

/// Build a real save bundle containing the given files.
pub fn bundle(files: &[(&str, &[u8])]) -> plume_core::bundle::Bundle {
    let tmp = tempfile::tempdir().unwrap();
    for (rel, data) in files {
        let p = tmp.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }
    create_bundle(&[SaveRoot {
        alias: "saves".into(),
        base: tmp.path().to_path_buf(),
        patterns: vec![],
    }])
    .unwrap()
}
