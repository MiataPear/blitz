# Blitz Native UI

The browser chrome from the Figma file "Browser Studies — Split B", drawn natively with a
monochrome dark palette and driven by `blitz-runtime`.

| Crate | Responsibility |
| --- | --- |
| `crates/blitz-ui` | Layout, painting, text, motion, input, and the accessibility tree. Has no window or OpenGL context of its own. |
| `crates/blitz-assistant` | Bolt's connection to an OpenAI-compatible endpoint: requests, streamed replies, the chat so far, and keys in the system's own store. |
| `crates/blitz-voice` | Optional voice input: records the microphone and turns speech into text on this PC. Only in builds with the `voice` feature. |
| `crates/blitz-app` | The `blitz` binary: `winit` window, OpenGL context, clipboard, profile folder, and the bridge to `BrowserController`. |

## Module map (`crates/blitz-ui/src`)

- `theme.rs` — monochrome Split B palette (`ACCENT_MAIN #F6F5F2`, 8 dark surface levels, strokes, radii, `AI_OVERLAY_BREAKPOINT`, `TARGET_MIN`).
- `geometry.rs` — `Rect`, rounded-corner helpers, angled tab paths, and dashed docked tab outlines.
- `icons.rs` — embedded SVG icons (43 assets under `assets/icons/`) with `<defs>` stripping, `<path>`/`<rect rx>`/`<circle>` parsing, and rotation support.
- `motion.rs` — timing curves, `RollingCounter`, `TabFlight` arc, tooltip delay/grace, stagger timings, and reduced-motion fade support.
- `model.rs` — `UiModel`, `DownloadItem`, `DownloadState`, `PageError`, `Protection`, and helpers.
- `scene.rs` — Taffy window band layout, tab collapse (narrow windows), suggestions dropdown, headerless menus vs headered panels, history day grouping, downloads panel, AI panel checklist/conversation/docked tabs, tooltips, and interactive `Region`s.
- `state.rs` — `Ui`, `UiState`, `UiCommand`, keyboard navigation (`Up`/`Down`, `Esc` layering, `Ctrl+J`), AI state/notices, tooltip/copy timers.
- `state/tabs.rs` — a new tab sliding out from behind the one before it while the rest make room.
- `scene/ai.rs` — Bolt's panel: start view, conversation, tasks, approval card, docked tabs, attachments, and the chat bar.
- `agent.rs` — what Bolt's agents report (`AgentEvent`), what people ask of them (`AgentCommand`), and the `Task` shown from both.
- `scene/chats.rs`, `paint/chats.rs` — the saved chats, shown in place of the conversation.
- `chat.rs`, `state/chat.rs` — the connect form, what the panel asks of the model (`ChatCommand`), and what comes back (`ChatEvent`).
- `scene/context.rs`, `state/context.rs` — right-click menus: what each one offers, where it opens, and focus while it is open. Shift+F10 and the Menu key open them too.
- `scene/connect.rs` — layout of the connect form.
- `voice.rs` — voice input state, its commands, and attachments.
- `butterfly.rs` — how Bolt's ASCII butterfly and the voice waveform move in each state.
- `wings.rs` — what the butterflies look like, on the new tab page, beside Bolt, and on pages that can't be shown.
- `flock.rs` — the butterflies on the new tab page: how they fly, and which character goes where. This and `wings.rs` are adapted from the MIT-licensed [ascii-animals](https://github.com/DesignerStephen1/ascii-animals); keep `licenses/ascii-animals-MIT.txt` with them.
- `cursor.rs` — the agents' cursors: travel, click, pause, and fade. Agents name a page element; `Scene::page_element` says where it is.
- `expenses.rs`, `scene/expenses.rs` — the sample expenses page the demo works on.
- `access.rs` — AccessKit tree built from `Scene::regions`.
- `paint/` — modular FemtoVG painters:
  - `mod.rs` — `Artwork`, `Ui::paint`, shared `Painter` primitives, checkbox, switch, buttons, tooltip, drop shadow, and single-line fields.
  - `chrome.rs` — tabs (including loading/sleeping/narrow/AI-shared states), toolbar, address bar, bookmarks bar, and `More bookmarks`.
  - `page.rs` — start page (clock, 52 px search bar, shortcuts, wallpaper controls), error page, and placeholder page.
  - `popovers.rs` — suggestions dropdown, menus/panels, ad blocker monochrome card with rolling digits, and downloads empty/active rows.
  - `ai.rs` — Bolt side panel, disconnected state, inline tab checklist, staggered contextual chips, conversation (bubbles, quote cards, actions, notices), docked angled tabs, and tab flight arc.
  - `wallpaper.rs` — paints the butterflies from `flock.rs`.
  - `bolt.rs` — animated butterfly, agents with their cursors, steps, files, and the approval card.
  - `connect.rs` — the form that connects a model.
  - `expenses.rs` — the sample expenses page and the agents' cursors on it.
  - `composer.rs` — 1–5 line chat bar, attachments, and the mic that stretches into a voice pill.

## Run it

```bash
cargo run --release -p blitz-app
```

This includes Servo, which takes a long time and a lot of memory to build. To work on the interface
alone, leave it out; pages then show a placeholder:

```bash
cargo run -p blitz-app --no-default-features --features capture -- --demo
```

Linux needs a display and OpenGL. Set `BLITZ_PROFILE` to a folder to keep settings, history, and
bookmarks there instead of the platform default.

For design review, the `capture` feature adds the sample session from Figma and one-frame
screenshots:

```bash
cargo run -p blitz-app --features capture -- --demo
cargo run -p blitz-app --features capture -- --capture shield.png --scene shield-paused --size 1440x900
```

The demo opens on a sample expenses page. Open Bolt, tick "Expense drafts", and press Send to
watch Verifier and Exporter work through a scripted task on it. Add the `voice`
feature to use the mic:

```bash
cargo run --release -p blitz-app --features capture,voice -- --demo
```

Builds with `voice` contain [tinyasr](https://github.com/dkaraush/tinyasr) and its model, so anyone
who shares one must follow GPL-3.0 for it. Release builds leave it out. Linux needs
`libasound2-dev` to build it. Speech takes about 55 MB of memory while in use, and is unloaded
after a minute. A panic inside tinyasr would close the browser, because release builds abort.

Scenes: `new-tab`, `narrow`, `narrow-hover`, `tab-hover`, `moon-hover`, `bookmarked`, `typing-address`, `typing-search`, `menu`, `history`,
`downloads-empty`, `downloads`, `folder`, `more-bookmarks`, `edit`, `shield`, `shield-paused`,
`ai-disconnected`, `ai`, `ai-one-tab`, `ai-two-tabs`, `ai-typing`, `ai-reading`, `ai-answer`, `ai-error`,
`expenses`, `bolt-moving`, `bolt-working`, `bolt-approval`, `bolt-paused`, `bolt-finished`, `bolt-listening`,
`bolt-transcribing`, `bolt-attachments`, `bolt-mic-problem`, `page-error`, `page`.

Right-click scenes: `right-tab`, `right-bookmark`, `right-field`, `right-page`, `right-corner`.

Chat scenes: `chat-connect`, `chat-connect-checking`, `chat-connect-failed`, `chat-empty`, `chat`,
`chat-waiting`, `chat-writing`, `chat-failed`, `chat-menu`,
`chat-named`, `chats`, `chats-delete`.

## Chatting with a model

Open Bolt and enter the address of any OpenAI-compatible endpoint, its key if it needs one, and the
model's name. Connect sends one short test message. After that Bolt can chat, but it can't read or
use pages: it gets only the titles and addresses of tabs people share, without anything after `?`
or `#`.

- The key goes in Windows Credential Manager, the macOS Keychain, or the Linux Secret Service, filed
  under the endpoint's address. It is never written to `config.toml`, shown, copied, or logged.
- `config.toml` keeps the address, the model, and whether there is a key.
- Unencrypted `http` works only for this PC and private networks. Redirects are not followed, so a
  key never goes anywhere it was not entered for.
- Each request has its own thread, which ends with the request. Stop, closing the panel, and
  disconnecting cut the connection at once.
- Chats are saved in `blitz.db` in the profile, unencrypted like history: what was said, and the
  titles and addresses of tabs shared along with it. Keys are never in there. Deleting a chat also
  overwrites it in the file. Disconnecting keeps saved chats; they are back once a model is
  connected.
- After its first complete answer, a new chat is named by the model. That is one extra small request
  with the start of the first two messages. Until it works, the chat goes by its first message.

## How a frame works

1. The app copies `BrowserController::snapshot()`, bookmarks, and history into a `UiModel`.
2. `Ui::layout` builds a `Scene`. Taffy places the window's bands; offsets inside them come from
   Figma. The scene also lists every interactive `Region`.
3. Hit testing, Tab-key focus, arrow-key navigation, and the AccessKit tree all read those same
   regions, so a control that can be clicked can also be reached by keyboard and screen reader.
4. `Ui::paint` first records everything in the frame in a `DrawList` (`paint/list.rs`), and compares
   it with the last one. If nothing changed, the graphics driver is not called at all.
5. Otherwise FemtoVG draws only the parts that changed into a kept image (`paint/kept.rs`), which is
   then copied to the window over the wallpaper. Text is shaped by Cosmic Text.
6. Input goes to `Ui`, which returns `UiCommand`s. The app runs them and starts again at 1.

Painters only record. Anything that decides what a frame looks like has to be in the list, or a
change to it goes unnoticed. While the window is being resized, everything is drawn again for each
frame, without the kept image.

## Top bar

- The bar is the design's (tabs 48, toolbar 56 and bookmarks 38 px high) at 90% of its size, 128 px in
  all. Everything in it is scaled together: heights, gaps, icons, corners and text.
- Code gives the lengths of the design to `theme::bar`, which scales them. Change `BAR_SCALE` to make
  the whole bar bigger or smaller. Lines stay 1 px wide, and edges go to whole device pixels.
- The contents of each row share one centre line, half way down the title bar and the toolbar.
- The first icon of every row is at the same distance from the left edge, and the close button, the menu
  and "More bookmarks" are at the same distance from the right.
- Back and forward share a shape, and reload has its own. The ad blocker, Bolt, downloads and the menu
  only have one under the pointer. All can be hit over the full height of the toolbar.
- The address field has the same room on both sides. Narrow windows take from that room first.

## Tabs and the bookmark star

- Every tab has the same width, selected or not, so selecting one never moves the others.
- The selected tab's slanted shape starts at the same height as the highlight of a hovered tab, and
  runs down into the toolbar.
- Tabs show their close button at the end. Sleeping ones have a moon there, which turns into the
  close button when the pointer is anywhere on the tab, or when the keyboard reaches it.
- With many tabs (under 120 px each), the site icon turns into the close button in the same way, and
  the title gets the room at the end. The moon of a sleeping tab then sits on its icon. Both sides of
  the icon select the tab, and so does a press on the icon before the close button has come up.
- The lines on both sides of a tab fade out while the pointer is on it, as its highlight fades in.
- A sleeping tab shows a moon where its close button goes, and the moon turns into that button.
- A new tab slides out from behind the one before it, and a closed tab slides back and fades while
  the rest close the gap. Both take 260 ms, with the keyboard too. Clicks already use the final
  layout.
- Clicking a close button keeps the other tabs at the same size, so the next close button slides
  under the pointer and several tabs can be closed without moving the mouse. The tabs take up the
  free room when the pointer leaves the title bar, or when a tab opens.
- The slide counts frames that were shown, not time since the click. A slow first frame of the new
  page would otherwise use up most of the movement.
- The star fills when a page is bookmarked, and empties when that is undone.
- "Reduce motion" turns the slide and the filling into instant changes.

## Web pages

With the `servo-backend` feature, Servo draws the page into its own GPU buffer. The interface is
painted into another one that is see-through where `UiModel::engine_shows_page` is `true`, and is laid
over the page. The pointer, keyboard, and input methods go to the page when nothing in the interface
wants them; browser shortcuts and right-click menus stay with Blitz.

`Ctrl+F` opens the find bar over the page (`scene/find.rs`, `state/find.rs`). A script in the page
(`blitz-engine/src/find.js`) counts the matches and selects one. It keeps nothing afterwards: each
step searches again from the selection. Text in frames and shadow roots is not found.

## Performance rules

- The event loop sleeps unless something is moving. `Ui::next_frame` says when to wake up, and
  `blitz-app/src/pace.rs` keeps that to one frame per screen refresh.
- Most of a frame's cost is the driver's, however little is drawn. Leaving out a frame saves more
  than making one cheaper.
- `TextEngine` keeps shaped lines, the widths of words and wrapped texts for as long as they are in
  use. Text is wrapped by adding up the widths of its words, and a line is only shaped to be sure
  when it is about as wide as the room for it.
- Messages that are scrolled out of view are laid out, but not shaped or recorded.
- At startup the driver compiles only the shaders FemtoVG uses here, all at once
  (`blitz-app/src/shaders.rs`), and the butterflies' shape is worked out on another thread.
- The wallpaper's characters are rendered to one small texture. Each frame draws them as one batch of quads per brightness, at most 32, however many characters there are.
- The clock, the search field and the shortcuts (48 px) stand in the middle of the page together. Short pages move them up to keep the shortcuts clear of the controls.
- People can add shortcuts with the last button, and change or remove one from its right-click menu. There is room for 10: up to 6 tiles in one row, more in two. The form asks for an address and refuses anything that can't be one. Without a name it uses the site's. Sites without an icon show their first letter.
- Shortcuts are kept in `config.toml` under `ui.shortcuts`, which is missing until people change the first five. The others slide over when one comes or goes.
- Butterflies dim behind the clock and shortcuts, and scatter from a click on the empty page.
- The wallpaper runs at 20 fps and stops when the window loses focus, when motion is paused, and
  with "Reduce motion" on.
- Bolt's butterfly runs at 12 fps and stops when the window loses focus, while it waits for your
  OK, and while a task is paused. While the model is writing it keeps moving in the
  background too, because it is the only sign of progress.
- The agents' cursors only ask for frames while they travel, click, or fade on the page being
  shown.
- Reduced motion stops movement and wallpaper animation while keeping the 180 ms opacity fade.
- System fonts are only scanned when text needs a character the embedded fonts do not have.

## Not connected yet

| Feature | Today | Where to plug it in |
| --- | --- | --- |
| Web pages | Live Servo 0.9 + SpiderMonkey rendering with zero-copy GPU compositing (`servo-backend` default) | `crates/blitz-engine/src/servo_backend.rs`, `crates/blitz-app/src/gl.rs` |
| Ad blocking | Live EasyList + EasyPrivacy request interception via Brave `adblock-rust` (`blitz-adblock`) | `crates/blitz-engine/src/servo_backend.rs` (`WebViewDelegate::load_web_resource`), [adblock.md](adblock.md) |
| Bolt's agents | With a model connected, Bolt chats and persists conversations in SQLite. `--demo` plays a scripted task through the same events real agents will use | Set `UiModel::agents_ready`, act on `UiCommand::Agent`, and report through `Ui::agent_event`, as `blitz-app/src/demo.rs` does. For cursors on real pages, answer `Scene::page_element` from the engine |
| Downloads | Panel UI works with empty and active rows; commands log only | `UiCommand::{CancelDownload, OpenDownload, RetryDownload}` in `crates/blitz-app/src/app.rs` |

## Fonts and icons

Inter 3.19 is bundled on purpose: it is the release Figma renders this file with, and 4.x has
different widths. Inter and IBM Plex Mono are under the SIL Open Font License; the licences are in
`crates/blitz-ui/assets/fonts`. Icons are Figma's SVG exports stored locally under
`crates/blitz-ui/assets/icons`. The GitHub, Figma, Canvas, and Gmail marks belong to their owners.
