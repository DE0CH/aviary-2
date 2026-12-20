#!/usr/bin/env bash
# Fast-boot (~15s AWS EC2 floor) AMI provisioning script for Aviary 2 sandboxes.
set -euo pipefail

export DEBIAN_FRONTEND=noninteractive

# 1. Install minimal networking, zero-trust firewall, and developer toolchain
sudo apt-get update -qq
sudo apt-get install -y -qq --no-install-recommends \
  ca-certificates curl git jq ripgrep fd-find python3 python3-venv \
  wireguard-tools nftables iproute2 build-essential pkg-config

# 2. Install Node.js 22 LTS + Claude Code CLI
curl -fsSL https://deb.nodesource.com/setup_22.x | sudo -E bash -
sudo apt-get install -y -qq nodejs
sudo npm install -g @anthropic-ai/claude-code

# 3. Install Antigravity CLI (agy) if available via official installer
# (Pin or install into /usr/local/bin/agy during AMI build)
if [ -n "${AGY_INSTALL_URL:-}" ]; then
  curl -fsSL "$AGY_INSTALL_URL" | sudo sh
fi

# 4. Create unprivileged sandbox user + workspace/session directories
sudo useradd --system --uid 10001 --create-home --shell /bin/bash sandbox || true
sudo mkdir -p /workspace /var/lib/aviary/session
sudo chown -R sandbox:sandbox /workspace /var/lib/aviary

# 5. Install Aviary Supervisor binary & early-boot unit
sudo install -m 0755 /tmp/aviary-supervisor /usr/local/bin/aviary-supervisor
sudo install -m 0755 /tmp/aviary-boot.sh /usr/local/sbin/aviary-boot.sh
sudo install -m 0644 /tmp/aviary-boot.service /etc/systemd/system/aviary-boot.service
sudo rm -f /tmp/aviary-supervisor /tmp/aviary-boot.sh /tmp/aviary-boot.service

# 6. Strip slow cloud-init & non-essential daemons to approach the ~15s AWS boot floor
sudo systemctl enable aviary-boot.service
sudo systemctl disable --now \
  cloud-init.service cloud-init-local.service cloud-config.service cloud-final.service \
  apt-daily.timer apt-daily-upgrade.timer unattended-upgrades.service \
  ssh.service ssh.socket multipathd.service systemd-networkd-wait-online.service 2>/dev/null || true

# Clean caches to keep EBS snapshot small and fast to hydrate
sudo apt-get clean
sudo rm -rf /var/lib/apt/lists/* /var/log/* /tmp/*
