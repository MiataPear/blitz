#!/usr/bin/env bash
# Build macOS (Apple Silicon + Intel) release archives locally on a Mac and upload them
# to a GitHub Release—bypassing GitHub's slow macOS runner queue.
#
# Usage:
#   ./scripts/release-macos.sh <tag> [--dry-run] [--skip-checks]
#
# Examples:
#   ./scripts/release-macos.sh v0.1.0 --dry-run
#   ./scripts/release-macos.sh v0.2.0
set -euo pipefail

export PATH="${HOME}/.cargo/bin:${PATH}"

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "error: scripts/release-macos.sh must be run on macOS" >&2
  exit 1
fi

if [[ $# -lt 1 ]]; then
  echo "Usage: $0 <tag> [--dry-run] [--skip-checks]" >&2
  exit 1
fi

TAG="$1"
shift

DRY_RUN=false
SKIP_CHECKS=false
for arg in "$@"; do
  case "${arg}" in
    --dry-run) DRY_RUN=true ;;
    --skip-checks) SKIP_CHECKS=true ;;
    *)
      echo "error: unknown option '${arg}'" >&2
      exit 1
      ;;
  esac
done

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT_DIR}"

if ! command -v cargo >/dev/null 2>&1 || ! command -v rustup >/dev/null 2>&1; then
  echo "error: rustup and cargo must be installed locally on macOS" >&2
  exit 1
fi

if [[ "${DRY_RUN}" == "false" ]]; then
  if ! command -v gh >/dev/null 2>&1; then
    echo "error: GitHub CLI (gh) is required to upload releases" >&2
    exit 1
  fi
  if ! git diff --quiet || ! git diff --cached --quiet; then
    echo "error: working tree has uncommitted changes; commit or pass --dry-run" >&2
    exit 1
  fi
  if git rev-parse -q --verify "refs/tags/${TAG}" >/dev/null; then
    TAG_SHA="$(git rev-list -n 1 "refs/tags/${TAG}")"
    HEAD_SHA="$(git rev-parse HEAD)"
    if [[ "${TAG_SHA}" != "${HEAD_SHA}" ]]; then
      echo "error: HEAD (${HEAD_SHA:0:7}) does not match tag ${TAG} (${TAG_SHA:0:7})" >&2
      echo "       Checkout ${TAG} first or pass --dry-run." >&2
      exit 1
    fi
  fi
fi

# Auto-detect desktop app once the UI branch merges `crates/blitz-app`.
if [[ -f "crates/blitz-app/Cargo.toml" ]]; then
  RELEASE_PACKAGE="blitz-app"
  RELEASE_BIN="blitz"
else
  RELEASE_PACKAGE="blitz-runtime"
  RELEASE_BIN="blitz-backend"
fi

if [[ "${SKIP_CHECKS}" == "false" ]]; then
  ./scripts/check.sh
fi

for target in aarch64-apple-darwin x86_64-apple-darwin; do
  if ! rustup target list --installed | grep -qx "${target}"; then
    echo "==> Installing missing Rust target: ${target}"
    rustup target add "${target}"
  fi
done

OUT_DIR="${ROOT_DIR}/target/macos-release/${TAG}"
rm -rf "${OUT_DIR}"
mkdir -p "${OUT_DIR}"

ARCHIVES=()
for pair in "aarch64-apple-darwin:macos-arm64" "x86_64-apple-darwin:macos-x86_64"; do
  TARGET="${pair%%:*}"
  LABEL="${pair##*:}"
  echo "==> Building ${RELEASE_BIN} for ${LABEL} (${TARGET})"
  cargo build --release --locked \
    --target "${TARGET}" \
    -p "${RELEASE_PACKAGE}" \
    --bin "${RELEASE_BIN}"

  STAGE="${RELEASE_BIN}-${TAG}-${LABEL}"
  mkdir -p "${OUT_DIR}/${STAGE}"
  cp "target/${TARGET}/release/${RELEASE_BIN}" "${OUT_DIR}/${STAGE}/"
  cp README.md "${OUT_DIR}/${STAGE}/"
  tar -C "${OUT_DIR}" -czf "${OUT_DIR}/${STAGE}.tar.gz" "${STAGE}"
  rm -rf "${OUT_DIR}/${STAGE}"
  ARCHIVES+=("${OUT_DIR}/${STAGE}.tar.gz")
done

(
  cd "${OUT_DIR}"
  shasum -a 256 ./*.tar.gz | sed 's| \./| |' > SHA256SUMS.macos.txt
)

echo "==> Built macOS release artifacts in ${OUT_DIR}:"
cat "${OUT_DIR}/SHA256SUMS.macos.txt"

if [[ "${DRY_RUN}" == "true" ]]; then
  echo "==> Dry run complete (skipped GitHub Release upload)."
  exit 0
fi

REPO="${BLITZ_GITHUB_REPO:-MiataPear/blitz}"
MERGED_SUMS="${OUT_DIR}/SHA256SUMS.txt"

if gh release view "${TAG}" --repo "${REPO}" >/dev/null 2>&1; then
  echo "==> Updating existing GitHub Release ${TAG} on ${REPO}"
  if gh release download "${TAG}" --repo "${REPO}" --pattern "SHA256SUMS.txt" --dir "${OUT_DIR}" --clobber >/dev/null 2>&1; then
    grep -vE -- '-macos-(arm64|x86_64)\.tar\.gz$' "${OUT_DIR}/SHA256SUMS.txt" > "${OUT_DIR}/SHA256SUMS.base.txt" || true
    cat "${OUT_DIR}/SHA256SUMS.base.txt" "${OUT_DIR}/SHA256SUMS.macos.txt" | sort -k2 > "${MERGED_SUMS}"
  else
    cp "${OUT_DIR}/SHA256SUMS.macos.txt" "${MERGED_SUMS}"
  fi
  gh release upload "${TAG}" "${ARCHIVES[@]}" "${MERGED_SUMS}" --repo "${REPO}" --clobber
else
  echo "==> Creating new GitHub Release ${TAG} on ${REPO}"
  cp "${OUT_DIR}/SHA256SUMS.macos.txt" "${MERGED_SUMS}"
  gh release create "${TAG}" "${ARCHIVES[@]}" "${MERGED_SUMS}" \
    --repo "${REPO}" \
    --title "Blitz ${TAG}" \
    --generate-notes
fi

echo "==> Published macOS release archives for ${TAG}!"
