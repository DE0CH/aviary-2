use serde::{Deserialize, Serialize};

/// Per-route authentication mode enforced by the Egress & Policy Gateway.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteAuthMode {
    /// Gateway injects secrets the sandbox never sees.
    GatewayInjected,
    /// Gateway verifies sandbox identity & policy, while caller supplies upstream auth.
    CallerPassthrough,
}

/// Declarative virtual service route configuration (deployment-supplied; zero org logic in core).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VirtualServiceConfig {
    /// Virtual service name exposed inside sandboxes as `/v1/services/<name>/*`.
    pub name: String,
    /// Upstream base URL (e.g. `https://api.anthropic.com` or `http://aviary-server:8080`).
    pub upstream_base_url: String,
    /// Allowed HTTP methods (e.g. `["GET", "POST"]`).
    pub allowed_methods: Vec<String>,
    /// Allowed path prefixes (e.g. `["/v1/messages"]` or `["/internal/v1/"]`).
    pub allowed_path_prefixes: Vec<String>,
    /// Authentication handling mode.
    pub auth_mode: RouteAuthMode,
    /// Header name to inject when `auth_mode == GatewayInjected` (e.g. `x-api-key` or `authorization`).
    #[serde(default)]
    pub inject_header_name: Option<String>,
    /// Optional prefix for injected header value (e.g. `"Bearer "`).
    #[serde(default)]
    pub inject_header_prefix: Option<String>,
    /// Name of the environment variable holding the secret value on the Gateway host.
    #[serde(default)]
    pub secret_env_var: Option<String>,
    /// Whether to stamp verified `X-Aviary-*` identity headers onto upstream calls.
    #[serde(default)]
    pub stamp_aviary_identity: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GatewayPolicyConfig {
    pub services: Vec<VirtualServiceConfig>,
    /// Allowlisted `host` patterns for authenticated HTTP CONNECT tunneling (e.g. `*.googleapis.com`).
    #[serde(default)]
    pub allowed_connect_hosts: Vec<String>,
}
