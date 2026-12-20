pub mod adapters;
pub mod git_checkpoint;
pub mod hygiene;
pub mod sync;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use aviary_contracts::{
    CONTRACT_VERSION, ControlInput, HEADER_CORRELATION_ID, HarnessEventKind, HarnessKind,
    IngestEventItem, IngestEventsRequest, SandboxBootHandshake, SandboxBootHandshakeResponse,
};
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, mpsc};
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::adapters::{
    AdapterContext, AntigravityAdapter, ClaudeCodeAdapter, HarnessAdapter, SyntheticAdapter,
};
use crate::git_checkpoint::{capture_turn_checkpoint, init_workspace_git};
use crate::hygiene::{
    ContextHygieneTracker, apply_supervisor_oom_protection, materialize_layered_instructions,
};
use crate::sync::{restore_state_archive, snapshot_state_archive};

#[derive(Debug, Clone)]
pub struct SupervisorConfig {
    pub sandbox_id: Uuid,
    pub conversation_id: Uuid,
    pub lease_epoch: i64,
    pub harness: HarnessKind,
    pub model: Option<String>,
    pub project_repo_url: Option<String>,
    pub project_branch: Option<String>,
    pub sandbox_token: String,
    pub gateway_base_url: String,
    pub contract_version: String,
    pub workspace_dir: PathBuf,
    pub session_state_dir: PathBuf,
    pub bind_addr: SocketAddr,
    /// Optional advertised control URL (e.g. `http://10.200.x.y:9000/control` over WireGuard).
    pub advertise_control_url: Option<String>,
}

#[derive(Clone)]
struct ControlState {
    tx: mpsc::Sender<ControlInput>,
}

pub async fn run_supervisor(config: SupervisorConfig) -> anyhow::Result<()> {
    let boot_started = Instant::now();

    // 1. Tiered memory protection: shield supervisor process from OOM killer first
    apply_supervisor_oom_protection();

    tokio::fs::create_dir_all(&config.workspace_dir).await?;
    tokio::fs::create_dir_all(&config.session_state_dir).await?;

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(60))
        .build()?;

    // 2. Bind control listener before boot handshake so Orchestrator can reach us immediately
    let (control_tx, mut control_rx) = mpsc::channel::<ControlInput>(64);
    let control_router = Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/control", post(receive_control))
        .with_state(ControlState { tx: control_tx });

    let listener = TcpListener::bind(config.bind_addr).await?;
    let local_addr = listener.local_addr()?;
    let control_url = config
        .advertise_control_url
        .clone()
        .unwrap_or_else(|| format!("http://{local_addr}/control"));

    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, control_router).await;
    });

    // 3. Boot handshake via Egress & Policy Gateway -> Sandbox Orchestrator
    let boot_ms = boot_started.elapsed().as_millis() as u64;
    let handshake_url = format!(
        "{}/v1/services/orchestrator/internal/v1/sandboxes/{}/handshake",
        config.gateway_base_url.trim_end_matches('/'),
        config.sandbox_id
    );
    let handshake_req = SandboxBootHandshake {
        sandbox_id: config.sandbox_id,
        contract_version: config.contract_version.clone(),
        control_url: control_url.clone(),
        boot_ms,
    };

    let resp = client
        .post(&handshake_url)
        .bearer_auth(&config.sandbox_token)
        .json(&handshake_req)
        .send()
        .await?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        anyhow::bail!(
            "boot handshake rejected (status={status}, contract={}): {body}",
            config.contract_version
        );
    }

    let handshake_resp: SandboxBootHandshakeResponse = resp.json().await?;
    if !handshake_resp.accepted {
        anyhow::bail!(
            "incompatible sandbox contract version '{}' (expected '{}')",
            config.contract_version,
            handshake_resp.expected_contract_version
        );
    }

    info!(
        sandbox_id = %config.sandbox_id,
        %control_url,
        boot_ms,
        contract_version = CONTRACT_VERSION,
        "sandbox supervisor handshake accepted"
    );

    // 4. Restore prior externalized workspace & native harness state if present
    if let Some(download_path) = &handshake_resp.state_download_path {
        let dl_url = format!(
            "{}{}",
            config.gateway_base_url.trim_end_matches('/'),
            download_path
        );
        match client
            .get(&dl_url)
            .bearer_auth(&config.sandbox_token)
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => {
                if let Ok(bytes) = r.bytes().await {
                    if let Err(e) = restore_state_archive(
                        &bytes,
                        &config.workspace_dir,
                        &config.session_state_dir,
                    ) {
                        warn!(error = %e, "failed to restore externalized state archive");
                    } else {
                        info!(
                            bytes = bytes.len(),
                            "restored externalized workspace & harness state"
                        );
                    }
                }
            }
            _ => {}
        }
    }

    // 4.5. Initialize Git workspace + optional project repo clone for per-turn checkpoints
    let proxy_url = {
        let host = config
            .gateway_base_url
            .trim_start_matches("http://")
            .trim_start_matches("https://")
            .split('/')
            .next()
            .unwrap_or("10.200.0.1:8083")
            .split(':')
            .next()
            .unwrap_or("10.200.0.1");
        format!("http://sandbox:{}@{host}:8084", config.sandbox_token)
    };
    init_workspace_git(
        &config.workspace_dir,
        config.project_repo_url.as_deref(),
        config.project_branch.as_deref(),
        config.project_repo_url.as_ref().map(|_| proxy_url.as_str()),
    )
    .await;

    // 5. Instantiate pluggable HarnessAdapter
    let adapter: Arc<dyn HarnessAdapter> = match config.harness {
        HarnessKind::ClaudeCode => Arc::new(ClaudeCodeAdapter::new()),
        HarnessKind::Antigravity => Arc::new(AntigravityAdapter::new()),
        HarnessKind::Synthetic => Arc::new(SyntheticAdapter::new()),
    };

    let adapter_ctx = AdapterContext {
        sandbox_id: config.sandbox_id,
        workspace_dir: config.workspace_dir.clone(),
        session_state_dir: config.session_state_dir.clone(),
        gateway_base_url: config.gateway_base_url.clone(),
        sandbox_token: config.sandbox_token.clone(),
        model: config.model.clone(),
    };

    let mut hygiene = ContextHygieneTracker::new(512 * 1024); // Compact at 512 KiB idle threshold
    let state_upload_url = format!(
        "{}{}",
        config.gateway_base_url.trim_end_matches('/'),
        handshake_resp.state_upload_path
    );
    let ingest_url = format!(
        "{}/v1/services/conversation-server/internal/v1/conversations/{}/events",
        config.gateway_base_url.trim_end_matches('/'),
        config.conversation_id
    );

    let active_turn_lock = Arc::new(Mutex::new(()));

    // 6. Main control loop + continuous state sync + graceful drain
    let mut sync_interval = tokio::time::interval(Duration::from_secs(30));
    sync_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            maybe_ctrl = control_rx.recv() => {
                let Some(ctrl) = maybe_ctrl else { break; };
                let correlation_id = match &ctrl {
                    ControlInput::SendMessage { correlation_id, .. }
                    | ControlInput::AnswerPrompt { correlation_id, .. }
                    | ControlInput::Interrupt { correlation_id, .. }
                    | ControlInput::CompactContext { correlation_id } => correlation_id.clone(),
                };

                let turn_index = match &ctrl {
                    ControlInput::SendMessage { turn_index, .. } => *turn_index,
                    _ => 0,
                };
                let is_send_message = matches!(&ctrl, ControlInput::SendMessage { .. });

                if let ControlInput::SendMessage { instructions, text, .. } = &ctrl {
                    hygiene.record_bytes(text.len() as u64);
                    if let Err(e) = materialize_layered_instructions(&config.workspace_dir, instructions).await {
                        warn!(error = %e, "failed to materialize layered instructions");
                    }
                }

                let (ev_tx, mut ev_rx) = mpsc::channel::<HarnessEventKind>(128);
                let client_for_emit = client.clone();
                let ingest_url_clone = ingest_url.clone();
                let token_clone = config.sandbox_token.clone();
                let lease_epoch = config.lease_epoch;
                let cid_clone = correlation_id.clone();

                let forwarder = tokio::spawn(async move {
                    while let Some(kind) = ev_rx.recv().await {
                        let req = IngestEventsRequest {
                            lease_epoch,
                            events: vec![IngestEventItem {
                                id: Uuid::new_v4(),
                                correlation_id: cid_clone.clone(),
                                turn_index,
                                kind,
                            }],
                        };
                        match client_for_emit
                            .post(&ingest_url_clone)
                            .bearer_auth(&token_clone)
                            .header(HEADER_CORRELATION_ID, &cid_clone)
                            .json(&req)
                            .send()
                            .await
                        {
                            Ok(r) if r.status().is_success() => {}
                            Ok(r) => {
                                warn!(status = %r.status(), "event ingestion rejected by conversation server");
                            }
                            Err(e) => {
                                warn!(error = %e, "failed to forward harness event via gateway");
                            }
                        }
                    }
                });

                let _turn_guard = active_turn_lock.lock().await;
                if let Err(e) = adapter.handle_control(&adapter_ctx, ctrl, ev_tx.clone()).await {
                    error!(error = %e, "harness adapter turn failed");
                    let _ = ev_tx.send(HarnessEventKind::TurnFailed {
                        category: aviary_contracts::FailureCategory::AgentTool,
                        code: "harness_execution_error".to_string(),
                        message: e.to_string(),
                    }).await;
                }
                if is_send_message
                    && let Some(cp_ev) = capture_turn_checkpoint(&config.workspace_dir, turn_index).await
                {
                    let _ = ev_tx.send(cp_ev).await;
                }
                drop(ev_tx);
                let _ = forwarder.await;

                // Continuous externalized state sync at every turn boundary
                if let Err(e) = push_state_snapshot(
                    &client,
                    &state_upload_url,
                    &config.sandbox_token,
                    &config.workspace_dir,
                    &config.session_state_dir,
                    adapter.session_id().await,
                ).await {
                    warn!(error = %e, "post-turn state sync failed");
                }

                // Context hygiene check at safe idle boundary
                if let Some((before, after)) = hygiene.maybe_trigger_compaction() {
                    let req = IngestEventsRequest {
                        lease_epoch: config.lease_epoch,
                        events: vec![IngestEventItem {
                            id: Uuid::new_v4(),
                            correlation_id: correlation_id.clone(),
                            turn_index,
                            kind: HarnessEventKind::ContextCompacted {
                                before_bytes: before,
                                after_bytes: after,
                            },
                        }],
                    };
                    let _ = client
                        .post(&ingest_url)
                        .bearer_auth(&config.sandbox_token)
                        .json(&req)
                        .send()
                        .await;
                }
            }
            _ = sync_interval.tick() => {
                let _ = push_state_snapshot(
                    &client,
                    &state_upload_url,
                    &config.sandbox_token,
                    &config.workspace_dir,
                    &config.session_state_dir,
                    adapter.session_id().await,
                ).await;
            }
            _ = shutdown_signal() => {
                info!("aviary-supervisor received shutdown signal; flushing final state snapshot");
                let _ = push_state_snapshot(
                    &client,
                    &state_upload_url,
                    &config.sandbox_token,
                    &config.workspace_dir,
                    &config.session_state_dir,
                    adapter.session_id().await,
                ).await;
                break;
            }
        }
    }

    server_task.abort();
    Ok(())
}

async fn receive_control(
    State(state): State<ControlState>,
    axum::Json(input): axum::Json<ControlInput>,
) -> StatusCode {
    match state.tx.send(input).await {
        Ok(()) => StatusCode::ACCEPTED,
        Err(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}

async fn push_state_snapshot(
    client: &reqwest::Client,
    upload_url: &str,
    token: &str,
    workspace_dir: &Path,
    session_state_dir: &Path,
    session_id: Option<String>,
) -> anyhow::Result<()> {
    let bytes = snapshot_state_archive(workspace_dir, session_state_dir)?;
    let mut req = client
        .put(upload_url)
        .bearer_auth(token)
        .header("content-type", "application/gzip")
        .body(bytes);
    if let Some(sid) = session_id {
        req = req.header("x-harness-session-id", sid);
    }
    let resp = req.send().await?;
    if !resp.status().is_success() {
        anyhow::bail!("state snapshot upload returned HTTP {}", resp.status());
    }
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
}
