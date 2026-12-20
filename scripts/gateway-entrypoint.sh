#!/usr/bin/env bash
set -euo pipefail

if [ -n "${AVIARY_WG_PRIVATE_KEY:-}" ]; then
  echo "Configuring WireGuard hub interface wg0 (10.200.0.1/16, UDP 51820)..."
  ip link del dev wg0 2>/dev/null || true
  ip link add dev wg0 type wireguard
  ip address add 10.200.0.1/16 dev wg0
  wg set wg0 listen-port 51820 private-key <(printf '%s' "$AVIARY_WG_PRIVATE_KEY")
  ip link set up dev wg0
fi

exec /usr/local/bin/aviary-gateway "$@"
