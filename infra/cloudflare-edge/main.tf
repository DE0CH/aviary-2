# Enforce Full (strict) end-to-end TLS across deyaochen.com (prevents Flexible HTTP-80 308 loops)
resource "cloudflare_zone_setting" "ssl" {
  zone_id    = var.zone_id
  setting_id = "ssl"
  value      = "strict"
}

# Origin DNS record pointing directly to Hetzner Talos LB11 (DNS-only for clean Let's Encrypt TLS & SSE streaming)
resource "cloudflare_dns_record" "api_origin" {
  zone_id = var.zone_id
  name    = var.api_hostname
  type    = "A"
  content = var.hetzner_lb_ip
  ttl     = 120
  proxied = false
  comment = "Aviary 2 origin on Hetzner Talos sin LB11 (managed by OpenTofu)"
}

# Reusable Cloudflare Zero Trust Access Policy allowing only approved owner emails
resource "cloudflare_zero_trust_access_policy" "aviary_owner" {
  account_id = var.account_id
  name       = "Aviary 2 Owner Allow"
  decision   = "allow"

  include = [
    for email in var.allowed_emails : {
      email = {
        email = email
      }
    }
  ]
}

# Cloudflare Zero Trust Access Self-Hosted Application protecting aviary.deyaochen.com
resource "cloudflare_zero_trust_access_application" "aviary" {
  account_id                = var.account_id
  name                      = "Aviary 2"
  domain                    = var.app_hostname
  type                      = "self_hosted"
  session_duration          = "24h"
  auto_redirect_to_identity = false
  http_only_cookie_attribute = true
  same_site_cookie_attribute = "lax"

  policies = [
    {
      id         = cloudflare_zero_trust_access_policy.aviary_owner.id
      precedence = 1
    }
  ]
}
