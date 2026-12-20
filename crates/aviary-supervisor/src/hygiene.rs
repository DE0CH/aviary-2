use std::path::Path;

use aviary_contracts::{InstructionLayer, LayeredInstruction};
use tracing::debug;

/// Tiered memory protection: protect supervisor and core agent process first so
/// runaway tool subprocesses are terminated by Linux OOM killer before the sandbox dies.
pub fn apply_supervisor_oom_protection() {
    #[cfg(target_os = "linux")]
    {
        if let Err(e) = std::fs::write("/proc/self/oom_score_adj", b"-900") {
            debug!(error = %e, "could not adjust oom_score_adj (non-root dev mode)");
        }
    }
}

/// Materializes instructions in strict non-overridable trust precedence:
/// 1. Organization (locked) -> 2. User preferences -> 3. Project context.
pub async fn materialize_layered_instructions(
    workspace_dir: &Path,
    instructions: &[LayeredInstruction],
) -> anyhow::Result<()> {
    if instructions.is_empty() {
        return Ok(());
    }
    let mut ordered = instructions.to_vec();
    ordered.sort_by_key(|i| i.layer);

    let mut rendered = String::from("# Aviary 2 Layered Instructions\n\n");
    for inst in ordered {
        let tier = match inst.layer {
            InstructionLayer::Organization => "ORGANIZATION (NON-OVERRIDABLE)",
            InstructionLayer::User => "USER PREFERENCES",
            InstructionLayer::Project => "PROJECT CONTEXT",
        };
        rendered.push_str(&format!(
            "## [{}] {}\n\n{}\n\n",
            tier, inst.title, inst.content
        ));
    }

    let aviary_dir = workspace_dir.join(".aviary");
    tokio::fs::create_dir_all(&aviary_dir).await?;
    tokio::fs::write(aviary_dir.join("instructions.md"), rendered).await?;
    Ok(())
}

/// Monitors context bloat and triggers compaction strictly at safe idle boundaries.
pub struct ContextHygieneTracker {
    threshold_bytes: u64,
    accumulated_bytes: u64,
}

impl ContextHygieneTracker {
    pub fn new(threshold_bytes: u64) -> Self {
        Self {
            threshold_bytes,
            accumulated_bytes: 0,
        }
    }

    pub fn record_bytes(&mut self, bytes: u64) {
        self.accumulated_bytes = self.accumulated_bytes.saturating_add(bytes);
    }

    /// Called only at safe idle boundaries after a turn finishes.
    pub fn maybe_trigger_compaction(&mut self) -> Option<(u64, u64)> {
        if self.accumulated_bytes >= self.threshold_bytes {
            let before = self.accumulated_bytes;
            let after = before / 4;
            self.accumulated_bytes = after;
            Some((before, after))
        } else {
            None
        }
    }
}
