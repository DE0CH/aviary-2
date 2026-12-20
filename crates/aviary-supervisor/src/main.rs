use std::net::SocketAddr;
use std::path::PathBuf;

use aviary_contracts::{CONTRACT_VERSION, HarnessKind};
use aviary_supervisor::{SupervisorConfig, run_supervisor};
use tracing_subscriber::EnvFilter;
use uuid::Uuid;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse()?))
        .json()
        .init();

    let sandbox_id: Uuid = std::env::var("AVIARY_SANDBOX_ID")?.parse()?;
    let conversation_id: Uuid = std::env::var("AVIARY_CONVERSATION_ID")?.parse()?;
    let lease_epoch: i64 = std::env::var("AVIARY_LEASE_EPOCH")?.parse()?;
    let harness = match std::env::var("AVIARY_HARNESS")
        .unwrap_or_else(|_| "claude_code".into())
        .as_str()
    {
        "antigravity" => HarnessKind::Antigravity,
        "synthetic" => HarnessKind::Synthetic,
        _ => HarnessKind::ClaudeCode,
    };

    let config = SupervisorConfig {
        sandbox_id,
        conversation_id,
        lease_epoch,
        harness,
        model: std::env::var("AVIARY_MODEL").ok().filter(|s| !s.is_empty()),
        project_repo_url: std::env::var("AVIARY_PROJECT_REPO_URL")
            .ok()
            .filter(|s| !s.is_empty()),
        project_branch: std::env::var("AVIARY_PROJECT_BRANCH")
            .ok()
            .filter(|s| !s.is_empty()),
        sandbox_token: std::env::var("AVIARY_SANDBOX_TOKEN")?,
        gateway_base_url: std::env::var("AVIARY_GATEWAY_URL")?,
        contract_version: std::env::var("AVIARY_CONTRACT_VERSION")
            .unwrap_or_else(|_| CONTRACT_VERSION.to_string()),
        workspace_dir: std::env::var("AVIARY_WORKSPACE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/workspace")),
        session_state_dir: std::env::var("AVIARY_SESSION_STATE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/var/lib/aviary/session")),
        bind_addr: std::env::var("AVIARY_SUPERVISOR_BIND")
            .unwrap_or_else(|_| "0.0.0.0:9000".to_string())
            .parse::<SocketAddr>()?,
        advertise_control_url: std::env::var("AVIARY_CONTROL_ADVERTISE_URL")
            .ok()
            .filter(|s| !s.is_empty()),
    };

    run_supervisor(config).await
}
