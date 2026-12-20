#!/usr/bin/env bash
# Runs the entire 5-role Aviary 2 stack locally (with in-memory DB + local process supervisor)
# so you can explore the Mission Control UI immediately on http://127.0.0.1:8080.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

echo "Building Rust workspace & Mission Control Web UI..."
cargo build --workspace --bins
(cd web && npm run build)

export AVIARY_EDGE_DEV_USER="${AVIARY_EDGE_DEV_USER:-DE0CH}"
export AVIARY_STATIC_DIR="$ROOT_DIR/web/dist"
export AVIARY_SUPERVISOR_BIN="$ROOT_DIR/target/debug/aviary-supervisor"
export AVIARY_GATEWAY_POLICY_FILE="$ROOT_DIR/config/gateway-policy.local.toml"

cat > "$AVIARY_GATEWAY_POLICY_FILE" <<'EOF'
[[services]]
name = "conversation-server"
upstream_base_url = "http://127.0.0.1:8081"
allowed_methods = ["POST"]
allowed_path_prefixes = ["/internal/v1/conversations/"]
auth_mode = "gateway_injected"
stamp_aviary_identity = true

[[services]]
name = "orchestrator"
upstream_base_url = "http://127.0.0.1:8082"
allowed_methods = ["GET", "POST", "PUT"]
allowed_path_prefixes = ["/internal/v1/sandboxes/", "/internal/v1/state/"]
auth_mode = "gateway_injected"
stamp_aviary_identity = true

[[services]]
name = "anthropic"
upstream_base_url = "https://api.anthropic.com"
allowed_methods = ["POST"]
allowed_path_prefixes = ["/v1/messages", "/v1/complete"]
auth_mode = "gateway_injected"
inject_header_name = "x-api-key"
secret_env_var = "AVIARY_ANTHROPIC_API_KEY"
stamp_aviary_identity = false

[[services]]
name = "antigravity"
upstream_base_url = "https://generativelanguage.googleapis.com"
allowed_methods = ["GET", "POST"]
allowed_path_prefixes = ["/v1/", "/v1beta/"]
auth_mode = "gateway_injected"
inject_header_name = "x-goog-api-key"
secret_env_var = "AVIARY_GEMINI_API_KEY"
stamp_aviary_identity = false
EOF

trap 'kill 0' EXIT

./target/debug/aviary-orchestrator &
./target/debug/aviary-gateway &
./target/debug/aviary-server &
./target/debug/aviary-edge &

echo ""
echo "Aviary 2 Mission Control is running at http://127.0.0.1:8080 (Ctrl+C to stop)"
wait
