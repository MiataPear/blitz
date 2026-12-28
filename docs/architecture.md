# Blitz Core Backend Architecture

This repository branch (`feat/core-backend`) implements the **Core Backend** for Blitz—designed to stay strictly decoupled from the custom native UI (`Winit` + `FemtoVG` + `Taffy` + `Cosmic Text` + `AccessKit`) owned by the UI team.

## Workspace Crate Map

| Crate | Stack Components | Responsibility |
| --- | --- | --- |
| `crates/blitz-config` | TOML + Serde | Configuration parsing, defaults, resource-budget validation |
| `crates/blitz-storage` | SQLite + `rusqlite` (bundled, WAL, 2 MiB cache) | Bookmarks CRUD, history recording/search/pruning, lazy session-tab persistence |
| `crates/blitz-core` | Pure Rust | `TabManager` (lazy loading, automatic hibernation, per-tab back/forward stack) and `BoundedCache` (strict entry + byte LRU) |
| `crates/blitz-engine` | Servo + SpiderMonkey boundary | `WebEngine` trait, `IsolationMode`, `EngineConfig`, `MockEngine` for fast CI/Docker testing, `servo_backend` scaffold |
| `crates/blitz-runtime` | Backend facade + DHAT harness | `BrowserController` API (`BrowserCommand`, `BrowserEvent`, `BrowserSnapshot`) + `blitz-backend` headless verification/profiling binary |

## UI Integration Contract (For the UI Branch)

When adding `crates/blitz-ui` / `crates/blitz-app` in the UI branch:

1. Depend only on `blitz-runtime` (plus re-exported types from `blitz-core` / `blitz-engine` / `blitz-config`).
2. Construct `BrowserController::new(config, storage, engine)` on startup and call `restore_session(now)` for zero-cost lazy tab restoration.
3. Dispatch UI interactions through `BrowserController::dispatch(command, now)`:
   - `OpenTab`, `CloseTab`, `ActivateTab`, `Navigate` (auto-resolves URL vs search query + HTTPS-first), `GoBack`, `GoForward`, `Reload`
   - `SetPinned`, `SetScrollY`, `ResizeViewport` (from Taffy viewport layout)
   - `ToggleBookmark`, `TickHibernation`, `SaveSession`
4. Read immutable UI state via `BrowserController::snapshot() -> BrowserSnapshot` (tabs, active URL, `can_go_back` / `can_go_forward`, live/lazy/hibernated tab states, cache usage) and query SQLite via `list_bookmarks`, `search_history`, and `recent_history`.

Because UI crates never touch SQLite queries, hibernation heuristics, or Servo lifecycle internals directly, the UI and backend teams can iterate in parallel with minimal merge conflicts.

## Memory & Security Invariants

- **Lazy tab loading:** Restored and background tabs start in `TabState::Unloaded` (zero engine WebViews allocated until activated).
- **Automatic tab hibernation:** Non-pinned background tabs exceeding `hibernate_after_secs` or `max_live_tabs` transition to `TabState::Hibernated`, triggering `WebEngine::destroy_webview` while retaining URL, title, history stack, and scroll offset.
- **Bounded memory caches:** `BoundedCache<K, V>` enforces strict entry-count and byte caps via deterministic LRU eviction. SQLite runs in WAL mode with `PRAGMA cache_size = -2000` (~2 MiB cap).
- **Process isolation:** `EngineConfig` defaults to `IsolationMode::MultiProcessSandboxed` for Servo's multiprocess + OS-sandboxing boundary.

## Multi-Platform Testing from macOS

- **Docker (Linux CI parity + DHAT profiling):** `docker compose run --rm test`, `lint`, or `dhat`.
- **GitHub Actions (Windows / macOS / Linux):** Every PR runs formatting, strict Clippy (`-D warnings`), workspace tests, and Windows MSVC release builds.
- **Windows profiling:** Build with `--profile profiling` and inspect with Windows Performance Analyzer (WPA), or run DHAT (`--features dhat-heap`) on any OS.
