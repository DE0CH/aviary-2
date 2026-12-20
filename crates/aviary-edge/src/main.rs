use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::PathBuf;

use aviary_contracts::UserProfile;
use aviary_edge::{EdgeConfig, EdgeState, build_router};
use tokio::net::TcpListener;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse()?))
        .json()
        .init();

    let bind_addr: SocketAddr = std::env::var("AVIARY_EDGE_BIND")
        .unwrap_or_else(|_| "0.0.0.0:8080".to_string())
        .parse()?;

    let allowed_github_logins: HashSet<String> = std::env::var("AVIARY_ALLOWED_GITHUB_LOGINS")
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    let dev_user = std::env::var("AVIARY_EDGE_DEV_USER")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|login| UserProfile {
            id: format!("dev:{login}"),
            login,
            avatar_url: None,
        });

    let config = EdgeConfig {
        server_base_url: std::env::var("AVIARY_SERVER_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:8081".to_string()),
        orchestrator_base_url: std::env::var("AVIARY_ORCHESTRATOR_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:8082".to_string()),
        edge_auth_secret: std::env::var("AVIARY_EDGE_AUTH_SECRET")
            .unwrap_or_else(|_| "dev-edge-secret".to_string()),
        internal_auth_secret: std::env::var("AVIARY_INTERNAL_AUTH_SECRET")
            .unwrap_or_else(|_| "dev-internal-secret".to_string()),
        session_signing_secret: std::env::var("AVIARY_SESSION_SIGNING_SECRET")
            .unwrap_or_else(|_| "dev-session-signing-secret-change-in-prod".to_string()),
        public_base_url: std::env::var("AVIARY_PUBLIC_BASE_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:8080".to_string()),
        github_client_id: std::env::var("GITHUB_OAUTH_CLIENT_ID")
            .ok()
            .filter(|s| !s.is_empty()),
        github_client_secret: std::env::var("GITHUB_OAUTH_CLIENT_SECRET")
            .ok()
            .filter(|s| !s.is_empty()),
        allowed_github_logins,
        static_dir: std::env::var("AVIARY_STATIC_DIR")
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from),
        cookie_secure: std::env::var("AVIARY_COOKIE_SECURE")
            .map(|v| v == "true" || v == "1")
            .unwrap_or(false),
        dev_user,
    };

    let state = EdgeState::new(config)?;
    let app = build_router(state);

    let listener = TcpListener::bind(bind_addr).await?;
    info!(%bind_addr, "aviary-edge listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    info!("aviary-edge drained cleanly");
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
    info!("aviary-edge received shutdown signal, draining");
}
