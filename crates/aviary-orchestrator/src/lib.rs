pub mod compute;
pub mod identity;
pub mod state_store;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use aviary_contracts::{
    CONTRACT_VERSION, ControlInput, EnsureSandboxRequest, ErrorEnvelope, FailureCategory,
    HEADER_CONVERSATION_ID, HEADER_CORRELATION_ID, HEADER_GATEWAY_AUTH, HEADER_INTERNAL_AUTH,
    HEADER_LEASE_EPOCH, HEADER_SANDBOX_ID, JwkSet, SandboxBootHandshake,
    SandboxBootHandshakeResponse, SandboxLifecycleNotification, SandboxLivenessResponse,
    SandboxState, SandboxStatusResponse, StateSnapshotMeta, StopSandboxRequest, WarmHintRequest,
};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use tokio::sync::RwLock;
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::compute::{ComputeBackend, LaunchSpec};
use crate::identity::SandboxSigner;
use crate::state_store::StateStore;

#[derive(Debug, Clone)]
pub struct OrchestratorConfig {
    pub issuer: String,
    pub internal_auth_secret: String,
    pub gateway_auth_secret: String,
    pub server_base_url: String,
    pub sandbox_gateway_url: String,
    pub token_ttl_secs: i64,
    pub idle_timeout_secs: u64,
}

#[derive(Debug, Clone)]
struct SandboxRecord {
    sandbox_id: Uuid,
    conversation_id: Uuid,
    _user_id: String,
    lease_epoch: i64,
    state: SandboxState,
    contract_version: String,
    provider_handle: Option<String>,
    control_url: Option<String>,
    detail: String,
    boot_ms: Option<u64>,
    updated_at: DateTime<Utc>,
}

#[derive(Clone)]
pub struct OrchestratorState {
    config: Arc<OrchestratorConfig>,
    signer: Arc<SandboxSigner>,
    compute: Arc<dyn ComputeBackend>,
    state_store: Arc<dyn StateStore>,
    sandboxes: Arc<RwLock<HashMap<Uuid, SandboxRecord>>>,
    latest_lease_by_conv: Arc<RwLock<HashMap<Uuid, i64>>>,
    client: reqwest::Client,
    draining: Arc<AtomicBool>,
}

impl OrchestratorState {
    pub fn new(
        config: OrchestratorConfig,
        signer: SandboxSigner,
        compute: Arc<dyn ComputeBackend>,
        state_store: Arc<dyn StateStore>,
    ) -> anyhow::Result<Self> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .build()?;

        Ok(Self {
            config: Arc::new(config),
            signer: Arc::new(signer),
            compute,
            state_store,
            sandboxes: Arc::new(RwLock::new(HashMap::new())),
            latest_lease_by_conv: Arc::new(RwLock::new(HashMap::new())),
            client,
            draining: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn begin_drain(&self) {
        self.draining.store(true, Ordering::SeqCst);
    }

    pub fn jwk_set(&self) -> JwkSet {
        self.signer.jwk_set()
    }

    async fn notify_server(&self, notif: SandboxLifecycleNotification) {
        let url = format!(
            "{}/internal/v1/sandbox-lifecycle",
            self.config.server_base_url.trim_end_matches('/')
        );
        let res = self
            .client
            .post(&url)
            .header(HEADER_INTERNAL_AUTH, &self.config.internal_auth_secret)
            .header(HEADER_CORRELATION_ID, &notif.correlation_id)
            .json(&notif)
            .send()
            .await;

        if let Err(e) = res {
            warn!(
                sandbox_id = %notif.sandbox_id,
                error = %e,
                "failed to notify conversation server of sandbox lifecycle transition"
            );
        }
    }
}

pub fn build_router(state: OrchestratorState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/.well-known/jwks.json", get(jwks))
        .route("/internal/v1/sandboxes/ensure", post(ensure_sandbox))
        .route("/internal/v1/sandboxes/stop", post(stop_sandbox))
        .route(
            "/internal/v1/sandboxes/{sandbox_id}/status",
            get(get_status),
        )
        .route(
            "/internal/v1/sandboxes/{sandbox_id}/liveness",
            get(get_liveness),
        )
        .route(
            "/internal/v1/sandboxes/{sandbox_id}/handshake",
            post(boot_handshake),
        )
        .route(
            "/internal/v1/sandboxes/{sandbox_id}/control",
            post(forward_control),
        )
        .route(
            "/internal/v1/sandboxes/{sandbox_id}/agy-auth",
            get(get_agy_auth),
        )
        .route("/internal/v1/warm-hints", post(receive_warm_hint))
        .route(
            "/internal/v1/state/{conversation_id}",
            put(upload_state).get(download_state),
        )
        .with_state(state)
}

async fn healthz() -> &'static str {
    "ok"
}

async fn readyz(State(state): State<OrchestratorState>) -> StatusCode {
    if state.draining.load(Ordering::SeqCst) {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::OK
    }
}

async fn jwks(State(state): State<OrchestratorState>) -> axum::Json<JwkSet> {
    axum::Json(state.jwk_set())
}

fn correlation_id(headers: &HeaderMap) -> String {
    headers
        .get(HEADER_CORRELATION_ID)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .unwrap_or_else(|| Uuid::new_v4().to_string())
}

fn require_internal_auth(
    state: &OrchestratorState,
    headers: &HeaderMap,
    cid: &str,
) -> Result<(), Response> {
    let provided = headers
        .get(HEADER_INTERNAL_AUTH)
        .and_then(|v| v.to_str().ok());
    if provided != Some(state.config.internal_auth_secret.as_str()) {
        return Err((
            StatusCode::UNAUTHORIZED,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::PolicyRefusal,
                "invalid_internal_auth",
                "Missing or invalid internal service token",
                cid,
                false,
            )),
        )
            .into_response());
    }
    Ok(())
}

fn require_gateway_auth(
    state: &OrchestratorState,
    headers: &HeaderMap,
    cid: &str,
) -> Result<(Uuid, Uuid, i64), Response> {
    let gw = headers
        .get(HEADER_GATEWAY_AUTH)
        .and_then(|v| v.to_str().ok());
    if gw != Some(state.config.gateway_auth_secret.as_str()) {
        return Err((
            StatusCode::UNAUTHORIZED,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::PolicyRefusal,
                "invalid_gateway_auth",
                "Sandbox calls must traverse the Egress & Policy Gateway",
                cid,
                false,
            )),
        )
            .into_response());
    }
    let sandbox_id = headers
        .get(HEADER_SANDBOX_ID)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| Uuid::parse_str(s).ok());
    let conv_id = headers
        .get(HEADER_CONVERSATION_ID)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| Uuid::parse_str(s).ok());
    let lease_epoch = headers
        .get(HEADER_LEASE_EPOCH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<i64>().ok());

    match (sandbox_id, conv_id, lease_epoch) {
        (Some(s), Some(c), Some(e)) => Ok((s, c, e)),
        _ => Err((
            StatusCode::BAD_REQUEST,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::PolicyRefusal,
                "missing_verified_sandbox_identity",
                "Gateway identity headers are incomplete",
                cid,
                false,
            )),
        )
            .into_response()),
    }
}

async fn ensure_sandbox(
    State(state): State<OrchestratorState>,
    headers: HeaderMap,
    axum::Json(req): axum::Json<EnsureSandboxRequest>,
) -> Response {
    let cid = if req.correlation_id.is_empty() {
        correlation_id(&headers)
    } else {
        req.correlation_id.clone()
    };
    if let Err(resp) = require_internal_auth(&state, &headers, &cid) {
        return resp;
    }
    if state.draining.load(Ordering::SeqCst) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::Infrastructure,
                "orchestrator_draining",
                "Orchestrator is draining and not accepting new sandbox leases",
                cid,
                true,
            )),
        )
            .into_response();
    }

    let sandbox_id = Uuid::new_v4();
    let now = Utc::now();

    let token = match state.signer.mint_sandbox_token(
        sandbox_id,
        req.conversation_id,
        &req.user_id,
        req.lease_epoch,
        CONTRACT_VERSION,
        state.config.token_ttl_secs,
    ) {
        Ok(t) => t,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                axum::Json(ErrorEnvelope::new(
                    FailureCategory::Infrastructure,
                    "token_mint_failed",
                    format!("Failed to sign sandbox identity token: {e}"),
                    cid,
                    true,
                )),
            )
                .into_response();
        }
    };

    // Fence older sandboxes for this conversation
    {
        let mut latest = state.latest_lease_by_conv.write().await;
        latest.insert(req.conversation_id, req.lease_epoch);
    }

    let record = SandboxRecord {
        sandbox_id,
        conversation_id: req.conversation_id,
        _user_id: req.user_id.clone(),
        lease_epoch: req.lease_epoch,
        state: SandboxState::Starting,
        contract_version: CONTRACT_VERSION.to_string(),
        provider_handle: None,
        control_url: None,
        detail: "Provisioning isolated compute".to_string(),
        boot_ms: None,
        updated_at: now,
    };

    {
        let mut map = state.sandboxes.write().await;
        // Mark any previous active sandbox for this conversation as Stopped
        for existing in map.values_mut() {
            if existing.conversation_id == req.conversation_id
                && existing.state != SandboxState::Stopped
            {
                existing.state = SandboxState::Stopped;
                existing.detail = "Superseded by newer sandbox lease".to_string();
                existing.updated_at = now;
            }
        }
        map.insert(sandbox_id, record.clone());
    }

    // Asynchronous provisioning — NEVER blocks caller on compute startup
    let bg_state = state.clone();
    let launch_spec = LaunchSpec {
        sandbox_id,
        conversation_id: req.conversation_id,
        user_id: req.user_id,
        lease_epoch: req.lease_epoch,
        harness: req.harness,
        model: req.model,
        project_repo_url: req.project_repo_url,
        project_branch: req.project_branch,
        sandbox_token: token,
        gateway_base_url: state.config.sandbox_gateway_url.clone(),
        contract_version: CONTRACT_VERSION.to_string(),
        correlation_id: cid.clone(),
    };

    tokio::spawn(async move {
        match bg_state.compute.launch(launch_spec).await {
            Ok(handle) => {
                info!(%sandbox_id, provider_handle = %handle.provider_id, "sandbox compute launched");
                let mut map = bg_state.sandboxes.write().await;
                if let Some(rec) = map.get_mut(&sandbox_id) {
                    rec.provider_handle = Some(handle.provider_id);
                    rec.detail = handle.detail;
                    rec.updated_at = Utc::now();
                }
            }
            Err(e) => {
                error!(%sandbox_id, error = %e, "sandbox compute launch failed");
                let notif = {
                    let mut map = bg_state.sandboxes.write().await;
                    if let Some(rec) = map.get_mut(&sandbox_id) {
                        rec.state = SandboxState::Stopped;
                        rec.detail = format!("Provisioning failed: {e}");
                        rec.updated_at = Utc::now();
                        Some(SandboxLifecycleNotification {
                            conversation_id: rec.conversation_id,
                            sandbox_id,
                            lease_epoch: rec.lease_epoch,
                            state: SandboxState::Stopped,
                            detail: rec.detail.clone(),
                            boot_ms: None,
                            correlation_id: cid.clone(),
                        })
                    } else {
                        None
                    }
                };
                if let Some(n) = notif {
                    bg_state.notify_server(n).await;
                }
            }
        }
    });

    let status_resp = SandboxStatusResponse {
        sandbox_id,
        conversation_id: record.conversation_id,
        lease_epoch: record.lease_epoch,
        state: SandboxState::Starting,
        contract_version: record.contract_version,
        detail: record.detail,
        boot_ms: None,
        updated_at: now,
    };

    (StatusCode::ACCEPTED, axum::Json(status_resp)).into_response()
}

async fn stop_sandbox(
    State(state): State<OrchestratorState>,
    headers: HeaderMap,
    axum::Json(req): axum::Json<StopSandboxRequest>,
) -> Response {
    let cid = if req.correlation_id.is_empty() {
        correlation_id(&headers)
    } else {
        req.correlation_id.clone()
    };
    if let Err(resp) = require_internal_auth(&state, &headers, &cid) {
        return resp;
    }

    let (provider_handle, notif) = {
        let mut map = state.sandboxes.write().await;
        let Some(rec) = map.get_mut(&req.sandbox_id) else {
            return (
                StatusCode::NOT_FOUND,
                axum::Json(ErrorEnvelope::new(
                    FailureCategory::Infrastructure,
                    "sandbox_not_found",
                    "Sandbox not found",
                    cid,
                    false,
                )),
            )
                .into_response();
        };
        rec.state = SandboxState::Stopped;
        rec.detail = format!("Stopped: {}", req.reason);
        rec.updated_at = Utc::now();
        (
            rec.provider_handle.clone(),
            SandboxLifecycleNotification {
                conversation_id: rec.conversation_id,
                sandbox_id: rec.sandbox_id,
                lease_epoch: rec.lease_epoch,
                state: SandboxState::Stopped,
                detail: rec.detail.clone(),
                boot_ms: rec.boot_ms,
                correlation_id: cid.clone(),
            },
        )
    };

    if let Some(handle) = provider_handle
        && let Err(e) = state.compute.terminate(&handle).await
    {
        warn!(sandbox_id = %req.sandbox_id, error = %e, "error terminating compute handle");
    }

    state.notify_server(notif).await;
    StatusCode::NO_CONTENT.into_response()
}

async fn get_status(
    State(state): State<OrchestratorState>,
    headers: HeaderMap,
    Path(sandbox_id): Path<Uuid>,
) -> Response {
    let cid = correlation_id(&headers);
    if let Err(resp) = require_internal_auth(&state, &headers, &cid) {
        return resp;
    }
    let map = state.sandboxes.read().await;
    match map.get(&sandbox_id) {
        Some(rec) => axum::Json(SandboxStatusResponse {
            sandbox_id: rec.sandbox_id,
            conversation_id: rec.conversation_id,
            lease_epoch: rec.lease_epoch,
            state: rec.state,
            contract_version: rec.contract_version.clone(),
            detail: rec.detail.clone(),
            boot_ms: rec.boot_ms,
            updated_at: rec.updated_at,
        })
        .into_response(),
        None => (
            StatusCode::NOT_FOUND,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::Infrastructure,
                "sandbox_not_found",
                "Sandbox not found",
                cid,
                false,
            )),
        )
            .into_response(),
    }
}

async fn get_liveness(
    State(state): State<OrchestratorState>,
    headers: HeaderMap,
    Path(sandbox_id): Path<Uuid>,
) -> Response {
    let cid = correlation_id(&headers);
    if let Err(resp) = require_internal_auth(&state, &headers, &cid) {
        return resp;
    }
    let map = state.sandboxes.read().await;
    let Some(rec) = map.get(&sandbox_id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let active = matches!(rec.state, SandboxState::Starting | SandboxState::Ready);
    axum::Json(SandboxLivenessResponse {
        sandbox_id: rec.sandbox_id,
        conversation_id: rec.conversation_id,
        lease_epoch: rec.lease_epoch,
        active,
        state: rec.state,
        checked_at: Utc::now(),
    })
    .into_response()
}

async fn boot_handshake(
    State(state): State<OrchestratorState>,
    headers: HeaderMap,
    Path(sandbox_id): Path<Uuid>,
    axum::Json(req): axum::Json<SandboxBootHandshake>,
) -> Response {
    let cid = correlation_id(&headers);
    let (verified_sandbox_id, conv_id, lease_epoch) =
        match require_gateway_auth(&state, &headers, &cid) {
            Ok(id) => id,
            Err(resp) => return resp,
        };

    if verified_sandbox_id != sandbox_id || req.sandbox_id != sandbox_id {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::PolicyRefusal,
                "sandbox_id_mismatch",
                "Handshake sandbox_id does not match verified token identity",
                cid,
                false,
            )),
        )
            .into_response();
    }

    // Explicit contract version check at live sandbox boundary: fail loudly on mismatch!
    if req.contract_version != CONTRACT_VERSION {
        warn!(
            %sandbox_id,
            sandbox_version = %req.contract_version,
            expected = CONTRACT_VERSION,
            "rejecting sandbox with incompatible contract version"
        );
        return (
            StatusCode::CONFLICT,
            axum::Json(SandboxBootHandshakeResponse {
                accepted: false,
                expected_contract_version: CONTRACT_VERSION.to_string(),
                state_download_path: None,
                state_upload_path: String::new(),
            }),
        )
            .into_response();
    }

    let notif = {
        let mut map = state.sandboxes.write().await;
        let Some(rec) = map.get_mut(&sandbox_id) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        if rec.lease_epoch != lease_epoch || rec.state == SandboxState::Stopped {
            return (
                StatusCode::CONFLICT,
                axum::Json(ErrorEnvelope::new(
                    FailureCategory::PolicyRefusal,
                    "stale_sandbox_lease",
                    "Sandbox lease has been superseded or stopped",
                    cid,
                    false,
                )),
            )
                .into_response();
        }
        rec.state = SandboxState::Ready;
        rec.control_url = Some(req.control_url);
        rec.boot_ms = Some(req.boot_ms);
        rec.detail = format!("Ready in {}ms", req.boot_ms);
        rec.updated_at = Utc::now();

        SandboxLifecycleNotification {
            conversation_id: conv_id,
            sandbox_id,
            lease_epoch,
            state: SandboxState::Ready,
            detail: rec.detail.clone(),
            boot_ms: Some(req.boot_ms),
            correlation_id: cid.clone(),
        }
    };

    state.notify_server(notif).await;

    let has_prior_state = state.state_store.exists(conv_id).await.unwrap_or(false);
    let state_path = format!("/v1/services/orchestrator/internal/v1/state/{conv_id}");

    axum::Json(SandboxBootHandshakeResponse {
        accepted: true,
        expected_contract_version: CONTRACT_VERSION.to_string(),
        state_download_path: has_prior_state.then(|| state_path.clone()),
        state_upload_path: state_path,
    })
    .into_response()
}

async fn forward_control(
    State(state): State<OrchestratorState>,
    headers: HeaderMap,
    Path(sandbox_id): Path<Uuid>,
    axum::Json(input): axum::Json<ControlInput>,
) -> Response {
    let cid = correlation_id(&headers);
    if let Err(resp) = require_internal_auth(&state, &headers, &cid) {
        return resp;
    }

    let control_url = {
        let map = state.sandboxes.read().await;
        let Some(rec) = map.get(&sandbox_id) else {
            return (
                StatusCode::NOT_FOUND,
                axum::Json(ErrorEnvelope::new(
                    FailureCategory::Infrastructure,
                    "sandbox_not_found",
                    "Sandbox not found",
                    cid,
                    false,
                )),
            )
                .into_response();
        };
        if rec.state != SandboxState::Ready {
            return (
                StatusCode::CONFLICT,
                axum::Json(ErrorEnvelope::new(
                    FailureCategory::Infrastructure,
                    "sandbox_not_ready",
                    format!("Sandbox is in state {:?}, not Ready", rec.state),
                    cid,
                    true,
                )),
            )
                .into_response();
        }
        rec.control_url.clone()
    };

    let Some(url) = control_url else {
        return (
            StatusCode::BAD_GATEWAY,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::Infrastructure,
                "missing_control_url",
                "Ready sandbox has no registered control URL",
                cid,
                true,
            )),
        )
            .into_response();
    };

    let resp_result = if url.starts_with("http://10.200.") {
        let gw_internal = std::env::var("AVIARY_GATEWAY_INTERNAL_URL")
            .unwrap_or_else(|_| "http://aviary-gateway.aviary.svc.cluster.local:8083".to_string());
        let relay_url = format!(
            "{}/internal/v1/wg/control",
            gw_internal.trim_end_matches('/')
        );
        state
            .client
            .post(&relay_url)
            .header(HEADER_INTERNAL_AUTH, &state.config.internal_auth_secret)
            .header(HEADER_CORRELATION_ID, &cid)
            .json(&serde_json::json!({
                "target_url": url,
                "payload": input,
            }))
            .send()
            .await
    } else {
        state
            .client
            .post(&url)
            .header(HEADER_CORRELATION_ID, &cid)
            .json(&input)
            .send()
            .await
    };

    match resp_result {
        Ok(resp) if resp.status().is_success() => StatusCode::ACCEPTED.into_response(),
        Ok(resp) => (
            StatusCode::BAD_GATEWAY,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::Infrastructure,
                "supervisor_rejected_control",
                format!("Supervisor returned HTTP {}", resp.status()),
                cid,
                true,
            )),
        )
            .into_response(),
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::Infrastructure,
                "supervisor_unreachable",
                format!("Failed to reach sandbox supervisor: {e}"),
                cid,
                true,
            )),
        )
            .into_response(),
    }
}

async fn get_agy_auth(
    State(state): State<OrchestratorState>,
    headers: HeaderMap,
    Path(sandbox_id): Path<Uuid>,
) -> Response {
    let cid = correlation_id(&headers);
    let (verified_sandbox_id, _conv_id, _lease_epoch) =
        match require_gateway_auth(&state, &headers, &cid) {
            Ok(id) => id,
            Err(resp) => return resp,
        };
    if verified_sandbox_id != sandbox_id {
        return StatusCode::FORBIDDEN.into_response();
    }
    let auth_path = std::env::var("AVIARY_AGY_AUTH_FILE")
        .unwrap_or_else(|_| "/etc/aviary/agy-auth/antigravity-oauth-token-unified".to_string());
    match tokio::fs::read(&auth_path).await {
        Ok(bytes) if !bytes.is_empty() => (StatusCode::OK, bytes).into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn receive_warm_hint(
    State(state): State<OrchestratorState>,
    headers: HeaderMap,
    axum::Json(req): axum::Json<WarmHintRequest>,
) -> Response {
    let cid = correlation_id(&headers);
    if let Err(resp) = require_internal_auth(&state, &headers, &cid) {
        return resp;
    }
    // Non-binding internal optimization hint; logged without exposing internal states.
    info!(
        %cid,
        user_id = %req.user_id,
        conversation_id = ?req.conversation_id,
        harness = ?req.harness,
        "received warm hint from client edge"
    );
    StatusCode::ACCEPTED.into_response()
}

async fn upload_state(
    State(state): State<OrchestratorState>,
    headers: HeaderMap,
    Path(conversation_id): Path<Uuid>,
    body: Bytes,
) -> Response {
    let cid = correlation_id(&headers);
    let (sandbox_id, verified_conv_id, lease_epoch) =
        match require_gateway_auth(&state, &headers, &cid) {
            Ok(id) => id,
            Err(resp) => return resp,
        };

    if verified_conv_id != conversation_id {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::PolicyRefusal,
                "conversation_scope_mismatch",
                "Sandbox token is not authorized for this conversation's state",
                cid,
                false,
            )),
        )
            .into_response();
    }

    // Fence out stale sandboxes from overwriting newer workspace/harness state
    {
        let latest = state.latest_lease_by_conv.read().await;
        if let Some(&current_epoch) = latest.get(&conversation_id)
            && lease_epoch < current_epoch
        {
            return (
                StatusCode::CONFLICT,
                axum::Json(ErrorEnvelope::new(
                    FailureCategory::PolicyRefusal,
                    "fenced_out_state_write",
                    format!(
                        "Stale lease epoch {lease_epoch} fenced out by active epoch {current_epoch}"
                    ),
                    cid,
                    false,
                )),
            )
                .into_response();
        }
    }

    let mut hasher = Sha256::new();
    hasher.update(&body);
    let sha256 = hex::encode(hasher.finalize());
    let size_bytes = body.len() as u64;

    match state.state_store.put(conversation_id, body).await {
        Ok(state_uri) => axum::Json(StateSnapshotMeta {
            conversation_id,
            sandbox_id,
            lease_epoch,
            state_uri,
            sha256,
            size_bytes,
            harness_session_id: headers
                .get("x-harness-session-id")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string),
            updated_at: Utc::now(),
        })
        .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::Infrastructure,
                "state_upload_failed",
                format!("Failed to persist sandbox state: {e}"),
                cid,
                true,
            )),
        )
            .into_response(),
    }
}

async fn download_state(
    State(state): State<OrchestratorState>,
    headers: HeaderMap,
    Path(conversation_id): Path<Uuid>,
) -> Response {
    let cid = correlation_id(&headers);
    let (_sandbox_id, verified_conv_id, _lease_epoch) =
        match require_gateway_auth(&state, &headers, &cid) {
            Ok(id) => id,
            Err(resp) => return resp,
        };

    if verified_conv_id != conversation_id {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::PolicyRefusal,
                "conversation_scope_mismatch",
                "Sandbox token is not authorized for this conversation's state",
                cid,
                false,
            )),
        )
            .into_response();
    }

    match state.state_store.get(conversation_id).await {
        Ok(Some(bytes)) => (StatusCode::OK, bytes).into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::Infrastructure,
                "state_download_failed",
                format!("Failed to read sandbox state: {e}"),
                cid,
                true,
            )),
        )
            .into_response(),
    }
}
