#!/usr/bin/env python3
"""Prompt securely for Cloudflare Access + OpenRouter API key, auto-generate internal Aviary 2
shared secrets, and wire them directly into Cloudflare Worker secrets and Talos K8s Secrets.
Zero secrets are ever written to Git."""

import getpass
import os
from pathlib import Path
import secrets
import stat
import subprocess
import sys


def run_checked(cmd: list[str], *, input_text: str | None = None, env: dict[str, str] | None = None) -> None:
    proc = subprocess.run(
        cmd,
        input=input_text,
        text=True,
        env=env,
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"Command failed ({proc.returncode}): {' '.join(cmd)}")


def load_env_file(path: Path, env: dict[str, str]) -> None:
    if not path.exists():
        return
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("export "):
            line = line[len("export "):]
        if "=" in line:
            k, v = line.split("=", 1)
            env[k.strip()] = v.strip().strip("'\"")


def main() -> int:
    print("Aviary 2 — Cloudflare Access & OpenRouter Secrets Setup")
    print("Auto-generates internal service auth secrets and pushes directly to Cloudflare + Talos K8s.\n")

    cf_team_domain = input("Cloudflare Access Team Domain (e.g. yourteam.cloudflareaccess.com): ").strip()
    cf_aud = input("Cloudflare Access Application AUD tag: ").strip()
    openrouter_key = getpass.getpass("OpenRouter API Key (for Claude Code, optional): ").strip()

    config_dir = Path.home() / ".config" / "aviary-2"
    config_dir.mkdir(parents=True, exist_ok=True)
    os.chmod(config_dir, stat.S_IRWXU)

    # Reuse or generate 4 random 32-byte shared internal secrets
    shared_path = config_dir / "shared-secrets.env"
    shared: dict[str, str] = {}
    load_env_file(shared_path, shared)
    for key in [
        "AVIARY_EDGE_AUTH_SECRET",
        "AVIARY_GATEWAY_AUTH_SECRET",
        "AVIARY_INTERNAL_AUTH_SECRET",
        "AVIARY_SESSION_SIGNING_SECRET",
    ]:
        shared.setdefault(key, secrets.token_hex(32))

    shared_path.write_text(
        "".join(f"export {k}='{v}'\n" for k, v in shared.items()),
        encoding="utf-8",
    )
    os.chmod(shared_path, stat.S_IRUSR | stat.S_IWUSR)

    env = os.environ.copy()
    env["PATH"] = f"{Path.home() / '.local' / 'bin'}:{env.get('PATH', '')}"
    load_env_file(config_dir / "cloudflare.env", env)
    kubeconfig = config_dir / "kubeconfig"
    if kubeconfig.exists():
        env["KUBECONFIG"] = str(kubeconfig)

    # 1. Push secrets to Cloudflare Edge Worker
    if env.get("CLOUDFLARE_API_TOKEN"):
        print("\nPushing secrets to Cloudflare Worker (aviary-2-edge)...")
        cf_secrets = {
            "AVIARY_EDGE_AUTH_SECRET": shared["AVIARY_EDGE_AUTH_SECRET"],
            "AVIARY_INTERNAL_AUTH_SECRET": shared["AVIARY_INTERNAL_AUTH_SECRET"],
        }
        if cf_team_domain:
            cf_secrets["CF_ACCESS_TEAM_DOMAIN"] = cf_team_domain
        if cf_aud:
            cf_secrets["CF_ACCESS_AUD"] = cf_aud

        worker_dir = Path("/home/admin/aviary-2/edge-cloudflare")
        for name, val in cf_secrets.items():
            proc = subprocess.run(
                ["npx", "wrangler", "secret", "put", name],
                cwd=worker_dir,
                input=val + "\n",
                text=True,
                env=env,
                check=False,
            )
            if proc.returncode != 0:
                print(f"Warning: failed to set Cloudflare secret {name}", file=sys.stderr)
    else:
        print("Skipping Cloudflare secrets (~/.config/aviary-2/cloudflare.env not found)")

    # 2. Push secrets to Talos Kubernetes (`aviary` namespace)
    if kubeconfig.exists():
        print("\nPushing Kubernetes Secrets to Talos cluster (namespace: aviary)...")
        subprocess.run(
            ["kubectl", "create", "namespace", "aviary"],
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            check=False,
        )

        runtime_cmd = [
            "kubectl", "-n", "aviary", "create", "secret", "generic", "aviary-runtime-secrets",
            f"--from-literal=AVIARY_EDGE_AUTH_SECRET={shared['AVIARY_EDGE_AUTH_SECRET']}",
            f"--from-literal=AVIARY_GATEWAY_AUTH_SECRET={shared['AVIARY_GATEWAY_AUTH_SECRET']}",
            f"--from-literal=AVIARY_INTERNAL_AUTH_SECRET={shared['AVIARY_INTERNAL_AUTH_SECRET']}",
            f"--from-literal=AVIARY_SESSION_SIGNING_SECRET={shared['AVIARY_SESSION_SIGNING_SECRET']}",
            "--dry-run=client", "-o", "yaml",
        ]
        yaml_out = subprocess.check_output(runtime_cmd, text=True, env=env)
        run_checked(["kubectl", "apply", "-f", "-"], input_text=yaml_out, env=env)

        model_cmd = [
            "kubectl", "-n", "aviary", "create", "secret", "generic", "aviary-model-secrets",
            f"--from-literal=AVIARY_OPENROUTER_API_KEY={openrouter_key}",
            "--dry-run=client", "-o", "yaml",
        ]
        model_yaml = subprocess.check_output(model_cmd, text=True, env=env)
        run_checked(["kubectl", "apply", "-f", "-"], input_text=model_yaml, env=env)

        # Ensure placeholder aviary-aws-orchestrator exists until AWS OpenTofu populates real keys
        aws_check = subprocess.run(
            ["kubectl", "-n", "aviary", "get", "secret", "aviary-aws-orchestrator"],
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            check=False,
        )
        if aws_check.returncode != 0:
            aws_placeholder = subprocess.check_output(
                [
                    "kubectl", "-n", "aviary", "create", "secret", "generic", "aviary-aws-orchestrator",
                    "--from-literal=AVIARY_COMPUTE_BACKEND=local",
                    "--dry-run=client", "-o", "yaml",
                ],
                text=True,
                env=env,
            )
            run_checked(["kubectl", "apply", "-f", "-"], input_text=aws_placeholder, env=env)

        print("Secrets applied to Talos K8s cleanly!")
    else:
        print("Skipping Kubernetes secrets (kubeconfig not found)")

    print("\nAll done!")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
