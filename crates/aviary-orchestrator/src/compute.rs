use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use aviary_contracts::HarnessKind;
use aws_sdk_ec2::types::{LaunchTemplateSpecification, ResourceType, Tag, TagSpecification};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rand::rngs::OsRng;
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tracing::{info, warn};
use uuid::Uuid;
use x25519_dalek::{PublicKey, StaticSecret};

#[derive(Debug, Clone)]
pub struct LaunchSpec {
    pub sandbox_id: Uuid,
    pub conversation_id: Uuid,
    pub user_id: String,
    pub lease_epoch: i64,
    pub harness: HarnessKind,
    pub model: Option<String>,
    pub project_repo_url: Option<String>,
    pub project_branch: Option<String>,
    pub sandbox_token: String,
    pub gateway_base_url: String,
    pub contract_version: String,
    pub correlation_id: String,
}

#[derive(Debug, Clone)]
pub struct ComputeHandle {
    pub provider_id: String,
    pub detail: String,
}

#[async_trait]
pub trait ComputeBackend: Send + Sync {
    async fn launch(&self, spec: LaunchSpec) -> anyhow::Result<ComputeHandle>;
    async fn terminate(&self, provider_id: &str) -> anyhow::Result<()>;
}

/// Ephemeral AWS EC2 fast-boot sandbox backend (ap-southeast-1, no warm pool).
/// Launches 1 dedicated x86_64 EC2 instance per sandbox using the minimal custom AMI
/// and a Nitro Security Group permitting ONLY WireGuard UDP 51820 to `aviary-gateway`.
pub struct AwsEc2Backend {
    client: aws_sdk_ec2::Client,
    http: reqwest::Client,
    gateway_internal_url: String,
    internal_auth_secret: String,
    launch_template_id: String,
    subnet_id: String,
    wireguard_gateway_endpoint: String,
    wireguard_gateway_pubkey: String,
    peer_keys_by_instance: Arc<Mutex<HashMap<String, String>>>,
}

impl AwsEc2Backend {
    pub async fn from_env() -> anyhow::Result<Self> {
        let aws_cfg = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
        let client = aws_sdk_ec2::Client::new(&aws_cfg);
        let gateway_internal_url = std::env::var("AVIARY_GATEWAY_INTERNAL_URL")
            .unwrap_or_else(|_| "http://aviary-gateway.aviary.svc.cluster.local:8083".to_string());
        let internal_auth_secret = std::env::var("AVIARY_INTERNAL_AUTH_SECRET")
            .unwrap_or_else(|_| "dev-internal-secret".to_string());
        let launch_template_id = std::env::var("AVIARY_EC2_LAUNCH_TEMPLATE_ID")?;
        let subnet_id = std::env::var("AVIARY_EC2_SUBNET_ID")?;
        let wireguard_gateway_endpoint = std::env::var("AVIARY_WG_GATEWAY_ENDPOINT")?;
        let wireguard_gateway_pubkey = std::env::var("AVIARY_WG_GATEWAY_PUBKEY")?;
        Ok(Self {
            client,
            http: reqwest::Client::new(),
            gateway_internal_url,
            internal_auth_secret,
            launch_template_id,
            subnet_id,
            wireguard_gateway_endpoint,
            wireguard_gateway_pubkey,
            peer_keys_by_instance: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    fn render_boot_payload(
        &self,
        spec: &LaunchSpec,
        wg_private_key: &str,
        wg_local_ip: &str,
    ) -> String {
        // Minimal env payload read by `aviary-boot.service` in early boot (~15s total EC2 boot).
        // Contains ZERO long-lived secrets: only the short-lived Ed25519 sandbox JWT
        // and this sandbox's ephemeral single-use WireGuard keypair.
        let harness = match spec.harness {
            HarnessKind::ClaudeCode => "claude_code",
            HarnessKind::Antigravity => "antigravity",
            HarnessKind::Synthetic => "synthetic",
        };
        let payload = format!(
            "AVIARY_SANDBOX_ID={}\n\
             AVIARY_CONVERSATION_ID={}\n\
             AVIARY_LEASE_EPOCH={}\n\
             AVIARY_HARNESS={}\n\
             AVIARY_MODEL={}\n\
             AVIARY_PROJECT_REPO_URL={}\n\
             AVIARY_PROJECT_BRANCH={}\n\
             AVIARY_SANDBOX_TOKEN={}\n\
             AVIARY_GATEWAY_URL={}\n\
             AVIARY_CONTRACT_VERSION={}\n\
             AVIARY_WG_GATEWAY_ENDPOINT={}\n\
             AVIARY_WG_GATEWAY_PUBKEY={}\n\
             AVIARY_WG_PRIVATE_KEY={}\n\
             AVIARY_WG_LOCAL_IP={}\n",
            spec.sandbox_id,
            spec.conversation_id,
            spec.lease_epoch,
            harness,
            spec.model.as_deref().unwrap_or(""),
            spec.project_repo_url.as_deref().unwrap_or(""),
            spec.project_branch.as_deref().unwrap_or(""),
            spec.sandbox_token,
            spec.gateway_base_url,
            spec.contract_version,
            self.wireguard_gateway_endpoint,
            self.wireguard_gateway_pubkey,
            wg_private_key,
            wg_local_ip,
        );
        STANDARD.encode(payload)
    }
}

#[async_trait]
impl ComputeBackend for AwsEc2Backend {
    async fn launch(&self, spec: LaunchSpec) -> anyhow::Result<ComputeHandle> {
        // Generate ephemeral per-sandbox WireGuard keypair & deterministic /32 IP in 10.200.0.0/16
        let secret = StaticSecret::random_from_rng(OsRng);
        let public = PublicKey::from(&secret);
        let wg_priv_b64 = STANDARD.encode(secret.to_bytes());
        let wg_pub_b64 = STANDARD.encode(public.to_bytes());

        let id_bytes = spec.sandbox_id.as_bytes();
        let octet3 = (id_bytes[0] % 250) + 1;
        let octet4 = (id_bytes[1] % 250) + 2;
        let wg_local_ip = format!("10.200.{octet3}.{octet4}");

        // Register ephemeral peer on aviary-gateway BEFORE launching EC2 so tunnel comes up on first packet
        let peer_url = format!(
            "{}/internal/v1/wg/peers",
            self.gateway_internal_url.trim_end_matches('/')
        );
        let reg_resp = self
            .http
            .post(&peer_url)
            .header(
                aviary_contracts::HEADER_INTERNAL_AUTH,
                &self.internal_auth_secret,
            )
            .json(&serde_json::json!({
                "public_key": wg_pub_b64,
                "allowed_ip": wg_local_ip,
            }))
            .send()
            .await?;
        if !reg_resp.status().is_success() {
            anyhow::bail!(
                "failed to register WireGuard peer on aviary-gateway: HTTP {}",
                reg_resp.status()
            );
        }

        let user_data = self.render_boot_payload(&spec, &wg_priv_b64, &wg_local_ip);

        let tags = TagSpecification::builder()
            .resource_type(ResourceType::Instance)
            .tags(
                Tag::builder()
                    .key("Name")
                    .value(format!("aviary-sandbox-{}", spec.sandbox_id))
                    .build(),
            )
            .tags(Tag::builder().key("aviary:managed").value("true").build())
            .tags(
                Tag::builder()
                    .key("aviary:sandbox_id")
                    .value(spec.sandbox_id.to_string())
                    .build(),
            )
            .tags(
                Tag::builder()
                    .key("aviary:conversation_id")
                    .value(spec.conversation_id.to_string())
                    .build(),
            )
            .build();

        let lt = LaunchTemplateSpecification::builder()
            .launch_template_id(&self.launch_template_id)
            .version("$Latest")
            .build();

        let resp = self
            .client
            .run_instances()
            .launch_template(lt)
            .subnet_id(&self.subnet_id)
            .min_count(1)
            .max_count(1)
            .user_data(user_data)
            .tag_specifications(tags)
            .send()
            .await?;

        let instance_id = resp
            .instances()
            .first()
            .and_then(|i| i.instance_id())
            .ok_or_else(|| anyhow::anyhow!("EC2 RunInstances returned no instance ID"))?
            .to_string();

        self.peer_keys_by_instance
            .lock()
            .await
            .insert(instance_id.clone(), wg_pub_b64);

        info!(
            sandbox_id = %spec.sandbox_id,
            %instance_id,
            %wg_local_ip,
            "allocated ephemeral AWS EC2 sandbox instance"
        );

        Ok(ComputeHandle {
            provider_id: instance_id.clone(),
            detail: format!("Booting EC2 instance {instance_id}"),
        })
    }

    async fn terminate(&self, provider_id: &str) -> anyhow::Result<()> {
        self.client
            .terminate_instances()
            .instance_ids(provider_id)
            .send()
            .await?;
        if let Some(pubkey) = self.peer_keys_by_instance.lock().await.remove(provider_id) {
            let del_url = format!(
                "{}/internal/v1/wg/peers/{}",
                self.gateway_internal_url.trim_end_matches('/'),
                urlencoding::encode(&pubkey)
            );
            if let Err(e) = self
                .http
                .delete(&del_url)
                .header(
                    aviary_contracts::HEADER_INTERNAL_AUTH,
                    &self.internal_auth_secret,
                )
                .send()
                .await
            {
                warn!(error = %e, "failed to remove WireGuard peer on terminate");
            }
        }
        info!(instance_id = %provider_id, "terminated ephemeral AWS EC2 sandbox instance");
        Ok(())
    }
}

/// Local process backend for zero-AWS local development and fast local iteration.
pub struct LocalProcessBackend {
    supervisor_bin: PathBuf,
    children: Arc<Mutex<HashMap<String, Child>>>,
}

impl LocalProcessBackend {
    pub fn new(supervisor_bin: PathBuf) -> Self {
        Self {
            supervisor_bin,
            children: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

#[async_trait]
impl ComputeBackend for LocalProcessBackend {
    async fn launch(&self, spec: LaunchSpec) -> anyhow::Result<ComputeHandle> {
        let harness = match spec.harness {
            HarnessKind::ClaudeCode => "claude_code",
            HarnessKind::Antigravity => "antigravity",
            HarnessKind::Synthetic => "synthetic",
        };
        let workdir = std::env::temp_dir().join(format!("aviary-sbx-{}", spec.sandbox_id));
        tokio::fs::create_dir_all(&workdir).await?;

        let child = Command::new(&self.supervisor_bin)
            .env("AVIARY_SANDBOX_ID", spec.sandbox_id.to_string())
            .env("AVIARY_CONVERSATION_ID", spec.conversation_id.to_string())
            .env("AVIARY_LEASE_EPOCH", spec.lease_epoch.to_string())
            .env("AVIARY_HARNESS", harness)
            .env("AVIARY_MODEL", spec.model.unwrap_or_default())
            .env(
                "AVIARY_PROJECT_REPO_URL",
                spec.project_repo_url.unwrap_or_default(),
            )
            .env(
                "AVIARY_PROJECT_BRANCH",
                spec.project_branch.unwrap_or_default(),
            )
            .env("AVIARY_SANDBOX_TOKEN", spec.sandbox_token)
            .env("AVIARY_GATEWAY_URL", spec.gateway_base_url)
            .env("AVIARY_CONTRACT_VERSION", spec.contract_version)
            .env("AVIARY_WORKSPACE_DIR", &workdir)
            .env("AVIARY_SUPERVISOR_BIND", "127.0.0.1:0")
            .spawn()?;

        let provider_id = format!("local-{}", spec.sandbox_id);
        self.children
            .lock()
            .await
            .insert(provider_id.clone(), child);

        Ok(ComputeHandle {
            provider_id,
            detail: "Booting local sandbox supervisor process".to_string(),
        })
    }

    async fn terminate(&self, provider_id: &str) -> anyhow::Result<()> {
        if let Some(mut child) = self.children.lock().await.remove(provider_id) {
            let _ = child.kill().await;
        }
        Ok(())
    }
}
