# Blitz

A modern desktop web browser built in Rust for speed, simplicity, and productivity—without Electron or Chromium.

## Architecture Split

- **Core Backend (this workspace):** `blitz-config`, `blitz-storage`, `blitz-core`, `blitz-engine` (Servo + SpiderMonkey boundary), and `blitz-runtime` (`BrowserController` facade).
- **Native UI (separate `frontend` branch):** Consumes `blitz-runtime` (`BrowserCommand` / `BrowserSnapshot`) to render custom chrome with `Winit`, `FemtoVG`, `Taffy`, `Cosmic Text`, and `AccessKit`.

## Quick Start

### Interactive Core Backend Demo (Native Rust)

```bash
# Start interactive clickable web demo at http://127.0.0.1:7878
cargo run -p blitz-runtime -- --demo

# Or use the interactive terminal REPL
cargo run -p blitz-runtime -- --cli
```

### Local Quality Gate (Native Rust or Docker fallback)

```bash
./scripts/check.sh
```

Runs `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `blitz-backend --smoke`.

### Docker Verification & DHAT Profiling

```bash
docker compose run --rm test
docker compose run --rm lint
docker compose run --rm dhat
```

## Fast Cross-Platform Releases (Bypassing Slow GitHub macOS Queues)

- **Windows (`x86_64`) + Linux (`x86_64`, `arm64`)** build automatically on GitHub Actions in ~2 minutes when you push a version tag (`git tag v0.2.0 && git push origin v0.2.0`).
- **macOS (`arm64` Apple Silicon + `x86_64` Intel)** build locally on your MacBook in seconds and attach directly to the GitHub Release (with merged `SHA256SUMS.txt`):

```bash
# Dry-run local macOS arm64 + x86_64 release build
./scripts/release-macos.sh v0.1.0 --dry-run

# Build & upload macOS archives to GitHub Release v0.1.0
./scripts/release-macos.sh v0.1.0
```

GitHub macOS runners remain available on demand via **Actions → Release → Run workflow → `include_macos: true`**.

See [docs/architecture.md](docs/architecture.md) for crate boundaries, the UI integration contract, and profiling workflows.
