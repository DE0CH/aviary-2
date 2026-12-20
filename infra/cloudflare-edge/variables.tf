variable "account_id" {
  type        = string
  description = "Cloudflare Account ID"
}

variable "zone_id" {
  type        = string
  description = "Cloudflare Zone ID for deyaochen.com"
}

variable "domain" {
  type        = string
  default     = "deyaochen.com"
  description = "Root domain managed in Cloudflare"
}

variable "app_hostname" {
  type        = string
  default     = "aviary.deyaochen.com"
  description = "Public hostname for the Cloudflare Edge Worker"
}

variable "api_hostname" {
  type        = string
  default     = "api.aviary.deyaochen.com"
  description = "Origin hostname pointing to Hetzner Talos LB11"
}

variable "hetzner_lb_ip" {
  type        = string
  description = "Public IPv4 of Hetzner Load Balancer (from infra/hetzner-talos output)"
}

variable "allowed_emails" {
  type        = list(string)
  sensitive   = true
  description = "Allowlisted user emails permitted through Cloudflare Access (pass via TF_VAR_allowed_emails)"
}
