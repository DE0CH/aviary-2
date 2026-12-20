use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;
use uuid::Uuid;

use crate::{FailureCategory, SandboxState};

/// One harness per conversation. Switching harnesses forks a new conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum HarnessKind {
    ClaudeCode,
    Antigravity,
    Synthetic,
}

impl HarnessKind {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Antigravity => "Antigravity",
            Self::Synthetic => "Synthetic (Test)",
        }
    }
}

/// Reasoning effort level (T3 Code `ModelSelection` option).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum EffortLevel {
    Low,
    Medium,
    High,
    Xhigh,
}

/// Agent interaction/execution mode (T3 Code `ProviderInteractionMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum InteractionMode {
    Auto,
    Plan,
    AcceptEdits,
}

/// Unified model & harness selection (modeled after T3 Code's `ModelSelection`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ModelSelection {
    pub provider: HarnessKind,
    pub model: String,
    #[serde(default)]
    pub effort: Option<EffortLevel>,
    #[serde(default)]
    pub interaction_mode: Option<InteractionMode>,
}

/// Layered instruction precedence: Organization (non-overridable) -> User -> Project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum InstructionLayer {
    Organization = 0,
    User = 1,
    Project = 2,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct LayeredInstruction {
    pub layer: InstructionLayer,
    pub title: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct AttachmentRef {
    pub file_id: Uuid,
    pub path: String,
    pub content_type: String,
    pub size_bytes: u64,
}

/// Narrow control input boundary delivered to the In-Sandbox Supervisor / Harness Adapter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub enum ControlInput {
    SendMessage {
        correlation_id: String,
        text: String,
        attachments: Vec<AttachmentRef>,
        instructions: Vec<LayeredInstruction>,
        #[serde(default)]
        turn_index: u32,
        #[serde(default)]
        effort: Option<EffortLevel>,
        #[serde(default)]
        interaction_mode: Option<InteractionMode>,
    },
    AnswerPrompt {
        correlation_id: String,
        prompt_id: Uuid,
        answer: Value,
    },
    Interrupt {
        correlation_id: String,
        reason: String,
    },
    CompactContext {
        correlation_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub enum UserPromptKind {
    Question {
        options: Vec<String>,
        multi_select: bool,
    },
    Approval {
        action: String,
        details: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum BackgroundTaskStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

/// Normalized event stream emitted by every pluggable Harness Adapter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub enum HarnessEventKind {
    UserMessage {
        text: String,
        attachments: Vec<AttachmentRef>,
    },
    TextDelta {
        text: String,
    },
    ReasoningDelta {
        text: String,
    },
    ToolCallStart {
        call_id: String,
        tool_name: String,
        input: Value,
    },
    ToolCallResult {
        call_id: String,
        tool_name: String,
        output: Value,
        is_error: bool,
        duration_ms: u64,
    },
    ArtifactProduced {
        file_id: Uuid,
        path: String,
        content_type: String,
        size_bytes: u64,
        sha256: String,
    },
    UserInputRequest {
        prompt_id: Uuid,
        title: String,
        body: String,
        kind: UserPromptKind,
    },
    UserInputResolved {
        prompt_id: Uuid,
        answer: Value,
    },
    BackgroundTaskUpdate {
        task_id: String,
        label: String,
        status: BackgroundTaskStatus,
        summary: String,
    },
    ContextCompacted {
        before_bytes: u64,
        after_bytes: u64,
    },
    TurnComplete {
        summary: Option<String>,
        input_tokens: u64,
        output_tokens: u64,
        duration_ms: u64,
    },
    TurnFailed {
        category: FailureCategory,
        code: String,
        message: String,
    },
    SandboxLifecycle {
        state: SandboxState,
        detail: String,
        boot_ms: Option<u64>,
    },
    CheckpointCreated {
        turn_index: u32,
        git_ref: String,
        files_changed: u32,
        insertions: u32,
        deletions: u32,
        diff: String,
    },
}

/// Persisted canonical event record stored directly in PostgreSQL and streamed via SSE.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct CapturedEvent {
    pub seq: i64,
    pub id: Uuid,
    pub conversation_id: Uuid,
    pub sandbox_id: Option<Uuid>,
    pub lease_epoch: i64,
    #[serde(default)]
    pub turn_index: u32,
    pub correlation_id: String,
    pub created_at: DateTime<Utc>,
    pub kind: HarnessEventKind,
}
