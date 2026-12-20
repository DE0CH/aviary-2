use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::Duration;

use aviary_contracts::GatewayPolicyConfig;
use aviary_gateway::{GatewayConfig, GatewayState, build_router};
use tokio::net::TcpListener;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse()?))
        .json()
        .init();

    let bind_addr: SocketAddr = std::env::var("AVIARY_GATEWAY_BIND")
        .unwrap_or_else(|_| "0.0.0.0:8083".to_string())
        .parse()?;
    let orchestrator_base_url = std::env::var("AVIARY_ORCHESTRATOR_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:8082".to_string());
    let gateway_auth_secret = std::env::var("AVIARY_GATEWAY_AUTH_SECRET")
        .unwrap_or_else(|_| "dev-gateway-secret".to_string());
    let internal_auth_secret = std::env::var("AVIARY_INTERNAL_AUTH_SECRET")
        .unwrap_or_else(|_| "dev-internal-secret".to_string());

    let policy_path = std::env::var("AVIARY_GATEWAY_POLICY_FILE")
        .unwrap_or_else(|_| "config/gateway-policy.toml".to_string());
    let raw_policy = tokio::fs::read_to_string(&policy_path).await?;
    let policy: GatewayPolicyConfig = toml::from_str(&raw_policy)?;

    let state = GatewayState::new(GatewayConfig {
        orchestrator_base_url,
        gateway_auth_secret,
        internal_auth_secret,
        jwks_cache_ttl: Duration::from_secs(60),
        liveness_cache_ttl: Duration::from_secs(15),
        policy,
        secret_overrides: HashMap::new(),
    })?;

    let proxy_bind_addr: SocketAddr = std::env::var("AVIARY_GATEWAY_PROXY_BIND")
        .unwrap_or_else(|_| "0.0.0.0:8084".to_string())
        .parse()?;
    let proxy_state = state.clone();
    tokio::spawn(async move {
        if let Err(e) =
            aviary_gateway::connect_proxy::serve_connect_proxy(proxy_bind_addr, proxy_state).await
        {
            tracing::error!(error = %e, "CONNECT proxy listener exited");
        }
    });

    let app = build_router(state);
    let listener = TcpListener::bind(bind_addr).await?;
    info!(%bind_addr, "aviary-gateway listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    info!("aviary-gateway drained cleanly");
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
    info!("aviary-gateway received shutdown signal, draining in-flight requests");
}
