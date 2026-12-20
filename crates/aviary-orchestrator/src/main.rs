use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use aviary_orchestrator::compute::{AwsEc2Backend, ComputeBackend, LocalProcessBackend};
use aviary_orchestrator::identity::SandboxSigner;
use aviary_orchestrator::state_store::{AwsS3StateStore, LocalDirStateStore, StateStore};
use aviary_orchestrator::{OrchestratorConfig, OrchestratorState, build_router};
use tokio::net::TcpListener;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse()?))
        .json()
        .init();

    let bind_addr: SocketAddr = std::env::var("AVIARY_ORCHESTRATOR_BIND")
        .unwrap_or_else(|_| "0.0.0.0:8082".to_string())
        .parse()?;

    let config = OrchestratorConfig {
        issuer: std::env::var("AVIARY_ORCHESTRATOR_ISSUER")
            .unwrap_or_else(|_| "https://aviary-orchestrator.internal".to_string()),
        internal_auth_secret: std::env::var("AVIARY_INTERNAL_AUTH_SECRET")
            .unwrap_or_else(|_| "dev-internal-secret".to_string()),
        gateway_auth_secret: std::env::var("AVIARY_GATEWAY_AUTH_SECRET")
            .unwrap_or_else(|_| "dev-gateway-secret".to_string()),
        server_base_url: std::env::var("AVIARY_SERVER_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:8081".to_string()),
        sandbox_gateway_url: std::env::var("AVIARY_SANDBOX_GATEWAY_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:8083".to_string()),
        token_ttl_secs: std::env::var("AVIARY_SANDBOX_TOKEN_TTL_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(3600),
        idle_timeout_secs: std::env::var("AVIARY_SANDBOX_IDLE_TIMEOUT_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1800),
    };

    let signer = SandboxSigner::generate(&config.issuer)?;

    let compute_mode = std::env::var("AVIARY_COMPUTE_BACKEND").unwrap_or_else(|_| "local".into());
    let compute: Arc<dyn ComputeBackend> = match compute_mode.as_str() {
        "aws_ec2" => Arc::new(AwsEc2Backend::from_env().await?),
        _ => {
            let bin = std::env::var("AVIARY_SUPERVISOR_BIN")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("aviary-supervisor"));
            Arc::new(LocalProcessBackend::new(bin))
        }
    };

    let state_store: Arc<dyn StateStore> = match std::env::var("AVIARY_S3_STATE_BUCKET") {
        Ok(bucket) if !bucket.is_empty() => {
            let prefix =
                std::env::var("AVIARY_S3_STATE_PREFIX").unwrap_or_else(|_| "aviary-2".into());
            Arc::new(AwsS3StateStore::new(bucket, prefix).await)
        }
        _ => {
            let dir = std::env::var("AVIARY_LOCAL_STATE_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| std::env::temp_dir().join("aviary-state"));
            Arc::new(LocalDirStateStore::new(dir))
        }
    };

    let state = OrchestratorState::new(config, signer, compute, state_store)?;
    let drain_state = state.clone();
    let app = build_router(state);

    let listener = TcpListener::bind(bind_addr).await?;
    info!(%bind_addr, %compute_mode, "aviary-orchestrator listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            shutdown_signal().await;
            drain_state.begin_drain();
        })
        .await?;

    info!("aviary-orchestrator drained cleanly");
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
    info!("aviary-orchestrator received shutdown signal, draining");
}
