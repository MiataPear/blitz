#!/usr/bin/env bash
# Local quality gate for Blitz Core Backend.
# Uses native Rust (`cargo`) when installed, or falls back to Docker automatically.
set -euo pipefail

export PATH="${HOME}/.cargo/bin:${PATH}"

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT_DIR}"

if command -v cargo >/dev/null 2>&1; then
  echo "==> Running local native checks ($(rustc --version))"
  echo "--> python3 -m unittest discover scripts"
  python3 -m unittest discover scripts
  echo "--> cargo fmt --all -- --check"
  cargo fmt --all -- --check
  echo "--> cargo clippy --workspace --all-targets --all-features -- -D warnings"
  cargo clippy --workspace --all-targets --all-features -- -D warnings
  echo "--> cargo clippy -p blitz-app --no-default-features --all-targets -- -D warnings"
  cargo clippy -p blitz-app --no-default-features --all-targets -- -D warnings
  echo "--> cargo test --workspace --all-features"
  cargo test --workspace --all-features
  echo "--> cargo run -p blitz-runtime -- --smoke"
  cargo run -p blitz-runtime -- --smoke
  echo "==> All local checks passed!"
elif command -v docker >/dev/null 2>&1; then
  echo "==> Local cargo not found; falling back to Docker checks"
  docker compose run --rm lint
  docker compose run --rm test
  echo "==> All Docker checks passed!"
else
  echo "error: neither cargo nor docker is available on PATH" >&2
  exit 1
fi
