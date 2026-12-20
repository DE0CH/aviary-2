output "access_application_id" {
  value       = cloudflare_zero_trust_access_application.aviary.id
  description = "Cloudflare Access Application ID"
}

output "access_application_aud" {
  value       = cloudflare_zero_trust_access_application.aviary.aud
  description = "Cloudflare Access Application Audience (AUD) tag verified by edge-cloudflare Worker"
}

output "api_dns_record_id" {
  value = cloudflare_dns_record.api_origin.id
}
