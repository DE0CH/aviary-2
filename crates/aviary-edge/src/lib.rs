use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use aviary_contracts::{
    ErrorEnvelope, FailureCategory, HEADER_CORRELATION_ID, HEADER_EDGE_AUTH, HEADER_INTERNAL_AUTH,
    HEADER_USER_AVATAR, HEADER_USER_ID, HEADER_USER_LOGIN, UserProfile, WarmHintRequest,
    is_untrusted_platform_header,
};
use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::header::{COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{any, get, post};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use tokio::sync::RwLock;
use tower_http::services::{ServeDir, ServeFile};
use tracing::{info, warn};
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

const SESSION_COOKIE_NAME: &str = "aviary_session";

#[derive(Debug, Clone)]
pub struct EdgeConfig {
    pub server_base_url: String,
    pub orchestrator_base_url: String,
    pub edge_auth_secret: String,
    pub internal_auth_secret: String,
    pub session_signing_secret: String,
    pub public_base_url: String,
    pub github_client_id: Option<String>,
    pub github_client_secret: Option<String>,
    pub allowed_github_logins: HashSet<String>,
    pub static_dir: Option<PathBuf>,
    pub cookie_secure: bool,
    /// Optional dev-only synthetic user (NEVER set in production).
    pub dev_user: Option<UserProfile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SessionPayload {
    id: String,
    login: String,
    avatar_url: Option<String>,
    exp: i64,
}

#[derive(Clone)]
struct CachedBootstrap {
    body: bytes::Bytes,
    fetched_at: Instant,
}

#[derive(Clone)]
pub struct EdgeState {
    config: Arc<EdgeConfig>,
    client: reqwest::Client,
    bootstrap_cache: Arc<RwLock<HashMap<String, CachedBootstrap>>>,
}

impl EdgeState {
    pub fn new(config: EdgeConfig) -> anyhow::Result<Self> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .user_agent("aviary-2-edge/0.1")
            .build()?;
        Ok(Self {
            config: Arc::new(config),
            client,
            bootstrap_cache: Arc::new(RwLock::new(HashMap::new())),
        })
    }

    fn sign_session(&self, user: &UserProfile) -> anyhow::Result<String> {
        let payload = SessionPayload {
            id: user.id.clone(),
            login: user.login.clone(),
            avatar_url: user.avatar_url.clone(),
            exp: chrono::Utc::now().timestamp() + 86_400 * 7,
        };
        let encoded = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload)?);
        let mut mac = HmacSha256::new_from_slice(self.config.session_signing_secret.as_bytes())?;
        mac.update(encoded.as_bytes());
        let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
        Ok(format!("{encoded}.{sig}"))
    }

    fn verify_session(&self, raw: &str) -> Option<UserProfile> {
        let (encoded, sig_b64) = raw.split_once('.')?;
        let sig = URL_SAFE_NO_PAD.decode(sig_b64).ok()?;
        let mut mac =
            HmacSha256::new_from_slice(self.config.session_signing_secret.as_bytes()).ok()?;
        mac.update(encoded.as_bytes());
        mac.verify_slice(&sig).ok()?;

        let payload_bytes = URL_SAFE_NO_PAD.decode(encoded).ok()?;
        let payload: SessionPayload = serde_json::from_slice(&payload_bytes).ok()?;
        if payload.exp < chrono::Utc::now().timestamp() {
            return None;
        }
        Some(UserProfile {
            id: payload.id,
            login: payload.login,
            avatar_url: payload.avatar_url,
        })
    }

    fn resolve_user(&self, headers: &HeaderMap) -> Option<UserProfile> {
        if let Some(cookie_hdr) = headers.get(COOKIE).and_then(|v| v.to_str().ok()) {
            for part in cookie_hdr.split(';') {
                let trimmed = part.trim();
                if let Some(val) = trimmed.strip_prefix(&format!("{SESSION_COOKIE_NAME}="))
                    && let Some(user) = self.verify_session(val)
                {
                    return Some(user);
                }
            }
        }
        self.config.dev_user.clone()
    }

    fn fire_warm_hint(&self, user_id: String, conversation_id: Option<Uuid>) {
        let client = self.client.clone();
        let url = format!(
            "{}/internal/v1/warm-hints",
            self.config.orchestrator_base_url.trim_end_matches('/')
        );
        let secret = self.config.internal_auth_secret.clone();
        tokio::spawn(async move {
            let _ = client
                .post(&url)
                .header(HEADER_INTERNAL_AUTH, secret)
                .timeout(Duration::from_secs(2))
                .json(&WarmHintRequest {
                    user_id,
                    conversation_id,
                    harness: None,
                })
                .send()
                .await;
        });
    }
}

pub fn build_router(state: EdgeState) -> Router {
    let static_dir = state.config.static_dir.clone();

    let mut router = Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(healthz))
        .route("/auth/login", get(auth_login))
        .route("/auth/callback", get(auth_callback))
        .route("/auth/logout", post(auth_logout))
        .route("/auth/me", get(auth_me))
        .route("/api/v1/{*rest}", any(proxy_api))
        .with_state(state);

    if let Some(dir) = static_dir {
        let index = dir.join("index.html");
        let serve = ServeDir::new(dir).fallback(ServeFile::new(index));
        router = router.fallback_service(serve);
    }

    router
}

async fn healthz() -> &'static str {
    "ok"
}

#[derive(Serialize)]
struct AuthMeResponse {
    authenticated: bool,
    oauth_configured: bool,
    user: Option<UserProfile>,
}

async fn auth_me(State(state): State<EdgeState>, headers: HeaderMap) -> Response {
    let user = state.resolve_user(&headers);
    axum::Json(AuthMeResponse {
        authenticated: user.is_some(),
        oauth_configured: state.config.github_client_id.is_some(),
        user,
    })
    .into_response()
}

async fn auth_login(State(state): State<EdgeState>) -> Response {
    let Some(client_id) = &state.config.github_client_id else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "GitHub OAuth is not configured on this edge instance",
        )
            .into_response();
    };
    let redirect_uri = format!(
        "{}/auth/callback",
        state.config.public_base_url.trim_end_matches('/')
    );
    let oauth_state = Uuid::new_v4().to_string();
    let url = format!(
        "https://github.com/login/oauth/authorize?client_id={}&redirect_uri={}&scope=read:user&state={}",
        urlencoding::encode(client_id),
        urlencoding::encode(&redirect_uri),
        urlencoding::encode(&oauth_state),
    );
    Redirect::temporary(&url).into_response()
}

#[derive(Deserialize)]
struct OAuthCallbackQuery {
    code: String,
}

#[derive(Deserialize)]
struct GitHubTokenResp {
    access_token: String,
}

#[derive(Deserialize)]
struct GitHubUserResp {
    id: u64,
    login: String,
    avatar_url: Option<String>,
}

async fn auth_callback(
    State(state): State<EdgeState>,
    Query(query): Query<OAuthCallbackQuery>,
) -> Response {
    let (Some(client_id), Some(client_secret)) = (
        &state.config.github_client_id,
        &state.config.github_client_secret,
    ) else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "GitHub OAuth not configured",
        )
            .into_response();
    };

    let token_resp = match state
        .client
        .post("https://github.com/login/oauth/access_token")
        .header("Accept", "application/json")
        .form(&[
            ("client_id", client_id.as_str()),
            ("client_secret", client_secret.as_str()),
            ("code", query.code.as_str()),
        ])
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => match r.json::<GitHubTokenResp>().await {
            Ok(t) => t,
            Err(e) => {
                warn!(error = %e, "failed to parse GitHub OAuth token response");
                return (StatusCode::BAD_GATEWAY, "OAuth token exchange failed").into_response();
            }
        },
        _ => return (StatusCode::BAD_GATEWAY, "OAuth token exchange failed").into_response(),
    };

    let gh_user = match state
        .client
        .get("https://api.github.com/user")
        .header("Accept", "application/vnd.github+json")
        .bearer_auth(&token_resp.access_token)
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => match r.json::<GitHubUserResp>().await {
            Ok(u) => u,
            Err(_) => {
                return (
                    StatusCode::BAD_GATEWAY,
                    "Failed to read GitHub user profile",
                )
                    .into_response();
            }
        },
        _ => return (StatusCode::BAD_GATEWAY, "GitHub user lookup failed").into_response(),
    };

    if !state.config.allowed_github_logins.is_empty()
        && !state
            .config
            .allowed_github_logins
            .contains(&gh_user.login.to_ascii_lowercase())
    {
        warn!(login = %gh_user.login, "rejected non-allowlisted GitHub user");
        return (
            StatusCode::FORBIDDEN,
            "Your GitHub account is not allowlisted for this Aviary 2 deployment",
        )
            .into_response();
    }

    let profile = UserProfile {
        id: format!("github:{}", gh_user.id),
        login: gh_user.login,
        avatar_url: gh_user.avatar_url,
    };

    let Ok(signed) = state.sign_session(&profile) else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "Session signing failed").into_response();
    };

    let secure_flag = if state.config.cookie_secure {
        "; Secure"
    } else {
        ""
    };
    let cookie = format!(
        "{SESSION_COOKIE_NAME}={signed}; Path=/; HttpOnly; SameSite=Lax; Max-Age=604800{secure_flag}"
    );

    info!(user_id = %profile.id, login = %profile.login, "GitHub OAuth login succeeded");

    let mut resp = Redirect::temporary("/").into_response();
    if let Ok(hv) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(SET_COOKIE, hv);
    }
    resp
}

async fn auth_logout() -> Response {
    let mut resp = StatusCode::NO_CONTENT.into_response();
    if let Ok(hv) = HeaderValue::from_str(&format!(
        "{SESSION_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"
    )) {
        resp.headers_mut().insert(SET_COOKIE, hv);
    }
    resp
}

async fn proxy_api(
    State(state): State<EdgeState>,
    Path(rest): Path<String>,
    req: Request,
) -> Response {
    let cid = req
        .headers()
        .get(HEADER_CORRELATION_ID)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    let Some(user) = state.resolve_user(req.headers()) else {
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(ErrorEnvelope::new(
                FailureCategory::PolicyRefusal,
                "unauthenticated",
                "Please sign in with GitHub",
                cid,
                false,
            )),
        )
            .into_response();
    };

    // Lightweight bootstrap read cache (5s TTL)
    if req.method() == Method::GET && rest == "bootstrap" {
        let guard = state.bootstrap_cache.read().await;
        if let Some(entry) = guard.get(&user.id)
            && entry.fetched_at.elapsed() < Duration::from_secs(5)
        {
            return Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "application/json")
                .header("x-aviary-edge-cache", "hit")
                .header(HEADER_CORRELATION_ID, &cid)
                .body(Body::from(entry.body.clone()))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
        }
    }

    // Fire non-blocking warm hint when user opens a conversation
    if req.method() == Method::GET
        && let Some(id_str) = rest.strip_prefix("conversations/")
        && !id_str.contains('/')
        && let Ok(conv_id) = Uuid::parse_str(id_str)
    {
        state.fire_warm_hint(user.id.clone(), Some(conv_id));
    }

    let query = req
        .uri()
        .query()
        .map(|q| format!("?{q}"))
        .unwrap_or_default();
    let upstream_url = format!(
        "{}/api/v1/{}{}",
        state.config.server_base_url.trim_end_matches('/'),
        rest,
        query
    );

    let is_bootstrap_get = req.method() == Method::GET && rest == "bootstrap";
    let method = match reqwest::Method::from_bytes(req.method().as_str().as_bytes()) {
        Ok(m) => m,
        Err(_) => return StatusCode::BAD_REQUEST.into_response(),
    };

    let (parts, body) = req.into_parts();
    let mut upstream_headers = reqwest::header::HeaderMap::new();

    // Strip untrusted client headers (including any spoofed x-aviary-* headers!)
    for (name, value) in &parts.headers {
        let lower = name.as_str().to_ascii_lowercase();
        if is_untrusted_platform_header(&lower)
            || lower == "host"
            || lower == "connection"
            || lower == "cookie"
            || lower == "content-length"
            || lower == "transfer-encoding"
        {
            continue;
        }
        if let (Ok(hn), Ok(hv)) = (
            reqwest::header::HeaderName::from_bytes(name.as_str().as_bytes()),
            reqwest::header::HeaderValue::from_bytes(value.as_bytes()),
        ) {
            upstream_headers.append(hn, hv);
        }
    }

    // Stamp verified user identity & correlation ID
    let stamped = [
        (HEADER_CORRELATION_ID, cid.clone()),
        (HEADER_USER_ID, user.id.clone()),
        (HEADER_USER_LOGIN, user.login.clone()),
        (
            HEADER_USER_AVATAR,
            user.avatar_url.clone().unwrap_or_default(),
        ),
        (HEADER_EDGE_AUTH, state.config.edge_auth_secret.clone()),
    ];
    for (k, v) in stamped {
        if let (Ok(hn), Ok(hv)) = (
            reqwest::header::HeaderName::from_bytes(k.as_bytes()),
            reqwest::header::HeaderValue::from_str(&v),
        ) {
            upstream_headers.insert(hn, hv);
        }
    }

    let body_bytes = match axum::body::to_bytes(body, 32 * 1024 * 1024).await {
        Ok(b) => b,
        Err(_) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
    };

    let mut builder = state
        .client
        .request(method, &upstream_url)
        .headers(upstream_headers);
    if !body_bytes.is_empty() {
        builder = builder.body(body_bytes);
    }

    let upstream_resp = match builder.send().await {
        Ok(r) => r,
        Err(e) => {
            return (
                StatusCode::BAD_GATEWAY,
                axum::Json(ErrorEnvelope::new(
                    FailureCategory::Infrastructure,
                    "conversation_server_unreachable",
                    format!("Conversation server unavailable: {e}"),
                    cid,
                    true,
                )),
            )
                .into_response();
        }
    };

    let status = StatusCode::from_u16(upstream_resp.status().as_u16())
        .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);

    if is_bootstrap_get && status == StatusCode::OK {
        if let Ok(bytes) = upstream_resp.bytes().await {
            {
                let mut guard = state.bootstrap_cache.write().await;
                guard.insert(
                    user.id.clone(),
                    CachedBootstrap {
                        body: bytes.clone(),
                        fetched_at: Instant::now(),
                    },
                );
            }
            return Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "application/json")
                .header("x-aviary-edge-cache", "miss")
                .header(HEADER_CORRELATION_ID, &cid)
                .body(Body::from(bytes))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
        }
        return StatusCode::BAD_GATEWAY.into_response();
    }

    let mut resp_builder = Response::builder().status(status);
    for (name, value) in upstream_resp.headers() {
        let lower = name.as_str().to_ascii_lowercase();
        if lower == "transfer-encoding" || lower == "connection" {
            continue;
        }
        if let (Ok(hn), Ok(hv)) = (
            HeaderName::from_bytes(name.as_str().as_bytes()),
            HeaderValue::from_bytes(value.as_bytes()),
        ) {
            resp_builder = resp_builder.header(hn, hv);
        }
    }
    resp_builder = resp_builder.header(HEADER_CORRELATION_ID, &cid);

    let stream = upstream_resp.bytes_stream();
    resp_builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}
