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

skips_servo() {
  [ "${BLITZ_SKIP_SERVO_TESTS:-}" = "1" ]
}

warn_skipped() {
  echo "!!! SKIPPED: the Servo tests on real pages (BLITZ_SKIP_SERVO_TESTS=1). Nothing here has"
  echo "!!! checked that agents work, or are kept from harm, on real pages."
}

if command -v cargo >/dev/null 2>&1; then
  echo "==> Running local native checks ($(rustc --version))"
  echo "--> cargo fmt --all -- --check"
  cargo fmt --all -- --check
  echo "--> cargo clippy --workspace --all-targets --all-features -- -D warnings"
  cargo clippy --workspace --all-targets --all-features -- -D warnings
  echo "--> cargo clippy -p blitz-app --no-default-features --all-targets -- -D warnings"
  cargo clippy -p blitz-app --no-default-features --all-targets -- -D warnings
  # As people build it: on Windows that leaves Servo out.
  echo "--> cargo clippy -p blitz-app --all-targets -- -D warnings"
  cargo clippy -p blitz-app --all-targets -- -D warnings
  echo "--> cargo test --workspace --all-features"
  cargo test --workspace --all-features
  if skips_servo; then
    warn_skipped
  else
    echo "--> Servo tests on real pages (a few minutes)"
    servo_test cargo test -p blitz-engine --features servo-backend --test servo_masks -- --ignored
    servo_test cargo test -p blitz-engine --features servo-backend --test servo_containers -- --ignored
    servo_test cargo test -p blitz-engine --features servo-backend --test servo_wpt -- --ignored
    servo_test cargo test -p blitz-engine --features servo-backend --test servo_page -- --ignored
    case "$(uname -s)" in
      MINGW* | MSYS* | CYGWIN*)
        servo_test cargo test -p blitz-engine --features webview2-backend --test webview2_page -- --ignored
        ;;
    esac
    servo_test cargo test -p blitz-app --features servo-backend -- --ignored
  fi
  echo "--> cargo run -p blitz-runtime -- --smoke"
  cargo run -p blitz-runtime -- --smoke
  if skips_servo; then
    warn_skipped
    echo "==> All other local checks passed"
  else
    echo "==> All local checks passed!"
  fi
elif command -v docker >/dev/null 2>&1; then
  echo "==> Local cargo not found; falling back to Docker checks"
  docker compose run --rm lint
  docker compose run --rm test
  echo "==> All Docker checks passed!"
else
  echo "error: neither cargo nor docker is available on PATH" >&2
  exit 1
fi
