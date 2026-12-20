/// Canonical correlation ID propagated across all 5 Aviary 2 roles.
pub const HEADER_CORRELATION_ID: &str = "x-correlation-id";

/// Verified end-user identity stamped by Client Edge (never trusted from clients).
pub const HEADER_USER_ID: &str = "x-aviary-user-id";
pub const HEADER_USER_LOGIN: &str = "x-aviary-user-login";
pub const HEADER_USER_AVATAR: &str = "x-aviary-user-avatar";
pub const HEADER_EDGE_AUTH: &str = "x-aviary-edge-auth";

/// Verified sandbox identity stamped by Egress & Policy Gateway (never trusted from sandboxes).
pub const HEADER_SANDBOX_ID: &str = "x-aviary-sandbox-id";
pub const HEADER_CONVERSATION_ID: &str = "x-aviary-conversation-id";
pub const HEADER_LEASE_EPOCH: &str = "x-aviary-lease-epoch";
pub const HEADER_CONTRACT_VERSION: &str = "x-aviary-contract-version";
pub const HEADER_GATEWAY_AUTH: &str = "x-aviary-gateway-auth";

/// Internal service-to-service shared token header.
pub const HEADER_INTERNAL_AUTH: &str = "x-aviary-internal-auth";

/// Returns true if a header belongs to the reserved `x-aviary-*` platform identity namespace
/// and MUST be stripped at untrusted boundaries (Client Edge and Egress Gateway).
pub fn is_untrusted_platform_header(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with("x-aviary-")
}
