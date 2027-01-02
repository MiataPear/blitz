# Blitz Architecture

Blitz is a native desktop web browser written in Rust focused on minimal RAM/CPU consumption, bounded caches, and automatic tab hibernation—without Electron or Chromium.

## Workspace Crate Map

| Crate | Stack Components | Responsibility |
| --- | --- | --- |
| `crates/blitz-config` | TOML + Serde | Configuration parsing, defaults, resource-budget validation |
| `crates/blitz-storage` | SQLite + `rusqlite` (bundled, WAL, 2 MiB cache) | Bookmarks CRUD, history search/pruning, lazy session-tab persistence |
| `crates/blitz-core` | Pure Rust | `TabManager` (lazy loading, automatic hibernation, per-tab back/forward stack) and `BoundedCache` (strict entry + byte LRU) |
| `crates/blitz-adblock` | Brave's `adblock` + `ureq` | `ContentBlocker` (ads, trackers, counts, pause) and background filter list updates. See [docs/adblock.md](adblock.md). |
| `crates/blitz-engine` | Servo + SpiderMonkey boundary | `WebEngine` trait, `IsolationMode`, `EngineConfig`, `MockEngine`, `servo_backend` scaffold |
| `crates/blitz-runtime` | Backend facade + DHAT harness | `BrowserController` API (`BrowserCommand`, `BrowserEvent`, `BrowserSnapshot`) + `blitz-backend` headless smoke/profiling binary |
| `crates/blitz-ui` | Taffy + FemtoVG + Cosmic Text + AccessKit | Native custom browser chrome (layout, painting, text editing, motion, accessibility; zero window/GL dependencies). See [docs/ui.md](ui.md). |
| `crates/blitz-app` | Winit + Glutin + `accesskit_winit` + `arboard` + DHAT | The `blitz` desktop browser binary, OpenGL context, clipboard, profile directory, and bridge to `BrowserController` |

## UI ↔ Core Backend Boundary

1. `blitz-app` owns `Backend` (wrapping `BrowserController`) and keeps a read-only `UiModel` synchronized after each `BrowserCommand`.
2. `blitz-ui` computes layout with Taffy, paints with FemtoVG + Cosmic Text, and exposes the exact same interactive `Region`s to hit testing, keyboard Tab traversal, and AccessKit.
3. Internal `about:` pages (such as `about:newtab`) are excluded from SQLite browsing history inside `blitz-runtime`.
4. Session tabs (including pinned state) are saved to SQLite on tab changes and restored lazily (`TabState::Unloaded`) on launch.

## Memory & Security Invariants

- **Idle-zero event loop:** Winit uses `ControlFlow::WaitUntil` and sleeps whenever animations/wallpaper are inactive or unfocused.
- **Automatic tab hibernation:** Non-pinned background tabs exceeding `hibernate_after_secs` or `max_live_tabs` transition to `TabState::Hibernated`, triggering `WebEngine::destroy_webview` while retaining URL, title, history stack, and scroll offset. While Blitz uses more than `memory_budget_mb` (800 by default), it puts background tabs to sleep one at a time, oldest first, even below `max_live_tabs`. The page in front, pinned tabs, pages with typed text in a field and a tab left less than five seconds ago stay awake.
- **Large pictures:** Servo keeps every picture at full size. [vendor/servo-pixels](../vendor/servo-pixels/README.md) keeps the shorter side at 1600 pixels at most, while the page still sees the original size. Pictures over 1 MiB are kept as the file they came in and decoded only when they are drawn.
- **Large freed blocks:** On macOS, [vendor/servo-allocator](../vendor/servo-allocator/README.md) takes blocks of 1 MiB and more straight from the system, so freeing them gives the memory back at once.
- **Bounded caches:** `BoundedCache<K, V>` enforces strict entry-count and byte caps via deterministic LRU eviction. SQLite runs in WAL mode with `PRAGMA cache_size = -2000` (~2 MiB cap).
- **Honest protection:** The UI only claims to block ads, and filter lists are only downloaded, when `WebEngine::blocks_requests` is `true`.
- **No sandbox yet:** Web pages run in Blitz's own process on every platform (`IsolationMode::SingleProcess`). A flaw in the web engine that a page can exploit reaches everything Blitz can reach, and a crash closes every tab. The `enable_multiprocess` and `enable_sandbox` settings have no effect: Servo 0.9 starts page processes without a sandbox on Apple Silicon and Windows, and panics if asked for one. Until pages have a restricted process of their own, no feature may act on a page's behalf by default.
- **Pages that can't load:** The error page and the warning for certificates that can't be trusted are in [vendor/servo-default-resources](../vendor/servo-default-resources/README.md). There is no way past the warning.
- **Memory of a quiet window:** Five seconds after the window last changed, or when it can't be seen, `Gpu::release_drawing_buffers` frees what is only needed while drawing: the image of the interface, the page's depth buffer and, on macOS, the window's back buffer. macOS goes on showing the last frame, and the next one draws the interface again. The start page is drawn straight to the window, without an image in between. The window's own depth and stencil buffer is never used, so on macOS it is freed at once.
- **Shared textures:** WebRender collects glyphs and small images in shared textures. They are 1024 pixels wide instead of 2048, so a simple page does not pay for a large one, and a busy page gets more of them.
- **Memory of a quiet page:** Five seconds after a page last drew something, or when the window can't be seen, `WebEngine::release_idle_memory` frees WebRender's textures and glyphs and returns unused heap to the system. The picture on screen stays, and is built again when the page next changes. This needs a small patch to Servo, in [vendor/servo-paint](../vendor/servo-paint/README.md). The patch also pauses CSS animations 20 seconds after the last input to the page, because one endless animation would keep the page from ever going quiet.

## Profiling & Testing

- **Local quality gate:** `./scripts/check.sh` runs `rustfmt`, `clippy --all-features -- -D warnings`, workspace unit + UI interaction tests, and `blitz-backend --smoke`.
- **From commit to release:** `./scripts/harness.py verify` checks a commit, and its `merge` and `release` steps refuse what has not passed. See [harness](../harness/README.md).
- **Memory on real pages (macOS and Linux):** `./scripts/memory.py --save before.json`, then `--compare before.json` after a change. Use it for every change meant to save memory.
- **DHAT heap profiling:**
  ```bash
  cargo run --profile profiling -p blitz-runtime --features dhat-heap -- --smoke
  cargo run --profile profiling -p blitz-app --features dhat-heap
  ```
- **Windows Performance Analyzer (WPA):** Build with `--profile profiling` (optimized + debug symbols) on Windows and capture ETW traces with `wpr`.
