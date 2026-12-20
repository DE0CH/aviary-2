#!/usr/bin/env python3
"""Prompt securely for the OpenRouter API key, update Talos K8s `aviary-model-secrets`,
and restart `aviary-gateway` so Claude Code picks it up immediately. Never touches Git."""

import getpass
import os
from pathlib import Path
import subprocess
import sys


def main() -> int:
    print("Aviary 2 — OpenRouter API Key Setup (mounted ONLY on aviary-gateway)")
    openrouter_key = getpass.getpass("Enter OpenRouter API Key: ").strip()
    if not openrouter_key:
        print("Error: OpenRouter API key cannot be empty.", file=sys.stderr)
        return 1

    kubeconfig = Path.home() / ".config" / "aviary-2" / "kubeconfig"
    if not kubeconfig.exists():
        print(f"Error: kubeconfig not found at {kubeconfig}", file=sys.stderr)
        return 1

    env = os.environ.copy()
    env["PATH"] = f"{Path.home() / '.local' / 'bin'}:{env.get('PATH', '')}"
    env["KUBECONFIG"] = str(kubeconfig)

    manifest = subprocess.check_output(
        [
            "kubectl", "-n", "aviary", "create", "secret", "generic", "aviary-model-secrets",
            f"--from-literal=AVIARY_OPENROUTER_API_KEY={openrouter_key}",
            "--dry-run=client", "-o", "yaml",
        ],
        text=True,
        env=env,
    )
    subprocess.run(["kubectl", "apply", "-f", "-"], input=manifest, text=True, env=env, check=True)
    subprocess.run(["kubectl", "-n", "aviary", "rollout", "restart", "deployment/aviary-gateway"], env=env, check=True)
    subprocess.run(["kubectl", "-n", "aviary", "rollout", "status", "deployment/aviary-gateway", "--timeout=60s"], env=env, check=True)

    print("\nOpenRouter API key updated on aviary-gateway!")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
