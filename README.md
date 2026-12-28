# Blitz

A modern desktop web browser built in Rust for speed, simplicity, and productivity—without Electron or Chromium.

## Architecture Split

- **Core Backend (this workspace):** `blitz-config`, `blitz-storage`, `blitz-core`, `blitz-engine` (Servo + SpiderMonkey boundary), and `blitz-runtime` (`BrowserController` facade).
- **Native UI:** `blitz-ui` (chrome) and `blitz-app` (the `blitz` binary) consume `blitz-runtime` (`BrowserCommand` / `BrowserSnapshot`) and render with `Winit`, `FemtoVG`, `Taffy`, `Cosmic Text`, and `AccessKit`. See [docs/ui.md](docs/ui.md).

## Engineering Priorities

- Minimal RAM and CPU consumption with minimal dependencies
- Automatic tab hibernation and lazy tab loading
- Bounded memory caches (strict entry + byte caps) and 2 MiB SQLite WAL cache
- Security and process isolation (`IsolationMode::MultiProcessSandboxed`)
- Windows-first CI and delivery with full cross-platform support (macOS & Linux)

## Quick Start

### Option A: Test on macOS using Docker (no local Rust required)

```bash
# Run all workspace unit/integration tests + headless smoke check
docker compose run --rm test

# Run rustfmt and strict clippy (-D warnings)
docker compose run --rm lint

# Run DHAT heap profiling smoke test (generates dhat-heap.json)
docker compose run --rm dhat
```

### Option B: Native Local Build (macOS / Windows / Linux)

Install Rust via [rustup](https://rustup.rs/), then:

```bash
cargo test --workspace
cargo run -p blitz-runtime -- --smoke
cargo run --release -p blitz-app   # the browser window
```

See [docs/architecture.md](docs/architecture.md) for crate boundaries, the UI integration contract, and profiling workflows.

## Cross-Platform Releases

[.github/workflows/release.yml](.github/workflows/release.yml) builds release archives and `SHA256SUMS.txt` for **Windows (`x86_64`)**, **macOS (`arm64` + `x86_64`)**, and **Linux (`x86_64` + `arm64`)**:

- **Publish a GitHub Release:** push a version tag (e.g., `git tag v0.1.0 && git push origin v0.1.0`).
- **Dry-run build without tagging:** trigger the **Release** workflow manually via GitHub Actions (**Run workflow**) to download all 5 platform archives from the `blitz-release-bundle` artifact.

