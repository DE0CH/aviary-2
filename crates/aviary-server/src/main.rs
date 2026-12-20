use std::net::SocketAddr;
use std::sync::Arc;

use aviary_server::store::{ConversationStore, InMemoryConversationStore, PgConversationStore};
use aviary_server::{ServerConfig, ServerState, build_router};
use tokio::net::TcpListener;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse()?))
        .json()
        .init();

    let bind_addr: SocketAddr = std::env::var("AVIARY_SERVER_BIND")
        .unwrap_or_else(|_| "0.0.0.0:8081".to_string())
        .parse()?;

    let config = ServerConfig {
        deployment_name: std::env::var("AVIARY_DEPLOYMENT_NAME")
            .unwrap_or_else(|_| "Aviary 2".to_string()),
        orchestrator_base_url: std::env::var("AVIARY_ORCHESTRATOR_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:8082".to_string()),
        edge_auth_secret: std::env::var("AVIARY_EDGE_AUTH_SECRET")
            .unwrap_or_else(|_| "dev-edge-secret".to_string()),
        gateway_auth_secret: std::env::var("AVIARY_GATEWAY_AUTH_SECRET")
            .unwrap_or_else(|_| "dev-gateway-secret".to_string()),
        internal_auth_secret: std::env::var("AVIARY_INTERNAL_AUTH_SECRET")
            .unwrap_or_else(|_| "dev-internal-secret".to_string()),
        harnesses: ServerConfig::default_harnesses(),
        org_instructions: vec![],
    };

    let store: Arc<dyn ConversationStore> = match std::env::var("DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => {
            info!("connecting to PostgreSQL and running migrations");
            Arc::new(PgConversationStore::connect_and_migrate(&url).await?)
        }
        _ => {
            info!("DATABASE_URL not set; using in-memory conversation store (dev/test mode)");
            Arc::new(InMemoryConversationStore::new())
        }
    };

    let state = ServerState::new(config, store)?;
    let app = build_router(state);

    let listener = TcpListener::bind(bind_addr).await?;
    info!(%bind_addr, "aviary-server listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    info!("aviary-server drained cleanly");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    info!("aviary-server received shutdown signal, draining");
}
