use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use async_trait::async_trait;
use aviary_contracts::{
    CapturedEvent, CheckpointDiff, ControlInput, ConversationDetail, ConversationSummary,
    CreateProjectRequest, EffortLevel, FileRecord, HarnessEventKind, HarnessKind, InteractionMode,
    ModelSelection, PendingPromptRecord, Project, ProjectScript, PromptStatus, SandboxState,
    SearchHit, UpdateProjectRequest, UserPromptKind,
};
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{PgPool, Row};
use tokio::sync::RwLock;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct NewConversation {
    pub id: Uuid,
    pub user_id: String,
    pub project_id: Option<Uuid>,
    pub title: String,
    pub harness: HarnessKind,
    pub model: String,
    pub effort: Option<EffortLevel>,
    pub interaction_mode: Option<InteractionMode>,
    pub forked_from_conversation_id: Option<Uuid>,
    pub fork_summary: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AppendEventInput {
    pub id: Uuid,
    pub conversation_id: Uuid,
    pub sandbox_id: Option<Uuid>,
    pub lease_epoch: i64,
    pub turn_index: u32,
    pub correlation_id: String,
    pub kind: HarnessEventKind,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("conversation not found")]
    NotFound,
    #[error(
        "stale or unauthorized sandbox fenced out (expected sandbox={expected_sandbox:?}, epoch={expected_epoch})"
    )]
    FencedOut {
        expected_sandbox: Option<Uuid>,
        expected_epoch: i64,
    },
    #[error("prompt not found or already resolved")]
    PromptNotFound,
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
}

#[async_trait]
pub trait ConversationStore: Send + Sync {
    async fn create_conversation(
        &self,
        input: NewConversation,
    ) -> Result<ConversationSummary, StoreError>;
    async fn list_conversations(
        &self,
        user_id: &str,
    ) -> Result<Vec<ConversationSummary>, StoreError>;
    async fn get_conversation_summary(
        &self,
        id: Uuid,
        user_id: Option<&str>,
    ) -> Result<ConversationSummary, StoreError>;
    async fn get_conversation_detail(
        &self,
        id: Uuid,
        user_id: &str,
    ) -> Result<ConversationDetail, StoreError>;
    async fn list_events_after(
        &self,
        conversation_id: Uuid,
        after_seq: i64,
    ) -> Result<Vec<CapturedEvent>, StoreError>;
    async fn append_event(
        &self,
        input: AppendEventInput,
        enforce_sandbox_fence: bool,
    ) -> Result<CapturedEvent, StoreError>;
    async fn allocate_lease(&self, conversation_id: Uuid) -> Result<i64, StoreError>;
    async fn set_sandbox_state(
        &self,
        conversation_id: Uuid,
        sandbox_id: Uuid,
        lease_epoch: i64,
        state: SandboxState,
    ) -> Result<(), StoreError>;
    async fn resolve_prompt(
        &self,
        conversation_id: Uuid,
        prompt_id: Uuid,
        answer: Value,
    ) -> Result<PendingPromptRecord, StoreError>;
    async fn update_title(&self, conversation_id: Uuid, title: String) -> Result<(), StoreError>;
    async fn begin_turn(
        &self,
        conversation_id: Uuid,
        effort: Option<EffortLevel>,
        interaction_mode: Option<InteractionMode>,
    ) -> Result<u32, StoreError>;
    async fn list_checkpoints(
        &self,
        conversation_id: Uuid,
    ) -> Result<Vec<CheckpointDiff>, StoreError>;
    async fn enqueue_control(
        &self,
        conversation_id: Uuid,
        input: ControlInput,
    ) -> Result<(), StoreError>;
    async fn drain_queued_controls(
        &self,
        conversation_id: Uuid,
    ) -> Result<Vec<ControlInput>, StoreError>;
    async fn create_project(
        &self,
        user_id: &str,
        req: CreateProjectRequest,
    ) -> Result<Project, StoreError>;
    async fn list_projects(&self, user_id: &str) -> Result<Vec<Project>, StoreError>;
    async fn get_project(&self, id: Uuid, user_id: &str) -> Result<Project, StoreError>;
    async fn update_project(
        &self,
        id: Uuid,
        user_id: &str,
        req: UpdateProjectRequest,
    ) -> Result<Project, StoreError>;
    async fn delete_project(&self, id: Uuid, user_id: &str) -> Result<(), StoreError>;
    async fn search(&self, user_id: &str, query: &str) -> Result<Vec<SearchHit>, StoreError>;
}

fn effort_to_str(e: EffortLevel) -> &'static str {
    match e {
        EffortLevel::Low => "low",
        EffortLevel::Medium => "medium",
        EffortLevel::High => "high",
        EffortLevel::Xhigh => "xhigh",
    }
}

fn str_to_effort(s: Option<String>) -> Option<EffortLevel> {
    match s.as_deref() {
        Some("low") => Some(EffortLevel::Low),
        Some("medium") => Some(EffortLevel::Medium),
        Some("high") => Some(EffortLevel::High),
        Some("xhigh") => Some(EffortLevel::Xhigh),
        _ => None,
    }
}

fn interaction_mode_to_str(m: InteractionMode) -> &'static str {
    match m {
        InteractionMode::Auto => "auto",
        InteractionMode::Plan => "plan",
        InteractionMode::AcceptEdits => "accept_edits",
    }
}

fn str_to_interaction_mode(s: Option<String>) -> Option<InteractionMode> {
    match s.as_deref() {
        Some("auto") => Some(InteractionMode::Auto),
        Some("plan") => Some(InteractionMode::Plan),
        Some("accept_edits") => Some(InteractionMode::AcceptEdits),
        _ => None,
    }
}

fn harness_to_str(h: HarnessKind) -> &'static str {
    match h {
        HarnessKind::ClaudeCode => "claude_code",
        HarnessKind::Antigravity => "antigravity",
        HarnessKind::Synthetic => "synthetic",
    }
}

fn str_to_harness(s: &str) -> HarnessKind {
    match s {
        "claude_code" => HarnessKind::ClaudeCode,
        "antigravity" => HarnessKind::Antigravity,
        _ => HarnessKind::Synthetic,
    }
}

fn sandbox_state_to_str(s: SandboxState) -> &'static str {
    match s {
        SandboxState::Absent => "absent",
        SandboxState::Starting => "starting",
        SandboxState::Ready => "ready",
        SandboxState::Stopped => "stopped",
    }
}

fn str_to_sandbox_state(s: &str) -> SandboxState {
    match s {
        "starting" => SandboxState::Starting,
        "ready" => SandboxState::Ready,
        "stopped" => SandboxState::Stopped,
        _ => SandboxState::Absent,
    }
}

fn extract_search_text(kind: &HarnessEventKind) -> String {
    match kind {
        HarnessEventKind::UserMessage { text, .. }
        | HarnessEventKind::TextDelta { text }
        | HarnessEventKind::ReasoningDelta { text } => text.clone(),
        HarnessEventKind::ToolCallStart { tool_name, .. } => tool_name.clone(),
        HarnessEventKind::ToolCallResult {
            tool_name, output, ..
        } => format!("{tool_name} {output}"),
        HarnessEventKind::ArtifactProduced { path, .. } => path.clone(),
        HarnessEventKind::UserInputRequest { title, body, .. } => format!("{title} {body}"),
        HarnessEventKind::TurnComplete { summary, .. } => summary.clone().unwrap_or_default(),
        HarnessEventKind::TurnFailed { message, .. } => message.clone(),
        _ => String::new(),
    }
}

fn event_type_name(kind: &HarnessEventKind) -> &'static str {
    match kind {
        HarnessEventKind::UserMessage { .. } => "user_message",
        HarnessEventKind::TextDelta { .. } => "text_delta",
        HarnessEventKind::ReasoningDelta { .. } => "reasoning_delta",
        HarnessEventKind::ToolCallStart { .. } => "tool_call_start",
        HarnessEventKind::ToolCallResult { .. } => "tool_call_result",
        HarnessEventKind::ArtifactProduced { .. } => "artifact_produced",
        HarnessEventKind::UserInputRequest { .. } => "user_input_request",
        HarnessEventKind::UserInputResolved { .. } => "user_input_resolved",
        HarnessEventKind::BackgroundTaskUpdate { .. } => "background_task_update",
        HarnessEventKind::ContextCompacted { .. } => "context_compacted",
        HarnessEventKind::TurnComplete { .. } => "turn_complete",
        HarnessEventKind::TurnFailed { .. } => "turn_failed",
        HarnessEventKind::SandboxLifecycle { .. } => "sandbox_lifecycle",
        HarnessEventKind::CheckpointCreated { .. } => "checkpoint_created",
    }
}

/// Real PostgreSQL persistence store backed by CloudNativePG on Talos Kubernetes.
pub struct PgConversationStore {
    pool: PgPool,
}

impl PgConversationStore {
    pub async fn connect_and_migrate(database_url: &str) -> anyhow::Result<Self> {
        let pool = PgPool::connect(database_url).await?;
        sqlx::migrate!("./migrations").run(&pool).await?;
        Ok(Self { pool })
    }
}

#[async_trait]
impl ConversationStore for PgConversationStore {
    async fn create_conversation(
        &self,
        input: NewConversation,
    ) -> Result<ConversationSummary, StoreError> {
        let now = Utc::now();
        sqlx::query(
            r#"
            INSERT INTO conversations (
                id, user_id, project_id, title, harness, model, effort, interaction_mode,
                turn_count, sandbox_state, lease_epoch,
                forked_from_conversation_id, fork_summary, created_at, updated_at
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 0, 'absent', 0, $9, $10, $11, $11)
            "#,
        )
        .bind(input.id)
        .bind(&input.user_id)
        .bind(input.project_id)
        .bind(&input.title)
        .bind(harness_to_str(input.harness))
        .bind(&input.model)
        .bind(input.effort.map(effort_to_str))
        .bind(input.interaction_mode.map(interaction_mode_to_str))
        .bind(input.forked_from_conversation_id)
        .bind(&input.fork_summary)
        .bind(now)
        .execute(&self.pool)
        .await?;

        Ok(ConversationSummary {
            id: input.id,
            user_id: input.user_id,
            project_id: input.project_id,
            title: input.title,
            harness: input.harness,
            model: input.model,
            effort: input.effort,
            interaction_mode: input.interaction_mode,
            turn_count: 0,
            sandbox_state: SandboxState::Absent,
            active_sandbox_id: None,
            lease_epoch: 0,
            pending_prompt_count: 0,
            forked_from_conversation_id: input.forked_from_conversation_id,
            created_at: now,
            updated_at: now,
        })
    }

    async fn list_conversations(
        &self,
        user_id: &str,
    ) -> Result<Vec<ConversationSummary>, StoreError> {
        let rows = sqlx::query(
            r#"
            SELECT c.id, c.user_id, c.project_id, c.title, c.harness, c.model,
                   c.effort, c.interaction_mode, c.turn_count, c.sandbox_state,
                   c.active_sandbox_id, c.lease_epoch, c.forked_from_conversation_id,
                   c.created_at, c.updated_at,
                   (SELECT COUNT(*) FROM pending_prompts p
                    WHERE p.conversation_id = c.id AND p.status = 'pending') AS pending_count
            FROM conversations c
            WHERE c.user_id = $1
            ORDER BY c.updated_at DESC
            LIMIT 200
            "#,
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| ConversationSummary {
                id: r.get("id"),
                user_id: r.get("user_id"),
                project_id: r.get("project_id"),
                title: r.get("title"),
                harness: str_to_harness(r.get::<String, _>("harness").as_str()),
                model: r.get("model"),
                effort: str_to_effort(r.get("effort")),
                interaction_mode: str_to_interaction_mode(r.get("interaction_mode")),
                turn_count: r.get::<i32, _>("turn_count").max(0) as u32,
                sandbox_state: str_to_sandbox_state(r.get::<String, _>("sandbox_state").as_str()),
                active_sandbox_id: r.get("active_sandbox_id"),
                lease_epoch: r.get("lease_epoch"),
                pending_prompt_count: r.get::<i64, _>("pending_count") as u32,
                forked_from_conversation_id: r.get("forked_from_conversation_id"),
                created_at: r.get("created_at"),
                updated_at: r.get("updated_at"),
            })
            .collect())
    }

    async fn get_conversation_summary(
        &self,
        id: Uuid,
        user_id: Option<&str>,
    ) -> Result<ConversationSummary, StoreError> {
        let row = sqlx::query(
            r#"
            SELECT c.id, c.user_id, c.project_id, c.title, c.harness, c.model,
                   c.effort, c.interaction_mode, c.turn_count, c.sandbox_state,
                   c.active_sandbox_id, c.lease_epoch, c.forked_from_conversation_id,
                   c.created_at, c.updated_at,
                   (SELECT COUNT(*) FROM pending_prompts p
                    WHERE p.conversation_id = c.id AND p.status = 'pending') AS pending_count
            FROM conversations c
            WHERE c.id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or(StoreError::NotFound)?;

        let row_user_id: String = row.get("user_id");
        if let Some(uid) = user_id
            && row_user_id != uid
        {
            return Err(StoreError::NotFound);
        }

        Ok(ConversationSummary {
            id: row.get("id"),
            user_id: row_user_id,
            project_id: row.get("project_id"),
            title: row.get("title"),
            harness: str_to_harness(row.get::<String, _>("harness").as_str()),
            model: row.get("model"),
            effort: str_to_effort(row.get("effort")),
            interaction_mode: str_to_interaction_mode(row.get("interaction_mode")),
            turn_count: row.get::<i32, _>("turn_count").max(0) as u32,
            sandbox_state: str_to_sandbox_state(row.get::<String, _>("sandbox_state").as_str()),
            active_sandbox_id: row.get("active_sandbox_id"),
            lease_epoch: row.get("lease_epoch"),
            pending_prompt_count: row.get::<i64, _>("pending_count") as u32,
            forked_from_conversation_id: row.get("forked_from_conversation_id"),
            created_at: row.get("created_at"),
            updated_at: row.get("updated_at"),
        })
    }

    async fn get_conversation_detail(
        &self,
        id: Uuid,
        user_id: &str,
    ) -> Result<ConversationDetail, StoreError> {
        let summary = self.get_conversation_summary(id, Some(user_id)).await?;
        let fork_row = sqlx::query("SELECT fork_summary FROM conversations WHERE id = $1")
            .bind(id)
            .fetch_one(&self.pool)
            .await?;
        let fork_summary: Option<String> = fork_row.get("fork_summary");

        let events = self.list_events_after(id, 0).await?;

        let prompt_rows = sqlx::query(
            r#"
            SELECT id, conversation_id, title, body, kind, status, answer, created_at, resolved_at
            FROM pending_prompts
            WHERE conversation_id = $1
            ORDER BY created_at ASC
            "#,
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;

        let mut pending_prompts = Vec::with_capacity(prompt_rows.len());
        for r in prompt_rows {
            let kind: UserPromptKind = serde_json::from_value(r.get("kind"))?;
            let status = match r.get::<String, _>("status").as_str() {
                "resolved" => PromptStatus::Resolved,
                "cancelled" => PromptStatus::Cancelled,
                _ => PromptStatus::Pending,
            };
            pending_prompts.push(PendingPromptRecord {
                id: r.get("id"),
                conversation_id: r.get("conversation_id"),
                title: r.get("title"),
                body: r.get("body"),
                kind,
                status,
                answer: r.get("answer"),
                created_at: r.get("created_at"),
                resolved_at: r.get("resolved_at"),
            });
        }

        let file_rows = sqlx::query(
            r#"
            SELECT id, conversation_id, path, content_type, size_bytes, sha256, created_at
            FROM files
            WHERE conversation_id = $1
            ORDER BY created_at ASC
            "#,
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;

        let files = file_rows
            .into_iter()
            .map(|r| FileRecord {
                id: r.get("id"),
                conversation_id: r.get("conversation_id"),
                path: r.get("path"),
                content_type: r.get("content_type"),
                size_bytes: r.get::<i64, _>("size_bytes") as u64,
                sha256: r.get("sha256"),
                created_at: r.get("created_at"),
            })
            .collect();

        let checkpoints = self.list_checkpoints(id).await?;

        Ok(ConversationDetail {
            summary,
            fork_summary,
            events,
            pending_prompts,
            files,
            checkpoints,
        })
    }

    async fn list_events_after(
        &self,
        conversation_id: Uuid,
        after_seq: i64,
    ) -> Result<Vec<CapturedEvent>, StoreError> {
        let rows = sqlx::query(
            r#"
            SELECT seq, id, conversation_id, sandbox_id, lease_epoch, turn_index,
                   correlation_id, payload, created_at
            FROM events
            WHERE conversation_id = $1 AND seq > $2
            ORDER BY seq ASC
            "#,
        )
        .bind(conversation_id)
        .bind(after_seq)
        .fetch_all(&self.pool)
        .await?;

        let mut events = Vec::with_capacity(rows.len());
        for r in rows {
            let kind: HarnessEventKind = serde_json::from_value(r.get("payload"))?;
            events.push(CapturedEvent {
                seq: r.get("seq"),
                id: r.get("id"),
                conversation_id: r.get("conversation_id"),
                sandbox_id: r.get("sandbox_id"),
                lease_epoch: r.get("lease_epoch"),
                turn_index: r.get::<i32, _>("turn_index").max(0) as u32,
                correlation_id: r.get("correlation_id"),
                created_at: r.get("created_at"),
                kind,
            });
        }
        Ok(events)
    }

    async fn append_event(
        &self,
        input: AppendEventInput,
        enforce_sandbox_fence: bool,
    ) -> Result<CapturedEvent, StoreError> {
        let mut tx = self.pool.begin().await?;

        let conv = sqlx::query(
            "SELECT active_sandbox_id, lease_epoch FROM conversations WHERE id = $1 FOR UPDATE",
        )
        .bind(input.conversation_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(StoreError::NotFound)?;

        let active_sandbox_id: Option<Uuid> = conv.get("active_sandbox_id");
        let current_epoch: i64 = conv.get("lease_epoch");

        if enforce_sandbox_fence
            && (active_sandbox_id != input.sandbox_id || current_epoch != input.lease_epoch)
        {
            return Err(StoreError::FencedOut {
                expected_sandbox: active_sandbox_id,
                expected_epoch: current_epoch,
            });
        }

        let payload = serde_json::to_value(&input.kind)?;
        let search_text = extract_search_text(&input.kind);
        let now = Utc::now();

        let row = sqlx::query(
            r#"
            INSERT INTO events (
                id, conversation_id, sandbox_id, lease_epoch, turn_index, correlation_id,
                event_type, payload, search_text, created_at
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
            RETURNING seq
            "#,
        )
        .bind(input.id)
        .bind(input.conversation_id)
        .bind(input.sandbox_id)
        .bind(input.lease_epoch)
        .bind(input.turn_index as i32)
        .bind(&input.correlation_id)
        .bind(event_type_name(&input.kind))
        .bind(&payload)
        .bind(&search_text)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;

        let seq: i64 = row.get("seq");

        match &input.kind {
            HarnessEventKind::UserInputRequest {
                prompt_id,
                title,
                body,
                kind,
            } => {
                let kind_json = serde_json::to_value(kind)?;
                sqlx::query(
                    r#"
                    INSERT INTO pending_prompts (
                        id, conversation_id, sandbox_id, lease_epoch, title, body, kind, status, created_at
                    ) VALUES ($1, $2, $3, $4, $5, $6, $7, 'pending', $8)
                    ON CONFLICT (id) DO NOTHING
                    "#,
                )
                .bind(prompt_id)
                .bind(input.conversation_id)
                .bind(input.sandbox_id)
                .bind(input.lease_epoch)
                .bind(title)
                .bind(body)
                .bind(kind_json)
                .bind(now)
                .execute(&mut *tx)
                .await?;
            }
            HarnessEventKind::ArtifactProduced {
                file_id,
                path,
                content_type,
                size_bytes,
                sha256,
            } => {
                sqlx::query(
                    r#"
                    INSERT INTO files (
                        id, conversation_id, path, content_type, size_bytes, sha256, created_at
                    ) VALUES ($1, $2, $3, $4, $5, $6, $7)
                    ON CONFLICT (id) DO NOTHING
                    "#,
                )
                .bind(file_id)
                .bind(input.conversation_id)
                .bind(path)
                .bind(content_type)
                .bind(*size_bytes as i64)
                .bind(sha256)
                .bind(now)
                .execute(&mut *tx)
                .await?;
            }
            HarnessEventKind::CheckpointCreated {
                turn_index,
                git_ref,
                files_changed,
                insertions,
                deletions,
                diff,
            } => {
                sqlx::query(
                    r#"
                    INSERT INTO checkpoints (
                        id, conversation_id, turn_index, git_ref, files_changed,
                        insertions, deletions, diff, created_at
                    ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                    ON CONFLICT (id) DO NOTHING
                    "#,
                )
                .bind(Uuid::new_v4())
                .bind(input.conversation_id)
                .bind(*turn_index as i32)
                .bind(git_ref)
                .bind(*files_changed as i32)
                .bind(*insertions as i32)
                .bind(*deletions as i32)
                .bind(diff)
                .bind(now)
                .execute(&mut *tx)
                .await?;
            }
            _ => {}
        }

        sqlx::query("UPDATE conversations SET updated_at = $1 WHERE id = $2")
            .bind(now)
            .bind(input.conversation_id)
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;

        Ok(CapturedEvent {
            seq,
            id: input.id,
            conversation_id: input.conversation_id,
            sandbox_id: input.sandbox_id,
            lease_epoch: input.lease_epoch,
            turn_index: input.turn_index,
            correlation_id: input.correlation_id,
            created_at: now,
            kind: input.kind,
        })
    }

    async fn allocate_lease(&self, conversation_id: Uuid) -> Result<i64, StoreError> {
        let row = sqlx::query(
            r#"
            UPDATE conversations
            SET lease_epoch = lease_epoch + 1, updated_at = NOW()
            WHERE id = $1
            RETURNING lease_epoch
            "#,
        )
        .bind(conversation_id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or(StoreError::NotFound)?;

        Ok(row.get("lease_epoch"))
    }

    async fn set_sandbox_state(
        &self,
        conversation_id: Uuid,
        sandbox_id: Uuid,
        lease_epoch: i64,
        state: SandboxState,
    ) -> Result<(), StoreError> {
        let active_id = if state == SandboxState::Stopped {
            None
        } else {
            Some(sandbox_id)
        };
        sqlx::query(
            r#"
            UPDATE conversations
            SET sandbox_state = $1,
                active_sandbox_id = $2,
                updated_at = NOW()
            WHERE id = $3 AND lease_epoch = $4
            "#,
        )
        .bind(sandbox_state_to_str(state))
        .bind(active_id)
        .bind(conversation_id)
        .bind(lease_epoch)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn resolve_prompt(
        &self,
        conversation_id: Uuid,
        prompt_id: Uuid,
        answer: Value,
    ) -> Result<PendingPromptRecord, StoreError> {
        let now = Utc::now();
        let row = sqlx::query(
            r#"
            UPDATE pending_prompts
            SET status = 'resolved', answer = $1, resolved_at = $2
            WHERE id = $3 AND conversation_id = $4 AND status = 'pending'
            RETURNING id, conversation_id, title, body, kind, status, answer, created_at, resolved_at
            "#,
        )
        .bind(&answer)
        .bind(now)
        .bind(prompt_id)
        .bind(conversation_id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or(StoreError::PromptNotFound)?;

        let kind: UserPromptKind = serde_json::from_value(row.get("kind"))?;
        Ok(PendingPromptRecord {
            id: row.get("id"),
            conversation_id: row.get("conversation_id"),
            title: row.get("title"),
            body: row.get("body"),
            kind,
            status: PromptStatus::Resolved,
            answer: row.get("answer"),
            created_at: row.get("created_at"),
            resolved_at: row.get("resolved_at"),
        })
    }

    async fn update_title(&self, conversation_id: Uuid, title: String) -> Result<(), StoreError> {
        sqlx::query("UPDATE conversations SET title = $1, updated_at = NOW() WHERE id = $2")
            .bind(title)
            .bind(conversation_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn begin_turn(
        &self,
        conversation_id: Uuid,
        effort: Option<EffortLevel>,
        interaction_mode: Option<InteractionMode>,
    ) -> Result<u32, StoreError> {
        let row = sqlx::query(
            r#"
            UPDATE conversations
            SET turn_count = turn_count + 1,
                effort = COALESCE($2, effort),
                interaction_mode = COALESCE($3, interaction_mode),
                updated_at = NOW()
            WHERE id = $1
            RETURNING turn_count
            "#,
        )
        .bind(conversation_id)
        .bind(effort.map(effort_to_str))
        .bind(interaction_mode.map(interaction_mode_to_str))
        .fetch_optional(&self.pool)
        .await?
        .ok_or(StoreError::NotFound)?;

        Ok(row.get::<i32, _>("turn_count").max(1) as u32)
    }

    async fn list_checkpoints(
        &self,
        conversation_id: Uuid,
    ) -> Result<Vec<CheckpointDiff>, StoreError> {
        let rows = sqlx::query(
            r#"
            SELECT id, conversation_id, turn_index, git_ref, files_changed,
                   insertions, deletions, diff, created_at
            FROM checkpoints
            WHERE conversation_id = $1
            ORDER BY turn_index ASC, created_at ASC
            "#,
        )
        .bind(conversation_id)
        .fetch_all(&self.pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| CheckpointDiff {
                id: r.get("id"),
                conversation_id: r.get("conversation_id"),
                turn_index: r.get::<i32, _>("turn_index").max(0) as u32,
                git_ref: r.get("git_ref"),
                files_changed: r.get::<i32, _>("files_changed").max(0) as u32,
                insertions: r.get::<i32, _>("insertions").max(0) as u32,
                deletions: r.get::<i32, _>("deletions").max(0) as u32,
                diff: r.get("diff"),
                created_at: r.get("created_at"),
            })
            .collect())
    }

    async fn enqueue_control(
        &self,
        conversation_id: Uuid,
        input: ControlInput,
    ) -> Result<(), StoreError> {
        let payload = serde_json::to_value(&input)?;
        sqlx::query(
            r#"
            INSERT INTO queued_controls (conversation_id, payload)
            VALUES ($1, $2)
            "#,
        )
        .bind(conversation_id)
        .bind(payload)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn drain_queued_controls(
        &self,
        conversation_id: Uuid,
    ) -> Result<Vec<ControlInput>, StoreError> {
        let rows = sqlx::query(
            r#"
            DELETE FROM queued_controls
            WHERE id IN (
                SELECT id FROM queued_controls
                WHERE conversation_id = $1
                ORDER BY id ASC
                FOR UPDATE SKIP LOCKED
            )
            RETURNING payload
            "#,
        )
        .bind(conversation_id)
        .fetch_all(&self.pool)
        .await?;

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let ctrl: ControlInput = serde_json::from_value(r.get("payload"))?;
            out.push(ctrl);
        }
        Ok(out)
    }

    async fn create_project(
        &self,
        user_id: &str,
        req: CreateProjectRequest,
    ) -> Result<Project, StoreError> {
        let now = Utc::now();
        let id = Uuid::new_v4();
        let default_branch = req
            .default_branch
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("main")
            .to_string();
        let repo_url = req
            .repo_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let scripts_json = serde_json::to_value(&req.scripts)?;
        let default_model_json = req
            .default_model_selection
            .as_ref()
            .map(serde_json::to_value)
            .transpose()?;

        sqlx::query(
            r#"
            INSERT INTO projects (
                id, user_id, name, repo_url, default_branch, scripts,
                default_model_selection, created_at, updated_at
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8)
            "#,
        )
        .bind(id)
        .bind(user_id)
        .bind(req.name.trim())
        .bind(&repo_url)
        .bind(&default_branch)
        .bind(&scripts_json)
        .bind(&default_model_json)
        .bind(now)
        .execute(&self.pool)
        .await?;

        Ok(Project {
            id,
            user_id: user_id.to_string(),
            name: req.name.trim().to_string(),
            repo_url,
            default_branch,
            scripts: req.scripts,
            default_model_selection: req.default_model_selection,
            created_at: now,
            updated_at: now,
        })
    }

    async fn list_projects(&self, user_id: &str) -> Result<Vec<Project>, StoreError> {
        let rows = sqlx::query(
            r#"
            SELECT id, user_id, name, repo_url, default_branch, scripts,
                   default_model_selection, created_at, updated_at
            FROM projects
            WHERE user_id = $1
            ORDER BY updated_at DESC
            LIMIT 100
            "#,
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?;

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let scripts: Vec<ProjectScript> = serde_json::from_value(r.get("scripts"))?;
            let default_model_selection: Option<ModelSelection> = r
                .get::<Option<Value>, _>("default_model_selection")
                .map(serde_json::from_value)
                .transpose()?;
            out.push(Project {
                id: r.get("id"),
                user_id: r.get("user_id"),
                name: r.get("name"),
                repo_url: r.get("repo_url"),
                default_branch: r.get("default_branch"),
                scripts,
                default_model_selection,
                created_at: r.get("created_at"),
                updated_at: r.get("updated_at"),
            });
        }
        Ok(out)
    }

    async fn get_project(&self, id: Uuid, user_id: &str) -> Result<Project, StoreError> {
        let row = sqlx::query(
            r#"
            SELECT id, user_id, name, repo_url, default_branch, scripts,
                   default_model_selection, created_at, updated_at
            FROM projects
            WHERE id = $1 AND user_id = $2
            "#,
        )
        .bind(id)
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or(StoreError::NotFound)?;

        let scripts: Vec<ProjectScript> = serde_json::from_value(row.get("scripts"))?;
        let default_model_selection: Option<ModelSelection> = row
            .get::<Option<Value>, _>("default_model_selection")
            .map(serde_json::from_value)
            .transpose()?;

        Ok(Project {
            id: row.get("id"),
            user_id: row.get("user_id"),
            name: row.get("name"),
            repo_url: row.get("repo_url"),
            default_branch: row.get("default_branch"),
            scripts,
            default_model_selection,
            created_at: row.get("created_at"),
            updated_at: row.get("updated_at"),
        })
    }

    async fn update_project(
        &self,
        id: Uuid,
        user_id: &str,
        req: UpdateProjectRequest,
    ) -> Result<Project, StoreError> {
        let mut proj = self.get_project(id, user_id).await?;
        if let Some(name) = req.name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            proj.name = name.to_string();
        }
        if let Some(repo) = req.repo_url {
            let trimmed = repo.trim();
            proj.repo_url = (!trimmed.is_empty()).then(|| trimmed.to_string());
        }
        if let Some(branch) = req
            .default_branch
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            proj.default_branch = branch.to_string();
        }
        if let Some(scripts) = req.scripts {
            proj.scripts = scripts;
        }
        if let Some(sel) = req.default_model_selection {
            proj.default_model_selection = Some(sel);
        }
        proj.updated_at = Utc::now();

        let scripts_json = serde_json::to_value(&proj.scripts)?;
        let default_model_json = proj
            .default_model_selection
            .as_ref()
            .map(serde_json::to_value)
            .transpose()?;

        sqlx::query(
            r#"
            UPDATE projects
            SET name = $1, repo_url = $2, default_branch = $3, scripts = $4,
                default_model_selection = $5, updated_at = $6
            WHERE id = $7 AND user_id = $8
            "#,
        )
        .bind(&proj.name)
        .bind(&proj.repo_url)
        .bind(&proj.default_branch)
        .bind(&scripts_json)
        .bind(&default_model_json)
        .bind(proj.updated_at)
        .bind(id)
        .bind(user_id)
        .execute(&self.pool)
        .await?;

        Ok(proj)
    }

    async fn delete_project(&self, id: Uuid, user_id: &str) -> Result<(), StoreError> {
        let res = sqlx::query("DELETE FROM projects WHERE id = $1 AND user_id = $2")
            .bind(id)
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    async fn search(&self, user_id: &str, query: &str) -> Result<Vec<SearchHit>, StoreError> {
        let rows = sqlx::query(
            r#"
            SELECT c.id AS conversation_id,
                   c.title AS conversation_title,
                   c.harness AS harness,
                   COALESCE(e.search_text, c.title) AS snippet,
                   COALESCE(e.created_at, c.updated_at) AS matched_at
            FROM conversations c
            LEFT JOIN events e ON e.conversation_id = c.id
            WHERE c.user_id = $1
              AND (
                c.search_vector @@ plainto_tsquery('english', $2)
                OR e.search_vector @@ plainto_tsquery('english', $2)
              )
            ORDER BY matched_at DESC
            LIMIT 50
            "#,
        )
        .bind(user_id)
        .bind(query)
        .fetch_all(&self.pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| SearchHit {
                conversation_id: r.get("conversation_id"),
                conversation_title: r.get("conversation_title"),
                harness: str_to_harness(r.get::<String, _>("harness").as_str()),
                snippet: r.get("snippet"),
                matched_at: r.get("matched_at"),
            })
            .collect())
    }
}

/// Fast in-memory store for local development without Postgres and deterministic CI E2E tests.
#[derive(Default)]
struct InMemoryData {
    projects: HashMap<Uuid, Project>,
    conversations: HashMap<Uuid, (ConversationSummary, Option<String>)>,
    events: HashMap<Uuid, Vec<CapturedEvent>>,
    prompts: HashMap<Uuid, Vec<PendingPromptRecord>>,
    files: HashMap<Uuid, Vec<FileRecord>>,
    checkpoints: HashMap<Uuid, Vec<CheckpointDiff>>,
    queued_controls: HashMap<Uuid, Vec<ControlInput>>,
}

pub struct InMemoryConversationStore {
    data: Arc<RwLock<InMemoryData>>,
    seq: AtomicI64,
}

impl Default for InMemoryConversationStore {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryConversationStore {
    pub fn new() -> Self {
        Self {
            data: Arc::new(RwLock::new(InMemoryData::default())),
            seq: AtomicI64::new(1),
        }
    }
}

#[async_trait]
impl ConversationStore for InMemoryConversationStore {
    async fn create_conversation(
        &self,
        input: NewConversation,
    ) -> Result<ConversationSummary, StoreError> {
        let now = Utc::now();
        let summary = ConversationSummary {
            id: input.id,
            user_id: input.user_id,
            project_id: input.project_id,
            title: input.title,
            harness: input.harness,
            model: input.model,
            effort: input.effort,
            interaction_mode: input.interaction_mode,
            turn_count: 0,
            sandbox_state: SandboxState::Absent,
            active_sandbox_id: None,
            lease_epoch: 0,
            pending_prompt_count: 0,
            forked_from_conversation_id: input.forked_from_conversation_id,
            created_at: now,
            updated_at: now,
        };
        let mut guard = self.data.write().await;
        guard
            .conversations
            .insert(input.id, (summary.clone(), input.fork_summary));
        Ok(summary)
    }

    async fn list_conversations(
        &self,
        user_id: &str,
    ) -> Result<Vec<ConversationSummary>, StoreError> {
        let guard = self.data.read().await;
        let mut out: Vec<ConversationSummary> = guard
            .conversations
            .values()
            .filter(|(c, _)| c.user_id == user_id)
            .map(|(c, _)| {
                let mut c = c.clone();
                c.pending_prompt_count = guard
                    .prompts
                    .get(&c.id)
                    .map(|ps| {
                        ps.iter()
                            .filter(|p| p.status == PromptStatus::Pending)
                            .count() as u32
                    })
                    .unwrap_or(0);
                c
            })
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
        Ok(out)
    }

    async fn get_conversation_summary(
        &self,
        id: Uuid,
        user_id: Option<&str>,
    ) -> Result<ConversationSummary, StoreError> {
        let guard = self.data.read().await;
        let (conv, _) = guard.conversations.get(&id).ok_or(StoreError::NotFound)?;
        if let Some(uid) = user_id
            && conv.user_id != uid
        {
            return Err(StoreError::NotFound);
        }
        let mut c = conv.clone();
        c.pending_prompt_count = guard
            .prompts
            .get(&c.id)
            .map(|ps| {
                ps.iter()
                    .filter(|p| p.status == PromptStatus::Pending)
                    .count() as u32
            })
            .unwrap_or(0);
        Ok(c)
    }

    async fn get_conversation_detail(
        &self,
        id: Uuid,
        user_id: &str,
    ) -> Result<ConversationDetail, StoreError> {
        let guard = self.data.read().await;
        let (conv, fork_summary) = guard.conversations.get(&id).ok_or(StoreError::NotFound)?;
        if conv.user_id != user_id {
            return Err(StoreError::NotFound);
        }
        let mut summary = conv.clone();
        let prompts = guard.prompts.get(&id).cloned().unwrap_or_default();
        summary.pending_prompt_count = prompts
            .iter()
            .filter(|p| p.status == PromptStatus::Pending)
            .count() as u32;
        Ok(ConversationDetail {
            summary,
            fork_summary: fork_summary.clone(),
            events: guard.events.get(&id).cloned().unwrap_or_default(),
            pending_prompts: prompts,
            files: guard.files.get(&id).cloned().unwrap_or_default(),
            checkpoints: guard.checkpoints.get(&id).cloned().unwrap_or_default(),
        })
    }

    async fn list_events_after(
        &self,
        conversation_id: Uuid,
        after_seq: i64,
    ) -> Result<Vec<CapturedEvent>, StoreError> {
        let guard = self.data.read().await;
        Ok(guard
            .events
            .get(&conversation_id)
            .map(|ev| ev.iter().filter(|e| e.seq > after_seq).cloned().collect())
            .unwrap_or_default())
    }

    async fn append_event(
        &self,
        input: AppendEventInput,
        enforce_sandbox_fence: bool,
    ) -> Result<CapturedEvent, StoreError> {
        let mut guard = self.data.write().await;
        let (conv, _) = guard
            .conversations
            .get_mut(&input.conversation_id)
            .ok_or(StoreError::NotFound)?;

        if enforce_sandbox_fence
            && (conv.active_sandbox_id != input.sandbox_id || conv.lease_epoch != input.lease_epoch)
        {
            return Err(StoreError::FencedOut {
                expected_sandbox: conv.active_sandbox_id,
                expected_epoch: conv.lease_epoch,
            });
        }

        let now: DateTime<Utc> = Utc::now();
        conv.updated_at = now;
        let seq = self.seq.fetch_add(1, Ordering::SeqCst);

        let ev = CapturedEvent {
            seq,
            id: input.id,
            conversation_id: input.conversation_id,
            sandbox_id: input.sandbox_id,
            lease_epoch: input.lease_epoch,
            turn_index: input.turn_index,
            correlation_id: input.correlation_id,
            created_at: now,
            kind: input.kind.clone(),
        };

        match &input.kind {
            HarnessEventKind::UserInputRequest {
                prompt_id,
                title,
                body,
                kind,
            } => {
                guard
                    .prompts
                    .entry(input.conversation_id)
                    .or_default()
                    .push(PendingPromptRecord {
                        id: *prompt_id,
                        conversation_id: input.conversation_id,
                        title: title.clone(),
                        body: body.clone(),
                        kind: kind.clone(),
                        status: PromptStatus::Pending,
                        answer: None,
                        created_at: now,
                        resolved_at: None,
                    });
            }
            HarnessEventKind::ArtifactProduced {
                file_id,
                path,
                content_type,
                size_bytes,
                sha256,
            } => {
                guard
                    .files
                    .entry(input.conversation_id)
                    .or_default()
                    .push(FileRecord {
                        id: *file_id,
                        conversation_id: input.conversation_id,
                        path: path.clone(),
                        content_type: content_type.clone(),
                        size_bytes: *size_bytes,
                        sha256: sha256.clone(),
                        created_at: now,
                    });
            }
            HarnessEventKind::CheckpointCreated {
                turn_index,
                git_ref,
                files_changed,
                insertions,
                deletions,
                diff,
            } => {
                guard
                    .checkpoints
                    .entry(input.conversation_id)
                    .or_default()
                    .push(CheckpointDiff {
                        id: Uuid::new_v4(),
                        conversation_id: input.conversation_id,
                        turn_index: *turn_index,
                        git_ref: git_ref.clone(),
                        files_changed: *files_changed,
                        insertions: *insertions,
                        deletions: *deletions,
                        diff: diff.clone(),
                        created_at: now,
                    });
            }
            _ => {}
        }

        guard
            .events
            .entry(input.conversation_id)
            .or_default()
            .push(ev.clone());
        Ok(ev)
    }

    async fn allocate_lease(&self, conversation_id: Uuid) -> Result<i64, StoreError> {
        let mut guard = self.data.write().await;
        let (conv, _) = guard
            .conversations
            .get_mut(&conversation_id)
            .ok_or(StoreError::NotFound)?;
        conv.lease_epoch += 1;
        conv.updated_at = Utc::now();
        Ok(conv.lease_epoch)
    }

    async fn set_sandbox_state(
        &self,
        conversation_id: Uuid,
        sandbox_id: Uuid,
        lease_epoch: i64,
        state: SandboxState,
    ) -> Result<(), StoreError> {
        let mut guard = self.data.write().await;
        if let Some((conv, _)) = guard.conversations.get_mut(&conversation_id)
            && conv.lease_epoch == lease_epoch
        {
            conv.sandbox_state = state;
            conv.active_sandbox_id = if state == SandboxState::Stopped {
                None
            } else {
                Some(sandbox_id)
            };
            conv.updated_at = Utc::now();
        }
        Ok(())
    }

    async fn resolve_prompt(
        &self,
        conversation_id: Uuid,
        prompt_id: Uuid,
        answer: Value,
    ) -> Result<PendingPromptRecord, StoreError> {
        let mut guard = self.data.write().await;
        let prompts = guard
            .prompts
            .get_mut(&conversation_id)
            .ok_or(StoreError::PromptNotFound)?;
        let prompt = prompts
            .iter_mut()
            .find(|p| p.id == prompt_id && p.status == PromptStatus::Pending)
            .ok_or(StoreError::PromptNotFound)?;
        prompt.status = PromptStatus::Resolved;
        prompt.answer = Some(answer);
        prompt.resolved_at = Some(Utc::now());
        Ok(prompt.clone())
    }

    async fn update_title(&self, conversation_id: Uuid, title: String) -> Result<(), StoreError> {
        let mut guard = self.data.write().await;
        if let Some((conv, _)) = guard.conversations.get_mut(&conversation_id) {
            conv.title = title;
            conv.updated_at = Utc::now();
        }
        Ok(())
    }

    async fn begin_turn(
        &self,
        conversation_id: Uuid,
        effort: Option<EffortLevel>,
        interaction_mode: Option<InteractionMode>,
    ) -> Result<u32, StoreError> {
        let mut guard = self.data.write().await;
        let (conv, _) = guard
            .conversations
            .get_mut(&conversation_id)
            .ok_or(StoreError::NotFound)?;
        conv.turn_count += 1;
        if let Some(e) = effort {
            conv.effort = Some(e);
        }
        if let Some(m) = interaction_mode {
            conv.interaction_mode = Some(m);
        }
        conv.updated_at = Utc::now();
        Ok(conv.turn_count)
    }

    async fn list_checkpoints(
        &self,
        conversation_id: Uuid,
    ) -> Result<Vec<CheckpointDiff>, StoreError> {
        let guard = self.data.read().await;
        Ok(guard
            .checkpoints
            .get(&conversation_id)
            .cloned()
            .unwrap_or_default())
    }

    async fn enqueue_control(
        &self,
        conversation_id: Uuid,
        input: ControlInput,
    ) -> Result<(), StoreError> {
        self.data
            .write()
            .await
            .queued_controls
            .entry(conversation_id)
            .or_default()
            .push(input);
        Ok(())
    }

    async fn drain_queued_controls(
        &self,
        conversation_id: Uuid,
    ) -> Result<Vec<ControlInput>, StoreError> {
        Ok(self
            .data
            .write()
            .await
            .queued_controls
            .remove(&conversation_id)
            .unwrap_or_default())
    }

    async fn create_project(
        &self,
        user_id: &str,
        req: CreateProjectRequest,
    ) -> Result<Project, StoreError> {
        let now = Utc::now();
        let project = Project {
            id: Uuid::new_v4(),
            user_id: user_id.to_string(),
            name: req.name.trim().to_string(),
            repo_url: req
                .repo_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            default_branch: req
                .default_branch
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("main")
                .to_string(),
            scripts: req.scripts,
            default_model_selection: req.default_model_selection,
            created_at: now,
            updated_at: now,
        };
        self.data
            .write()
            .await
            .projects
            .insert(project.id, project.clone());
        Ok(project)
    }

    async fn list_projects(&self, user_id: &str) -> Result<Vec<Project>, StoreError> {
        let guard = self.data.read().await;
        let mut list: Vec<Project> = guard
            .projects
            .values()
            .filter(|p| p.user_id == user_id)
            .cloned()
            .collect();
        list.sort_by_key(|p| std::cmp::Reverse(p.updated_at));
        Ok(list)
    }

    async fn get_project(&self, id: Uuid, user_id: &str) -> Result<Project, StoreError> {
        let guard = self.data.read().await;
        let proj = guard.projects.get(&id).ok_or(StoreError::NotFound)?;
        if proj.user_id != user_id {
            return Err(StoreError::NotFound);
        }
        Ok(proj.clone())
    }

    async fn update_project(
        &self,
        id: Uuid,
        user_id: &str,
        req: UpdateProjectRequest,
    ) -> Result<Project, StoreError> {
        let mut guard = self.data.write().await;
        let proj = guard.projects.get_mut(&id).ok_or(StoreError::NotFound)?;
        if proj.user_id != user_id {
            return Err(StoreError::NotFound);
        }
        if let Some(name) = req.name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            proj.name = name.to_string();
        }
        if let Some(repo) = req.repo_url {
            let trimmed = repo.trim();
            proj.repo_url = (!trimmed.is_empty()).then(|| trimmed.to_string());
        }
        if let Some(branch) = req
            .default_branch
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            proj.default_branch = branch.to_string();
        }
        if let Some(scripts) = req.scripts {
            proj.scripts = scripts;
        }
        if let Some(sel) = req.default_model_selection {
            proj.default_model_selection = Some(sel);
        }
        proj.updated_at = Utc::now();
        Ok(proj.clone())
    }

    async fn delete_project(&self, id: Uuid, user_id: &str) -> Result<(), StoreError> {
        let mut guard = self.data.write().await;
        let owned = guard
            .projects
            .get(&id)
            .map(|p| p.user_id == user_id)
            .unwrap_or(false);
        if !owned {
            return Err(StoreError::NotFound);
        }
        guard.projects.remove(&id);
        for (conv, _) in guard.conversations.values_mut() {
            if conv.project_id == Some(id) {
                conv.project_id = None;
            }
        }
        Ok(())
    }

    async fn search(&self, user_id: &str, query: &str) -> Result<Vec<SearchHit>, StoreError> {
        let needle = query.to_ascii_lowercase();
        let guard = self.data.read().await;
        let mut hits = Vec::new();
        for (conv, _) in guard.conversations.values() {
            if conv.user_id != user_id {
                continue;
            }
            if conv.title.to_ascii_lowercase().contains(&needle) {
                hits.push(SearchHit {
                    conversation_id: conv.id,
                    conversation_title: conv.title.clone(),
                    harness: conv.harness,
                    snippet: conv.title.clone(),
                    matched_at: conv.updated_at,
                });
            }
            if let Some(evs) = guard.events.get(&conv.id) {
                for e in evs {
                    let text = extract_search_text(&e.kind);
                    if text.to_ascii_lowercase().contains(&needle) {
                        hits.push(SearchHit {
                            conversation_id: conv.id,
                            conversation_title: conv.title.clone(),
                            harness: conv.harness,
                            snippet: text.chars().take(160).collect(),
                            matched_at: e.created_at,
                        });
                    }
                }
            }
        }
        hits.sort_by_key(|a| std::cmp::Reverse(a.matched_at));
        hits.truncate(50);
        Ok(hits)
    }
}
