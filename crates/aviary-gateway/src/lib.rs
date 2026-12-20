pub mod connect_proxy;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use aviary_contracts::{
    ErrorEnvelope, FailureCategory, GatewayPolicyConfig, HEADER_CONTRACT_VERSION,
    HEADER_CONVERSATION_ID, HEADER_CORRELATION_ID, HEADER_GATEWAY_AUTH, HEADER_LEASE_EPOCH,
    HEADER_SANDBOX_ID, HEADER_USER_ID, JwkSet, RouteAuthMode, SandboxIdentityClaims,
    SandboxLivenessResponse, VirtualServiceConfig, is_untrusted_platform_header,
};
use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, post};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use tokio::sync::RwLock;
use tracing::{info, warn};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct GatewayConfig {
    pub orchestrator_base_url: String,
    pub gateway_auth_secret: String,
    pub internal_auth_secret: String,
    pub jwks_cache_ttl: Duration,
    pub liveness_cache_ttl: Duration,
    pub policy: GatewayPolicyConfig,
    /// Optional explicit secret overrides (falls back to process env vars).
    pub secret_overrides: HashMap<String, String>,
}

#[derive(Clone)]
struct CachedJwks {
    keys: HashMap<String, DecodingKey>,
    fetched_at: Instant,
}

#[derive(Clone)]
struct CachedLiveness {
    active: bool,
    checked_at: Instant,
}

#[derive(Clone)]
pub struct GatewayState {
    config: Arc<GatewayConfig>,
    services: Arc<HashMap<String, VirtualServiceConfig>>,
    client: reqwest::Client,
    jwks_cache: Arc<RwLock<Option<CachedJwks>>>,
    liveness_cache: Arc<RwLock<HashMap<Uuid, CachedLiveness>>>,
}

impl GatewayState {
    pub fn new(config: GatewayConfig) -> anyhow::Result<Self> {
        let mut services = HashMap::new();
        for svc in &config.policy.services {
            services.insert(svc.name.clone(), svc.clone());
        }
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .build()?;

        Ok(Self {
            config: Arc::new(config),
            services: Arc::new(services),
            client,
            jwks_cache: Arc::new(RwLock::new(None)),
            liveness_cache: Arc::new(RwLock::new(HashMap::new())),
        })
    }

    async fn get_decoding_key(&self, kid: &str) -> Result<DecodingKey, String> {
        {
            let guard = self.jwks_cache.read().await;
            if let Some(cache) = guard.as_ref()
                && cache.fetched_at.elapsed() < self.config.jwks_cache_ttl
                && let Some(key) = cache.keys.get(kid)
            {
                return Ok(key.clone());
            }
        }

        // Refresh JWKS from Orchestrator discovery endpoint
        let url = format!(
            "{}/.well-known/jwks.json",
            self.config.orchestrator_base_url.trim_end_matches('/')
        );
        let resp = self
            .client
            .get(&url)
            .timeout(Duration::from_secs(3))
            .send()
            .await
            .map_err(|e| format!("failed to fetch JWKS from orchestrator: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("orchestrator JWKS returned {}", resp.status()));
        }

        let jwks: JwkSet = resp
            .json()
            .await
            .map_err(|e| format!("invalid JWKS payload: {e}"))?;

        let mut map = HashMap::new();
        for jwk in jwks.keys {
            if jwk.kty == "OKP" && jwk.crv == "Ed25519" {
                let dk = DecodingKey::from_ed_components(&jwk.x)
                    .map_err(|e| format!("invalid Ed25519 JWK component: {e}"))?;
                map.insert(jwk.kid, dk);
            }
        }

        let result = map
            .get(kid)
            .cloned()
            .ok_or_else(|| format!("unknown signing key id '{kid}'"));

        let mut guard = self.jwks_cache.write().await;
        *guard = Some(CachedJwks {
            keys: map,
            fetched_at: Instant::now(),
        });

        result
    }

    pub(crate) fn allowed_connect_hosts(&self) -> &[String] {
        &self.config.policy.allowed_connect_hosts
    }

    pub(crate) async fn verify_sandbox_token(
        &self,
        token: &str,
    ) -> Result<SandboxIdentityClaims, String> {
        let header = decode_header(token).map_err(|e| format!("invalid JWT header: {e}"))?;
        if header.alg != Algorithm::EdDSA {
            return Err(format!("unsupported JWT algorithm {:?}", header.alg));
        }
        let kid = header
            .kid
            .ok_or_else(|| "JWT missing required 'kid' header".to_string())?;

        let decoding_key = self.get_decoding_key(&kid).await?;

        let mut validation = Validation::new(Algorithm::EdDSA);
        validation.set_audience(&["aviary-gateway"]);
        validation.validate_exp = true;

        let token_data = decode::<SandboxIdentityClaims>(token, &decoding_key, &validation)
            .map_err(|e| format!("JWT verification failed: {e}"))?;

        Ok(token_data.claims)
    }

    /// Checks sandbox liveness with caching and graceful degradation if the
    /// orchestrator is momentarily unreachable (so active turns do not break).
    pub(crate) async fn check_liveness(&self, sandbox_id: Uuid) -> Result<bool, String> {
        {
            let guard = self.liveness_cache.read().await;
            if let Some(entry) = guard.get(&sandbox_id)
                && entry.checked_at.elapsed() < self.config.liveness_cache_ttl
            {
                return Ok(entry.active);
            }
        }

        let url = format!(
            "{}/internal/v1/sandboxes/{}/liveness",
            self.config.orchestrator_base_url.trim_end_matches('/'),
            sandbox_id
        );
        let req = self
            .client
            .get(&url)
            .header(
                aviary_contracts::HEADER_INTERNAL_AUTH,
                &self.config.internal_auth_secret,
            )
            .timeout(Duration::from_secs(2));

        match req.send().await {
            Ok(resp) if resp.status().is_success() => {
                match resp.json::<SandboxLivenessResponse>().await {
                    Ok(body) => {
                        let mut guard = self.liveness_cache.write().await;
                        guard.insert(
                            sandbox_id,
                            CachedLiveness {
                                active: body.active,
                                checked_at: Instant::now(),
                            },
                        );
                        Ok(body.active)
                    }
                    Err(e) => {
                        warn!(%sandbox_id, error = %e, "invalid liveness response; degrading gracefully");
                        Ok(self.fallback_liveness(sandbox_id).await)
                    }
                }
            }
            Ok(resp) if resp.status() == StatusCode::NOT_FOUND => {
                let mut guard = self.liveness_cache.write().await;
                guard.insert(
                    sandbox_id,
                    CachedLiveness {
                        active: false,
                        checked_at: Instant::now(),
                    },
                );
                Ok(false)
            }
            Ok(resp) => {
                warn!(%sandbox_id, status = %resp.status(), "orchestrator liveness degraded; honoring cached/JWT state");
                Ok(self.fallback_liveness(sandbox_id).await)
            }
            Err(e) => {
                warn!(%sandbox_id, error = %e, "orchestrator unreachable for liveness; degrading gracefully");
                Ok(self.fallback_liveness(sandbox_id).await)
            }
        }
    }

    async fn fallback_liveness(&self, sandbox_id: Uuid) -> bool {
        let guard = self.liveness_cache.read().await;
        match guard.get(&sandbox_id) {
            Some(cached) => cached.active,
            None => true, // Unexpired signed Ed25519 JWT stands in while orchestrator is unreachable
        }
    }

    fn resolve_secret(&self, env_var: &str) -> Option<String> {
        if let Some(v) = self.config.secret_overrides.get(env_var) {
            return Some(v.clone());
        }
        std::env::var(env_var).ok()
    }
}

pub fn build_router(state: GatewayState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(healthz))
        .route("/internal/v1/wg/peers", post(register_wg_peer))
        .route("/internal/v1/wg/peers/{pubkey}", delete(remove_wg_peer))
        .route("/internal/v1/wg/control", post(relay_wg_control))
        .route("/v1/services/{service}", any(proxy_service_root))
        .route("/v1/services/{service}/{*rest}", any(proxy_service_path))
        .with_state(state)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterWgPeerRequest {
    public_key: String,
    allowed_ip: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RelayWgControlRequest {
    target_url: String,
    payload: serde_json::Value,
}

fn check_internal_auth(state: &GatewayState, headers: &HeaderMap) -> bool {
    headers
        .get(aviary_contracts::HEADER_INTERNAL_AUTH)
        .and_then(|v| v.to_str().ok())
        == Some(state.config.internal_auth_secret.as_str())
}

async fn register_wg_peer(
    State(state): State<GatewayState>,
    headers: HeaderMap,
    axum::Json(req): axum::Json<RegisterWgPeerRequest>,
) -> Response {
    if !check_internal_auth(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let allowed = format!("{}/32", req.allowed_ip.trim_end_matches("/32"));
    let out = tokio::process::Command::new("wg")
        .args([
            "set",
            "wg0",
            "peer",
            &req.public_key,
            "allowed-ips",
            &allowed,
        ])
        .output()
        .await;
    match out {
        Ok(o) if o.status.success() => {
            info!(allowed_ip = %allowed, "registered ephemeral WireGuard sandbox peer");
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(o) => {
            let stderr = String::from_utf8_lossy(&o.stderr);
            warn!(%stderr, "wg set peer failed");
            (StatusCode::INTERNAL_SERVER_ERROR, stderr.to_string()).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn remove_wg_peer(
    State(state): State<GatewayState>,
    headers: HeaderMap,
    Path(pubkey): Path<String>,
) -> Response {
    if !check_internal_auth(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let _ = tokio::process::Command::new("wg")
        .args(["set", "wg0", "peer", &pubkey, "remove"])
        .output()
        .await;
    StatusCode::NO_CONTENT.into_response()
}

async fn relay_wg_control(
    State(state): State<GatewayState>,
    headers: HeaderMap,
    axum::Json(req): axum::Json<RelayWgControlRequest>,
) -> Response {
    if !check_internal_auth(&state, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    // Strictly restrict relay to our WireGuard sandbox subnet (10.200.0.0/16)
    if !req.target_url.starts_with("http://10.200.") {
        return (
            StatusCode::FORBIDDEN,
            "control relay target must be within WireGuard subnet 10.200.0.0/16",
        )
            .into_response();
    }
    let cid = headers
        .get(HEADER_CORRELATION_ID)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    match state
        .client
        .post(&req.target_url)
        .header(HEADER_CORRELATION_ID, cid)
        .json(&req.payload)
        .timeout(Duration::from_secs(15))
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => StatusCode::ACCEPTED.into_response(),
        Ok(r) => (
            StatusCode::BAD_GATEWAY,
            format!("sandbox supervisor returned HTTP {}", r.status()),
        )
            .into_response(),
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            format!("sandbox supervisor unreachable over WireGuard: {e}"),
        )
            .into_response(),
    }
}

async fn healthz() -> &'static str {
    "ok"
}

async fn proxy_service_root(
    State(state): State<GatewayState>,
    Path(service): Path<String>,
    req: Request,
) -> Response {
    handle_proxy(state, service, String::new(), req).await
}

async fn proxy_service_path(
    State(state): State<GatewayState>,
    Path((service, rest)): Path<(String, String)>,
    req: Request,
) -> Response {
    handle_proxy(state, service, rest, req).await
}

fn json_error(
    status: StatusCode,
    category: FailureCategory,
    code: &str,
    message: impl Into<String>,
    correlation_id: &str,
    retryable: bool,
) -> Response {
    let env = ErrorEnvelope::new(category, code, message, correlation_id, retryable);
    (status, axum::Json(env)).into_response()
}

fn extract_sandbox_token(headers: &HeaderMap) -> Option<String> {
    // Allow explicit `x-sandbox-token` (useful for caller_passthrough routes where
    // the sandbox uses `Authorization` for its own upstream credentials).
    if let Some(v) = headers.get("x-sandbox-token").and_then(|h| h.to_str().ok()) {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    if let Some(v) = headers.get("authorization").and_then(|h| h.to_str().ok())
        && let Some(stripped) = v.strip_prefix("Bearer ")
    {
        return Some(stripped.trim().to_string());
    }
    None
}

async fn handle_proxy(
    state: GatewayState,
    service_name: String,
    rest_path: String,
    req: Request,
) -> Response {
    let correlation_id = req
        .headers()
        .get(HEADER_CORRELATION_ID)
        .and_then(|h| h.to_str().ok())
        .map(str::to_string)
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    // 1. Verify sandbox identity JWT
    let Some(token) = extract_sandbox_token(req.headers()) else {
        return json_error(
            StatusCode::UNAUTHORIZED,
            FailureCategory::PolicyRefusal,
            "missing_sandbox_token",
            "Sandbox identity JWT is required on all gateway requests",
            &correlation_id,
            false,
        );
    };

    let claims = match state.verify_sandbox_token(&token).await {
        Ok(c) => c,
        Err(msg) => {
            return json_error(
                StatusCode::UNAUTHORIZED,
                FailureCategory::PolicyRefusal,
                "invalid_sandbox_token",
                msg,
                &correlation_id,
                false,
            );
        }
    };

    // 2. Check cached sandbox liveness (degrades gracefully on transient orchestrator outage)
    match state.check_liveness(claims.sandbox_id).await {
        Ok(true) => {}
        Ok(false) => {
            return json_error(
                StatusCode::FORBIDDEN,
                FailureCategory::PolicyRefusal,
                "sandbox_inactive",
                "Sandbox lease is no longer active",
                &correlation_id,
                false,
            );
        }
        Err(msg) => {
            return json_error(
                StatusCode::BAD_GATEWAY,
                FailureCategory::Infrastructure,
                "liveness_check_error",
                msg,
                &correlation_id,
                true,
            );
        }
    }

    // 3. Enforce allowlisted virtual service, HTTP method, and path prefix
    let Some(service_cfg) = state.services.get(&service_name) else {
        return json_error(
            StatusCode::FORBIDDEN,
            FailureCategory::PolicyRefusal,
            "service_not_allowlisted",
            format!("Virtual service '{service_name}' is not configured"),
            &correlation_id,
            false,
        );
    };

    let method_str = req.method().as_str().to_uppercase();
    if !service_cfg
        .allowed_methods
        .iter()
        .any(|m| m.eq_ignore_ascii_case(&method_str))
    {
        return json_error(
            StatusCode::FORBIDDEN,
            FailureCategory::PolicyRefusal,
            "method_not_allowed",
            format!("Method {method_str} is not permitted on service '{service_name}'"),
            &correlation_id,
            false,
        );
    }

    let normalized_path = if rest_path.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", rest_path.trim_start_matches('/'))
    };

    if !service_cfg
        .allowed_path_prefixes
        .iter()
        .any(|prefix| normalized_path.starts_with(prefix))
    {
        return json_error(
            StatusCode::FORBIDDEN,
            FailureCategory::PolicyRefusal,
            "path_not_allowed",
            format!("Path '{normalized_path}' is not allowlisted on service '{service_name}'"),
            &correlation_id,
            false,
        );
    }

    // 4. Construct upstream URL preserving query string
    let query = req
        .uri()
        .query()
        .map(|q| format!("?{q}"))
        .unwrap_or_default();
    let upstream_url = format!(
        "{}{}{}",
        service_cfg.upstream_base_url.trim_end_matches('/'),
        normalized_path,
        query
    );

    let reqwest_method = match reqwest::Method::from_bytes(req.method().as_str().as_bytes()) {
        Ok(m) => m,
        Err(_) => {
            return json_error(
                StatusCode::BAD_REQUEST,
                FailureCategory::PolicyRefusal,
                "invalid_method",
                "Unsupported HTTP method",
                &correlation_id,
                false,
            );
        }
    };

    let (parts, body) = req.into_parts();
    let mut upstream_headers = reqwest::header::HeaderMap::new();

    // 5. Strip untrusted platform headers & hop-by-hop headers
    for (name, value) in &parts.headers {
        let lower = name.as_str().to_ascii_lowercase();
        if is_untrusted_platform_header(&lower)
            || lower == "host"
            || lower == "connection"
            || lower == "content-length"
            || lower == "transfer-encoding"
            || lower == "x-sandbox-token"
        {
            continue;
        }
        // In gateway_injected mode, strip sandbox's Authorization, API key headers, & injected secret header
        if service_cfg.auth_mode == RouteAuthMode::GatewayInjected {
            if lower == "authorization" || lower == "x-api-key" || lower == "x-goog-api-key" {
                continue;
            }
            if let Some(inject_hdr) = &service_cfg.inject_header_name
                && lower == inject_hdr.to_ascii_lowercase()
            {
                continue;
            }
        }
        if let (Ok(hn), Ok(hv)) = (
            reqwest::header::HeaderName::from_bytes(name.as_str().as_bytes()),
            reqwest::header::HeaderValue::from_bytes(value.as_bytes()),
        ) {
            upstream_headers.append(hn, hv);
        }
    }

    // 6. Inject upstream credentials when auth_mode == GatewayInjected
    if service_cfg.auth_mode == RouteAuthMode::GatewayInjected
        && let (Some(header_name), Some(secret_var)) =
            (&service_cfg.inject_header_name, &service_cfg.secret_env_var)
    {
        let Some(secret_val) = state.resolve_secret(secret_var) else {
            return json_error(
                StatusCode::BAD_GATEWAY,
                FailureCategory::Infrastructure,
                "missing_upstream_credential",
                format!("Gateway secret '{secret_var}' is not configured"),
                &correlation_id,
                false,
            );
        };
        let prefix = service_cfg.inject_header_prefix.as_deref().unwrap_or("");
        let full_val = format!("{prefix}{secret_val}");
        if let (Ok(hn), Ok(hv)) = (
            reqwest::header::HeaderName::from_bytes(header_name.as_bytes()),
            reqwest::header::HeaderValue::from_str(&full_val),
        ) {
            upstream_headers.insert(hn, hv);
        }
    }

    // 7. Stamp verified Aviary sandbox identity headers when configured
    if let Ok(hv) = reqwest::header::HeaderValue::from_str(&correlation_id) {
        upstream_headers.insert(
            reqwest::header::HeaderName::from_static(HEADER_CORRELATION_ID),
            hv,
        );
    }
    if service_cfg.stamp_aviary_identity {
        let stamps = [
            (HEADER_SANDBOX_ID, claims.sandbox_id.to_string()),
            (HEADER_CONVERSATION_ID, claims.conversation_id.to_string()),
            (HEADER_USER_ID, claims.user_id.clone()),
            (HEADER_LEASE_EPOCH, claims.lease_epoch.to_string()),
            (HEADER_CONTRACT_VERSION, claims.contract_version.clone()),
            (
                HEADER_GATEWAY_AUTH,
                state.config.gateway_auth_secret.clone(),
            ),
        ];
        for (k, v) in stamps {
            if let (Ok(hn), Ok(hv)) = (
                reqwest::header::HeaderName::from_bytes(k.as_bytes()),
                reqwest::header::HeaderValue::from_str(&v),
            ) {
                upstream_headers.insert(hn, hv);
            }
        }
    }

    // Stream request body (or collect bounded body) to upstream
    let body_bytes = match axum::body::to_bytes(body, 64 * 1024 * 1024).await {
        Ok(b) => b,
        Err(e) => {
            return json_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                FailureCategory::PolicyRefusal,
                "request_body_too_large",
                format!("Failed to read request body: {e}"),
                &correlation_id,
                false,
            );
        }
    };

    info!(
        %correlation_id,
        sandbox_id = %claims.sandbox_id,
        service = %service_name,
        method = %parts.method,
        path = %normalized_path,
        "forwarding sandbox egress request"
    );

    let mut builder = state
        .client
        .request(reqwest_method, &upstream_url)
        .headers(upstream_headers);
    if !body_bytes.is_empty() || matches!(parts.method, Method::POST | Method::PUT | Method::PATCH)
    {
        builder = builder.body(body_bytes);
    }

    let upstream_resp = match builder.send().await {
        Ok(r) => r,
        Err(e) => {
            let category = if service_name == "anthropic" || service_name == "antigravity" {
                FailureCategory::ModelProvider
            } else {
                FailureCategory::Infrastructure
            };
            return json_error(
                StatusCode::BAD_GATEWAY,
                category,
                "upstream_unreachable",
                format!("Upstream '{service_name}' request failed: {e}"),
                &correlation_id,
                true,
            );
        }
    };

    let status = StatusCode::from_u16(upstream_resp.status().as_u16())
        .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut response_builder = Response::builder().status(status);
    for (name, value) in upstream_resp.headers() {
        let lower = name.as_str().to_ascii_lowercase();
        if lower == "transfer-encoding" || lower == "connection" {
            continue;
        }
        if let (Ok(hn), Ok(hv)) = (
            HeaderName::from_bytes(name.as_str().as_bytes()),
            HeaderValue::from_bytes(value.as_bytes()),
        ) {
            response_builder = response_builder.header(hn, hv);
        }
    }
    response_builder = response_builder.header(HEADER_CORRELATION_ID, &correlation_id);

    let stream = upstream_resp.bytes_stream();
    response_builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}
