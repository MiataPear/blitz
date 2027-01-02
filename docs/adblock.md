# Blitz Ad Blocking

Blocks ads and trackers before they are downloaded. The matching is done by
[`adblock`](https://github.com/brave/adblock-rust), the engine inside Brave (MPL-2.0, like Blitz).

> **Status:** wired end-to-end into live `ServoEngine` via `WebViewDelegate::load_web_resource`,
> cancelling blocked ad and tracker requests before download while `MockEngine` stays lightweight
> for headless unit tests.

## How it fits together

```text
Servo wants a URL ──> ContentBlocker::check ──> Allow, or Block(Ads | Trackers)
                             ▲        │
      filter lists ──────────┘        └──> BrowserSnapshot::protection ──> Shield panel
   (FilterUpdater thread)
```

| Part | Where |
| --- | --- |
| `ContentBlocker`: decides, counts, pauses | `crates/blitz-adblock/src/blocker.rs` |
| `FilterStore`: lists and compiled caches on disk | `crates/blitz-adblock/src/store.rs` |
| `FilterUpdater`: background download and refresh | `crates/blitz-adblock/src/update.rs` |
| `WebEngine::attach_blocker` / `blocks_requests` | `crates/blitz-engine/src/lib.rs` |
| `BrowserCommand::SetBlockingPaused`, `BrowserController::load_filters`, `ProtectionSnapshot` | `crates/blitz-runtime/src/lib.rs` |

## Rules

- **Lists:** EasyList counts as ads, EasyPrivacy as trackers. They are downloaded, never bundled, so
  they stay fresh and Blitz does not redistribute them.
- **Refresh:** every 4 days, the interval both lists ask for. A failed refresh keeps the old list.
- **Exceptions are shared:** an "allow" rule in one list also overrides a block from the other, unless
  the block is marked `$important`. Without this, sites that the lists deliberately fix would break.
- **Pages always open:** a page the user navigates to is never blocked, only what it loads.
- **Bolt's check comes second:** what the blocker rejects never leaves, so nobody is asked about it.
  Everything else that an agent causes still waits for your OK, even at an address in a list.
- **When unsure, allow:** a URL that cannot be parsed, or one that is not HTTP(S) or WebSocket, loads.
- **Pausing** lasts until the user turns blocking on again or restarts Blitz.
- **Nothing is downloaded or held in memory** while `WebEngine::blocks_requests` is `false`.

## Connecting Servo

1. In `attach_blocker`, keep the `Rc<ContentBlocker>` next to the `WebViewDelegate`.
2. In `WebViewDelegate::load_web_resource`, describe the load as a `ResourceRequest` and call
   `check`. Use `ResourceKind::Document` when `is_for_main_frame` is set, otherwise map
   `destination`. `page_url` is the URL of the tab, not `referrer_url`, which sites can hide.
3. On `Verdict::Block`, call `load.intercept(..).cancel()`, or `finish()` for a frame: Servo forgets
   a cancelled frame, and the page around it would load forever. Otherwise drop `load` and it
   continues.
4. Return `true` from `blocks_requests`. Downloads start and the Shield panel goes live by itself.

WebView2 does the same in its `WebResourceRequested` handler (`webview2_backend.rs`). It can't cancel a
request there, so a blocked one gets an empty answer with status 403.

## Files

In the `filters` folder of the profile:

| File | Contents |
| --- | --- |
| `easylist.txt`, `easyprivacy.txt` | The lists as downloaded. Their modified time is the download time. |
| `*.<arch>.dat` | Compiled form for a fast start. Safe to delete; rebuilt from the text. |

## Try it

```bash
cargo run --release -p blitz-adblock --example check
cargo run --release -p blitz-adblock --example check -- https://ads.example/banner.js https://news.example script
```

This downloads the real lists and prints what would be blocked.

## Alternatives considered

| Option | Why not |
| --- | --- |
| Copy Brave's code into this repository | Blitz would have to maintain it and merge every fix by hand |
| Write a matcher | The filter syntax is large, and mistakes break websites |
| Block by domain in the DNS resolver | Cannot see paths, request types, or which site is asking, so it over- and under-blocks |

## Not included yet

- Hiding the empty space an ad leaves behind (cosmetic filters).
- YouTube ads, which need scripts injected into the page.
- Turning blocking off for a single site.
