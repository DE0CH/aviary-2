#!/usr/bin/env bash
# Uploads an official Talos Linux x86_64 hcloud snapshot (with qemu-guest-agent + iscsi-tools)
# to Hetzner Cloud (sin) using hcloud-upload-image.
set -euo pipefail

: "${HCLOUD_TOKEN:?Set HCLOUD_TOKEN first}"
TALOS_VERSION="${TALOS_VERSION:-v1.9.4}"
LOCATION="${LOCATION:-sin}"
SERVER_TYPE="${SERVER_TYPE:-cpx12}"

# Talos Image Factory schematic with qemu-guest-agent + iscsi-tools
SCHEMATIC_ID=$(curl -fsSL -X POST https://factory.talos.dev/schematics \
  -H 'Content-Type: application/yaml' \
  --data-binary $'customization:\n  systemExtensions:\n    officialExtensions:\n      - siderolabs/iscsi-tools\n      - siderolabs/qemu-guest-agent\n' \
  | jq -r '.id')

IMAGE_URL="https://factory.talos.dev/image/${SCHEMATIC_ID}/${TALOS_VERSION}/hcloud-amd64.raw.xz"
echo "Uploading Talos ${TALOS_VERSION} (${SCHEMATIC_ID}) to Hetzner ${LOCATION} using ${SERVER_TYPE}..."
echo "Image URL: ${IMAGE_URL}"

hcloud-upload-image upload \
  --image-url="${IMAGE_URL}" \
  --server-type="${SERVER_TYPE}" \
  --compression=xz \
  --location="${LOCATION}" \
  --description="talos-${TALOS_VERSION}-amd64" \
  --labels="os=talos,version=${TALOS_VERSION},project=aviary-2"
