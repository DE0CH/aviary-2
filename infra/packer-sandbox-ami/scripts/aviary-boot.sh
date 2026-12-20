#!/usr/bin/env bash
# Runs once as root on fast-boot EC2 startup:
# 1. Reads ephemeral bootstrap env from IMDSv2 User Data (zero long-lived secrets).
# 2. Locks down IMDS (169.254.169.254) for the unprivileged `sandbox` UID via nftables.
# 3. Brings up WireGuard wg0 (~50ms) to `aviary-gateway` on Hetzner Talos K8s.
# 4. Drops privileges to UID `sandbox` and execs `aviary-supervisor`.
set -euo pipefail

# Wait briefly for DHCP link + IMDSv2 (usually < 1s on Nitro)
IMDS_TOKEN=""
for _ in $(seq 1 50); do
  IMDS_TOKEN=$(curl -fsSL --max-time 1 -X PUT "http://169.254.169.254/latest/api/token" \
    -H "X-aws-ec2-metadata-token-ttl-seconds: 60" 2>/dev/null || true)
  if [ -n "$IMDS_TOKEN" ]; then
    break
  fi
  sleep 0.2
done
if [ -z "$IMDS_TOKEN" ]; then
  echo "ERROR: timed out waiting for IMDSv2" >&2
  exit 1
fi
USER_DATA=$(curl -fsSL -H "X-aws-ec2-metadata-token: ${IMDS_TOKEN}" \
  "http://169.254.169.254/latest/user-data")

ENV_FILE="/run/aviary-sandbox.env"
printf '%s\n' "$USER_DATA" > "$ENV_FILE"
chmod 0600 "$ENV_FILE"
# Export all variables from User Data so `aviary-supervisor` inherits them after setpriv
set -a
# shellcheck source=/dev/null
source "$ENV_FILE"
set +a

# Lock down EC2 IMDS (169.254.169.254) for UID sandbox (10001) BEFORE running untrusted code
nft delete table inet aviary_imds_guard 2>/dev/null || true
nft -f - <<'EOF'
table inet aviary_imds_guard {
  chain output {
    type filter hook output priority 0; policy accept;
    meta skuid 10001 ip daddr 169.254.169.254 counter drop
  }
}
EOF

# Configure WireGuard tunnel to Hetzner aviary-gateway (ONLY outbound traffic allowed by AWS SG)
if [ -n "${AVIARY_WG_GATEWAY_ENDPOINT:-}" ] && [ -n "${AVIARY_WG_GATEWAY_PUBKEY:-}" ]; then
  WG_PRIV="${AVIARY_WG_PRIVATE_KEY:-$(wg genkey)}"
  if [ -n "${AVIARY_WG_LOCAL_IP:-}" ]; then
    WG_LOCAL_IP="${AVIARY_WG_LOCAL_IP}"
  else
    OCTET3=$(( (0x${AVIARY_SANDBOX_ID:0:2} % 250) + 1 ))
    OCTET4=$(( (0x${AVIARY_SANDBOX_ID:2:2} % 250) + 2 ))
    WG_LOCAL_IP="10.200.${OCTET3}.${OCTET4}"
  fi

  ip link del dev wg0 2>/dev/null || true
  ip link add dev wg0 type wireguard
  ip address add "${WG_LOCAL_IP}/16" dev wg0
  wg set wg0 private-key <(printf '%s' "$WG_PRIV") \
    peer "${AVIARY_WG_GATEWAY_PUBKEY}" \
    endpoint "${AVIARY_WG_GATEWAY_ENDPOINT}" \
    allowed-ips "10.200.0.0/16" \
    persistent-keepalive 15
  ip link set up dev wg0

  export AVIARY_CONTROL_ADVERTISE_URL="http://${WG_LOCAL_IP}:9000/control"

  # Wait briefly for WireGuard tunnel handshake to aviary-gateway
  for _ in $(seq 1 25); do
    if curl -fsS --max-time 1 "${AVIARY_GATEWAY_URL%/}/healthz" >/dev/null 2>&1; then
      break
    fi
    sleep 0.2
  done
fi

# Remove bootstrap env file so untrusted child processes cannot read raw file
rm -f "$ENV_FILE"

export HOME="/home/sandbox"
export USER="sandbox"
export LOGNAME="sandbox"
export PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
export AVIARY_WORKSPACE_DIR="/workspace"
export AVIARY_SESSION_STATE_DIR="/var/lib/aviary/session"
export AVIARY_SUPERVISOR_BIND="0.0.0.0:9000"

exec setpriv --reuid=10001 --regid=10001 --init-groups /usr/local/bin/aviary-supervisor
