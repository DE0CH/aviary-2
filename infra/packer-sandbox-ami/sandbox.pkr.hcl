packer {
  required_plugins {
    amazon = {
      version = ">= 1.3.0"
      source  = "github.com/hashicorp/amazon"
    }
  }
}

variable "aws_region" {
  type    = string
  default = "ap-southeast-1"
}

variable "supervisor_binary_path" {
  type    = string
  default = "../../target/x86_64-unknown-linux-musl/release/aviary-supervisor"
}

variable "agy_binary_path" {
  type    = string
  default = "/home/admin/.local/bin/agy"
}

source "amazon-ebs" "aviary_sandbox" {
  ami_name      = "aviary-2-sandbox-fastboot-{{timestamp}}"
  instance_type = "c7i-flex.large"
  region        = var.aws_region
  ssh_username  = "ubuntu"

  source_ami_filter {
    filters = {
      name                = "ubuntu-minimal/images/hvm-ssd-gp3/ubuntu-noble-24.04-amd64-minimal-*"
      root-device-type    = "ebs"
      virtualization-type = "hvm"
    }
    most_recent = true
    owners      = ["099720109477"] # Canonical
  }

  launch_block_device_mappings {
    device_name           = "/dev/sda1"
    volume_size           = 20
    volume_type           = "gp3"
    delete_on_termination = true
  }

  tags = {
    Name    = "aviary-2-sandbox-fastboot"
    project = "aviary-2"
    arch    = "x86_64"
  }
}

build {
  name    = "aviary-2-sandbox"
  sources = ["source.amazon-ebs.aviary_sandbox"]

  provisioner "file" {
    source      = var.supervisor_binary_path
    destination = "/tmp/aviary-supervisor"
  }

  provisioner "file" {
    source      = var.agy_binary_path
    destination = "/tmp/agy"
  }

  provisioner "file" {
    source      = "scripts/aviary-boot.sh"
    destination = "/tmp/aviary-boot.sh"
  }

  provisioner "file" {
    source      = "files/aviary-boot.service"
    destination = "/tmp/aviary-boot.service"
  }

  provisioner "shell" {
    script = "scripts/provision.sh"
  }
}
