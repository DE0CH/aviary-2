variable "hcloud_token" {
  type        = string
  sensitive   = true
  description = "Hetzner Cloud Read & Write API token (pass via TF_VAR_hcloud_token, never commit)"
}

variable "cluster_name" {
  type        = string
  default     = "aviary-2-sin"
  description = "Talos Kubernetes cluster name"
}

variable "location" {
  type        = string
  default     = "sin"
  description = "Hetzner Cloud datacenter location (Singapore)"
}

variable "network_zone" {
  type        = string
  default     = "ap-southeast"
  description = "Hetzner private network zone matching Singapore"
}

variable "talos_version" {
  type        = string
  default     = "v1.12.4"
  description = "Talos Linux version"
}

variable "kubernetes_version" {
  type        = string
  default     = "1.34.1"
  description = "Kubernetes version compatible with Talos v1.12.4"
}

variable "talos_schematic_id" {
  type        = string
  default     = "dc7b152cb3ea99b821fcb7340ce7168313ce393d663740b791c36f6e95fc8586"
  description = "Talos Image Factory schematic ID (iscsi-tools + qemu-guest-agent)"
}

variable "cp_server_type" {
  type        = string
  default     = "cpx22"
  description = "Control plane instance type in Hetzner sin (2 vCPU, 4 GB RAM)"
}

variable "worker_server_type" {
  type        = string
  default     = "cpx32"
  description = "Worker instance type in Hetzner sin (4 vCPU, 8 GB RAM)"
}

variable "control_plane_count" {
  type        = number
  default     = 1
  description = "Starter Prod default: 1 CP node (raise to 3 for full etcd HA)"
}

variable "worker_count" {
  type        = number
  default     = 2
  description = "Starter Prod default: 2 worker nodes"
}

variable "admin_cidrs" {
  type        = list(string)
  default     = ["0.0.0.0/0"]
  description = "CIDRs allowed to reach Talos API (50000), K8s API (6443), and temporary rescue SSH (22)"
}
