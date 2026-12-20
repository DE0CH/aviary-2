#!/usr/bin/env bash
# Flashes a Talos Linux raw.xz image directly onto a Hetzner server booted in Rescue Mode,
# reboots it into Talos maintenance mode, and waits until Talos API (TCP 50000) is reachable.
# Requires ZERO Hetzner snapshot quota!
set -euo pipefail

NODE_IP="${1:?Usage: flash-talos-node.sh <node_ip> <talos_raw_xz_url>}"
IMAGE_URL="${2:?Usage: flash-talos-node.sh <node_ip> <talos_raw_xz_url>}"

KEY_FILE=$(mktemp)
trap 'rm -f "$KEY_FILE"' EXIT
printf '%s\n' "$RESCUE_SSH_PRIVATE_KEY" > "$KEY_FILE"
chmod 0600 "$KEY_FILE"

SSH_OPTS=(-i "$KEY_FILE" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=5 -o BatchMode=yes)

echo "[$NODE_IP] Waiting for Hetzner Rescue SSH..."
for _ in $(seq 1 40); do
  if ssh "${SSH_OPTS[@]}" "root@${NODE_IP}" "true" 2>/dev/null; then
    break
  fi
  sleep 2
done

echo "[$NODE_IP] Flashing Talos Linux from ${IMAGE_URL}..."
ssh "${SSH_OPTS[@]}" "root@${NODE_IP}" bash -s -- "$IMAGE_URL" <<'REMOTE'
set -euo pipefail
URL="$1"
DISK=$(lsblk -dpno NAME,TYPE | awk '$2=="disk"{print $1; exit}')
echo "Target disk: $DISK"
wipefs -af "$DISK" || true
curl -fsSL "$URL" | xz -dc | dd of="$DISK" bs=4M conv=fsync
sync
nohup sh -c 'sleep 2 && reboot -f' >/dev/null 2>&1 &
REMOTE

echo "[$NODE_IP] Rebooting into Talos Linux — waiting for Talos API on TCP 50000..."
sleep 10
for _ in $(seq 1 60); do
  if (echo >/dev/tcp/"${NODE_IP}"/50000) 2>/dev/null; then
    echo "[$NODE_IP] Talos maintenance API is up!"
    exit 0
  fi
  sleep 3
done

echo "[$NODE_IP] Timed out waiting for Talos API on port 50000" >&2
exit 1
