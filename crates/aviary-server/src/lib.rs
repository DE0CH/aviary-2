pub mod store;

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use aviary_contracts::{
    AnswerPromptRequest, BootstrapResponse, CONTRACT_VERSION, CapturedEvent, ControlInput,
    ConversationSummary, CreateConversationRequest, CreateProjectRequest, EnsureSandboxRequest,
    ErrorEnvelope, FailureCategory, ForkConversationRequest, HEADER_CONVERSATION_ID,
    HEADER_CORRELATION_ID, HEADER_EDGE_AUTH, HEADER_GATEWAY_AUTH, HEADER_INTERNAL_AUTH,
    HEADER_LEASE_EPOCH, HEADER_SANDBOX_ID, HEADER_USER_AVATAR, HEADER_USER_ID, HEADER_USER_LOGIN,
    HarnessCatalogItem, HarnessEventKind, HarnessKind, IngestEventsRequest, IngestEventsResponse,
    InstructionLayer, InterruptRequest, LayeredInstruction, SandboxLifecycleNotification,
    SandboxState, SandboxStatusResponse, SearchResponse, SendMessageRequest, StopSandboxRequest,
    TurnRangeDiffResponse, UpdateProjectRequest, UserProfile,
};
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use futures::stream::Stream;
use serde::Deserialize;
use tokio::sync::{RwLock, broadcast};
use tracing::{info, warn};
use uuid::Uuid;

use crate::store::{AppendEventInput, ConversationStore, NewConversation, StoreError};

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub deployment_name: String,
    pub orchestrator_base_url: String,
    pub edge_auth_secret: String,
    pub gateway_auth_secret: String,
    pub internal_auth_secret: String,
    pub harnesses: Vec<HarnessCatalogItem>,
    pub org_instructions: Vec<LayeredInstruction>,
}

impl ServerConfig {
    pub fn default_harnesses() -> Vec<HarnessCatalogItem> {
        vec![
            HarnessCatalogItem {
                kind: HarnessKind::ClaudeCode,
                display_name: "Claude Code".to_string(),
                description: "Claude Code CLI via OpenRouter (DeepSeek & GLM models)".to_string(),
                default_model: "deepseek/deepseek-v4.1-flash".to_string(),
                models: vec![
                    "deepseek/deepseek-v4.1-flash".to_string(),
                    "deepseek/deepseek-v4-pro".to_string(),
                    "z-ai/glm-5.3".to_string(),
                    "z-ai/glm-5.3-prime".to_string(),
                ],
            },
            HarnessCatalogItem {
                kind: HarnessKind::Antigravity,
                display_name: "Antigravity".to_string(),
                description: "Antigravity CLI powered by Gemini 4 Neon (Google subscription)"
                    .to_string(),
                default_model: "gemini-4-neon-high".to_string(),
                models: vec![
                    "gemini-4-neon-high".to_string(),
                    "gemini-4-neon-xhigh".to_string(),
                    "gemini-4-neon-medium".to_string(),
                    "gemini-4-neon-low".to_string(),
                ],
            },
        ]
    }
}

#[derive(Clone)]
pub struct ServerState {
    config: Arc<ServerConfig>,
    store: Arc<dyn ConversationStore>,
    client: reqwest::Client,
    channels: Arc<RwLock<HashMap<Uuid, broadcast::Sender<CapturedEvent>>>>,
}

impl ServerState {
    pub fn new(config: ServerConfig, store: Arc<dyn ConversationStore>) -> anyhow::Result<Self> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .build()?;
        Ok(Self {
            config: Arc::new(config),
            store,
            client,
            channels: Arc::new(RwLock::new(HashMap::new())),
        })
    }

    async fn broadcaster(&self, conv_id: Uuid) -> broadcast::Sender<CapturedEvent> {
        {
            let guard = self.channels.read().await;
            if let Some(tx) = guard.get(&conv_id) {
                return tx.clone();
            }
        }
        let mut guard = self.channels.write().await;
        guard
            .entry(conv_id)
            .or_insert_with(|| broadcast::channel(512).0)
            .clone()
    }

    async fn publish_event(&self, ev: CapturedEvent) {
        let tx = self.broadcaster(ev.conversation_id).await;
        let _ = tx.send(ev);
    }

    fn resolve_model(&self, harness: HarnessKind, requested: Option<String>) -> String {
        if let Some(m) = requested
            && !m.trim().is_empty()
        {
            return m;
        }
        self.config
            .harnesses
            .iter()
            .find(|h| h.kind == harness)
            .map(|h| h.default_model.clone())
            .unwrap_or_else(|| "default".to_string())
    }

    async fn ensure_or_dispatch_control(
        &self,
        summary: &ConversationSummary,
        input: ControlInput,
        cid: &str,
    ) -> Result<(), ErrorEnvelope> {
        if summary.sandbox_state == SandboxState::Ready
            && let Some(sandbox_id) = summary.active_sandbox_id
        {
            return self
                .send_control_to_orchestrator(sandbox_id, &input, cid)
                .await;
        }

        // Persist queued control input in PostgreSQL so ANY replica receiving the Ready
        // webhook flushes it reliably (multi-replica safe, survives restarts).
        self.store
            .enqueue_control(summary.id, input)
            .await
            .map_err(|e| {
                ErrorEnvelope::new(
                    FailureCategory::Infrastructure,
                    "control_queue_failed",
                    e.to_string(),
                    cid,
                    true,
                )
            })?;

        if summary.sandbox_state == SandboxState::Starting {
            return Ok(());
        }

        // Allocate a new exclusive lease epoch and request async sandbox provisioning
        let lease_epoch = self.store.allocate_lease(summary.id).await.map_err(|e| {
            ErrorEnvelope::new(
                FailureCategory::Infrastructure,
                "lease_allocation_failed",
                e.to_string(),
                cid,
                true,
            )
        })?;

        let (project_repo_url, project_branch) = if let Some(pid) = summary.project_id {
            match self.store.get_project(pid, &summary.user_id).await {
                Ok(p) => (p.repo_url, Some(p.default_branch)),
                Err(_) => (None, None),
            }
        } else {
            (None, None)
        };

        let req = EnsureSandboxRequest {
            conversation_id: summary.id,
            user_id: summary.user_id.clone(),
            harness: summary.harness,
            model: Some(summary.model.clone()),
            lease_epoch,
            state_uri: None,
            project_repo_url,
            project_branch,
            correlation_id: cid.to_string(),
        };

        let url = format!(
            "{}/internal/v1/sandboxes/ensure",
            self.config.orchestrator_base_url.trim_end_matches('/')
        );
        let resp = self
            .client
            .post(&url)
            .header(HEADER_INTERNAL_AUTH, &self.config.internal_auth_secret)
            .header(HEADER_CORRELATION_ID, cid)
            .json(&req)
            .send()
            .await
            .map_err(|e| {
                ErrorEnvelope::new(
                    FailureCategory::Infrastructure,
                    "orchestrator_unreachable",
                    format!("Failed to request sandbox: {e}"),
                    cid,
                    true,
                )
            })?;

        if !resp.status().is_success() {
            return Err(ErrorEnvelope::new(
                FailureCategory::Infrastructure,
                "orchestrator_rejected_ensure",
                format!("Orchestrator returned HTTP {}", resp.status()),
                cid,
                true,
            ));
        }

        let status: SandboxStatusResponse = resp.json().await.map_err(|e| {
            ErrorEnvelope::new(
                FailureCategory::Infrastructure,
                "invalid_orchestrator_response",
                e.to_string(),
                cid,
                false,
            )
        })?;

        let _ = self
            .store
            .set_sandbox_state(summary.id, status.sandbox_id, lease_epoch, status.state)
            .await;

        if let Ok(ev) = self
            .store
            .append_event(
                AppendEventInput {
                    id: Uuid::new_v4(),
                    conversation_id: summary.id,
                    sandbox_id: Some(status.sandbox_id),
                    lease_epoch,
                    turn_index: summary.turn_count,
                    correlation_id: cid.to_string(),
                    kind: HarnessEventKind::SandboxLifecycle {
                        state: status.state,
                        detail: status.detail,
                        boot_ms: status.boot_ms,
                    },
                },
                false,
            )
            .await
        {
            self.publish_event(ev).await;
        }

        Ok(())
    }

    async fn send_control_to_orchestrator(
        &self,
        sandbox_id: Uuid,
        input: &ControlInput,
        cid: &str,
    ) -> Result<(), ErrorEnvelope> {
        let url = format!(
            "{}/internal/v1/sandboxes/{}/control",
            self.config.orchestrator_base_url.trim_end_matches('/'),
            sandbox_id
        );
        let resp = self
            .client
            .post(&url)
            .header(HEADER_INTERNAL_AUTH, &self.config.internal_auth_secret)
            .header(HEADER_CORRELATION_ID, cid)
            .json(input)
            .send()
            .await
            .map_err(|e| {
                ErrorEnvelope::new(
                    FailureCategory::Infrastructure,
                    "control_dispatch_failed",
                    format!("Failed to forward control input to orchestrator: {e}"),
                    cid,
                    true,
                )
            })?;

        if !resp.status().is_success() {
            return Err(ErrorEnvelope::new(
                FailureCategory::Infrastructure,
                "control_rejected",
                format!(
                    "Orchestrator returned HTTP {} for control input",
                    resp.status()
                ),
                cid,
                true,
            ));
        }
        Ok(())
    }
}

pub fn build_router(state: ServerState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(healthz))
        .route("/api/v1/bootstrap", get(get_bootstrap))
        .route("/api/v1/projects", get(list_projects).post(create_project))
        .route(
            "/api/v1/projects/{id}",
            patch(update_project).delete(delete_project),
        )
        .route(
            "/api/v1/conversations",
            get(list_conversations).post(create_conversation),
        )
        .route("/api/v1/conversations/{id}", get(get_conversation))
        .route(
            "/api/v1/conversations/{id}/diff",
            get(get_conversation_diff),
        )
        .route(
            "/api/v1/conversations/{id}/events",
            get(stream_conversation_events),
        )
        .route("/api/v1/conversations/{id}/messages", post(send_message))
        .route(
            "/api/v1/conversations/{id}/prompts/{prompt_id}/answer",
            post(answer_prompt),
        )
        .route("/api/v1/conversations/{id}/interrupt", post(interrupt_turn))
        .route("/api/v1/conversations/{id}/fork", post(fork_conversation))
        .route(
            "/api/v1/conversations/{id}/sandbox/stop",
            post(stop_conversation_sandbox),
        )
        .route("/api/v1/search", get(search_conversations))
        .route(
            "/internal/v1/conversations/{id}/events",
            post(ingest_sandbox_events),
        )
        .route(
            "/internal/v1/sandbox-lifecycle",
            post(handle_sandbox_lifecycle),
        )
        .with_state(state)
}

async fn healthz() -> &'static str {
    "ok"
}

fn correlation_id(headers: &HeaderMap) -> String {
    headers
        .get(HEADER_CORRELATION_ID)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .unwrap_or_else(|| Uuid::new_v4().to_string())
}

fn extract_verified_user(
    state: &ServerState,
    headers: &HeaderMap,
    cid: &str,
) -> Result<UserProfile, Response> {
    let edge_auth = headers.get(HEADER_EDGE_AUTH).and_then(|v| v.to_str().ok());
    if edge_auth != Some(state.config.edge_auth_secret.as_str()) {
        return Err((
            StatusCode::UNAUTHORIZED,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::PolicyRefusal,
                "unverified_edge_caller",
                "API requests must be authenticated through Client Edge",
                cid,
                false,
            )),
        )
            .into_response());
    }
    let id = headers
        .get(HEADER_USER_ID)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let login = headers
        .get(HEADER_USER_LOGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let avatar_url = headers
        .get(HEADER_USER_AVATAR)
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    match (id, login) {
        (Some(id), Some(login)) if !id.is_empty() => Ok(UserProfile {
            id,
            login,
            avatar_url,
        }),
        _ => Err((
            StatusCode::UNAUTHORIZED,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::PolicyRefusal,
                "missing_user_identity",
                "Verified user identity headers are missing",
                cid,
                false,
            )),
        )
            .into_response()),
    }
}

fn store_err_response(err: StoreError, cid: &str) -> Response {
    match err {
        StoreError::NotFound => (
            StatusCode::NOT_FOUND,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::PolicyRefusal,
                "not_found",
                "Conversation not found",
                cid,
                false,
            )),
        )
            .into_response(),
        StoreError::FencedOut {
            expected_sandbox,
            expected_epoch,
        } => (
            StatusCode::CONFLICT,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::PolicyRefusal,
                "fenced_out",
                format!(
                    "Sandbox is fenced out (active sandbox={expected_sandbox:?}, epoch={expected_epoch})"
                ),
                cid,
                false,
            )),
        )
            .into_response(),
        StoreError::PromptNotFound => (
            StatusCode::NOT_FOUND,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::PolicyRefusal,
                "prompt_not_found",
                "Pending prompt not found or already resolved",
                cid,
                false,
            )),
        )
            .into_response(),
        other => (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::Infrastructure,
                "storage_error",
                other.to_string(),
                cid,
                true,
            )),
        )
            .into_response(),
    }
}

async fn get_bootstrap(State(state): State<ServerState>, headers: HeaderMap) -> Response {
    let cid = correlation_id(&headers);
    let user = match extract_verified_user(&state, &headers, &cid) {
        Ok(u) => u,
        Err(r) => return r,
    };
    let projects = state
        .store
        .list_projects(&user.id)
        .await
        .unwrap_or_default();

    axum::Json(BootstrapResponse {
        user,
        deployment_name: state.config.deployment_name.clone(),
        contract_version: CONTRACT_VERSION.to_string(),
        harnesses: state.config.harnesses.clone(),
        projects,
    })
    .into_response()
}

async fn list_projects(State(state): State<ServerState>, headers: HeaderMap) -> Response {
    let cid = correlation_id(&headers);
    let user = match extract_verified_user(&state, &headers, &cid) {
        Ok(u) => u,
        Err(r) => return r,
    };
    match state.store.list_projects(&user.id).await {
        Ok(list) => axum::Json(list).into_response(),
        Err(e) => store_err_response(e, &cid),
    }
}

async fn create_project(
    State(state): State<ServerState>,
    headers: HeaderMap,
    axum::Json(req): axum::Json<CreateProjectRequest>,
) -> Response {
    let cid = correlation_id(&headers);
    let user = match extract_verified_user(&state, &headers, &cid) {
        Ok(u) => u,
        Err(r) => return r,
    };
    if req.name.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::PolicyRefusal,
                "invalid_project_name",
                "Project name cannot be empty",
                cid,
                false,
            )),
        )
            .into_response();
    }
    match state.store.create_project(&user.id, req).await {
        Ok(p) => (StatusCode::CREATED, axum::Json(p)).into_response(),
        Err(e) => store_err_response(e, &cid),
    }
}

async fn update_project(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    axum::Json(req): axum::Json<UpdateProjectRequest>,
) -> Response {
    let cid = correlation_id(&headers);
    let user = match extract_verified_user(&state, &headers, &cid) {
        Ok(u) => u,
        Err(r) => return r,
    };
    match state.store.update_project(id, &user.id, req).await {
        Ok(p) => axum::Json(p).into_response(),
        Err(e) => store_err_response(e, &cid),
    }
}

async fn delete_project(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    let cid = correlation_id(&headers);
    let user = match extract_verified_user(&state, &headers, &cid) {
        Ok(u) => u,
        Err(r) => return r,
    };
    match state.store.delete_project(id, &user.id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => store_err_response(e, &cid),
    }
}

#[derive(Deserialize)]
struct DiffQuery {
    #[serde(default)]
    from: u32,
    #[serde(default)]
    to: Option<u32>,
}

async fn get_conversation_diff(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Query(query): Query<DiffQuery>,
) -> Response {
    let cid = correlation_id(&headers);
    let user = match extract_verified_user(&state, &headers, &cid) {
        Ok(u) => u,
        Err(r) => return r,
    };
    if let Err(e) = state
        .store
        .get_conversation_summary(id, Some(&user.id))
        .await
    {
        return store_err_response(e, &cid);
    }
    let checkpoints = match state.store.list_checkpoints(id).await {
        Ok(c) => c,
        Err(e) => return store_err_response(e, &cid),
    };

    let latest_turn = checkpoints.iter().map(|c| c.turn_index).max().unwrap_or(0);
    let to_turn = query.to.unwrap_or(latest_turn);
    let from_turn = query.from.min(to_turn);

    let mut files_changed = 0u32;
    let mut insertions = 0u32;
    let mut deletions = 0u32;
    let mut diffs = Vec::new();

    for cp in checkpoints
        .into_iter()
        .filter(|c| c.turn_index > from_turn && c.turn_index <= to_turn)
    {
        files_changed = files_changed.saturating_add(cp.files_changed);
        insertions = insertions.saturating_add(cp.insertions);
        deletions = deletions.saturating_add(cp.deletions);
        if !cp.diff.trim().is_empty() {
            diffs.push(format!(
                "# Turn {} ({})\n{}",
                cp.turn_index, cp.git_ref, cp.diff
            ));
        }
    }

    axum::Json(TurnRangeDiffResponse {
        conversation_id: id,
        from_turn,
        to_turn,
        files_changed,
        insertions,
        deletions,
        diff: diffs.join("\n\n"),
    })
    .into_response()
}

async fn list_conversations(State(state): State<ServerState>, headers: HeaderMap) -> Response {
    let cid = correlation_id(&headers);
    let user = match extract_verified_user(&state, &headers, &cid) {
        Ok(u) => u,
        Err(r) => return r,
    };
    match state.store.list_conversations(&user.id).await {
        Ok(list) => axum::Json(list).into_response(),
        Err(e) => store_err_response(e, &cid),
    }
}

fn derive_fallback_title(prompt: &str) -> String {
    let cleaned = prompt
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("New conversation");
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    let mut title = String::new();
    for w in words {
        if !title.is_empty() && title.len() + 1 + w.len() > 52 {
            break;
        }
        if !title.is_empty() {
            title.push(' ');
        }
        title.push_str(w);
    }
    if title.is_empty() {
        "New conversation".to_string()
    } else {
        title
    }
}

fn spawn_ai_title_task(state: ServerState, conv_id: Uuid, first_message: String) {
    let Ok(api_key) = std::env::var("AVIARY_OPENROUTER_API_KEY") else {
        return;
    };
    if api_key.trim().is_empty() {
        return;
    }
    tokio::spawn(async move {
        let model = std::env::var("AVIARY_TITLE_MODEL")
            .unwrap_or_else(|_| "deepseek/deepseek-v4.1-flash".to_string());
        let body = serde_json::json!({
            "model": model,
            "max_tokens": 24,
            "temperature": 0.2,
            "messages": [
                {
                    "role": "system",
                    "content": "Generate a concise 3-6 word title for this coding task. Output ONLY the plain title with no quotes or punctuation."
                },
                {
                    "role": "user",
                    "content": first_message.chars().take(600).collect::<String>()
                }
            ]
        });
        let resp = state
            .client
            .post("https://openrouter.ai/api/v1/chat/completions")
            .bearer_auth(&api_key)
            .json(&body)
            .timeout(Duration::from_secs(10))
            .send()
            .await;
        if let Ok(r) = resp
            && r.status().is_success()
            && let Ok(json) = r.json::<serde_json::Value>().await
            && let Some(raw) = json
                .pointer("/choices/0/message/content")
                .and_then(|v| v.as_str())
        {
            let clean = raw
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .chars()
                .take(64)
                .collect::<String>();
            if !clean.is_empty() {
                let _ = state.store.update_title(conv_id, clean).await;
            }
        }
    });
}

async fn create_conversation(
    State(state): State<ServerState>,
    headers: HeaderMap,
    axum::Json(req): axum::Json<CreateConversationRequest>,
) -> Response {
    let cid = correlation_id(&headers);
    let user = match extract_verified_user(&state, &headers, &cid) {
        Ok(u) => u,
        Err(r) => return r,
    };

    let model = state.resolve_model(req.harness, req.model);
    let conv_id = Uuid::new_v4();
    let explicit_title = req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let auto_title = explicit_title.is_none();
    let title = explicit_title.unwrap_or_else(|| {
        req.initial_message
            .as_deref()
            .map(derive_fallback_title)
            .unwrap_or_else(|| "New conversation".to_string())
    });

    let summary = match state
        .store
        .create_conversation(NewConversation {
            id: conv_id,
            user_id: user.id.clone(),
            project_id: req.project_id,
            title,
            harness: req.harness,
            model,
            effort: req.effort,
            interaction_mode: req.interaction_mode,
            forked_from_conversation_id: None,
            fork_summary: None,
        })
        .await
    {
        Ok(s) => s,
        Err(e) => return store_err_response(e, &cid),
    };

    if let Some(initial) = req.initial_message
        && !initial.trim().is_empty()
    {
        if auto_title {
            spawn_ai_title_task(state.clone(), conv_id, initial.clone());
        }
        let turn_index = state
            .store
            .begin_turn(conv_id, req.effort, req.interaction_mode)
            .await
            .unwrap_or(1);
        if let Ok(ev) = state
            .store
            .append_event(
                AppendEventInput {
                    id: Uuid::new_v4(),
                    conversation_id: conv_id,
                    sandbox_id: None,
                    lease_epoch: 0,
                    turn_index,
                    correlation_id: cid.clone(),
                    kind: HarnessEventKind::UserMessage {
                        text: initial.clone(),
                        attachments: vec![],
                    },
                },
                false,
            )
            .await
        {
            state.publish_event(ev).await;
        }

        let control = ControlInput::SendMessage {
            correlation_id: cid.clone(),
            text: initial,
            attachments: vec![],
            instructions: state.config.org_instructions.clone(),
            turn_index,
            effort: req.effort,
            interaction_mode: req.interaction_mode,
        };
        if let Err(env) = state
            .ensure_or_dispatch_control(&summary, control, &cid)
            .await
        {
            return (StatusCode::BAD_GATEWAY, axum::Json(env)).into_response();
        }
    }

    let fresh = state
        .store
        .get_conversation_summary(conv_id, Some(&user.id))
        .await
        .unwrap_or(summary);

    (StatusCode::CREATED, axum::Json(fresh)).into_response()
}

async fn get_conversation(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    let cid = correlation_id(&headers);
    let user = match extract_verified_user(&state, &headers, &cid) {
        Ok(u) => u,
        Err(r) => return r,
    };

    match state.store.get_conversation_detail(id, &user.id).await {
        Ok(detail) => axum::Json(detail).into_response(),
        Err(e) => store_err_response(e, &cid),
    }
}

#[derive(Deserialize)]
struct StreamQuery {
    #[serde(default)]
    after_seq: i64,
}

async fn stream_conversation_events(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Query(query): Query<StreamQuery>,
) -> Response {
    let cid = correlation_id(&headers);
    let user = match extract_verified_user(&state, &headers, &cid) {
        Ok(u) => u,
        Err(r) => return r,
    };

    if let Err(e) = state
        .store
        .get_conversation_summary(id, Some(&user.id))
        .await
    {
        return store_err_response(e, &cid);
    }

    let last_event_id = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let after_seq = query.after_seq.max(last_event_id);

    let mut rx = state.broadcaster(id).await.subscribe();
    let replay = state
        .store
        .list_events_after(id, after_seq)
        .await
        .unwrap_or_default();
    let mut last_sent_seq = after_seq;

    let (tx_sse, rx_sse) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(128);
    for ev in replay {
        if ev.seq > last_sent_seq {
            last_sent_seq = ev.seq;
            if let Ok(data) = serde_json::to_string(&ev) {
                let _ = tx_sse
                    .send(Ok(Event::default().id(ev.seq.to_string()).data(data)))
                    .await;
            }
        }
    }

    let store_clone = state.store.clone();
    tokio::spawn(async move {
        let mut poll_tick = tokio::time::interval(Duration::from_millis(500));
        poll_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                msg = rx.recv() => {
                    match msg {
                        Ok(ev) if ev.seq > last_sent_seq => {
                            last_sent_seq = ev.seq;
                            if let Ok(data) = serde_json::to_string(&ev)
                                && tx_sse.send(Ok(Event::default().id(ev.seq.to_string()).data(data))).await.is_err()
                            {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                        _ => {}
                    }
                }
                _ = poll_tick.tick() => {
                    if tx_sse.is_closed() {
                        break;
                    }
                    if let Ok(missed) = store_clone.list_events_after(id, last_sent_seq).await {
                        for ev in missed {
                            if ev.seq > last_sent_seq {
                                last_sent_seq = ev.seq;
                                if let Ok(data) = serde_json::to_string(&ev)
                                    && tx_sse.send(Ok(Event::default().id(ev.seq.to_string()).data(data))).await.is_err()
                                {
                                    return;
                                }
                            }
                        }
                    }
                }
            }
        }
    });

    let stream: std::pin::Pin<Box<dyn Stream<Item = Result<Event, Infallible>> + Send>> =
        Box::pin(tokio_stream::wrappers::ReceiverStream::new(rx_sse));

    Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response()
}

async fn send_message(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    axum::Json(req): axum::Json<SendMessageRequest>,
) -> Response {
    let cid = correlation_id(&headers);
    let user = match extract_verified_user(&state, &headers, &cid) {
        Ok(u) => u,
        Err(r) => return r,
    };

    let summary = match state
        .store
        .get_conversation_summary(id, Some(&user.id))
        .await
    {
        Ok(s) => s,
        Err(e) => return store_err_response(e, &cid),
    };

    let turn_index = match state
        .store
        .begin_turn(id, req.effort, req.interaction_mode)
        .await
    {
        Ok(t) => t,
        Err(e) => return store_err_response(e, &cid),
    };

    let ev = match state
        .store
        .append_event(
            AppendEventInput {
                id: Uuid::new_v4(),
                conversation_id: id,
                sandbox_id: summary.active_sandbox_id,
                lease_epoch: summary.lease_epoch,
                turn_index,
                correlation_id: cid.clone(),
                kind: HarnessEventKind::UserMessage {
                    text: req.text.clone(),
                    attachments: req.attachments.clone(),
                },
            },
            false,
        )
        .await
    {
        Ok(e) => e,
        Err(e) => return store_err_response(e, &cid),
    };
    state.publish_event(ev.clone()).await;

    let control = ControlInput::SendMessage {
        correlation_id: cid.clone(),
        text: req.text,
        attachments: req.attachments,
        instructions: state.config.org_instructions.clone(),
        turn_index,
        effort: req.effort.or(summary.effort),
        interaction_mode: req.interaction_mode.or(summary.interaction_mode),
    };

    if let Err(env) = state
        .ensure_or_dispatch_control(&summary, control, &cid)
        .await
    {
        return (StatusCode::BAD_GATEWAY, axum::Json(env)).into_response();
    }

    (StatusCode::ACCEPTED, axum::Json(ev)).into_response()
}

async fn answer_prompt(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path((id, prompt_id)): Path<(Uuid, Uuid)>,
    axum::Json(req): axum::Json<AnswerPromptRequest>,
) -> Response {
    let cid = correlation_id(&headers);
    let user = match extract_verified_user(&state, &headers, &cid) {
        Ok(u) => u,
        Err(r) => return r,
    };

    let summary = match state
        .store
        .get_conversation_summary(id, Some(&user.id))
        .await
    {
        Ok(s) => s,
        Err(e) => return store_err_response(e, &cid),
    };

    let resolved = match state
        .store
        .resolve_prompt(id, prompt_id, req.answer.clone())
        .await
    {
        Ok(p) => p,
        Err(e) => return store_err_response(e, &cid),
    };

    if let Ok(ev) = state
        .store
        .append_event(
            AppendEventInput {
                id: Uuid::new_v4(),
                conversation_id: id,
                sandbox_id: summary.active_sandbox_id,
                lease_epoch: summary.lease_epoch,
                turn_index: summary.turn_count,
                correlation_id: cid.clone(),
                kind: HarnessEventKind::UserInputResolved {
                    prompt_id,
                    answer: req.answer.clone(),
                },
            },
            false,
        )
        .await
    {
        state.publish_event(ev).await;
    }

    let control = ControlInput::AnswerPrompt {
        correlation_id: cid.clone(),
        prompt_id,
        answer: req.answer,
    };
    if let Err(env) = state
        .ensure_or_dispatch_control(&summary, control, &cid)
        .await
    {
        return (StatusCode::BAD_GATEWAY, axum::Json(env)).into_response();
    }

    axum::Json(resolved).into_response()
}

async fn interrupt_turn(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    axum::Json(req): axum::Json<InterruptRequest>,
) -> Response {
    let cid = correlation_id(&headers);
    let user = match extract_verified_user(&state, &headers, &cid) {
        Ok(u) => u,
        Err(r) => return r,
    };

    let summary = match state
        .store
        .get_conversation_summary(id, Some(&user.id))
        .await
    {
        Ok(s) => s,
        Err(e) => return store_err_response(e, &cid),
    };

    if let Some(sandbox_id) = summary.active_sandbox_id
        && summary.sandbox_state == SandboxState::Ready
    {
        let control = ControlInput::Interrupt {
            correlation_id: cid.clone(),
            reason: req
                .reason
                .unwrap_or_else(|| "Interrupted by user".to_string()),
        };
        if let Err(env) = state
            .send_control_to_orchestrator(sandbox_id, &control, &cid)
            .await
        {
            return (StatusCode::BAD_GATEWAY, axum::Json(env)).into_response();
        }
    }

    StatusCode::ACCEPTED.into_response()
}

async fn fork_conversation(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    axum::Json(req): axum::Json<ForkConversationRequest>,
) -> Response {
    let cid = correlation_id(&headers);
    let user = match extract_verified_user(&state, &headers, &cid) {
        Ok(u) => u,
        Err(r) => return r,
    };

    let detail = match state.store.get_conversation_detail(id, &user.id).await {
        Ok(d) => d,
        Err(e) => return store_err_response(e, &cid),
    };

    // Build concise carry-over context summary — one harness per conversation,
    // switching harnesses forks into a new conversation seeded with prior summary!
    let mut lines = vec![format!(
        "Forked from conversation '{}' (previous harness: {}).",
        detail.summary.title,
        detail.summary.harness.display_name()
    )];
    let mut msg_snippets = Vec::new();
    for ev in detail.events.iter().rev().take(20).rev() {
        match &ev.kind {
            HarnessEventKind::UserMessage { text, .. } => {
                msg_snippets.push(format!(
                    "User: {}",
                    text.chars().take(200).collect::<String>()
                ));
            }
            HarnessEventKind::TurnComplete {
                summary: Some(s), ..
            } => {
                msg_snippets.push(format!(
                    "Assistant: {}",
                    s.chars().take(200).collect::<String>()
                ));
            }
            _ => {}
        }
    }
    if !msg_snippets.is_empty() {
        lines.push("Recent context:".to_string());
        lines.extend(msg_snippets);
    }
    if !detail.files.is_empty() {
        let paths: Vec<_> = detail.files.iter().map(|f| f.path.as_str()).collect();
        lines.push(format!("Produced files: {}", paths.join(", ")));
    }
    let fork_summary = lines.join("\n");

    let new_title = req.title.unwrap_or_else(|| {
        format!(
            "{} ({})",
            detail.summary.title,
            req.target_harness.display_name()
        )
    });
    let model = state.resolve_model(req.target_harness, req.target_model);
    let new_id = Uuid::new_v4();

    let effort = req.effort.or(detail.summary.effort);
    let interaction_mode = req.interaction_mode.or(detail.summary.interaction_mode);
    let created = match state
        .store
        .create_conversation(NewConversation {
            id: new_id,
            user_id: user.id.clone(),
            project_id: detail.summary.project_id,
            title: new_title,
            harness: req.target_harness,
            model,
            effort,
            interaction_mode,
            forked_from_conversation_id: Some(id),
            fork_summary: Some(fork_summary.clone()),
        })
        .await
    {
        Ok(c) => c,
        Err(e) => return store_err_response(e, &cid),
    };

    // Queue project-layer context seed for the first turn on the new harness
    let seed = LayeredInstruction {
        layer: InstructionLayer::Project,
        title: "Prior Conversation Fork Summary".to_string(),
        content: fork_summary,
    };
    let mut instructions = state.config.org_instructions.clone();
    instructions.push(seed);

    let _ = state
        .store
        .append_event(
            AppendEventInput {
                id: Uuid::new_v4(),
                conversation_id: new_id,
                sandbox_id: None,
                lease_epoch: 0,
                turn_index: 0,
                correlation_id: cid.clone(),
                kind: HarnessEventKind::SandboxLifecycle {
                    state: SandboxState::Absent,
                    detail: format!(
                        "Forked from {} to {}",
                        detail.summary.harness.display_name(),
                        req.target_harness.display_name()
                    ),
                    boot_ms: None,
                },
            },
            false,
        )
        .await;

    if let Some(initial) = req.initial_message
        && !initial.trim().is_empty()
    {
        let turn_index = state
            .store
            .begin_turn(new_id, effort, interaction_mode)
            .await
            .unwrap_or(1);
        if let Ok(ev) = state
            .store
            .append_event(
                AppendEventInput {
                    id: Uuid::new_v4(),
                    conversation_id: new_id,
                    sandbox_id: None,
                    lease_epoch: 0,
                    turn_index,
                    correlation_id: cid.clone(),
                    kind: HarnessEventKind::UserMessage {
                        text: initial.clone(),
                        attachments: vec![],
                    },
                },
                false,
            )
            .await
        {
            state.publish_event(ev).await;
        }

        let control = ControlInput::SendMessage {
            correlation_id: cid.clone(),
            text: initial,
            attachments: vec![],
            instructions,
            turn_index,
            effort,
            interaction_mode,
        };
        if let Err(env) = state
            .ensure_or_dispatch_control(&created, control, &cid)
            .await
        {
            return (StatusCode::BAD_GATEWAY, axum::Json(env)).into_response();
        }
    }

    let fresh = state
        .store
        .get_conversation_summary(new_id, Some(&user.id))
        .await
        .unwrap_or(created);

    (StatusCode::CREATED, axum::Json(fresh)).into_response()
}

async fn stop_conversation_sandbox(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    let cid = correlation_id(&headers);
    let user = match extract_verified_user(&state, &headers, &cid) {
        Ok(u) => u,
        Err(r) => return r,
    };

    let summary = match state
        .store
        .get_conversation_summary(id, Some(&user.id))
        .await
    {
        Ok(s) => s,
        Err(e) => return store_err_response(e, &cid),
    };

    let Some(sandbox_id) = summary.active_sandbox_id else {
        return StatusCode::NO_CONTENT.into_response();
    };

    let url = format!(
        "{}/internal/v1/sandboxes/stop",
        state.config.orchestrator_base_url.trim_end_matches('/')
    );
    let _ = state
        .client
        .post(&url)
        .header(HEADER_INTERNAL_AUTH, &state.config.internal_auth_secret)
        .header(HEADER_CORRELATION_ID, &cid)
        .json(&StopSandboxRequest {
            sandbox_id,
            reason: "Stopped by user".to_string(),
            correlation_id: cid,
        })
        .send()
        .await;

    StatusCode::NO_CONTENT.into_response()
}

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
}

async fn search_conversations(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<SearchQuery>,
) -> Response {
    let cid = correlation_id(&headers);
    let user = match extract_verified_user(&state, &headers, &cid) {
        Ok(u) => u,
        Err(r) => return r,
    };
    let trimmed = query.q.trim();
    if trimmed.is_empty() {
        return axum::Json(SearchResponse {
            query: String::new(),
            hits: vec![],
        })
        .into_response();
    }

    match state.store.search(&user.id, trimmed).await {
        Ok(hits) => axum::Json(SearchResponse {
            query: trimmed.to_string(),
            hits,
        })
        .into_response(),
        Err(e) => store_err_response(e, &cid),
    }
}

/// Exclusive active-sandbox event ingestion endpoint (called ONLY via Egress & Policy Gateway).
async fn ingest_sandbox_events(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(conversation_id): Path<Uuid>,
    axum::Json(req): axum::Json<IngestEventsRequest>,
) -> Response {
    let cid = correlation_id(&headers);

    if headers
        .get(HEADER_GATEWAY_AUTH)
        .and_then(|v| v.to_str().ok())
        != Some(state.config.gateway_auth_secret.as_str())
    {
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::PolicyRefusal,
                "invalid_gateway_auth",
                "Event ingestion must arrive via the Egress & Policy Gateway",
                cid,
                false,
            )),
        )
            .into_response();
    }

    let sandbox_id = headers
        .get(HEADER_SANDBOX_ID)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| Uuid::parse_str(s).ok());
    let header_conv = headers
        .get(HEADER_CONVERSATION_ID)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| Uuid::parse_str(s).ok());
    let header_epoch = headers
        .get(HEADER_LEASE_EPOCH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<i64>().ok());

    let (Some(sandbox_id), Some(header_conv), Some(header_epoch)) =
        (sandbox_id, header_conv, header_epoch)
    else {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::PolicyRefusal,
                "missing_sandbox_identity_headers",
                "Verified sandbox identity headers are missing",
                cid,
                false,
            )),
        )
            .into_response();
    };

    if header_conv != conversation_id || header_epoch != req.lease_epoch {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::PolicyRefusal,
                "sandbox_scope_mismatch",
                "Sandbox identity does not match conversation or lease_epoch",
                cid,
                false,
            )),
        )
            .into_response();
    }

    let mut last_seq = 0;
    let mut accepted_count = 0;
    for item in req.events {
        match state
            .store
            .append_event(
                AppendEventInput {
                    id: item.id,
                    conversation_id,
                    sandbox_id: Some(sandbox_id),
                    lease_epoch: header_epoch,
                    turn_index: item.turn_index,
                    correlation_id: item.correlation_id,
                    kind: item.kind,
                },
                true, // Strictly enforce exclusive active-sandbox fencing!
            )
            .await
        {
            Ok(captured) => {
                last_seq = captured.seq;
                accepted_count += 1;
                state.publish_event(captured).await;
            }
            Err(e) => return store_err_response(e, &cid),
        }
    }

    axum::Json(IngestEventsResponse {
        accepted_count,
        last_seq,
    })
    .into_response()
}

/// Receives lifecycle updates from Sandbox Orchestrator and flushes queued control inputs on Ready.
async fn handle_sandbox_lifecycle(
    State(state): State<ServerState>,
    headers: HeaderMap,
    axum::Json(notif): axum::Json<SandboxLifecycleNotification>,
) -> Response {
    let cid = if notif.correlation_id.is_empty() {
        correlation_id(&headers)
    } else {
        notif.correlation_id.clone()
    };

    if headers
        .get(HEADER_INTERNAL_AUTH)
        .and_then(|v| v.to_str().ok())
        != Some(state.config.internal_auth_secret.as_str())
    {
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::PolicyRefusal,
                "invalid_internal_auth",
                "Invalid internal service token",
                cid,
                false,
            )),
        )
            .into_response();
    }

    if let Err(e) = state
        .store
        .set_sandbox_state(
            notif.conversation_id,
            notif.sandbox_id,
            notif.lease_epoch,
            notif.state,
        )
        .await
    {
        warn!(error = %e, "failed to update sandbox state in store");
    }

    if let Ok(ev) = state
        .store
        .append_event(
            AppendEventInput {
                id: Uuid::new_v4(),
                conversation_id: notif.conversation_id,
                sandbox_id: Some(notif.sandbox_id),
                lease_epoch: notif.lease_epoch,
                turn_index: 0,
                correlation_id: cid.clone(),
                kind: HarnessEventKind::SandboxLifecycle {
                    state: notif.state,
                    detail: notif.detail.clone(),
                    boot_ms: notif.boot_ms,
                },
            },
            false,
        )
        .await
    {
        state.publish_event(ev).await;
    }

    if notif.state == SandboxState::Ready {
        let queued = state
            .store
            .drain_queued_controls(notif.conversation_id)
            .await
            .unwrap_or_default();
        for input in queued {
            info!(
                conversation_id = %notif.conversation_id,
                sandbox_id = %notif.sandbox_id,
                "flushing queued control input to newly ready sandbox"
            );
            if let Err(err) = state
                .send_control_to_orchestrator(notif.sandbox_id, &input, &cid)
                .await
            {
                warn!(error = ?err, "failed to flush queued control input");
            }
        }
    }

    StatusCode::NO_CONTENT.into_response()
}
