//! Strict, fail-fast boundary contracts shared across all five Aviary 2 roles
//! and exported to TypeScript for the Mission Control web UI.
//!
//! Every wire DTO uses `#[serde(deny_unknown_fields)]` so schema drift, typos,
//! or unversioned fields fail loudly at the boundary rather than silently degrading.

pub mod api;
pub mod error;
pub mod gateway;
pub mod harness;
pub mod headers;
pub mod project;
pub mod sandbox;

/// Explicit wire contract version declared by every sandbox at boot and
/// verified at the orchestrator and gateway boundaries.
pub const CONTRACT_VERSION: &str = "1";

pub use api::*;
pub use error::*;
pub use gateway::*;
pub use harness::*;
pub use headers::*;
pub use project::*;
pub use sandbox::*;

#[cfg(test)]
mod contract_tests {
    use super::*;

    #[test]
    fn rejects_unknown_fields_on_create_conversation() {
        let raw = r#"{"title":"hi","harness":"claude_code","unexpected":true}"#;
        let parsed: Result<CreateConversationRequest, _> = serde_json::from_str(raw);
        assert!(parsed.is_err(), "unknown fields must fail fast");
    }

    #[test]
    fn rejects_unknown_event_kind() {
        let raw = r#"{"type":"invented_event","foo":"bar"}"#;
        let parsed: Result<HarnessEventKind, _> = serde_json::from_str(raw);
        assert!(parsed.is_err(), "unknown event kinds must fail fast");
    }

    #[test]
    fn rejects_unknown_sandbox_state() {
        let raw = r#""freezing""#;
        let parsed: Result<SandboxState, _> = serde_json::from_str(raw);
        assert!(
            parsed.is_err(),
            "internal optimizations like freezing must never leak into external lifecycle"
        );
    }

    #[test]
    fn identity_header_stripping_covers_all_platform_headers() {
        assert!(is_untrusted_platform_header("x-aviary-user-id"));
        assert!(is_untrusted_platform_header("X-Aviary-Sandbox-Id"));
        assert!(is_untrusted_platform_header("X-Aviary-Lease-Epoch"));
        assert!(is_untrusted_platform_header("X-Aviary-Edge-Auth"));
        assert!(!is_untrusted_platform_header("content-type"));
        assert!(!is_untrusted_platform_header("authorization"));
    }
}
