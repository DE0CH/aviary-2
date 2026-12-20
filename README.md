# Aviary 2

Clean-room, zero-trust multi-harness agent platform built in **Rust** + **React (TypeScript)**, deployed via **Argo CD GitOps** on **Hetzner Cloud (Talos Linux, `sin`)**, with ephemeral fast-boot **AWS EC2 (`ap-southeast-1`)** sandboxes running **Claude Code** and **Antigravity (`agy`)**.

## Five Decoupled Roles

| Role | Crate | Owns |
|---|---|---|
| **1. Client Edge (Thin)** | [`crates/aviary-edge`](crates/aviary-edge) | Static Mission Control SPA, GitHub OAuth cookies, bootstrap cache, warm hints, transparent SSE/REST pass-through |
| **2. Conversation Server** | [`crates/aviary-server`](crates/aviary-server) | Canonical REST + SSE API, PostgreSQL persistence (CloudNativePG), full-text search, active-sandbox lease fencing, harness fork |
| **3. Sandbox Orchestrator** | [`crates/aviary-orchestrator`](crates/aviary-orchestrator) | Minimal 4-state lifecycle (`Absent -> Starting -> Ready -> Stopped`), Ed25519 JWT/JWKS identity, async AWS EC2 allocation, S3 state store |
| **4. In-Sandbox Supervisor** | [`crates/aviary-supervisor`](crates/aviary-supervisor) | Pluggable `HarnessAdapter` (`ClaudeCode`, `Antigravity`, `Synthetic`), continuous externalized state sync, OOM/cgroup protection, context hygiene, layered instructions |
| **5. Egress & Policy Gateway** | [`crates/aviary-gateway`](crates/aviary-gateway) | Single door out for every sandbox: Ed25519 JWKS verification, cached liveness with graceful degradation, identity header stripping/stamping, declarative virtual services (`gateway_injected` & `caller_passthrough`) |

Shared strict wire contracts live in [`crates/aviary-contracts`](crates/aviary-contracts) with `#[serde(deny_unknown_fields)]` and `ts-rs` TypeScript bindings synced to [`web/src/contracts/`](web/src/contracts/).

## Quick Local Run

```bash
# Run all unit, strict contract & 5-role synthetic E2E tests
cargo test --workspace

# Build and run the full stack locally with Mission Control UI on http://127.0.0.1:8080
chmod +x scripts/dev-local.sh
./scripts/dev-local.sh
```

## Production Deployment (`sin` + `ap-southeast-1`)

1. **Upload Talos Linux snapshot to Hetzner `sin`:**
   ```bash
   export HCLOUD_TOKEN="..."
   ./scripts/upload-talos-snapshot.sh
   ```
2. **Provision Hetzner Talos cluster (1 CP `cpx21` + 2 Workers `cpx31` + LB11):**
   ```bash
   cd infra/hetzner-talos
   tofu init && tofu apply
   tofu output -raw kubeconfig > kubeconfig
   ```
3. **Bootstrap Cilium CNI, Hetzner CCM, and Argo CD GitOps:**
   ```bash
   export KUBECONFIG=$PWD/kubeconfig
   cd ../..
   ./scripts/bootstrap-gitops.sh
   ```
4. **Build fast-boot (~15s) x86_64 EC2 sandbox AMI in `ap-southeast-1`:**
   ```bash
   cargo build --release -p aviary-supervisor
   cd infra/packer-sandbox-ami
   packer init . && packer build sandbox.pkr.hcl
   ```
5. **Provision locked-down AWS EC2 Sandbox VPC, Nitro WireGuard-only SG, S3 state bucket, and least-privilege runtime IAM:**
   ```bash
   cd infra/aws-sandboxes
   tofu init && tofu apply
   ```
6. **Create Kubernetes Secrets in `aviary` namespace** (`aviary-runtime-secrets`, `aviary-aws-orchestrator`, `aviary-model-secrets`) from `.env.example` — zero secrets are ever committed to Git.
