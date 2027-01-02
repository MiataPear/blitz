# Blitz Architecture

Blitz is a native desktop web browser written in Rust focused on minimal RAM/CPU consumption, bounded caches, automatic tab hibernation, and process isolation—without Electron. Chromium is only there for those who choose it, as Windows' own WebView2.

## Workspace Crate Map

| Crate | Stack Components | Responsibility |
| --- | --- | --- |
| `crates/blitz-config` | TOML + Serde | Configuration parsing, defaults, resource-budget validation |
| `crates/blitz-storage` | SQLite + `rusqlite` (bundled, WAL, 2 MiB cache) | Bookmarks CRUD, history search/pruning, lazy session-tab persistence |
| `crates/blitz-core` | Pure Rust | `TabManager` (lazy loading, automatic hibernation, per-tab back/forward stack) and `BoundedCache` (strict entry + byte LRU) |
| `crates/blitz-adblock` | Brave's `adblock` + `ureq` | `ContentBlocker` (ads, trackers, counts, pause) and background filter list updates. See [docs/adblock.md](adblock.md). |
| `crates/blitz-engine` | WebView2 on Windows, Servo + SpiderMonkey elsewhere | `WebEngine` trait, `IsolationMode`, `EngineConfig`, `MockEngine`, `servo_backend`, `webview2_backend`, and `acting` and `page.js`, which agents use with both |
| `crates/blitz-runtime` | Backend facade + DHAT harness | `BrowserController` API (`BrowserCommand`, `BrowserEvent`, `BrowserSnapshot`) + `blitz-backend` headless smoke/profiling binary |
| `crates/blitz-assistant` | `ureq` + the system's key store | Bolt's connection to an OpenAI-compatible endpoint: streamed replies, tool calls, saved keys. See [docs/ui.md](ui.md). |
| `crates/blitz-agent` | Pure Rust + `psl` | What Bolt's agents may do on web pages: a state machine from `Input` to `Output` with the safety rules, without a window, network or engine |
| `crates/blitz-voice` | tinyasr, only with the `voice` feature | Turns speech into text on this PC |
| `crates/blitz-ui` | Taffy + FemtoVG + Cosmic Text + AccessKit | Native custom browser chrome (layout, painting, text editing, motion, accessibility; zero window/GL dependencies). See [docs/ui.md](ui.md). |
| `crates/blitz-app` | Winit + Glutin + `accesskit_winit` + `arboard` + DHAT | The `blitz` desktop browser binary, OpenGL context, clipboard, profile directory, and bridge to `BrowserController` |

## UI ↔ Core Backend Boundary

1. `blitz-app` owns `Backend` (wrapping `BrowserController`) and keeps a read-only `UiModel` synchronized after each `BrowserCommand`.
2. `blitz-ui` computes layout with Taffy, paints with FemtoVG + Cosmic Text, and exposes the exact same interactive `Region`s to hit testing, keyboard Tab traversal, and AccessKit.
3. Internal `about:` pages (such as `about:newtab`) are excluded from SQLite browsing history inside `blitz-runtime`.
4. Session tabs (including pinned state) are saved to SQLite on tab changes and restored lazily (`TabState::Unloaded`) on launch.

## Web engines

WebView2 draws pages on Windows, and Servo on macOS and Linux. `blitz-app/build.rs` picks it when Blitz is built. A Windows build has no Servo in it at all.

WebView2 comes with Windows 11 and most of Windows 10. If it isn't there or doesn't start, Blitz opens all the same and says in the page area what to do.

To work on the Servo side on Windows, run `cargo run -p blitz-app --no-default-features --features servo-backend`.

| | Servo | WebView2 |
| --- | --- | --- |
| Draws pages | Into Blitz's own GPU buffer | Into a DirectComposition layer under the interface (`blitz-app/src/layers.rs`) |
| Keyboard | Blitz passes keys on | The page has the keyboard itself. `listener.js` tells Blitz that someone typed, so that agents let go |
| What leaves a page is held by | `WebViewDelegate` | `WebResourceRequested`, and DevTools' `Fetch` for the first page of a new window |
| Redirects | Held without an address | Held with their address |
| Profile | The profile folder | `webview2` in the profile folder: cookies and sign-ins are not those of a Servo build |
| Full screen | Not yet | The page gets the whole window, and a notice says that Esc leaves it |

Known limits of WebView2: when a person types while an agent works, the first key reaches the page before the agent lets go. Typing inside nested frames isn't noticed. Blitz closes if Windows resets the graphics card.

## Memory & Security Invariants

- **Idle-zero event loop:** Winit uses `ControlFlow::WaitUntil` and sleeps whenever animations/wallpaper are inactive or unfocused.
- **Automatic tab hibernation:** Non-pinned background tabs exceeding `hibernate_after_secs` or `max_live_tabs` transition to `TabState::Hibernated`, triggering `WebEngine::destroy_webview` while retaining URL, title, history stack, and scroll offset.
- **Bounded caches:** `BoundedCache<K, V>` enforces strict entry-count and byte caps via deterministic LRU eviction. SQLite runs in WAL mode with `PRAGMA cache_size = -2000` (~2 MiB cap).
- **Honest protection:** The UI only claims to block ads, and filter lists are only downloaded, when `WebEngine::blocks_requests` is `true`.
- **Process isolation:** `EngineConfig` defaults to `IsolationMode::MultiProcessSandboxed` for Servo's multiprocess + OS-sandboxing boundary.

## Profiling & Testing

- **Altered engine parts:** `vendor/` has copies of four Servo crates with small changes, such as size container queries and picture masks. `vendor/README.md` says which, why, and what to do with a new Servo version.
- **Local quality gate:** `./scripts/check.sh` runs `rustfmt`, `clippy --all-features -- -D warnings`, workspace unit + UI interaction tests, the Servo and WebView2 tests on real pages (on Windows on a hidden desktop), and `blitz-backend --smoke`.
- **DHAT heap profiling:**
  ```bash
  cargo run --profile profiling -p blitz-runtime --features dhat-heap -- --smoke
  cargo run --profile profiling -p blitz-app --features dhat-heap
  ```
- **Windows Performance Analyzer (WPA):** Build with `--profile profiling` (optimized + debug symbols) on Windows and capture ETW traces with `wpr`.
