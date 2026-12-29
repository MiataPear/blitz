# Blitz Native UI

The browser chrome from the Figma file "Browser Studies — Split B" (design 07), drawn natively and
driven by `blitz-runtime`.

| Crate | Responsibility |
| --- | --- |
| `crates/blitz-ui` | Layout, painting, text, motion, input, and the accessibility tree. Has no window or OpenGL context of its own. |
| `crates/blitz-app` | The `blitz` binary: `winit` window, OpenGL context, clipboard, profile folder, and the bridge to `BrowserController`. |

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

Scenes: `new-tab`, `shield`, `shield-paused`, `ai`, `ai-chat`, `menu`, `edit`, `address`, `page`,
`typing`.

## How a frame works

1. The app copies `BrowserController::snapshot()`, bookmarks, and history into a `UiModel`.
2. `Ui::layout` builds a `Scene`. Taffy places the window's bands; offsets inside them come from
   Figma. The scene also lists every interactive `Region`.
3. Hit testing, Tab-key focus, and the AccessKit tree all read those same regions, so a control
   that can be clicked can also be reached by keyboard and screen reader.
4. `Ui::paint` draws the scene with FemtoVG. Text is shaped by Cosmic Text.
5. Input goes to `Ui`, which returns `UiCommand`s. The app runs them and starts again at 1.

## Performance rules

- The event loop sleeps unless something is moving. `Ui::next_frame` says when to wake up.
- Each wallpaper butterfly is rendered to a texture once, then animated as three textured quads.
  Drawing the rotated ASCII art directly takes about 1,400 path fills per frame.
- The clock is about 600 small characters (`clock.rs`), so it is rendered to a texture when the
  minute or the screen scale changes. Both textures are freed when the new tab page is not visible.
- The wallpaper runs at 30 fps and stops when the window loses focus, when motion is paused, and
  with "Reduce motion" on.
- System fonts are only scanned when text needs a character the embedded fonts do not have.

## Not connected yet

| Feature | Today | Where to plug it in |
| --- | --- | --- |
| Web pages | Placeholder, because `blitz-engine` only has `MockEngine` | Swap the engine in `blitz-app/src/backend.rs`, draw it in `Scene::page`, and set `UiModel::engine_paints_page` |
| Ad blocking | The switch works; nothing is blocked and counts stay at 0 | Fill `UiModel::protection` and act on `UiState::blocking_paused` |
| Blitz AI | Tab sharing and prompts work; replies say no model is connected | `Ui::send_prompt` in `blitz-ui/src/state.rs` |
| Downloads | Always empty | `PopoverKind::Downloads` in `blitz-ui/src/scene.rs` |

## Colour

The interface is monochrome. State is shown by brightness, shape, and words, never by colour alone.
Colours come from `theme.rs`, and `icons.rs` turns coloured site marks grey. The window close
button's red hover is the system's own colour.

## Fonts and icons

Inter 3.19 is bundled on purpose: it is the release Figma renders this file with, and 4.x has
different widths. Inter and IBM Plex Mono are under the SIL Open Font License; the licences are in
`crates/blitz-ui/assets/fonts`. Icons are Figma's SVG exports. The GitHub, Figma, Canvas, and Gmail
marks belong to their owners.
