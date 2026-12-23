use ff_core::Config;
use ff_db::Database;
use ff_server::{build_router, AppState};
use ff_tg::ClientPool;
use std::net::SocketAddr;
use std::sync::Arc;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let config = Arc::new(Config::from_env()?);
    let db = Database::connect(&config.database_url, &config.database_name).await?;
    let tg_pool = ClientPool::new();

    tg_pool
        .connect_bot(0, config.api_id, &config.api_hash, &config.bot_token)
        .await?;

    for (idx, token) in config.multi_tokens.iter().enumerate() {
        tg_pool
            .connect_bot(idx + 1, config.api_id, &config.api_hash, token)
            .await?;
    }

    let state = AppState {
        config: Arc::clone(&config),
        db: db.clone(),
        tg_pool: tg_pool.clone(),
    };

    let addr: SocketAddr = format!("{}:{}", config.bind_address, config.port).parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    info!("FlashFile-Rust HTTP server listening on http://{addr}");

    let bot_handle = tokio::spawn(ff_bot::run_bot(Arc::clone(&config), db, tg_pool));
    let server_handle = tokio::spawn(async move {
        axum::serve(listener, build_router(state))
            .with_graceful_shutdown(shutdown_signal())
            .await
    });

    tokio::select! {
        res = bot_handle => { res??; }
        res = server_handle => { res??; }
    }

    Ok(())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    info!("Shutdown signal received, draining active connections...");
}
