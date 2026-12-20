data "aws_caller_identity" "current" {}

data "aws_availability_zones" "available" {
  state = "available"
}

# Dedicated VPC for untrusted Aviary 2 runner sandboxes
resource "aws_vpc" "sandboxes" {
  cidr_block           = "10.50.0.0/16"
  enable_dns_support   = true
  enable_dns_hostnames = true

  tags = {
    Name = "aviary-2-sandboxes-${var.environment}"
  }
}

resource "aws_internet_gateway" "sandboxes" {
  vpc_id = aws_vpc.sandboxes.id

  tags = {
    Name = "aviary-2-sandboxes-igw"
  }
}

resource "aws_subnet" "sandbox_a" {
  vpc_id                  = aws_vpc.sandboxes.id
  cidr_block              = "10.50.1.0/24"
  availability_zone       = data.aws_availability_zones.available.names[0]
  map_public_ip_on_launch = true

  tags = {
    Name = "aviary-2-sandbox-subnet-a"
  }
}

resource "aws_route_table" "sandbox" {
  vpc_id = aws_vpc.sandboxes.id

  route {
    cidr_block = "0.0.0.0/0"
    gateway_id = aws_internet_gateway.sandboxes.id
  }

  tags = {
    Name = "aviary-2-sandbox-rt"
  }
}

resource "aws_route_table_association" "sandbox_a" {
  subnet_id      = aws_subnet.sandbox_a.id
  route_table_id = aws_route_table.sandbox.id
}

# ZERO-TRUST NITRO HYPERVISOR SECURITY GROUP ("One Door Out")
# - ZERO inbound rules (no SSH, no exposed ports)
# - ONLY outbound WireGuard UDP 51820 to Hetzner aviary-gateway IP
# - Impossible to bypass even by root inside the EC2 VM!
resource "aws_security_group" "sandbox_zero_trust" {
  name        = "aviary-2-sandbox-zero-trust-${var.environment}"
  description = "Zero-trust Aviary 2 sandbox SG: deny all inbound, allow ONLY WireGuard UDP 51820 to Egress Gateway"
  vpc_id      = aws_vpc.sandboxes.id

  egress {
    description = "WireGuard tunnel to Hetzner aviary-gateway ONLY"
    from_port   = 51820
    to_port     = 51820
    protocol    = "udp"
    cidr_blocks = ["${var.hetzner_gateway_public_ip}/32"]
  }

  tags = {
    Name = "aviary-2-sandbox-zero-trust"
  }
}

# Fast-boot EC2 Launch Template (no warm pool; optimized for ~15s cold boot)
resource "aws_launch_template" "sandbox" {
  name_prefix   = "aviary-2-sandbox-${var.environment}-"
  image_id      = var.sandbox_ami_id
  instance_type = var.sandbox_instance_type

  instance_initiated_shutdown_behavior = "terminate"

  vpc_security_group_ids = [aws_security_group.sandbox_zero_trust.id]

  block_device_mappings {
    device_name = "/dev/sda1"
    ebs {
      volume_size           = 20
      volume_type           = "gp3"
      iops                  = 3000
      throughput            = 250
      delete_on_termination = true
      encrypted             = true
    }
  }

  # IMDSv2 required; aviary-boot.service reads user-data once then blocks 169.254.169.254 for sandbox UID
  metadata_options {
    http_endpoint               = "enabled"
    http_tokens                 = "required"
    http_put_response_hop_limit = 1
  }

  tag_specifications {
    resource_type = "instance"
    tags = {
      "aviary:managed" = "true"
      "aviary:env"     = var.environment
    }
  }
}

# Externalized workspace & harness session state bucket in ap-southeast-1 (same region = zero egress fees)
resource "aws_s3_bucket" "state" {
  bucket = "aviary-2-state-${data.aws_caller_identity.current.account_id}-${var.aws_region}"
}

resource "aws_s3_bucket_public_access_block" "state" {
  bucket                  = aws_s3_bucket.state.id
  block_public_acls       = true
  block_public_policy     = true
  ignore_public_acls      = true
  restrict_public_buckets = true
}

resource "aws_s3_bucket_server_side_encryption_configuration" "state" {
  bucket = aws_s3_bucket.state.id
  rule {
    apply_server_side_encryption_by_default {
      sse_algorithm = "AES256"
    }
  }
}

resource "aws_s3_bucket_lifecycle_configuration" "state" {
  bucket = aws_s3_bucket.state.id
  rule {
    id     = "expire-old-versions"
    status = "Enabled"
    noncurrent_version_expiration {
      noncurrent_days = 30
    }
  }
}

# Least-privilege runtime IAM user solely for `aviary-orchestrator` on Hetzner Talos K8s
resource "aws_iam_user" "orchestrator" {
  name = "aviary-2-orchestrator-${var.environment}"
}

resource "aws_iam_user_policy" "orchestrator" {
  name = "aviary-2-orchestrator-policy"
  user = aws_iam_user.orchestrator.name

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [
      {
        Sid    = "LaunchSandboxesOnlyFromTemplate"
        Effect = "Allow"
        Action = [
          "ec2:RunInstances",
          "ec2:CreateTags"
        ]
        Resource = [
          aws_launch_template.sandbox.arn,
          aws_subnet.sandbox_a.arn,
          aws_security_group.sandbox_zero_trust.arn,
          "arn:aws:ec2:${var.aws_region}:${data.aws_caller_identity.current.account_id}:instance/*",
          "arn:aws:ec2:${var.aws_region}:${data.aws_caller_identity.current.account_id}:network-interface/*",
          "arn:aws:ec2:${var.aws_region}:${data.aws_caller_identity.current.account_id}:volume/*",
          "arn:aws:ec2:${var.aws_region}::image/*"
        ]
      },
      {
        Sid    = "TerminateOnlyAviaryManagedSandboxes"
        Effect = "Allow"
        Action = ["ec2:TerminateInstances"]
        Resource = "arn:aws:ec2:${var.aws_region}:${data.aws_caller_identity.current.account_id}:instance/*"
        Condition = {
          StringEquals = {
            "ec2:ResourceTag/aviary:managed" = "true"
          }
        }
      },
      {
        Sid      = "DescribeSandboxes"
        Effect   = "Allow"
        Action   = ["ec2:DescribeInstances"]
        Resource = "*"
      },
      {
        Sid    = "StateBucketAccess"
        Effect = "Allow"
        Action = [
          "s3:GetObject",
          "s3:PutObject",
          "s3:DeleteObject",
          "s3:HeadObject"
        ]
        Resource = "${aws_s3_bucket.state.arn}/aviary-2/*"
      },
      {
        Sid      = "StateBucketList"
        Effect   = "Allow"
        Action   = ["s3:ListBucket"]
        Resource = aws_s3_bucket.state.arn
      }
    ]
  })
}

resource "aws_iam_access_key" "orchestrator" {
  user = aws_iam_user.orchestrator.name
}
