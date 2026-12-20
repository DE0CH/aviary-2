use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;
use uuid::Uuid;

use crate::{
    AttachmentRef, CapturedEvent, CheckpointDiff, EffortLevel, HarnessEventKind, HarnessKind,
    InteractionMode, Project, SandboxState, UserPromptKind,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct UserProfile {
    pub id: String,
    pub login: String,
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct HarnessCatalogItem {
    pub kind: HarnessKind,
    pub display_name: String,
    pub description: String,
    pub default_model: String,
    pub models: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct BootstrapResponse {
    pub user: UserProfile,
    pub deployment_name: String,
    pub contract_version: String,
    pub harnesses: Vec<HarnessCatalogItem>,
    pub projects: Vec<Project>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PromptStatus {
    Pending,
    Resolved,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PendingPromptRecord {
    pub id: Uuid,
    pub conversation_id: Uuid,
    pub title: String,
    pub body: String,
    pub kind: UserPromptKind,
    pub status: PromptStatus,
    pub answer: Option<Value>,
    pub created_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct FileRecord {
    pub id: Uuid,
    pub conversation_id: Uuid,
    pub path: String,
    pub content_type: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ConversationSummary {
    pub id: Uuid,
    pub user_id: String,
    pub project_id: Option<Uuid>,
    pub title: String,
    pub harness: HarnessKind,
    pub model: String,
    pub effort: Option<EffortLevel>,
    pub interaction_mode: Option<InteractionMode>,
    pub turn_count: u32,
    pub sandbox_state: SandboxState,
    pub active_sandbox_id: Option<Uuid>,
    pub lease_epoch: i64,
    pub pending_prompt_count: u32,
    pub forked_from_conversation_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ConversationDetail {
    pub summary: ConversationSummary,
    pub fork_summary: Option<String>,
    pub events: Vec<CapturedEvent>,
    pub pending_prompts: Vec<PendingPromptRecord>,
    pub files: Vec<FileRecord>,
    pub checkpoints: Vec<CheckpointDiff>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct CreateConversationRequest {
    #[serde(default)]
    pub project_id: Option<Uuid>,
    #[serde(default)]
    pub title: Option<String>,
    pub harness: HarnessKind,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<EffortLevel>,
    #[serde(default)]
    pub interaction_mode: Option<InteractionMode>,
    #[serde(default)]
    pub initial_message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ForkConversationRequest {
    pub target_harness: HarnessKind,
    #[serde(default)]
    pub target_model: Option<String>,
    #[serde(default)]
    pub effort: Option<EffortLevel>,
    #[serde(default)]
    pub interaction_mode: Option<InteractionMode>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub initial_message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct SendMessageRequest {
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<AttachmentRef>,
    #[serde(default)]
    pub effort: Option<EffortLevel>,
    #[serde(default)]
    pub interaction_mode: Option<InteractionMode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct AnswerPromptRequest {
    pub answer: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct InterruptRequest {
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct SearchHit {
    pub conversation_id: Uuid,
    pub conversation_title: String,
    pub harness: HarnessKind,
    pub snippet: String,
    pub matched_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct SearchResponse {
    pub query: String,
    pub hits: Vec<SearchHit>,
}

/// Batch of normalized harness events ingested from an active sandbox via Egress Gateway.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IngestEventsRequest {
    pub lease_epoch: i64,
    pub events: Vec<IngestEventItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IngestEventItem {
    pub id: Uuid,
    pub correlation_id: String,
    #[serde(default)]
    pub turn_index: u32,
    pub kind: HarnessEventKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IngestEventsResponse {
    pub accepted_count: usize,
    pub last_seq: i64,
}

/// Lifecycle webhook delivered from Sandbox Orchestrator -> Conversation Server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxLifecycleNotification {
    pub conversation_id: Uuid,
    pub sandbox_id: Uuid,
    pub lease_epoch: i64,
    pub state: SandboxState,
    pub detail: String,
    pub boot_ms: Option<u64>,
    pub correlation_id: String,
}
