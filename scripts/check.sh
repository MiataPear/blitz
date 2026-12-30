#!/usr/bin/env bash
# Local quality gate for Blitz Core Backend.
# Uses native Rust (`cargo`) when installed, or falls back to Docker automatically.
set -euo pipefail

export PATH="${HOME}/.cargo/bin:${PATH}"

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT_DIR}"

# Servo opens windows. On Windows they go to a desktop that nobody sees, so they can't take the
# keyboard from whoever is working.
servo_test() {
  case "$(uname -s)" in
    MINGW* | MSYS* | CYGWIN*)
      powershell -NoProfile -ExecutionPolicy Bypass -File scripts/hidden-desktop.ps1 "$*"
      ;;
    *) "$@" ;;
  esac
}

if command -v cargo >/dev/null 2>&1; then
  echo "==> Running local native checks ($(rustc --version))"
  echo "--> cargo fmt --all -- --check"
  cargo fmt --all -- --check
  echo "--> cargo clippy --workspace --all-targets --all-features -- -D warnings"
  cargo clippy --workspace --all-targets --all-features -- -D warnings
  echo "--> cargo clippy -p blitz-app --no-default-features --all-targets -- -D warnings"
  cargo clippy -p blitz-app --no-default-features --all-targets -- -D warnings
  echo "--> cargo test --workspace --all-features"
  cargo test --workspace --all-features
  echo "--> Servo tests on real pages (a few minutes)"
  servo_test cargo test -p blitz-engine --features servo-backend --test servo_page -- --ignored
  servo_test cargo test -p blitz-app -- --ignored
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
