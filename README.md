# Blitz

A modern desktop web browser built in Rust for speed, simplicity, and productivity—without Electron.

On Windows, pages are drawn by WebView2, the Chromium that comes with Windows. On macOS and Linux, where WebView2 doesn't exist, Servo draws them. See [docs/architecture.md](docs/architecture.md#web-engines).

## Architecture

- **Core Backend:** `blitz-config` (TOML + Serde), `blitz-storage` (SQLite + `rusqlite`), `blitz-core` (lazy/hibernating `TabManager` + `BoundedCache`), `blitz-engine` (WebView2 on Windows, Servo + SpiderMonkey elsewhere), and `blitz-runtime` (`BrowserController` facade).
- **Native UI:** `blitz-ui` (Taffy layout, FemtoVG painting, Cosmic Text shaping, AccessKit accessibility, motion & input) and `blitz-app` (the `blitz` desktop binary via Winit + OpenGL). See [docs/ui.md](docs/ui.md) and [docs/architecture.md](docs/architecture.md).

## Engineering Priorities

- Minimal RAM and CPU consumption with minimal dependencies
- Native custom UI without Electron
- Automatic tab hibernation and lazy tab loading
- Bounded memory caches (strict entry + byte caps) and 2 MiB SQLite WAL cache
- Security and process isolation (`IsolationMode::MultiProcessSandboxed`)
- Windows-first CI and delivery with full cross-platform support (macOS & Linux)

## Quick Start

### Run Blitz Desktop Browser (Native Rust)

```bash
# Launch the native Blitz desktop browser
cargo run --release -p blitz-app

# Launch with the Figma sample session (in-memory throwaway profile)
cargo run -p blitz-app --features capture -- --demo

# Render a one-frame design review screenshot
cargo run -p blitz-app --features capture -- --capture preview.png --scene new-tab --size 1440x900
```

To try Bolt's agents without a model, see "Try it without a model" in [docs/ui.md](docs/ui.md).

Set `BLITZ_PROFILE` to a custom directory to isolate settings, history, and bookmarks.

### Local Quality Gate (Native Rust or Docker fallback)

```bash
./scripts/check.sh
```

Runs `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, the tests on real pages with both engines, and `blitz-backend --smoke`. On Windows, run it from Git Bash; those tests stay off your screen.

### Docker Verification & DHAT Profiling

```bash
docker compose run --rm test
docker compose run --rm lint
docker compose run --rm dhat
```

## Fast Cross-Platform Releases

- **Windows (`x86_64`) + Linux (`x86_64`, `arm64`)** build automatically on GitHub Actions when you push a version tag (`git tag v0.2.0 && git push origin v0.2.0`).
- **macOS (`arm64` Apple Silicon + `x86_64` Intel)** build locally on your MacBook and attach directly to the GitHub Release (with merged `SHA256SUMS.txt`), bypassing slow GitHub macOS runner queues:

```bash
# Dry-run local macOS arm64 + x86_64 release build
./scripts/release-macos.sh v0.2.0 --dry-run

# Build & upload macOS archives to GitHub Release v0.2.0
./scripts/release-macos.sh v0.2.0
```

GitHub macOS runners remain available on demand via **Actions → Release → Run workflow → `include_macos: true`**.
