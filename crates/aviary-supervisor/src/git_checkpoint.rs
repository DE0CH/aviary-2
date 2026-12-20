use std::path::Path;

use aviary_contracts::HarnessEventKind;
use tokio::process::Command;
use tracing::{info, warn};

const MAX_DIFF_BYTES: usize = 512 * 1024;

/// Ensures the sandbox workspace is a valid Git repository with a baseline `refs/aviary/turn-0`
/// commit so every agent turn produces a clean per-turn `CheckpointDiff`.
pub async fn init_workspace_git(
    workspace_dir: &Path,
    repo_url: Option<&str>,
    branch: Option<&str>,
    proxy_url: Option<&str>,
) {
    let git_dir = workspace_dir.join(".git");

    // If a project repo URL is configured and workspace has no `.git` yet, try cloning it first
    if !git_dir.exists()
        && let Some(url) = repo_url.map(str::trim).filter(|s| !s.is_empty())
    {
        let is_empty = std::fs::read_dir(workspace_dir)
            .map(|mut d| d.next().is_none())
            .unwrap_or(false);
        if is_empty {
            let mut cmd = Command::new("git");
            cmd.current_dir(workspace_dir)
                .args(["clone", "--depth", "50"]);
            if let Some(br) = branch.map(str::trim).filter(|s| !s.is_empty()) {
                cmd.args(["--branch", br]);
            }
            cmd.arg(url).arg(".");
            if let Some(proxy) = proxy_url {
                cmd.env("HTTPS_PROXY", proxy)
                    .env("HTTP_PROXY", proxy)
                    .env("https_proxy", proxy)
                    .env("http_proxy", proxy);
            }
            match cmd.output().await {
                Ok(out) if out.status.success() => {
                    info!(repo = %url, "cloned project repository into sandbox workspace");
                }
                Ok(out) => {
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    warn!(repo = %url, stderr = %stderr.trim(), "git clone failed; falling back to empty repo");
                }
                Err(e) => {
                    warn!(repo = %url, error = %e, "git clone invocation failed");
                }
            }
        }
    }

    if !git_dir.exists() {
        let _ = Command::new("git")
            .current_dir(workspace_dir)
            .args(["init", "-q"])
            .status()
            .await;
    }

    let _ = Command::new("git")
        .current_dir(workspace_dir)
        .args(["config", "user.name", "Aviary Sandbox"])
        .status()
        .await;
    let _ = Command::new("git")
        .current_dir(workspace_dir)
        .args(["config", "user.email", "sandbox@aviary.local"])
        .status()
        .await;

    // Ensure at least one commit exists and anchor `refs/aviary/turn-0`
    let has_head = Command::new("git")
        .current_dir(workspace_dir)
        .args(["rev-parse", "--verify", "HEAD"])
        .output()
        .await
        .map(|o| o.status.success())
        .unwrap_or(false);

    if !has_head {
        let _ = Command::new("git")
            .current_dir(workspace_dir)
            .args(["add", "-A"])
            .status()
            .await;
        let _ = Command::new("git")
            .current_dir(workspace_dir)
            .args(["commit", "--allow-empty", "-q", "-m", "aviary baseline"])
            .status()
            .await;
    }

    let has_turn0 = Command::new("git")
        .current_dir(workspace_dir)
        .args(["rev-parse", "--verify", "refs/aviary/turn-0"])
        .output()
        .await
        .map(|o| o.status.success())
        .unwrap_or(false);

    if !has_turn0 {
        let _ = Command::new("git")
            .current_dir(workspace_dir)
            .args(["update-ref", "refs/aviary/turn-0", "HEAD"])
            .status()
            .await;
    }
}

/// Captures a Git checkpoint commit for `turn_index` if the workspace changed during the turn.
pub async fn capture_turn_checkpoint(
    workspace_dir: &Path,
    turn_index: u32,
) -> Option<HarnessEventKind> {
    if turn_index == 0 || !workspace_dir.join(".git").exists() {
        return None;
    }

    let _ = Command::new("git")
        .current_dir(workspace_dir)
        .args(["add", "-A"])
        .status()
        .await;

    let status_out = Command::new("git")
        .current_dir(workspace_dir)
        .args(["status", "--porcelain"])
        .output()
        .await
        .ok()?;
    if status_out.stdout.is_empty() {
        return None;
    }

    let commit_status = Command::new("git")
        .current_dir(workspace_dir)
        .args(["commit", "-q", "-m", &format!("aviary turn {turn_index}")])
        .status()
        .await
        .ok()?;
    if !commit_status.success() {
        return None;
    }

    let git_ref = format!("refs/aviary/turn-{turn_index}");
    let _ = Command::new("git")
        .current_dir(workspace_dir)
        .args(["update-ref", &git_ref, "HEAD"])
        .status()
        .await;

    let numstat = Command::new("git")
        .current_dir(workspace_dir)
        .args(["diff", "--numstat", "HEAD~1", "HEAD"])
        .output()
        .await
        .ok()?;

    let mut files_changed = 0u32;
    let mut insertions = 0u32;
    let mut deletions = 0u32;
    for line in String::from_utf8_lossy(&numstat.stdout).lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 3 {
            files_changed = files_changed.saturating_add(1);
            if let Ok(ins) = parts[0].parse::<u32>() {
                insertions = insertions.saturating_add(ins);
            }
            if let Ok(del) = parts[1].parse::<u32>() {
                deletions = deletions.saturating_add(del);
            }
        }
    }

    let diff_out = Command::new("git")
        .current_dir(workspace_dir)
        .args(["diff", "HEAD~1", "HEAD"])
        .output()
        .await
        .ok()?;
    let mut diff = String::from_utf8_lossy(&diff_out.stdout).to_string();
    if diff.len() > MAX_DIFF_BYTES {
        let mut end = MAX_DIFF_BYTES;
        while end > 0 && !diff.is_char_boundary(end) {
            end -= 1;
        }
        diff.truncate(end);
        diff.push_str("\n\n[truncated]");
    }

    Some(HarnessEventKind::CheckpointCreated {
        turn_index,
        git_ref,
        files_changed,
        insertions,
        deletions,
        diff,
    })
}
