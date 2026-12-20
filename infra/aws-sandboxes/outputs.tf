output "launch_template_id" {
  value = aws_launch_template.sandbox.id
}

output "subnet_id" {
  value = aws_subnet.sandbox_a.id
}

output "state_bucket_name" {
  value = aws_s3_bucket.state.bucket
}

output "orchestrator_aws_access_key_id" {
  value = aws_iam_access_key.orchestrator.id
}

output "orchestrator_aws_secret_access_key" {
  value     = aws_iam_access_key.orchestrator.secret
  sensitive = true
}
