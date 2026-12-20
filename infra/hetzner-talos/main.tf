locals {
  private_network_cidr = "10.0.0.0/16"
  node_subnet_cidr     = "10.0.1.0/24"
  cp_ip_base           = 10
  worker_ip_base       = 20
}

resource "hcloud_network" "cluster" {
  name     = "${var.cluster_name}-net"
  ip_range = local.private_network_cidr
}

resource "hcloud_network_subnet" "nodes" {
  network_id   = hcloud_network.cluster.id
  type         = "cloud"
  network_zone = var.network_zone
  ip_range     = local.node_subnet_cidr
}

resource "hcloud_firewall" "talos" {
  name = "${var.cluster_name}-fw"

  # Talos API (mTLS) — restrict admin_cidrs in production
  rule {
    direction  = "in"
    protocol   = "tcp"
    port       = "50000"
    source_ips = var.admin_cidrs
  }

  # Kubernetes API — restrict admin_cidrs in production
  rule {
    direction  = "in"
    protocol   = "tcp"
    port       = "6443"
    source_ips = var.admin_cidrs
  }

  # WireGuard UDP 51820 for zero-trust AWS EC2 sandboxes (encrypted + peer-keyed)
  rule {
    direction  = "in"
    protocol   = "udp"
    port       = "51820"
    source_ips = ["0.0.0.0/0", "::/0"]
  }

  # ICMP diagnostics
  rule {
    direction  = "in"
    protocol   = "icmp"
    source_ips = ["0.0.0.0/0", "::/0"]
  }
}

resource "hcloud_placement_group" "workers" {
  name = "${var.cluster_name}-workers-pg"
  type = "spread"
}

resource "hcloud_load_balancer" "ingress" {
  name               = "${var.cluster_name}-lb"
  load_balancer_type = "lb11"
  location           = var.location
}

resource "hcloud_load_balancer_network" "ingress" {
  load_balancer_id = hcloud_load_balancer.ingress.id
  network_id       = hcloud_network.cluster.id
  ip               = "10.0.1.2"
  depends_on       = [hcloud_network_subnet.nodes]
}

resource "hcloud_load_balancer_target" "workers" {
  type             = "label_selector"
  load_balancer_id = hcloud_load_balancer.ingress.id
  label_selector   = "cluster=${var.cluster_name},role=worker"
  use_private_ip   = true
  depends_on       = [hcloud_load_balancer_network.ingress]
}

resource "hcloud_load_balancer_service" "http" {
  load_balancer_id = hcloud_load_balancer.ingress.id
  protocol         = "tcp"
  listen_port      = 80
  destination_port = 30080
  proxyprotocol    = false
}

resource "hcloud_load_balancer_service" "https" {
  load_balancer_id = hcloud_load_balancer.ingress.id
  protocol         = "tcp"
  listen_port      = 443
  destination_port = 30443
  proxyprotocol    = false
}

# Talos cluster cryptographic secrets (stored only in TF state, never committed)
resource "talos_machine_secrets" "this" {
  talos_version = var.talos_version
}

resource "hcloud_server" "control_plane" {
  count        = var.control_plane_count
  name         = "${var.cluster_name}-cp-${count.index + 1}"
  server_type  = var.cp_server_type
  location     = var.location
  image        = var.talos_snapshot_id
  firewall_ids = [hcloud_firewall.talos.id]

  labels = {
    cluster = var.cluster_name
    role    = "control-plane"
  }

  public_net {
    ipv4_enabled = true
    ipv6_enabled = true
  }

  network {
    network_id = hcloud_network.cluster.id
    ip         = "10.0.1.${local.cp_ip_base + count.index}"
  }

  depends_on = [hcloud_network_subnet.nodes]
}

resource "hcloud_server" "workers" {
  count              = var.worker_count
  name               = "${var.cluster_name}-worker-${count.index + 1}"
  server_type        = var.worker_server_type
  location           = var.location
  image              = var.talos_snapshot_id
  firewall_ids       = [hcloud_firewall.talos.id]
  placement_group_id = hcloud_placement_group.workers.id

  labels = {
    cluster = var.cluster_name
    role    = "worker"
  }

  public_net {
    ipv4_enabled = true
    ipv6_enabled = true
  }

  network {
    network_id = hcloud_network.cluster.id
    ip         = "10.0.1.${local.worker_ip_base + count.index}"
  }

  depends_on = [hcloud_network_subnet.nodes]
}

locals {
  cluster_endpoint = "https://${hcloud_server.control_plane[0].ipv4_address}:6443"

  # Cilium CNI with kube-proxy replacement + Hetzner external cloud provider
  common_config_patch = yamlencode({
    cluster = {
      network = {
        cni = {
          name = "none"
        }
      }
      proxy = {
        disabled = true
      }
      externalCloudProvider = {
        enabled = true
      }
    }
    machine = {
      kubelet = {
        extraArgs = {
          cloud-provider = "external"
        }
      }
    }
  })
}

data "talos_machine_configuration" "controlplane" {
  cluster_name       = var.cluster_name
  cluster_endpoint   = local.cluster_endpoint
  machine_type       = "controlplane"
  machine_secrets    = talos_machine_secrets.this.machine_secrets
  talos_version      = var.talos_version
  kubernetes_version = var.kubernetes_version
  config_patches     = [local.common_config_patch]
}

data "talos_machine_configuration" "worker" {
  cluster_name       = var.cluster_name
  cluster_endpoint   = local.cluster_endpoint
  machine_type       = "worker"
  machine_secrets    = talos_machine_secrets.this.machine_secrets
  talos_version      = var.talos_version
  kubernetes_version = var.kubernetes_version
  config_patches     = [local.common_config_patch]
}

resource "talos_machine_configuration_apply" "controlplane" {
  count                       = var.control_plane_count
  client_configuration        = talos_machine_secrets.this.client_configuration
  machine_configuration_input = data.talos_machine_configuration.controlplane.machine_configuration
  node                        = hcloud_server.control_plane[count.index].ipv4_address
}

resource "talos_machine_configuration_apply" "worker" {
  count                       = var.worker_count
  client_configuration        = talos_machine_secrets.this.client_configuration
  machine_configuration_input = data.talos_machine_configuration.worker.machine_configuration
  node                        = hcloud_server.workers[count.index].ipv4_address
}

resource "talos_machine_bootstrap" "this" {
  depends_on           = [talos_machine_configuration_apply.controlplane]
  client_configuration = talos_machine_secrets.this.client_configuration
  node                 = hcloud_server.control_plane[0].ipv4_address
}

resource "talos_cluster_kubeconfig" "this" {
  depends_on           = [talos_machine_bootstrap.this]
  client_configuration = talos_machine_secrets.this.client_configuration
  node                 = hcloud_server.control_plane[0].ipv4_address
}

data "talos_client_configuration" "this" {
  cluster_name         = var.cluster_name
  client_configuration = talos_machine_secrets.this.client_configuration
  endpoints            = hcloud_server.control_plane[*].ipv4_address
  nodes                = concat(hcloud_server.control_plane[*].ipv4_address, hcloud_server.workers[*].ipv4_address)
}
