use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

use crate::HarnessKind;

/// Minimal external sandbox lifecycle exposed by the Sandbox Orchestrator.
/// Internal optimizations (pre-warming, snapshots, host placement) NEVER appear here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SandboxState {
    Absent,
    Starting,
    Ready,
    Stopped,
}

/// Standard JWT claims issued by the Sandbox Orchestrator (Ed25519 / EdDSA)
/// and publicly verifiable via `/.well-known/jwks.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxIdentityClaims {
    pub iss: String,
    pub sub: String,
    pub aud: String,
    pub iat: i64,
    pub exp: i64,
    pub jti: String,
    pub sandbox_id: Uuid,
    pub conversation_id: Uuid,
    pub user_id: String,
    pub lease_epoch: i64,
    pub contract_version: String,
}

/// Request from Conversation Server -> Sandbox Orchestrator to ensure an active sandbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnsureSandboxRequest {
    pub conversation_id: Uuid,
    pub user_id: String,
    pub harness: HarnessKind,
    pub model: Option<String>,
    pub lease_epoch: i64,
    pub state_uri: Option<String>,
    #[serde(default)]
    pub project_repo_url: Option<String>,
    #[serde(default)]
    pub project_branch: Option<String>,
    pub correlation_id: String,
}

/// Async response from Orchestrator — never blocks on compute boot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct SandboxStatusResponse {
    pub sandbox_id: Uuid,
    pub conversation_id: Uuid,
    pub lease_epoch: i64,
    pub state: SandboxState,
    pub contract_version: String,
    pub detail: String,
    pub boot_ms: Option<u64>,
    pub updated_at: DateTime<Utc>,
}

/// Request from Conversation Server -> Orchestrator to stop/recycle a sandbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopSandboxRequest {
    pub sandbox_id: Uuid,
    pub reason: String,
    pub correlation_id: String,
}

/// Boot handshake sent by In-Sandbox Supervisor -> Orchestrator (through Gateway).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxBootHandshake {
    pub sandbox_id: Uuid,
    pub contract_version: String,
    pub control_url: String,
    pub boot_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxBootHandshakeResponse {
    pub accepted: bool,
    pub expected_contract_version: String,
    pub state_download_path: Option<String>,
    pub state_upload_path: String,
}

/// Liveness query used by Egress & Policy Gateway (cached with graceful degradation).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxLivenessResponse {
    pub sandbox_id: Uuid,
    pub conversation_id: Uuid,
    pub lease_epoch: i64,
    pub active: bool,
    pub state: SandboxState,
    pub checked_at: DateTime<Utc>,
}

/// Non-binding warm hint from Client Edge -> Sandbox Orchestrator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WarmHintRequest {
    pub user_id: String,
    pub conversation_id: Option<Uuid>,
    pub harness: Option<HarnessKind>,
}

/// Externalized workspace & native harness session snapshot metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateSnapshotMeta {
    pub conversation_id: Uuid,
    pub sandbox_id: Uuid,
    pub lease_epoch: i64,
    pub state_uri: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub harness_session_id: Option<String>,
    pub updated_at: DateTime<Utc>,
}

/// RFC 7517 / RFC 8037 OKP Ed25519 JWK Set exposed at `/.well-known/jwks.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JwkSet {
    pub keys: Vec<Ed25519Jwk>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ed25519Jwk {
    pub kty: String,
    pub crv: String,
    pub alg: String,
    #[serde(rename = "use")]
    pub key_use: String,
    pub kid: String,
    pub x: String,
}
