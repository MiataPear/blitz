# Blitz Native UI

The browser chrome from the Figma file "Browser Studies — Split B", drawn natively with a
monochrome dark palette and driven by `blitz-runtime`.

| Crate | Responsibility |
| --- | --- |
| `crates/blitz-ui` | Layout, painting, text, motion, input, and the accessibility tree. Has no window or OpenGL context of its own. |
| `crates/blitz-app` | The `blitz` binary: `winit` window, OpenGL context, clipboard, profile folder, and the bridge to `BrowserController`. |

## Module map (`crates/blitz-ui/src`)

- `theme.rs` — monochrome Split B palette (`ACCENT_MAIN #F6F5F2`, 8 dark surface levels, strokes, radii, `AI_OVERLAY_BREAKPOINT`, `TARGET_MIN`).
- `geometry.rs` — `Rect`, rounded-corner helpers, angled tab paths, and dashed docked tab outlines.
- `icons.rs` — embedded SVG icons (39 assets under `assets/icons/`) with `<defs>` stripping, `<path>`/`<rect rx>`/`<circle>` parsing, and rotation support.
- `motion.rs` — timing curves, `RollingCounter`, `TabFlight` arc, tooltip delay/grace, stagger timings, and reduced-motion fade support.
- `model.rs` — `UiModel`, `DownloadItem`, `DownloadState`, `PageError`, `Protection`, and helpers.
- `scene.rs` — Taffy window band layout, tab collapse (narrow windows), suggestions dropdown, headerless menus vs headered panels, history day grouping, downloads panel, AI panel checklist/conversation/docked tabs, tooltips, and interactive `Region`s.
- `state.rs` — `Ui`, `UiState`, `UiCommand`, keyboard navigation (`Up`/`Down`, `Esc` layering, `Ctrl+J`), AI state/notices, tooltip/copy timers.
- `access.rs` — AccessKit tree built from `Scene::regions`.
- `paint/` — modular FemtoVG painters:
  - `mod.rs` — `Artwork`, `Ui::paint`, shared `Painter` primitives, checkbox, switch, buttons, tooltip, drop shadow, and single-line fields.
  - `chrome.rs` — tabs (including loading/sleeping/narrow/AI-shared states), toolbar, address bar, bookmarks bar, and `More bookmarks`.
  - `page.rs` — start page (neutral butterflies, clock, 56 px search bar, shortcuts, wallpaper controls), error page, and placeholder page.
  - `popovers.rs` — suggestions dropdown, menus/panels, ad blocker monochrome card with rolling digits, and downloads empty/active rows.
  - `ai.rs` — Blitz AI side panel, disconnected state, inline tab checklist, staggered contextual chips, conversation (bubbles, quote cards, actions, notices), docked angled tabs, dynamic 1–5 line composer, and tab flight arc.

## Run it

```bash
cargo run --release -p blitz-app
```

Linux needs a display and OpenGL. Set `BLITZ_PROFILE` to a folder to keep settings, history, and
bookmarks there instead of the platform default.

For design review, the `capture` feature adds the sample session from Figma and one-frame
screenshots:

```bash
cargo run -p blitz-app --features capture -- --demo
cargo run -p blitz-app --features capture -- --capture shield.png --scene shield-paused --size 1440x900
```

Scenes: `new-tab`, `narrow`, `typing-address`, `typing-search`, `menu`, `history`,
`downloads-empty`, `downloads`, `folder`, `more-bookmarks`, `edit`, `shield`, `shield-paused`,
`ai-disconnected`, `ai`, `ai-one-tab`, `ai-two-tabs`, `ai-reading`, `ai-answer`, `ai-error`,
`page-error`, `page`.

## How a frame works

1. The app copies `BrowserController::snapshot()`, bookmarks, and history into a `UiModel`.
2. `Ui::layout` builds a `Scene`. Taffy places the window's bands; offsets inside them come from
   Figma. The scene also lists every interactive `Region`.
3. Hit testing, Tab-key focus, arrow-key navigation, and the AccessKit tree all read those same
   regions, so a control that can be clicked can also be reached by keyboard and screen reader.
4. `Ui::paint` draws the scene with FemtoVG. Text is shaped by Cosmic Text.
5. Input goes to `Ui`, which returns `UiCommand`s. The app runs them and starts again at 1.

## Performance rules

- The event loop sleeps unless something is moving. `Ui::next_frame` says when to wake up.
- Each wallpaper butterfly is rendered to a texture once, then animated as three textured quads.
- The wallpaper runs at 30 fps and stops when the window loses focus, when motion is paused, and
  with "Reduce motion" on.
- Reduced motion stops movement and wallpaper animation while keeping the 180 ms opacity fade.
- System fonts are only scanned when text needs a character the embedded fonts do not have.

## Not connected yet

| Feature | Today | Where to plug it in |
| --- | --- | --- |
| Web pages | Placeholder, because `blitz-engine` only has `MockEngine` | Swap the engine in `blitz-app/src/backend.rs`, draw it in `Scene::page`, and set `UiModel::engine_paints_page` |
| Ad blocking | The switch works; nothing is blocked and counts stay at 0 | Fill `UiModel::protection` and act on `UiState::blocking_paused` |
| Blitz AI | Disconnected state, tab sharing, checklist, and notices work; replies say no model is connected | `Ui::send_prompt` in `blitz-ui/src/state.rs` |
| Downloads | Panel UI works with empty and active rows; commands log only | `UiCommand::{CancelDownload, OpenDownload, RetryDownload}` in `blitz-app/src/app.rs` |

## Fonts and icons

Inter 3.19 is bundled on purpose: it is the release Figma renders this file with, and 4.x has
different widths. Inter and IBM Plex Mono are under the SIL Open Font License; the licences are in
`crates/blitz-ui/assets/fonts`. Icons are Figma's SVG exports stored locally under
`crates/blitz-ui/assets/icons`. The GitHub, Figma, Canvas, and Gmail marks belong to their owners.
