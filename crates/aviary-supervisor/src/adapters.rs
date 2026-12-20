use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use aviary_contracts::{ControlInput, FailureCategory, HarnessEventKind, UserPromptKind};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{Mutex, mpsc};
use tracing::{info, warn};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct AdapterContext {
    pub workspace_dir: PathBuf,
    pub session_state_dir: PathBuf,
    pub gateway_base_url: String,
    pub sandbox_token: String,
    pub model: Option<String>,
}

/// Minimal pluggable Harness Adapter boundary:
/// 1. Control input (message / answer / interrupt / compact)
/// 2. Normalized event stream (`HarnessEventKind`)
/// 3. Externalized session identity for seamless cross-sandbox resume
#[async_trait]
pub trait HarnessAdapter: Send + Sync {
    async fn handle_control(
        &self,
        ctx: &AdapterContext,
        input: ControlInput,
        events: mpsc::Sender<HarnessEventKind>,
    ) -> anyhow::Result<()>;

    async fn session_id(&self) -> Option<String>;
}

/// Pluggable adapter for Anthropic's Claude Code CLI (`claude`).
/// Routes all model calls through `aviary-gateway`'s named `anthropic` virtual service
/// so real API keys never enter the sandbox.
pub struct ClaudeCodeAdapter {
    session_id: Arc<Mutex<Option<String>>>,
    active_pid: Arc<Mutex<Option<u32>>>,
}

impl Default for ClaudeCodeAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl ClaudeCodeAdapter {
    pub fn new() -> Self {
        Self {
            session_id: Arc::new(Mutex::new(None)),
            active_pid: Arc::new(Mutex::new(None)),
        }
    }
}

#[async_trait]
impl HarnessAdapter for ClaudeCodeAdapter {
    async fn handle_control(
        &self,
        ctx: &AdapterContext,
        input: ControlInput,
        events: mpsc::Sender<HarnessEventKind>,
    ) -> anyhow::Result<()> {
        match input {
            ControlInput::Interrupt { .. } => {
                if let Some(pid) = *self.active_pid.lock().await {
                    let _ = Command::new("kill")
                        .args(["-INT", &pid.to_string()])
                        .status()
                        .await;
                }
                Ok(())
            }
            ControlInput::CompactContext { .. } => Ok(()),
            ControlInput::AnswerPrompt { answer, .. } => {
                // Deliver user prompt answer as next turn input into resumed Claude session
                self.run_claude_turn(ctx, &format!("User answered prompt: {answer}"), events)
                    .await
            }
            ControlInput::SendMessage { text, .. } => {
                self.run_claude_turn(ctx, &text, events).await
            }
        }
    }

    async fn session_id(&self) -> Option<String> {
        self.session_id.lock().await.clone()
    }
}

impl ClaudeCodeAdapter {
    async fn run_claude_turn(
        &self,
        ctx: &AdapterContext,
        prompt: &str,
        events: mpsc::Sender<HarnessEventKind>,
    ) -> anyhow::Result<()> {
        let started = Instant::now();
        let claude_bin = std::env::var("AVIARY_CLAUDE_BIN").unwrap_or_else(|_| "claude".into());
        let anthropic_base = format!(
            "{}/v1/services/anthropic",
            ctx.gateway_base_url.trim_end_matches('/')
        );

        let mut cmd = Command::new(&claude_bin);
        cmd.current_dir(&ctx.workspace_dir)
            .arg("-p")
            .arg(prompt)
            .arg("--output-format")
            .arg("stream-json")
            .arg("--verbose")
            // Zero long-lived secrets in sandbox: gateway replaces auth header on egress!
            .env("ANTHROPIC_BASE_URL", &anthropic_base)
            .env("ANTHROPIC_AUTH_TOKEN", &ctx.sandbox_token)
            .env("ANTHROPIC_API_KEY", &ctx.sandbox_token)
            .env("CLAUDE_CONFIG_DIR", ctx.session_state_dir.join("claude"))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Some(model) = &ctx.model
            && !model.is_empty()
        {
            cmd.arg("--model").arg(model);
        }
        if let Some(sid) = self.session_id.lock().await.clone() {
            cmd.arg("--resume").arg(sid);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| anyhow::anyhow!("failed to launch Claude Code CLI '{claude_bin}': {e}"))?;
        *self.active_pid.lock().await = child.id();

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("missing stdout from claude"))?;
        let mut lines = BufReader::new(stdout).lines();

        let mut final_summary = None;
        let mut input_tokens = 0u64;
        let mut output_tokens = 0u64;

        while let Some(line) = lines.next_line().await? {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Value>(&line) {
                Ok(val) => {
                    if let Some(sid) = val.get("session_id").and_then(|v| v.as_str()) {
                        *self.session_id.lock().await = Some(sid.to_string());
                    }
                    translate_claude_ndjson(
                        &val,
                        &events,
                        &mut final_summary,
                        &mut input_tokens,
                        &mut output_tokens,
                    )
                    .await;
                }
                Err(e) => {
                    warn!(error = %e, "non-JSON line from claude stream-json");
                }
            }
        }

        let status = child.wait().await?;
        *self.active_pid.lock().await = None;

        if !status.success() {
            let _ = events
                .send(HarnessEventKind::TurnFailed {
                    category: FailureCategory::AgentTool,
                    code: "claude_exit_nonzero".to_string(),
                    message: format!("Claude Code exited with status {status}"),
                })
                .await;
            return Ok(());
        }

        let _ = events
            .send(HarnessEventKind::TurnComplete {
                summary: final_summary,
                input_tokens,
                output_tokens,
                duration_ms: started.elapsed().as_millis() as u64,
            })
            .await;

        Ok(())
    }
}

async fn translate_claude_ndjson(
    val: &Value,
    events: &mpsc::Sender<HarnessEventKind>,
    final_summary: &mut Option<String>,
    input_tokens: &mut u64,
    output_tokens: &mut u64,
) {
    let kind = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match kind {
        "assistant" => {
            if let Some(content) = val
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(|c| c.as_array())
            {
                for block in content {
                    match block.get("type").and_then(|t| t.as_str()) {
                        Some("text") => {
                            if let Some(text) = block.get("text").and_then(|t| t.as_str()) {
                                let _ = events
                                    .send(HarnessEventKind::TextDelta {
                                        text: text.to_string(),
                                    })
                                    .await;
                                *final_summary = Some(text.chars().take(240).collect());
                            }
                        }
                        Some("thinking") => {
                            if let Some(text) = block.get("thinking").and_then(|t| t.as_str()) {
                                let _ = events
                                    .send(HarnessEventKind::ReasoningDelta {
                                        text: text.to_string(),
                                    })
                                    .await;
                            }
                        }
                        Some("tool_use") => {
                            let call_id = block
                                .get("id")
                                .and_then(|v| v.as_str())
                                .unwrap_or("unknown")
                                .to_string();
                            let tool_name = block
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("tool")
                                .to_string();
                            let input = block.get("input").cloned().unwrap_or(Value::Null);
                            let _ = events
                                .send(HarnessEventKind::ToolCallStart {
                                    call_id,
                                    tool_name,
                                    input,
                                })
                                .await;
                        }
                        _ => {}
                    }
                }
            }
        }
        "user" => {
            if let Some(content) = val
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(|c| c.as_array())
            {
                for block in content {
                    if block.get("type").and_then(|t| t.as_str()) == Some("tool_result") {
                        let call_id = block
                            .get("tool_use_id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("unknown")
                            .to_string();
                        let is_error = block
                            .get("is_error")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let output = block.get("content").cloned().unwrap_or(Value::Null);
                        let _ = events
                            .send(HarnessEventKind::ToolCallResult {
                                call_id,
                                tool_name: "tool".to_string(),
                                output,
                                is_error,
                                duration_ms: 0,
                            })
                            .await;
                    }
                }
            }
        }
        "result" => {
            if let Some(result_text) = val.get("result").and_then(|v| v.as_str()) {
                *final_summary = Some(result_text.chars().take(240).collect());
            }
            if let Some(usage) = val.get("usage") {
                *input_tokens = usage
                    .get("input_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(*input_tokens);
                *output_tokens = usage
                    .get("output_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(*output_tokens);
            }
        }
        _ => {}
    }
}

/// Pluggable adapter for Google DeepMind's Antigravity CLI (`agy`).
/// Drives `agy -p --output-format stream-json --no-server` and persists session state
/// under the externalized session directory for cross-sandbox resume.
pub struct AntigravityAdapter {
    conversation_id: Arc<Mutex<Option<String>>>,
    active_pid: Arc<Mutex<Option<u32>>>,
}

impl Default for AntigravityAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl AntigravityAdapter {
    pub fn new() -> Self {
        Self {
            conversation_id: Arc::new(Mutex::new(None)),
            active_pid: Arc::new(Mutex::new(None)),
        }
    }
}

#[async_trait]
impl HarnessAdapter for AntigravityAdapter {
    async fn handle_control(
        &self,
        ctx: &AdapterContext,
        input: ControlInput,
        events: mpsc::Sender<HarnessEventKind>,
    ) -> anyhow::Result<()> {
        match input {
            ControlInput::Interrupt { .. } => {
                if let Some(pid) = *self.active_pid.lock().await {
                    let _ = Command::new("kill")
                        .args(["-INT", &pid.to_string()])
                        .status()
                        .await;
                }
                Ok(())
            }
            ControlInput::CompactContext { .. } => Ok(()),
            ControlInput::AnswerPrompt { answer, .. } => {
                self.run_agy_turn(ctx, &format!("User answered prompt: {answer}"), events)
                    .await
            }
            ControlInput::SendMessage { text, .. } => self.run_agy_turn(ctx, &text, events).await,
        }
    }

    async fn session_id(&self) -> Option<String> {
        self.conversation_id.lock().await.clone()
    }
}

impl AntigravityAdapter {
    async fn run_agy_turn(
        &self,
        ctx: &AdapterContext,
        prompt: &str,
        events: mpsc::Sender<HarnessEventKind>,
    ) -> anyhow::Result<()> {
        let started = Instant::now();
        let agy_bin = std::env::var("AVIARY_AGY_BIN").unwrap_or_else(|_| "agy".into());
        let agy_gateway = format!(
            "{}/v1/services/antigravity",
            ctx.gateway_base_url.trim_end_matches('/')
        );

        let mut cmd = Command::new(&agy_bin);
        cmd.current_dir(&ctx.workspace_dir)
            .arg("-p")
            .arg(prompt)
            .arg("--output-format")
            .arg("stream-json")
            .arg("--no-server")
            .env("ANTIGRAVITY_BASE_URL", &agy_gateway)
            .env("ANTIGRAVITY_API_KEY", &ctx.sandbox_token)
            .env("HOME", ctx.session_state_dir.join("agy-home"))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Some(model) = &ctx.model
            && !model.is_empty()
        {
            cmd.arg("--model").arg(model);
        }
        if let Some(cid) = self.conversation_id.lock().await.clone() {
            cmd.arg("--conversation").arg(cid);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| anyhow::anyhow!("failed to launch Antigravity CLI '{agy_bin}': {e}"))?;
        *self.active_pid.lock().await = child.id();

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("missing stdout from agy"))?;
        let mut lines = BufReader::new(stdout).lines();

        let mut final_summary = None;
        let mut input_tokens = 0u64;
        let mut output_tokens = 0u64;

        while let Some(line) = lines.next_line().await? {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Value>(&line) {
                Ok(val) => {
                    if let Some(cid) = val
                        .get("conversation_id")
                        .or_else(|| val.get("session_id"))
                        .and_then(|v| v.as_str())
                    {
                        *self.conversation_id.lock().await = Some(cid.to_string());
                    }
                    translate_agy_ndjson(
                        &val,
                        &events,
                        &mut final_summary,
                        &mut input_tokens,
                        &mut output_tokens,
                    )
                    .await;
                }
                Err(e) => {
                    warn!(error = %e, "non-JSON line from agy stream-json");
                }
            }
        }

        let status = child.wait().await?;
        *self.active_pid.lock().await = None;

        if !status.success() {
            let _ = events
                .send(HarnessEventKind::TurnFailed {
                    category: FailureCategory::AgentTool,
                    code: "agy_exit_nonzero".to_string(),
                    message: format!("Antigravity CLI exited with status {status}"),
                })
                .await;
            return Ok(());
        }

        let _ = events
            .send(HarnessEventKind::TurnComplete {
                summary: final_summary,
                input_tokens,
                output_tokens,
                duration_ms: started.elapsed().as_millis() as u64,
            })
            .await;

        Ok(())
    }
}

async fn translate_agy_ndjson(
    val: &Value,
    events: &mpsc::Sender<HarnessEventKind>,
    final_summary: &mut Option<String>,
    input_tokens: &mut u64,
    output_tokens: &mut u64,
) {
    let kind = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match kind {
        "text" | "text_delta" | "assistant" => {
            if let Some(text) = val
                .get("text")
                .or_else(|| val.get("delta"))
                .or_else(|| val.get("content"))
                .and_then(|v| v.as_str())
            {
                let _ = events
                    .send(HarnessEventKind::TextDelta {
                        text: text.to_string(),
                    })
                    .await;
                *final_summary = Some(text.chars().take(240).collect());
            }
        }
        "thinking" | "reasoning" | "reasoning_delta" => {
            if let Some(text) = val
                .get("text")
                .or_else(|| val.get("thinking"))
                .and_then(|v| v.as_str())
            {
                let _ = events
                    .send(HarnessEventKind::ReasoningDelta {
                        text: text.to_string(),
                    })
                    .await;
            }
        }
        "tool_call" | "tool_use" => {
            let call_id = val
                .get("id")
                .or_else(|| val.get("call_id"))
                .and_then(|v| v.as_str())
                .unwrap_or("agy-tool")
                .to_string();
            let tool_name = val
                .get("name")
                .or_else(|| val.get("tool_name"))
                .and_then(|v| v.as_str())
                .unwrap_or("tool")
                .to_string();
            let input = val
                .get("input")
                .or_else(|| val.get("args"))
                .cloned()
                .unwrap_or(Value::Null);
            let _ = events
                .send(HarnessEventKind::ToolCallStart {
                    call_id,
                    tool_name,
                    input,
                })
                .await;
        }
        "tool_result" => {
            let call_id = val
                .get("id")
                .or_else(|| val.get("call_id"))
                .and_then(|v| v.as_str())
                .unwrap_or("agy-tool")
                .to_string();
            let tool_name = val
                .get("name")
                .or_else(|| val.get("tool_name"))
                .and_then(|v| v.as_str())
                .unwrap_or("tool")
                .to_string();
            let output = val
                .get("output")
                .or_else(|| val.get("result"))
                .cloned()
                .unwrap_or(Value::Null);
            let is_error = val
                .get("is_error")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let _ = events
                .send(HarnessEventKind::ToolCallResult {
                    call_id,
                    tool_name,
                    output,
                    is_error,
                    duration_ms: 0,
                })
                .await;
        }
        "result" | "done" => {
            if let Some(usage) = val.get("usage") {
                *input_tokens = usage
                    .get("input_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(*input_tokens);
                *output_tokens = usage
                    .get("output_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(*output_tokens);
            }
            if let Some(summary) = val.get("result").and_then(|v| v.as_str()) {
                *final_summary = Some(summary.chars().take(240).collect());
            }
        }
        _ => {}
    }
}

/// Deterministic pluggable test harness used by `aviary-testkit` synthetic E2E runs
/// and zero-key local UI demos.
pub struct SyntheticAdapter {
    session: Arc<Mutex<String>>,
}

impl Default for SyntheticAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl SyntheticAdapter {
    pub fn new() -> Self {
        Self {
            session: Arc::new(Mutex::new(format!("syn-{}", Uuid::new_v4()))),
        }
    }
}

#[async_trait]
impl HarnessAdapter for SyntheticAdapter {
    async fn handle_control(
        &self,
        ctx: &AdapterContext,
        input: ControlInput,
        events: mpsc::Sender<HarnessEventKind>,
    ) -> anyhow::Result<()> {
        let started = Instant::now();
        match input {
            ControlInput::SendMessage { text, .. } => {
                info!(prompt = %text, "synthetic adapter executing turn");
                let _ = events
                    .send(HarnessEventKind::ReasoningDelta {
                        text: format!("Analyzing request in isolated workspace: {text}"),
                    })
                    .await;

                let call_id = format!("call-{}", Uuid::new_v4());
                let _ = events
                    .send(HarnessEventKind::ToolCallStart {
                        call_id: call_id.clone(),
                        tool_name: "workspace_write".to_string(),
                        input: json!({"path": "NOTES.md", "prompt": text}),
                    })
                    .await;

                let artifact_path = ctx.workspace_dir.join("NOTES.md");
                let content = format!("# Aviary 2 Synthetic Run\n\nPrompt: {text}\n");
                tokio::fs::write(&artifact_path, content.as_bytes()).await?;
                let sha = hex::encode(Sha256::digest(content.as_bytes()));

                let _ = events
                    .send(HarnessEventKind::ToolCallResult {
                        call_id,
                        tool_name: "workspace_write".to_string(),
                        output: json!({"written_bytes": content.len(), "path": "NOTES.md"}),
                        is_error: false,
                        duration_ms: 8,
                    })
                    .await;

                let _ = events
                    .send(HarnessEventKind::ArtifactProduced {
                        file_id: Uuid::new_v4(),
                        path: "NOTES.md".to_string(),
                        content_type: "text/markdown".to_string(),
                        size_bytes: content.len() as u64,
                        sha256: sha,
                    })
                    .await;

                if text.to_ascii_lowercase().contains("ask approval") {
                    let _ = events
                        .send(HarnessEventKind::UserInputRequest {
                            prompt_id: Uuid::new_v4(),
                            title: "Approve deployment rollout".to_string(),
                            body: "Apply manifests to Hetzner Talos cluster?".to_string(),
                            kind: UserPromptKind::Approval {
                                action: "kubectl apply".to_string(),
                                details: "gitops/apps/aviary".to_string(),
                            },
                        })
                        .await;
                }

                let reply = format!(
                    "Completed task in ephemeral sandbox and wrote `NOTES.md` ({} bytes).",
                    content.len()
                );
                let _ = events
                    .send(HarnessEventKind::TextDelta {
                        text: reply.clone(),
                    })
                    .await;

                let _ = events
                    .send(HarnessEventKind::TurnComplete {
                        summary: Some(reply),
                        input_tokens: 120,
                        output_tokens: 48,
                        duration_ms: started.elapsed().as_millis() as u64,
                    })
                    .await;
            }
            ControlInput::AnswerPrompt { answer, .. } => {
                let reply = format!("Received your answer ({answer}) and continued execution.");
                let _ = events
                    .send(HarnessEventKind::TextDelta {
                        text: reply.clone(),
                    })
                    .await;
                let _ = events
                    .send(HarnessEventKind::TurnComplete {
                        summary: Some(reply),
                        input_tokens: 40,
                        output_tokens: 20,
                        duration_ms: started.elapsed().as_millis() as u64,
                    })
                    .await;
            }
            ControlInput::Interrupt { reason, .. } => {
                let _ = events
                    .send(HarnessEventKind::TextDelta {
                        text: format!("Turn interrupted: {reason}"),
                    })
                    .await;
            }
            ControlInput::CompactContext { .. } => {
                let _ = events
                    .send(HarnessEventKind::ContextCompacted {
                        before_bytes: 100_000,
                        after_bytes: 25_000,
                    })
                    .await;
            }
        }
        Ok(())
    }

    async fn session_id(&self) -> Option<String> {
        Some(self.session.lock().await.clone())
    }
}
