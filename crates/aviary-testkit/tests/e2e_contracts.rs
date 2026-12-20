#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use aviary_contracts::{
    AnswerPromptRequest, CONTRACT_VERSION, ConversationDetail, ConversationSummary,
    CreateConversationRequest, CreateProjectRequest, EffortLevel, ForkConversationRequest,
    GatewayPolicyConfig, HarnessEventKind, HarnessKind, IngestEventItem, IngestEventsRequest,
    InteractionMode, Project, RouteAuthMode, SandboxBootHandshake, SandboxState, SearchResponse,
    SendMessageRequest, TurnRangeDiffResponse, UserProfile, VirtualServiceConfig,
};
use aviary_edge::{EdgeConfig, EdgeState};
use aviary_gateway::{GatewayConfig, GatewayState};
use aviary_orchestrator::compute::{ComputeBackend, ComputeHandle, LaunchSpec};
use aviary_orchestrator::identity::SandboxSigner;
use aviary_orchestrator::state_store::LocalDirStateStore;
use aviary_orchestrator::{OrchestratorConfig, OrchestratorState};
use aviary_server::store::InMemoryConversationStore;
use aviary_server::{ServerConfig, ServerState};
use aviary_supervisor::{SupervisorConfig, run_supervisor};
use tokio::net::TcpListener;
use uuid::Uuid;

struct InProcessSupervisorBackend;

#[async_trait]
impl ComputeBackend for InProcessSupervisorBackend {
    async fn launch(&self, spec: LaunchSpec) -> anyhow::Result<ComputeHandle> {
        let base = std::env::temp_dir().join(format!("aviary-test-sbx-{}", spec.sandbox_id));
        let cfg = SupervisorConfig {
            sandbox_id: spec.sandbox_id,
            conversation_id: spec.conversation_id,
            lease_epoch: spec.lease_epoch,
            harness: spec.harness,
            model: spec.model,
            project_repo_url: spec.project_repo_url,
            project_branch: spec.project_branch,
            sandbox_token: spec.sandbox_token,
            gateway_base_url: spec.gateway_base_url,
            contract_version: spec.contract_version,
            workspace_dir: base.join("workspace"),
            session_state_dir: base.join("session"),
            bind_addr: "127.0.0.1:0".parse()?,
            advertise_control_url: None,
        };
        tokio::spawn(async move {
            let _ = run_supervisor(cfg).await;
        });
        Ok(ComputeHandle {
            provider_id: format!("inproc-{}", spec.sandbox_id),
            detail: "In-process test supervisor launched".to_string(),
        })
    }

    async fn terminate(&self, _provider_id: &str) -> anyhow::Result<()> {
        Ok(())
    }
}

async fn bind_ephemeral() -> (TcpListener, SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral port");
    let addr = listener.local_addr().expect("local addr");
    (listener, addr)
}

#[tokio::test]
async fn full_five_role_synthetic_e2e_flow() {
    let (edge_l, edge_addr) = bind_ephemeral().await;
    let (srv_l, srv_addr) = bind_ephemeral().await;
    let (orch_l, orch_addr) = bind_ephemeral().await;
    let (gw_l, gw_addr) = bind_ephemeral().await;

    let edge_url = format!("http://{edge_addr}");
    let srv_url = format!("http://{srv_addr}");
    let orch_url = format!("http://{orch_addr}");
    let gw_url = format!("http://{gw_addr}");

    let state_dir = std::env::temp_dir().join(format!("aviary-e2e-state-{}", Uuid::new_v4()));

    // 1. Orchestrator
    let signer = SandboxSigner::generate("https://test-orch.local").expect("signer");
    let orch_state = OrchestratorState::new(
        OrchestratorConfig {
            issuer: "https://test-orch.local".to_string(),
            internal_auth_secret: "int-secret".to_string(),
            gateway_auth_secret: "gw-secret".to_string(),
            server_base_url: srv_url.clone(),
            sandbox_gateway_url: gw_url.clone(),
            token_ttl_secs: 600,
            idle_timeout_secs: 600,
        },
        signer,
        Arc::new(InProcessSupervisorBackend),
        Arc::new(LocalDirStateStore::new(state_dir.clone())),
    )
    .expect("orch state");
    tokio::spawn(async move {
        let _ = axum::serve(orch_l, aviary_orchestrator::build_router(orch_state)).await;
    });

    // 2. Egress & Policy Gateway
    let gw_state = GatewayState::new(GatewayConfig {
        orchestrator_base_url: orch_url.clone(),
        gateway_auth_secret: "gw-secret".to_string(),
        internal_auth_secret: "int-secret".to_string(),
        jwks_cache_ttl: Duration::from_secs(60),
        liveness_cache_ttl: Duration::from_secs(15),
        policy: GatewayPolicyConfig {
            allowed_connect_hosts: vec![],
            services: vec![
                VirtualServiceConfig {
                    name: "conversation-server".to_string(),
                    upstream_base_url: srv_url.clone(),
                    allowed_methods: vec!["POST".to_string()],
                    allowed_path_prefixes: vec!["/internal/v1/conversations/".to_string()],
                    auth_mode: RouteAuthMode::GatewayInjected,
                    inject_header_name: None,
                    inject_header_prefix: None,
                    secret_env_var: None,
                    stamp_aviary_identity: true,
                },
                VirtualServiceConfig {
                    name: "orchestrator".to_string(),
                    upstream_base_url: orch_url.clone(),
                    allowed_methods: vec!["GET".to_string(), "POST".to_string(), "PUT".to_string()],
                    allowed_path_prefixes: vec![
                        "/internal/v1/sandboxes/".to_string(),
                        "/internal/v1/state/".to_string(),
                    ],
                    auth_mode: RouteAuthMode::GatewayInjected,
                    inject_header_name: None,
                    inject_header_prefix: None,
                    secret_env_var: None,
                    stamp_aviary_identity: true,
                },
            ],
        },
        secret_overrides: HashMap::new(),
    })
    .expect("gw state");
    tokio::spawn(async move {
        let _ = axum::serve(gw_l, aviary_gateway::build_router(gw_state)).await;
    });

    // 3. Conversation Server
    let srv_state = ServerState::new(
        ServerConfig {
            deployment_name: "Aviary 2 Test".to_string(),
            orchestrator_base_url: orch_url.clone(),
            edge_auth_secret: "edge-secret".to_string(),
            gateway_auth_secret: "gw-secret".to_string(),
            internal_auth_secret: "int-secret".to_string(),
            harnesses: ServerConfig::default_harnesses(),
            org_instructions: vec![],
        },
        Arc::new(InMemoryConversationStore::new()),
    )
    .expect("srv state");
    tokio::spawn(async move {
        let _ = axum::serve(srv_l, aviary_server::build_router(srv_state)).await;
    });

    // 4. Thin Client Edge
    let edge_state = EdgeState::new(EdgeConfig {
        server_base_url: srv_url.clone(),
        orchestrator_base_url: orch_url.clone(),
        edge_auth_secret: "edge-secret".to_string(),
        internal_auth_secret: "int-secret".to_string(),
        session_signing_secret: "sess-secret".to_string(),
        public_base_url: edge_url.clone(),
        github_client_id: None,
        github_client_secret: None,
        allowed_github_logins: HashSet::new(),
        static_dir: None,
        cookie_secure: false,
        dev_user: Some(UserProfile {
            id: "github:1".to_string(),
            login: "DE0CH".to_string(),
            avatar_url: None,
        }),
    })
    .expect("edge state");
    tokio::spawn(async move {
        let _ = axum::serve(edge_l, aviary_edge::build_router(edge_state)).await;
    });

    let client = reqwest::Client::new();

    // Verify Client Edge bootstrap cache & pass-through
    let boot = client
        .get(format!("{edge_url}/api/v1/bootstrap"))
        .send()
        .await
        .expect("bootstrap");
    assert!(boot.status().is_success());

    // Create a T3-style Project first
    let project: Project = client
        .post(format!("{edge_url}/api/v1/projects"))
        .json(&CreateProjectRequest {
            name: "aviary-2".to_string(),
            repo_url: None,
            default_branch: Some("main".to_string()),
            scripts: vec![],
            default_model_selection: None,
        })
        .send()
        .await
        .expect("create project")
        .json()
        .await
        .expect("parse project");
    assert_eq!(project.name, "aviary-2");

    // Create conversation with Synthetic harness, linked to project, with effort & interaction_mode
    let created: ConversationSummary = client
        .post(format!("{edge_url}/api/v1/conversations"))
        .json(&CreateConversationRequest {
            project_id: Some(project.id),
            title: Some("Deploy Talos cluster".to_string()),
            harness: HarnessKind::Synthetic,
            model: None,
            effort: Some(EffortLevel::High),
            interaction_mode: Some(InteractionMode::Auto),
            initial_message: Some("Build and ask approval before applying".to_string()),
        })
        .send()
        .await
        .expect("create conv")
        .json()
        .await
        .expect("parse conv");
    assert_eq!(created.project_id, Some(project.id));
    assert_eq!(created.effort, Some(EffortLevel::High));
    assert_eq!(created.interaction_mode, Some(InteractionMode::Auto));
    assert_eq!(created.turn_count, 1);

    // Wait for async sandbox boot -> Ready -> TurnComplete + CheckpointCreated + Artifact + PendingPrompt
    let mut detail: Option<ConversationDetail> = None;
    for _ in 0..40 {
        let d: ConversationDetail = client
            .get(format!("{edge_url}/api/v1/conversations/{}", created.id))
            .send()
            .await
            .expect("get detail")
            .json()
            .await
            .expect("parse detail");
        let has_complete = d
            .events
            .iter()
            .any(|e| matches!(e.kind, HarnessEventKind::TurnComplete { .. }));
        let has_checkpoint = !d.checkpoints.is_empty();
        if has_complete && has_checkpoint {
            detail = Some(d);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let detail = detail.expect("sandbox did not finish synthetic turn + checkpoint in time");
    assert_eq!(detail.summary.sandbox_state, SandboxState::Ready);
    assert!(
        !detail.files.is_empty(),
        "artifact NOTES.md should be persisted"
    );
    assert_eq!(
        detail.pending_prompts.len(),
        1,
        "approval prompt should be persisted"
    );
    assert_eq!(
        detail.checkpoints.len(),
        1,
        "per-turn git checkpoint diff should be persisted"
    );
    assert_eq!(detail.checkpoints[0].turn_index, 1);
    assert!(detail.checkpoints[0].files_changed >= 1);
    assert!(detail.checkpoints[0].diff.contains("NOTES.md"));

    // Verify turn-range diff endpoint
    let diff_resp: TurnRangeDiffResponse = client
        .get(format!(
            "{edge_url}/api/v1/conversations/{}/diff?from=0&to=1",
            created.id
        ))
        .send()
        .await
        .expect("get diff")
        .json()
        .await
        .expect("parse diff");
    assert_eq!(diff_resp.from_turn, 0);
    assert_eq!(diff_resp.to_turn, 1);
    assert!(diff_resp.diff.contains("NOTES.md"));

    // Answer the pending approval prompt
    let prompt_id = detail.pending_prompts[0].id;
    let ans_resp = client
        .post(format!(
            "{edge_url}/api/v1/conversations/{}/prompts/{prompt_id}/answer",
            created.id
        ))
        .json(&AnswerPromptRequest {
            answer: serde_json::json!({"approved": true}),
        })
        .send()
        .await
        .expect("answer prompt");
    assert!(ans_resp.status().is_success());

    // Verify full-text search finds the conversation
    let search: SearchResponse = client
        .get(format!("{edge_url}/api/v1/search?q=Talos"))
        .send()
        .await
        .expect("search")
        .json()
        .await
        .expect("parse search");
    assert!(!search.hits.is_empty());

    // Verify switching harness works by forking into a new conversation
    let forked: ConversationSummary = client
        .post(format!(
            "{edge_url}/api/v1/conversations/{}/fork",
            created.id
        ))
        .json(&ForkConversationRequest {
            target_harness: HarnessKind::Antigravity,
            target_model: None,
            effort: None,
            interaction_mode: None,
            title: None,
            initial_message: None,
        })
        .send()
        .await
        .expect("fork")
        .json()
        .await
        .expect("parse fork");
    assert_eq!(forked.harness, HarnessKind::Antigravity);
    assert_eq!(forked.forked_from_conversation_id, Some(created.id));

    // Verify externalized state snapshot was persisted in StateStore
    let expected_archive = state_dir.join(format!("{}.tar.gz", created.id));
    let mut synced = false;
    for _ in 0..20 {
        if expected_archive.exists() {
            synced = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(synced, "continuous externalized state archive should exist");

    // Verify follow-up message on ready sandbox works
    let msg_resp = client
        .post(format!(
            "{edge_url}/api/v1/conversations/{}/messages",
            created.id
        ))
        .json(&SendMessageRequest {
            text: "Follow up message".to_string(),
            attachments: vec![],
            effort: Some(EffortLevel::Medium),
            interaction_mode: Some(InteractionMode::Plan),
        })
        .send()
        .await
        .expect("send follow-up");
    assert_eq!(msg_resp.status(), reqwest::StatusCode::ACCEPTED);
}

#[tokio::test]
async fn gateway_policy_fencing_and_contract_version_enforcement() {
    let (srv_l, srv_addr) = bind_ephemeral().await;
    let (orch_l, orch_addr) = bind_ephemeral().await;
    let (gw_l, gw_addr) = bind_ephemeral().await;

    let srv_url = format!("http://{srv_addr}");
    let orch_url = format!("http://{orch_addr}");
    let gw_url = format!("http://{gw_addr}");

    let signer = SandboxSigner::generate("https://test-orch.local").expect("signer");
    let conv_id = Uuid::new_v4();
    let stale_sbx = Uuid::new_v4();
    let stale_token = signer
        .mint_sandbox_token(stale_sbx, conv_id, "github:1", 1, CONTRACT_VERSION, 600)
        .expect("stale token");
    let bad_ver_sbx = Uuid::new_v4();
    let bad_ver_token = signer
        .mint_sandbox_token(bad_ver_sbx, conv_id, "github:1", 2, "999", 600)
        .expect("bad ver token");

    let orch_state = OrchestratorState::new(
        OrchestratorConfig {
            issuer: "https://test-orch.local".to_string(),
            internal_auth_secret: "int-secret".to_string(),
            gateway_auth_secret: "gw-secret".to_string(),
            server_base_url: srv_url.clone(),
            sandbox_gateway_url: gw_url.clone(),
            token_ttl_secs: 600,
            idle_timeout_secs: 600,
        },
        signer,
        Arc::new(InProcessSupervisorBackend),
        Arc::new(LocalDirStateStore::new(std::env::temp_dir())),
    )
    .expect("orch state");
    tokio::spawn(async move {
        let _ = axum::serve(orch_l, aviary_orchestrator::build_router(orch_state)).await;
    });

    let gw_state = GatewayState::new(GatewayConfig {
        orchestrator_base_url: orch_url.clone(),
        gateway_auth_secret: "gw-secret".to_string(),
        internal_auth_secret: "int-secret".to_string(),
        jwks_cache_ttl: Duration::from_secs(60),
        liveness_cache_ttl: Duration::from_secs(15),
        policy: GatewayPolicyConfig {
            allowed_connect_hosts: vec![],
            services: vec![
                VirtualServiceConfig {
                    name: "conversation-server".to_string(),
                    upstream_base_url: srv_url.clone(),
                    allowed_methods: vec!["POST".to_string()],
                    allowed_path_prefixes: vec!["/internal/v1/conversations/".to_string()],
                    auth_mode: RouteAuthMode::GatewayInjected,
                    inject_header_name: None,
                    inject_header_prefix: None,
                    secret_env_var: None,
                    stamp_aviary_identity: true,
                },
                VirtualServiceConfig {
                    name: "orchestrator".to_string(),
                    upstream_base_url: orch_url.clone(),
                    allowed_methods: vec!["POST".to_string()],
                    allowed_path_prefixes: vec!["/internal/v1/sandboxes/".to_string()],
                    auth_mode: RouteAuthMode::GatewayInjected,
                    inject_header_name: None,
                    inject_header_prefix: None,
                    secret_env_var: None,
                    stamp_aviary_identity: true,
                },
            ],
        },
        secret_overrides: HashMap::new(),
    })
    .expect("gw state");
    tokio::spawn(async move {
        let _ = axum::serve(gw_l, aviary_gateway::build_router(gw_state)).await;
    });

    let store = Arc::new(InMemoryConversationStore::new());
    let srv_state = ServerState::new(
        ServerConfig {
            deployment_name: "Aviary 2 Test".to_string(),
            orchestrator_base_url: orch_url.clone(),
            edge_auth_secret: "edge-secret".to_string(),
            gateway_auth_secret: "gw-secret".to_string(),
            internal_auth_secret: "int-secret".to_string(),
            harnesses: ServerConfig::default_harnesses(),
            org_instructions: vec![],
        },
        store,
    )
    .expect("srv state");
    tokio::spawn(async move {
        let _ = axum::serve(srv_l, aviary_server::build_router(srv_state)).await;
    });

    let client = reqwest::Client::new();

    // 1. Unauthenticated request to gateway -> 401
    let r = client
        .post(format!(
            "{gw_url}/v1/services/conversation-server/internal/v1/conversations/{conv_id}/events"
        ))
        .send()
        .await
        .expect("unauth");
    assert_eq!(r.status(), reqwest::StatusCode::UNAUTHORIZED);

    // 2. Unallowlisted service -> 403 (note: sandbox not in orchestrator -> inactive 403 too)
    let r = client
        .get(format!("{gw_url}/v1/services/public-internet/anything"))
        .bearer_auth(&stale_token)
        .send()
        .await
        .expect("blocked svc");
    assert_eq!(r.status(), reqwest::StatusCode::FORBIDDEN);

    // 3. Direct call to Conversation Server event ingest bypassing Gateway -> 401
    let r = client
        .post(format!(
            "{srv_url}/internal/v1/conversations/{conv_id}/events"
        ))
        .header("x-aviary-sandbox-id", stale_sbx.to_string())
        .header("x-aviary-conversation-id", conv_id.to_string())
        .header("x-aviary-lease-epoch", "1")
        .json(&IngestEventsRequest {
            lease_epoch: 1,
            events: vec![IngestEventItem {
                id: Uuid::new_v4(),
                correlation_id: "c1".to_string(),
                turn_index: 1,
                kind: HarnessEventKind::TextDelta {
                    text: "spoofed".to_string(),
                },
            }],
        })
        .send()
        .await
        .expect("direct bypass");
    assert_eq!(r.status(), reqwest::StatusCode::UNAUTHORIZED);

    // 4. Incompatible contract_version at Orchestrator handshake -> 409 Conflict
    let r = client
        .post(format!(
            "{orch_url}/internal/v1/sandboxes/{bad_ver_sbx}/handshake"
        ))
        .header("x-aviary-gateway-auth", "gw-secret")
        .header("x-aviary-sandbox-id", bad_ver_sbx.to_string())
        .header("x-aviary-conversation-id", conv_id.to_string())
        .header("x-aviary-lease-epoch", "2")
        .json(&SandboxBootHandshake {
            sandbox_id: bad_ver_sbx,
            contract_version: "999".to_string(),
            control_url: "http://127.0.0.1:9999/control".to_string(),
            boot_ms: 100,
        })
        .send()
        .await
        .expect("bad contract version");
    assert_eq!(r.status(), reqwest::StatusCode::CONFLICT);
    let _ = bad_ver_token;
}
