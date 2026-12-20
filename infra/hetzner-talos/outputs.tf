output "control_plane_ips" {
  value       = hcloud_server.control_plane[*].ipv4_address
  description = "Public IPv4 addresses of Talos control-plane nodes"
}

output "worker_ips" {
  value       = hcloud_server.workers[*].ipv4_address
  description = "Public IPv4 addresses of Talos worker nodes (host WireGuard UDP 51820)"
}

output "ingress_lb_ip" {
  value       = hcloud_load_balancer.ingress.ipv4
  description = "Point your domain A record at this Hetzner LB IPv4"
}

output "wireguard_gateway_ip" {
  value       = hcloud_server.workers[0].ipv4_address
  description = "Primary worker public IPv4 for AWS EC2 WireGuard SG allowlist (UDP 51820)"
}

output "kubeconfig" {
  value       = talos_cluster_kubeconfig.this.kubeconfig_raw
  sensitive   = true
  description = "Raw Kubernetes kubeconfig (export with `tofu output -raw kubeconfig > kubeconfig`)"
}

output "talosconfig" {
  value       = data.talos_client_configuration.this.talos_config
  sensitive   = true
  description = "Raw Talos client config (export with `tofu output -raw talosconfig > talosconfig`)"
}
