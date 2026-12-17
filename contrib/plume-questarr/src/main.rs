use clap::Parser;
use plume_questarr::config::{Args, Config};
use plume_questarr::{server, App};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let cfg = Config::resolve(Args::parse())?;
    if cfg.plume_webhook_secret.is_none() {
        tracing::warn!("PLUME_WEBHOOK_SECRET not set: /plume accepts unsigned requests");
    }
    if cfg.questarr_webhook_secret.is_none() {
        tracing::warn!("QUESTARR_WEBHOOK_SECRET not set: /questarr accepts unsigned requests");
    }
    tracing::info!(config = ?cfg, "starting plume-questarr");
    let bind = cfg.bind.clone();
    let app = App::new(cfg)?;
    let bg = tokio::spawn(server::background(app.clone()));
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    tracing::info!(%bind, "listening");
    axum::serve(listener, server::router(app))
        .with_graceful_shutdown(shutdown())
        .await?;
    bg.abort();
    tracing::info!("shut down");
    Ok(())
}

async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
