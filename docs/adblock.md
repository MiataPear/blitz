# Blitz Ad Blocking

Blocks ads and trackers before they are downloaded. The matching is done by
[`adblock`](https://github.com/brave/adblock-rust), the engine inside Brave (MPL-2.0, like Blitz).

Servo's HTTP(S) resource callbacks now enforce the blocker for pages and for requests
without an associated tab (including worker loads). The shield shows whether the engine
is connected, whether lists are ready, and actual session counts.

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
- **When unsure, allow:** a URL that cannot be parsed, or one that is not HTTP(S) or WebSocket, loads.
- **Pausing** lasts until the user turns blocking on again or restarts Blitz.
- **Nothing is downloaded or held in memory** while `WebEngine::blocks_requests` is `false`.

## Servo integration

- `ServoEngine::attach_blocker` shares the controller's blocker with both the WebView delegate
  and the global Servo delegate. Replacing lists and pausing apply immediately to both.
- Fetch destination metadata selects script/image/frame/fetch/etc. rules. Top-level documents
  remain allowed. We track the tab URL through navigation and redirects so a site's
  `Referrer-Policy: no-referrer` does not break first-party matching. Loads without a tab use
  their referrer when available, or the blocker's unknown-source fallback.
- Rejected loads call `load.intercept(..).cancel()` before the HTTP request is sent.
- Servo's parser prefetches scripts, images, and stylesheets, then requests them again. Both
  attempts are cancelled, but the shield counts each URL once per page load.
- Updates start after the window attaches Servo, rather than while the mock engine is active.
  Cached lists are installed before restoring live pages. Filter storage follows the backend's
  explicit profile path; throwaway sessions do not read the user's cache.
- The controller detects counter changes even when no title, navigation, or frame event arrives,
  so late fetches refresh the shield.

On a new profile, protection is incomplete until the initial download finishes. The shield
shows **Blocking starting** during this period. Reload an already-open page after lists are
ready. A failed update retains any previous lists; an offline profile with no cache cannot
block yet. A mock-only build shows **Blocking unavailable**.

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

Run the local live-engine regression test on a machine with a display/GL connection:

```bash
cargo test -p blitz-engine --features servo-backend servo_cancels_ads -- --ignored --nocapture
```

It serves a local page with scripts, an iframe, and a worker fetch; verifies that blocked URLs
never reach the server; checks same-site matching with no referrer; and verifies that pausing
restores the requests. It does not contact public ad servers.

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
- WebSocket interception: the matcher supports it, but Servo 0.9 exposes HTTP(S) loads through
  this callback, not WebSocket handshakes.
- Exact beacon typing: Servo exposes beacons as an empty Fetch destination, so they use
  fetch rules. Domain rules still apply.

See [privacy.md](privacy.md) for the native privacy controls inspired by CloakBrowser's approach.
