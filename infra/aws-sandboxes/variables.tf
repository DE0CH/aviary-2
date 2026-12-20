variable "aws_region" {
  type        = string
  default     = "ap-southeast-1"
  description = "AWS region (Singapore, paired with Hetzner sin)"
}

variable "environment" {
  type        = string
  default     = "prod"
  description = "Environment name"
}

variable "hetzner_gateway_public_ip" {
  type        = string
  description = "Public IPv4 of Hetzner Talos WireGuard hub (ONLY outbound destination allowed from EC2 sandboxes)"
}

variable "sandbox_ami_id" {
  type        = string
  description = "Fast-boot custom x86_64 AMI ID built by infra/packer-sandbox-ami"
}

variable "sandbox_instance_type" {
  type        = string
  default     = "c7i-flex.large"
  description = "x86_64 Nitro EC2 instance type for fast ~15s cold boot (supports claude & agy natively)"
}
