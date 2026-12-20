#!/usr/bin/env python3
"""Prompt securely for a Hetzner Cloud API token, validate it, and save to ~/.config/aviary-2/hetzner.env (0600)."""

import getpass
import json
import os
from pathlib import Path
import stat
import sys
import urllib.error
import urllib.request


def validate_token(token: str) -> tuple[bool, str]:
    req = urllib.request.Request(
        "https://api.hetzner.cloud/v1/locations",
        headers={
            "Authorization": f"Bearer {token}",
            "Accept": "application/json",
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=10) as resp:
            data = json.loads(resp.read().decode("utf-8"))
            locations = [loc["name"] for loc in data.get("locations", [])]
            return True, f"Valid token. Available locations: {', '.join(locations)}"
    except urllib.error.HTTPError as e:
        return False, f"Hetzner API rejected token (HTTP {e.code})"
    except Exception as e:
        return False, f"Failed to reach Hetzner API: {e}"


def main() -> int:
    print("Aviary 2 — Hetzner Cloud API Token Setup (never committed to Git)")
    token = getpass.getpass("Enter your Hetzner Cloud API token (Read & Write): ").strip()
    if not token:
        print("Error: token cannot be empty.", file=sys.stderr)
        return 1

    ok, msg = validate_token(token)
    print(msg)
    if not ok:
        return 1

    config_dir = Path.home() / ".config" / "aviary-2"
    config_dir.mkdir(parents=True, exist_ok=True)
    os.chmod(config_dir, stat.S_IRWXU)

    env_path = config_dir / "hetzner.env"
    content = (
        f"export HCLOUD_TOKEN='{token}'\n"
        f"export TF_VAR_hcloud_token='{token}'\n"
    )
    env_path.write_text(content, encoding="utf-8")
    os.chmod(env_path, stat.S_IRUSR | stat.S_IWUSR)

    print(f"\nSaved securely (chmod 600) to: {env_path}")
    print(f"Load in your shell with: source {env_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
