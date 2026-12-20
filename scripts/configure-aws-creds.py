#!/usr/bin/env python3
"""Prompt securely for AWS credentials and save to ~/.config/aviary-2/aws.env (0600)."""

import getpass
import os
from pathlib import Path
import stat
import sys


def main() -> int:
    print("Aviary 2 — AWS Credentials Setup (ap-southeast-1, never committed to Git)")
    access_key = input("AWS Access Key ID: ").strip()
    secret_key = getpass.getpass("AWS Secret Access Key: ").strip()
    region = input("AWS Region [ap-southeast-1]: ").strip() or "ap-southeast-1"

    if not access_key or not secret_key:
        print("Error: both Access Key ID and Secret Access Key are required.", file=sys.stderr)
        return 1

    config_dir = Path.home() / ".config" / "aviary-2"
    config_dir.mkdir(parents=True, exist_ok=True)
    os.chmod(config_dir, stat.S_IRWXU)

    env_path = config_dir / "aws.env"
    content = (
        f"export AWS_ACCESS_KEY_ID='{access_key}'\n"
        f"export AWS_SECRET_ACCESS_KEY='{secret_key}'\n"
        f"export AWS_REGION='{region}'\n"
        f"export AWS_DEFAULT_REGION='{region}'\n"
    )
    env_path.write_text(content, encoding="utf-8")
    os.chmod(env_path, stat.S_IRUSR | stat.S_IWUSR)

    print(f"\nSaved securely (chmod 600) to: {env_path}")
    print(f"Load in your shell with: source {env_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
