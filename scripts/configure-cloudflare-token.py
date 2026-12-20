#!/usr/bin/env python3
"""Prompt securely for a Cloudflare API token, verify it, and save to ~/.config/aviary-2/cloudflare.env (0600)."""

import getpass
import json
import os
from pathlib import Path
import stat
import sys
import urllib.error
import urllib.request


def verify_token(token: str) -> tuple[bool, str]:
    req = urllib.request.Request(
        "https://api.cloudflare.com/client/v4/user/tokens/verify",
        headers={
            "Authorization": f"Bearer {token}",
            "Accept": "application/json",
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=10) as resp:
            data = json.loads(resp.read().decode("utf-8"))
            if data.get("success"):
                status = data.get("result", {}).get("status", "unknown")
                return True, f"Valid Cloudflare token (status: {status})"
            return False, f"Cloudflare verification returned failure: {data}"
    except urllib.error.HTTPError as e:
        return False, f"Cloudflare API rejected token (HTTP {e.code})"
    except Exception as e:
        return False, f"Failed to reach Cloudflare API: {e}"


def main() -> int:
    print("Aviary 2 — Cloudflare API Token Setup (never committed to Git)")
    token = getpass.getpass("Enter your Cloudflare API token: ").strip()
    if not token:
        print("Error: token cannot be empty.", file=sys.stderr)
        return 1

    ok, msg = verify_token(token)
    print(msg)
    if not ok:
        return 1

    config_dir = Path.home() / ".config" / "aviary-2"
    config_dir.mkdir(parents=True, exist_ok=True)
    os.chmod(config_dir, stat.S_IRWXU)

    env_path = config_dir / "cloudflare.env"
    env_path.write_text(f"export CLOUDFLARE_API_TOKEN='{token}'\n", encoding="utf-8")
    os.chmod(env_path, stat.S_IRUSR | stat.S_IWUSR)

    print(f"\nSaved securely (chmod 600) to: {env_path}")
    print(f"Load in your shell with: source {env_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
