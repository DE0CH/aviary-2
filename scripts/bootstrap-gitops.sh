#!/usr/bin/env bash
# Bootstraps Cilium CNI (kube-proxy replacement), Hetzner CCM secret, and Argo CD
# on a freshly provisioned Hetzner Talos cluster, then applies the GitOps root Application.
set -euo pipefail

: "${KUBECONFIG:?Set KUBECONFIG to the exported Talos kubeconfig}"
: "${HCLOUD_TOKEN:?Set HCLOUD_TOKEN for Hetzner CCM/CSI}"

echo "1/4 Installing Cilium CNI (kube-proxy replacement)..."
helm repo add cilium https://helm.cilium.io/ >/dev/null 2>&1 || true
helm repo add argo https://argoproj.github.io/argo-helm >/dev/null 2>&1 || true
helm repo add hcloud https://charts.hetzner.cloud >/dev/null 2>&1 || true
helm repo update >/dev/null

helm upgrade --install cilium cilium/cilium \
  --namespace kube-system \
  --set ipam.mode=kubernetes \
  --set kubeProxyReplacement=true \
  --set k8sServiceHost="${K8S_SERVICE_HOST:-10.0.1.10}" \
  --set k8sServicePort="${K8S_SERVICE_PORT:-6443}" \
  --set securityContext.capabilities.ciliumAgent="{CHOWN,KILL,NET_ADMIN,NET_RAW,IPC_LOCK,SYS_ADMIN,SYS_RESOURCE,DAC_OVERRIDE,FOWNER,SETGID,SETUID}" \
  --set securityContext.capabilities.cleanCiliumState="{NET_ADMIN,SYS_ADMIN,SYS_RESOURCE}" \
  --set cgroup.autoMount.enabled=false \
  --set cgroup.hostRoot=/sys/fs/cgroup \
  --wait

echo "2/4 Creating Hetzner Cloud secret & installing Hetzner CCM..."
kubectl -n kube-system create secret generic hcloud \
  --from-literal=token="${HCLOUD_TOKEN}" \
  --from-literal=network="aviary-2-sin-net" \
  --dry-run=client -o yaml | kubectl apply -f -

helm upgrade --install hccm hcloud/hcloud-cloud-controller-manager \
  --namespace kube-system \
  --set networking.enabled=true \
  --wait

# Restart Cilium so all nodes bind VXLAN to private 10.0.1.x IPs assigned by hccm
kubectl -n kube-system rollout restart ds/cilium
kubectl -n kube-system rollout status ds/cilium --timeout=120s

echo "3/4 Installing Argo CD..."
kubectl create namespace argocd --dry-run=client -o yaml | kubectl apply -f -
helm upgrade --install argocd argo/argo-cd \
  --namespace argocd \
  --set configs.params."server\.insecure"=true \
  --wait

echo "4/4 Applying Aviary 2 GitOps root Application (DE0CH/aviary-2 main)..."
kubectl apply -f gitops/bootstrap/root-app.yaml

echo "GitOps bootstrap complete! Check sync status with: kubectl -n argocd get applications"
