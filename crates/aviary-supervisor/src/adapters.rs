use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use aviary_contracts::{
    ControlInput, EffortLevel, FailureCategory, HarnessEventKind, InteractionMode, UserPromptKind,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{Mutex, mpsc};
use tracing::{info, warn};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct AdapterContext {
    pub sandbox_id: Uuid,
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

/// Pluggable adapter for Claude Code CLI (`claude`) routed through `aviary-gateway` -> OpenRouter
/// (DeepSeek v4.1 / GLM 5.3 models). Real OpenRouter API keys never enter the sandbox.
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
                self.run_claude_turn(
                    ctx,
                    &format!("User answered prompt: {answer}"),
                    None,
                    None,
                    events,
                )
                .await
            }
            ControlInput::SendMessage {
                text,
                effort,
                interaction_mode,
                ..
            } => {
                self.run_claude_turn(ctx, &text, effort, interaction_mode, events)
                    .await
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
        _effort: Option<EffortLevel>,
        interaction_mode: Option<InteractionMode>,
        events: mpsc::Sender<HarnessEventKind>,
    ) -> anyhow::Result<()> {
        let started = Instant::now();
        let claude_bin = std::env::var("AVIARY_CLAUDE_BIN").unwrap_or_else(|_| "claude".into());
        let anthropic_base = format!(
            "{}/v1/services/anthropic",
            ctx.gateway_base_url.trim_end_matches('/')
        );
        let model = ctx
            .model
            .as_deref()
            .filter(|m| !m.is_empty())
            .unwrap_or("deepseek/deepseek-v4.1-flash");

        let claude_cfg_dir = ctx.session_state_dir.join("claude");
        tokio::fs::create_dir_all(&claude_cfg_dir).await?;

        let mut cmd = Command::new(&claude_bin);
        cmd.current_dir(&ctx.workspace_dir)
            .arg("-p")
            .arg(prompt)
            .arg("--output-format")
            .arg("stream-json")
            .arg("--verbose");

        match interaction_mode {
            Some(InteractionMode::Plan) => {
                cmd.arg("--permission-mode").arg("plan");
            }
            Some(InteractionMode::AcceptEdits) => {
                cmd.arg("--permission-mode").arg("acceptEdits");
            }
            Some(InteractionMode::Auto) | None => {
                cmd.arg("--dangerously-skip-permissions");
            }
        }

        cmd.arg("--model")
            .arg(model)
            // Zero long-lived secrets in sandbox: gateway verifies sandbox JWT and injects OpenRouter key!
            .env("ANTHROPIC_BASE_URL", &anthropic_base)
            .env("ANTHROPIC_AUTH_TOKEN", &ctx.sandbox_token)
            .env_remove("ANTHROPIC_API_KEY")
            // Pin all Claude Code internal model tiers to the selected OpenRouter model (zero Claude calls)
            .env("ANTHROPIC_MODEL", model)
            .env("ANTHROPIC_DEFAULT_SONNET_MODEL", model)
            .env("ANTHROPIC_DEFAULT_HAIKU_MODEL", model)
            .env("ANTHROPIC_DEFAULT_OPUS_MODEL", model)
            .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
            .env("CLAUDE_CONFIG_DIR", &claude_cfg_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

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
        let mut stderr = child.stderr.take();
        let stderr_task = tokio::spawn(async move {
            let mut buf = String::new();
            if let Some(ref mut err) = stderr {
                let _ = err.read_to_string(&mut buf).await;
            }
            buf
        });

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
        let stderr_text = stderr_task.await.unwrap_or_default();
        *self.active_pid.lock().await = None;

        if !status.success() {
            let detail = stderr_text.trim();
            let msg = if detail.is_empty() {
                format!("Claude Code exited with status {status}")
            } else {
                format!(
                    "Claude Code exited with status {status}: {}",
                    detail.chars().take(500).collect::<String>()
                )
            };
            let _ = events
                .send(HarnessEventKind::TurnFailed {
                    category: FailureCategory::AgentTool,
                    code: "claude_exit_nonzero".to_string(),
                    message: msg,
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

/// Pluggable adapter for Google DeepMind's Antigravity CLI (`agy`) powered by Gemini 4 Neon.
/// Routes HTTPS egress exclusively through `aviary-gateway`'s allowlisted CONNECT proxy (`:8084`)
/// and hydrates Google subscription auth strictly in-memory on boot (never baked in the AMI).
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

    async fn ensure_agy_auth_hydrated(&self, ctx: &AdapterContext, agy_home: &Path) {
        let cli_dir = agy_home.join(".gemini").join("antigravity-cli");
        let token_file = cli_dir.join("antigravity-oauth-token-unified");
        let session_marker = cli_dir.join("antigravity-oauth-token-unified-session");
        if token_file.exists() && session_marker.exists() {
            return;
        }
        let url = format!(
            "{}/v1/services/orchestrator/internal/v1/sandboxes/{}/agy-auth",
            ctx.gateway_base_url.trim_end_matches('/'),
            ctx.sandbox_id
        );
        let client = reqwest::Client::new();
        if let Ok(resp) = client
            .get(&url)
            .bearer_auth(&ctx.sandbox_token)
            .send()
            .await
            && resp.status().is_success()
            && let Ok(bytes) = resp.bytes().await
            && !bytes.is_empty()
        {
            let _ = tokio::fs::create_dir_all(&cli_dir).await;
            if tokio::fs::write(&token_file, &bytes).await.is_ok() {
                let _ = tokio::fs::write(&session_marker, b"").await;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = tokio::fs::set_permissions(
                        &token_file,
                        std::fs::Permissions::from_mode(0o600),
                    )
                    .await;
                    let _ = tokio::fs::set_permissions(
                        &session_marker,
                        std::fs::Permissions::from_mode(0o600),
                    )
                    .await;
                }
                info!("hydrated Antigravity OAuth session via aviary-gateway");
            }
        }
    }

    fn build_gateway_proxy_url(ctx: &AdapterContext) -> String {
        // Convert e.g. `http://10.200.0.1:8083` -> `http://sandbox:<jwt>@10.200.0.1:8084`
        let host = ctx
            .gateway_base_url
            .trim_start_matches("http://")
            .trim_start_matches("https://")
            .split('/')
            .next()
            .unwrap_or("10.200.0.1:8083")
            .split(':')
            .next()
            .unwrap_or("10.200.0.1");
        format!("http://sandbox:{}@{host}:8084", ctx.sandbox_token)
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
                self.run_agy_turn(
                    ctx,
                    &format!("User answered prompt: {answer}"),
                    None,
                    None,
                    events,
                )
                .await
            }
            ControlInput::SendMessage {
                text,
                effort,
                interaction_mode,
                ..
            } => {
                self.run_agy_turn(ctx, &text, effort, interaction_mode, events)
                    .await
            }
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
        effort: Option<EffortLevel>,
        interaction_mode: Option<InteractionMode>,
        events: mpsc::Sender<HarnessEventKind>,
    ) -> anyhow::Result<()> {
        let started = Instant::now();
        let agy_bin = std::env::var("AVIARY_AGY_BIN").unwrap_or_else(|_| "agy".into());
        let agy_home = ctx.session_state_dir.join("agy-home");
        tokio::fs::create_dir_all(&agy_home).await?;
        self.ensure_agy_auth_hydrated(ctx, &agy_home).await;

        let model = ctx
            .model
            .as_deref()
            .filter(|m| !m.is_empty())
            .unwrap_or("gemini-4-neon-high");
        let proxy_url = Self::build_gateway_proxy_url(ctx);

        let mut cmd = Command::new(&agy_bin);
        cmd.current_dir(&ctx.workspace_dir)
            .arg("-p")
            .arg(prompt)
            .arg("--output-format")
            .arg("stream-json")
            .arg("--no-server")
            .arg("--model")
            .arg(model);

        if let Some(eff) = effort {
            let eff_str = match eff {
                EffortLevel::Low => "low",
                EffortLevel::Medium => "medium",
                EffortLevel::High => "high",
                EffortLevel::Xhigh => "xhigh",
            };
            cmd.arg("--effort").arg(eff_str);
        }

        match interaction_mode {
            Some(InteractionMode::Plan) => {
                cmd.arg("--mode").arg("plan");
            }
            Some(InteractionMode::AcceptEdits) => {
                cmd.arg("--mode").arg("accept-edits");
            }
            Some(InteractionMode::Auto) | None => {
                cmd.arg("--mode")
                    .arg("auto")
                    .arg("--dangerously-skip-permissions");
            }
        }

        cmd.env("HOME", &agy_home)
            .env("HTTPS_PROXY", &proxy_url)
            .env("HTTP_PROXY", &proxy_url)
            .env("https_proxy", &proxy_url)
            .env("http_proxy", &proxy_url)
            .env("NO_PROXY", "127.0.0.1,localhost,10.200.0.1")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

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
        let mut stderr = child.stderr.take();
        let stderr_task = tokio::spawn(async move {
            let mut buf = String::new();
            if let Some(ref mut err) = stderr {
                let _ = err.read_to_string(&mut buf).await;
            }
            buf
        });

        let mut lines = BufReader::new(stdout).lines();
        let mut final_summary = None;
        let mut input_tokens = 0u64;
        let mut output_tokens = 0u64;
        let mut emitted_text = false;

        while let Some(line) = lines.next_line().await? {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Value>(&line) {
                Ok(val) => {
                    if let Some(cid) = val
                        .get("conversation_id")
                        .or_else(|| val.pointer("/step_update/conversation_id"))
                        .or_else(|| val.pointer("/result/conversation_id"))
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
                        &mut emitted_text,
                    )
                    .await;
                }
                Err(e) => {
                    warn!(error = %e, "non-JSON line from agy stream-json");
                }
            }
        }

        let status = child.wait().await?;
        let stderr_text = stderr_task.await.unwrap_or_default();
        *self.active_pid.lock().await = None;

        if !status.success() {
            let detail = stderr_text.trim();
            let msg = if detail.is_empty() {
                format!("Antigravity CLI exited with status {status}")
            } else {
                format!(
                    "Antigravity CLI exited with status {status}: {}",
                    detail.chars().take(500).collect::<String>()
                )
            };
            let _ = events
                .send(HarnessEventKind::TurnFailed {
                    category: FailureCategory::AgentTool,
                    code: "agy_exit_nonzero".to_string(),
                    message: msg,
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
    emitted_text: &mut bool,
) {
    let event = val.get("event").and_then(|v| v.as_str()).unwrap_or("");
    match event {
        "step_update" => {
            let Some(su) = val.get("step_update") else {
                return;
            };
            if let Some(thinking) = su
                .get("thinking_delta")
                .or_else(|| su.get("thinking"))
                .and_then(|v| v.as_str())
                && !thinking.is_empty()
            {
                let _ = events
                    .send(HarnessEventKind::ReasoningDelta {
                        text: thinking.to_string(),
                    })
                    .await;
            }
            if let Some(delta) = su.get("text_delta").and_then(|v| v.as_str())
                && !delta.is_empty()
            {
                *emitted_text = true;
                let _ = events
                    .send(HarnessEventKind::TextDelta {
                        text: delta.to_string(),
                    })
                    .await;
                *final_summary = Some(delta.chars().take(240).collect());
            }
            if let Some(tool_name) = su.get("tool_name").and_then(|v| v.as_str()) {
                let call_id = su
                    .get("step_index")
                    .map(|i| format!("agy-step-{i}"))
                    .unwrap_or_else(|| "agy-tool".to_string());
                let state = su.get("state").and_then(|v| v.as_str()).unwrap_or("");
                if state == "RUNNING" || state == "PENDING" {
                    let _ = events
                        .send(HarnessEventKind::ToolCallStart {
                            call_id,
                            tool_name: tool_name.to_string(),
                            input: su.get("tool_input").cloned().unwrap_or(Value::Null),
                        })
                        .await;
                } else if state == "DONE" || state == "ERROR" {
                    let _ = events
                        .send(HarnessEventKind::ToolCallResult {
                            call_id,
                            tool_name: tool_name.to_string(),
                            output: su
                                .get("tool_output")
                                .or_else(|| su.get("output"))
                                .cloned()
                                .unwrap_or(Value::Null),
                            is_error: state == "ERROR",
                            duration_ms: su
                                .get("duration_seconds")
                                .and_then(|v| v.as_f64())
                                .map(|s| (s * 1000.0) as u64)
                                .unwrap_or(0),
                        })
                        .await;
                }
            }
            if let Some(usage) = su.get("usage") {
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
        "result" => {
            if let Some(res) = val.get("result") {
                if let Some(resp_text) = res.get("response").and_then(|v| v.as_str())
                    && !resp_text.is_empty()
                {
                    if !*emitted_text {
                        *emitted_text = true;
                        let _ = events
                            .send(HarnessEventKind::TextDelta {
                                text: resp_text.to_string(),
                            })
                            .await;
                    }
                    *final_summary = Some(resp_text.chars().take(240).collect());
                }
                if let Some(usage) = res.get("usage") {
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
        }
        _ => {}
    }
}

/// Deterministic pluggable test harness used by `aviary-testkit` synthetic E2E runs.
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
