#!/usr/bin/env python3
"""
Generate an Ed25519 signing keypair for RustDesk custom GitHub Releases auto-update.

Usage:
    python scripts/setup_custom_release_keys.py

Put the printed values into your GitHub repository:
  - Settings -> Secrets and variables -> Actions -> Secrets:
      RUSTDESK_UPDATE_ED25519_SEED
  - Settings -> Secrets and variables -> Actions -> Variables:
      RUSTDESK_UPDATE_ED25519_PUBLIC_KEY
"""

import base64
import sys

try:
    from cryptography.hazmat.primitives import serialization
    from cryptography.hazmat.primitives.asymmetric import ed25519
except ImportError:
    print(
        "Missing 'cryptography' package. Install it first:\n"
        "    pip install cryptography\n",
        file=sys.stderr,
    )
    sys.exit(1)


def main():
    private_key = ed25519.Ed25519PrivateKey.generate()
    seed = private_key.private_bytes(
        encoding=serialization.Encoding.Raw,
        format=serialization.PrivateFormat.Raw,
        encryption_algorithm=serialization.NoEncryption(),
    )
    public_bytes = private_key.public_key().public_bytes(
        encoding=serialization.Encoding.Raw,
        format=serialization.PublicFormat.Raw,
    )

    seed_b64 = base64.b64encode(seed).decode("ascii")
    pub_b64 = base64.b64encode(public_bytes).decode("ascii")

    print("=== RustDesk Custom Auto-Update Ed25519 Keypair ===\n")
    print("1) GitHub Actions Secret (保密，切勿提交到仓库):")
    print(f"   Name : RUSTDESK_UPDATE_ED25519_SEED")
    print(f"   Value: {seed_b64}\n")
    print("2) GitHub Actions Variable (公开，打包进客户端用于验签):")
    print(f"   Name : RUSTDESK_UPDATE_ED25519_PUBLIC_KEY")
    print(f"   Value: {pub_b64}\n")
    print("3) 可选：本地编译时设置环境变量:")
    print(f'   $env:CUSTOM_UPDATE_GITHUB_REPO = "你的用户名/你的仓库名"')
    print(f'   $env:CUSTOM_UPDATE_ED25519_PUBLIC_KEY = "{pub_b64}"')


if __name__ == "__main__":
    main()
