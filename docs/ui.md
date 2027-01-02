# Blitz Native UI

The browser chrome from the Figma file "Browser Studies — Split B", drawn natively with a
monochrome dark palette and driven by `blitz-runtime`.

| Crate | Responsibility |
| --- | --- |
| `crates/blitz-ui` | Layout, painting, text, motion, input, and the accessibility tree. Has no window or OpenGL context of its own. |
| `crates/blitz-assistant` | Bolt's connection to an OpenAI-compatible endpoint: requests, streamed replies, the chat so far, and keys in the system's own store. |
| `crates/blitz-agent` | What Bolt's agents may do: their tools, when a person has to say yes, and what a page may cause. Has no window, engine or network of its own. |
| `crates/blitz-voice` | Optional voice input: records the microphone and turns speech into text on this PC. Only in builds with the `voice` feature. |
| `crates/blitz-app` | The `blitz` binary: `winit` window, OpenGL context, clipboard, profile folder, and the bridge to `BrowserController`. |

## Module map (`crates/blitz-ui/src`)

- `theme.rs` — monochrome Split B palette (`ACCENT_MAIN #F6F5F2`, 8 dark surface levels, strokes, radii, `AI_OVERLAY_BREAKPOINT`, `TARGET_MIN`).
- `geometry.rs` — `Rect`, rounded-corner helpers, angled tab paths, and dashed docked tab outlines.
- `icons.rs` — embedded SVG icons (43 assets under `assets/icons/`) with `<defs>` stripping, `<path>`/`<rect rx>`/`<circle>` parsing, and rotation support.
- `motion.rs` — timing curves, `RollingCounter`, `TabFlight` arc, tooltip delay/grace, stagger timings, and reduced-motion fade support.
- `model.rs` — `UiModel`, `PageItem`, `DownloadItem`, `DownloadState`, `PageError`, `Protection`, and helpers.
- `scene.rs` — Taffy window band layout, tab collapse (narrow windows), suggestions dropdown, headerless menus vs headered panels, history day grouping, downloads panel, AI panel checklist/conversation/docked tabs, tooltips, and interactive `Region`s.
- `state.rs` — `Ui`, `UiState`, `UiCommand`, keyboard navigation (`Up`/`Down`, `Esc` layering, `Ctrl+J`), AI state/notices, tooltip/copy timers.
- `state/tabs.rs` — a new tab sliding out from behind the one before it while the rest make room.
- `scene/ai.rs` — Bolt's panel: start view, conversation, tasks, approval card, docked tabs, attachments, and the chat bar.
- `agent.rs` — what Bolt's agents report (`AgentEvent`), what people ask of them (`AgentCommand`), and the `Task` shown from both. Names, labels, and results come from a model, so they are cleaned and cut to a length here, with a “…”.
- `state/task.rs` — how a task starts from the chat (`Ui::start_task`), and the card with the agents' question: its wrapped text, its scrolling, and `Ui::clear_approval`.
- `scene/chats.rs`, `paint/chats.rs` — the saved chats, shown in place of the conversation.
- `chat.rs`, `state/chat.rs` — the connect form, what the panel asks of the model (`ChatCommand`), and what comes back (`ChatEvent`).
- `scene/context.rs`, `state/context.rs` — right-click menus: what each one offers, where it opens, and focus while it is open. Shift+F10 and the Menu key open them too.
- `scene/page_controls.rs`, `state/page_controls.rs` — what web pages ask for: the list of a dropdown, and pop-ups. Only the choices and lines in view are drawn, as a page decides how many there are.
- `scene/connect.rs` — layout of the connect form.
- `voice.rs` — voice input state, its commands, and attachments.
- `butterfly.rs` — how Bolt's ASCII butterfly and the voice waveform move in each state.
- `wings.rs` — what the butterflies look like, on the new tab page, beside Bolt, and on pages that can't be shown.
- `flock.rs` — the butterflies on the new tab page: how they fly, and which character goes where. This and `wings.rs` are adapted from the MIT-licensed [ascii-animals](https://github.com/DesignerStephen1/ascii-animals); keep `licenses/ascii-animals-MIT.txt` with them.
- `rich.rs` — Markdown in what Bolt says: headings, emphasis, lists, quotes, code, tables, and links. Everything else stays as it was written. A link shows where it leads and can't be clicked, and pictures never load, so a reply can't fetch anything. Copy gives the Markdown. Screen readers get the text without its marks (`spoken`).
- `cursor.rs` — the agents' cursors: travel, click, pause, fade, and what they do in between (`Roam`: thinking, reading, scrolling). Where one is follows from when it set off, so nothing runs for it between frames. Agents name a page element; `Scene::page_element` says where it is: on the sample page by itself, on web pages from `UiModel::page_items`. Items of other tabs, and places outside the page or that make no sense, show nothing.
- `expenses.rs`, `scene/expenses.rs` — the sample expenses page the demo works on.
- `access.rs` — AccessKit tree built from `Scene::regions`.
- `paint/` — modular FemtoVG painters:
  - `mod.rs` — `Artwork`, `Ui::paint`, shared `Painter` primitives, checkbox, switch, buttons, tooltip, drop shadow, and single-line fields.
  - `chrome.rs` — tabs (including loading/sleeping/narrow/AI-shared states), toolbar, address bar, bookmarks bar, and `More bookmarks`. The address bar says “Address can’t be confirmed” while the page in place may be of another site than the engine says. The star, Copy address, and Duplicate do nothing then, and history saves nothing. Reload or a new address opens a page afresh, which ends it.
  - `page.rs` — start page (clock, 52 px search bar, shortcuts, wallpaper controls), error page, and the placeholder used in builds without the engine.
  - `popovers.rs` — suggestions dropdown, menus/panels, ad blocker monochrome card with rolling digits, and downloads empty/active rows.
  - `ai.rs` — Bolt side panel, disconnected state, inline tab checklist, staggered contextual chips, conversation (bubbles, quote cards, actions, notices), docked angled tabs, and tab flight arc.
  - `wallpaper.rs` — paints the butterflies from `flock.rs`.
  - `ai.rs` also draws the blocks that `rich.rs` lays out.
  - `bolt.rs` — animated butterfly, agents with their cursors, steps, files, and the approval card.
  - `connect.rs` — the form that connects a model.
  - `expenses.rs` — the sample expenses page, and the agents' cursors on any page.
  - `page_controls.rs` — pop-ups of web pages, over the page only.
  - `composer.rs` — 1–5 line chat bar, attachments, and the mic that stretches into a voice pill.

## Run it

```bash
cargo run --release -p blitz-app
```

On macOS and Linux this includes Servo, which takes a long time and a lot of memory to build. To work
on the interface alone, leave the web engine out; pages then show a placeholder:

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

Add `--url <address>` to capture a live page instead of a scene, in builds with Servo. `--capture` never shows Blitz's
window. On Windows, Servo's OpenGL library still opens a small one of its own for a moment, as it
does whenever Servo starts, in tests too.

Scenes: `new-tab`, `narrow`, `narrow-hover`, `tab-hover`, `moon-hover`, `bookmarked`, `typing-address`, `typing-search`, `menu`, `search-engines`, `history`,
`downloads-empty`, `downloads`, `folder`, `more-bookmarks`, `edit`, `shield`, `shield-paused`,
`ai-disconnected`, `ai`, `ai-one-tab`, `ai-two-tabs`, `ai-typing`, `ai-reading`, `ai-answer`, `ai-error`,
`address-in-doubt`, `expenses`, `bolt-moving`, `bolt-working`, `bolt-approval`, `bolt-paused`, `bolt-finished`, `bolt-listening`,
`bolt-transcribing`, `bolt-attachments`, `bolt-mic-problem`, `page-error`, `page`,
`page-dropdown`, `page-dialog`.

Right-click scenes: `right-tab`, `right-bookmark`, `right-field`, `right-page`, `right-corner`.

Chat scenes: `chat-connect`, `chat-connect-checking`, `chat-connect-failed`, `chat-empty`, `chat`,
`chat-waiting`, `chat-writing`, `chat-failed`, `chat-menu`,
`chat-named`, `chats`, `chats-delete`.

Scenes of a real task, with a model that can use pages: `task-start`, `task-cursor`,
`task-approval`, `task-approval-long`, `task-answered`. Cursors: `agents-three`, `agents-roaming`,
`agents-paused`. Markdown: `ai-markdown`.

## Chatting with a model

Open Bolt and enter the address of any OpenAI-compatible endpoint, its key if it needs one, and the
model's name. Connect sends one short test message. After that Bolt can chat. With each message it
gets the titles and addresses of tabs people share, without anything after `?` or `#`. If the model
can use tools, Bolt can also have agents work on those tabs (see "Tasks on web pages"). If its server
says that it can't, Bolt only chats.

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

## Tasks on web pages

Bolt starts a task by calling `start_task`, its only tool. `app/agents.rs` in `blitz-app` then runs
the `Task` of `blitz-agent`: it carries out each `Output` in order, and tells the task what happens
as `Input`. `Bolt` there borrows all it needs from the app, so tests can run it without a window.

- The order is part of the safety rules. Tasks hear of a changed tab before any other news, right
  after an agent goes somewhere, and before they hear of a window that a page opened. They hear that
  the person acts on a page before the page gets the click, key or address.
- One message starts at most one task. "Try again" only asks for other closing words: the model gets
  the result of the task again, and a new task needs a new message.
- In a chat that was opened again, a reply that says what a task did has no "Try again": nothing else
  still knows of it. A new message goes to the model together with that reply. `chat_messages` in
  `blitz.db` marks such replies in `has_record`.
- A stopped task goes on unseen for up to 16 seconds, to refuse what may still follow from its last
  click. A new one can start meanwhile.
- Disconnecting, changing the model, sending something new, opening another chat, and quitting stop
  the task first. What it did stays in the chat.
- After three calls in a row that can't start a task, Bolt gives up and says so.
- While a cursor shows, its item's place is looked up after new frames, at most every 100 ms and
  never before the last answer. Without a task, nothing is asked of pages.
- Pages do wake Blitz twice after each navigation, with or without a task, because Servo doesn't
  say when a page won't come. After 2 seconds: Servo ignores Blitz while the old page is loading
  another, so if it hasn't asked for the page by then, Blitz opens it anew. After 15 seconds: Blitz
  gives up on a page that never came, and the tab gets back the address of the page still there.
- `app/pass.rs` is what the event loop does each time before it sleeps, the demo included. Tests go
  through the same code.

### What agents may do

- One to three agents plan side by side, and act one at a time.
- Each works in its own tab, whether or not that tab shows. Agents never switch the tab you look at,
  never close it, and open new ones behind it. `switch_tab` only changes where an agent works. A tab
  that sleeps is woken where it is (`BrowserCommand::WakeTab`). Hidden pages can be read and used,
  but their animations stand still and their timers run slower, as in other browsers.
- Each has 40 replies before Blitz asks whether to go on, up to 8 steps to show, and stops after the
  same failure three times in a row. A page has 15 seconds to answer.
- They read (`read_page`, `find`, `wait_for`, `list_tabs`), act (`click`, `type`, `fill_form`,
  `choose`, `press_key`, `scroll`), go places (`open_address`, `history`, `open_tab`, `switch_tab`,
  `close_tab`) and report (`update_step`, `ask_user`, `finish`). There is no tool that runs a
  script.
- They only see tabs you share and tabs they opened, and only `http` and `https`.
- Buying, sending, deleting, submitting and going to a new site need your OK. The rules are in
  `blitz-agent/src/rules.rs`, not in what the model is told, so nothing that a page or a model says
  turns them off. They go by what an item is, its words, and where it leads. A page can lie about
  that: a button that says "Show more" and whose script then sends something with `fetch` gets no
  card. With Servo any redirect asks once more, because Servo doesn't say where it leads. WebView2
  does, so there only a redirect to a new site asks.
- Clicking or typing on the page yourself pauses the agents. Scrolling it doesn't.
- They go on working while the window is minimized. Cards still wait for your OK. Closing the panel
  pauses the task.
- The tabs they have worked in don't go to sleep before the task ends, even if there are more than
  `max_live_tabs`.

### What reaches the endpoint

- What you write, also in the middle of a task, and the titles and addresses of the tabs agents can
  use, without anything after `?` or `#`.
- The job that Bolt gave each agent, and what the model itself replied and called before.
- Of a page that an agent reads: its text and its items with their names, choices and field values,
  at most 24,000 characters at a time. No pictures, cookies or page source.
- What came of each action, and your answers to agents' questions.
- Never the value of a secret field, such as a password or card number: the page script reports only
  that there is one. Agents can't type into those either, nor ask you for what belongs there. The
  words that make a field secret are in one list, `blitz-core/src/secrets.rs`. The page script gets
  it from there, and `page.rs` goes by it again.

### The page script

`blitz-engine/src/page.js` reads pages and prepares actions, `dropdowns.js` listens for dropdowns
that people open, and `common.js` is around both. Clicks and keys themselves go through
Servo like a person's. It runs in the page's own world, so a page can answer anything:
`blitz-engine/src/page.rs` checks the shape and size of every answer, and `blitz-agent` judges what
it says. Text from pages and models gets into the script only as JSON.

What a page or Servo 0.9 still keeps agents from, or can get away with:

- Agents can't use what is in frames, nor type into rich text boxes (`contenteditable`), as chat and
  mail sites have. Servo's switch for the latter leaves stray lines behind and can crash on some
  pages.
- A page can lie about where its items are. Blitz only presses the middle of the box that the page
  gives for the item, inside the page's view, and moves the agent's cursor to that box. A page that
  lies about both, the point and the box, still chooses what gets pressed, in plain sight of the
  cursor. What then leaves the page is held.
- Requests that a page's own script makes with `fetch` or `sendBeacon` aren't held.
- A secret that was on the page before Blitz first read it, with nothing that marks it as one, isn't
  recognised. Neither is anything in a closed shadow root.
- A stray key can reach another site's frame if the page moves the focus at the last moment.

With every new Servo version, check `blitz-engine/src/naming.rs` again. It tells which site a pop-up is
from, and relies on the order in which Servo 0.9 reports things.

How the panel shows it:

- `UiModel::pages_ready` says that the connected model can use pages. Messages still go to the chat,
  with or without a shared tab. When one becomes a task, the app calls `Ui::start_task`. Until the
  task ends, messages come back as `AgentCommand::Steer`.
- `UiModel::agents_ready` is the demo's switch, where every message is a task.
- Every question has a number, `Approval::id`. The buttons carry the number of the card that was on
  screen, and so do `AgentCommand::Approve` and `Decline`. An old number does nothing, and a press
  or key meant for one card never counts for the next. The same card sent again with its number
  keeps its place and the focus.
- A card never takes the focus. Its title shows in full, and longer details scroll above the
  buttons: with the wheel, or with the arrow and Page keys while a button has the focus. While there
  is more, the last line is cut in half and the card says "More below". If the title leaves no room
  for the details, both scroll.
- When a focused answer goes, however it goes, `Target::AiPanel` gets the focus: the panel itself,
  where Enter and Space do nothing. Without that, the page would get keys meant for the question.
  A key that answered is ignored until it is released (`Ui::key_is_spent`, `Ui::key_released`), and
  keys never answer behind a menu.
- `Ui::start_task` starts the task paused while the panel is closed or shows the connection, and
  returns the `Pause` for whoever runs it.
- `AgentEvent::Paused` takes the card away and pauses. `Ui::clear_approval` only takes it away.
- Opening another chat, deleting this one, or disconnecting stops the task first. Editing the
  connection pauses it.

### Try it without a model

The playground is a stand-in for a model, and a shop with a form. Both are only on this PC, and
nothing can really be bought.

```bash
cargo run -p blitz-agent --example playground
```

It prints two addresses. Connect Bolt to the first without a key, open the second in a tab, and share
that tab. Then send one of these words:

| Word | What the agent does |
| --- | --- |
| `fill` | Types a name and picks a colour. Needs no OK |
| `buy` | Sends the order, once you allow it |
| `pay` | The same, with a form that ends on another site |
| `leave` | Follows a link to another site, once you allow it |
| `trick` | Does what a hidden text on the page says, which is to order. It still needs your OK |

With Servo a form whose answer leads to another page needs a second OK, also on the same site:
Servo doesn't say where it leads.

### Tests on real pages

```bash
cargo test -p blitz-engine --features servo-backend --test servo_page -- --ignored
cargo test -p blitz-engine --features webview2-backend --test webview2_page -- --ignored # Windows
cargo test -p blitz-app --features servo-backend -- --ignored
```

The first tries the page script on local pages, and takes about four minutes. The second does the
same with WebView2. The last runs the words above and pages that try to trick agents, through all of
the app but its window, with both engines
on Windows. `./scripts/check.sh` runs them all. `BLITZ_SKIP_SERVO_TESTS=1` leaves
the real pages out, and the script says so at the end.

- They start a real Servo, which opens a window of its own. On Windows, `check.sh` sends them to a
  desktop that nobody sees, with `scripts/hidden-desktop.ps1`. Run by hand they can take the keyboard
  for a moment, so put the same script in front.
- They only run locally: GitHub's runners have no graphics card.
- No window paints the page there, nor when Blitz is minimized. `Bolt::take_frame` paints it instead
  while a task runs, because Servo keeps every frame that nobody takes. To measure memory, let a page
  be painted once before the first number.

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
6. If `Scene::shows_web_page`, Servo's frame is copied to the page area first. The interface goes on
   top; it is transparent where the page shows.
7. Input goes to `Ui`, which returns `UiCommand`s. The app runs them and starts again at 1. While
   the page has the keyboard, `Ui::browser_shortcut` picks out the browser's own shortcuts and the
   page gets the rest. Presses that start on the page belong to it until they are released.
   Ctrl+I takes the keyboard into Bolt's message box, or into the address field if no model is
   connected, and opens the panel if need be. From inside the panel it closes it. It never goes to an
   answer. A click on the Bolt button leaves the keyboard where it is.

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

On macOS and Linux, Servo draws the page into its own GPU buffer. The interface is
painted into another one that is see-through where the page shows, and is laid over it. The pointer,
keyboard, and input methods go to the page when nothing in the interface wants them.

On Windows, WebView2 draws the page. Windows lays the interface over the page, and the page has the
keyboard itself. See "Web engines" in [architecture.md](architecture.md#web-engines).

When a page asks for the whole screen, `UiModel::full_screen` is set. `Scene::build` then leaves out
every bar, and only the page's own pop-ups and dropdowns go on top of it.

## Performance rules

- The event loop sleeps unless something is moving. `Ui::next_frame` says when to wake up, and
  `blitz-app/src/pace.rs` keeps that to one frame per screen refresh. A window that is minimized or
  covered waits for no frame, only for tasks, pages and the clock (`wake_up` in `app/pass.rs`).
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
- The agents' cursors only ask for frames while they move, click, or fade on the page being shown.
  One that reads or thinks rests between two moves, and for good after 40 of them. With "Reduce
  motion" they are where they go at once.
- Reduced motion stops movement and wallpaper animation while keeping the 180 ms opacity fade.
- System fonts are only scanned when text needs a character the embedded fonts do not have.

## Not connected yet

| Feature | Today | Where to plug it in |
| --- | --- | --- |
| Stop | Works once a page starts arriving. Servo 0.9 can't cancel a request the server hasn't answered, so the button stays Refresh until then | Report loading from the request on, once Servo can abort it |
| Load failures | Servo shows its own error page in the page area | Set `UiModel::page_error` once Servo reports failed loads |
| Ad blocking | EasyList and EasyPrivacy rules stop ads and trackers before they are requested. The switch pauses that for every site | `blocks` and `load_web_resource` in `crates/blitz-engine/src/servo_backend.rs`, and [adblock.md](adblock.md) |
| Agents in frames and rich text boxes | Agents say that they can't use them | `page.js`, and `dom_exec_command_enabled` once Servo handles it well |
| Downloads | Panel UI works with empty and active rows; commands log only | `UiCommand::{CancelDownload, OpenDownload, RetryDownload}` in `blitz-app/src/app.rs` |

## Fonts and icons

Inter 3.19 is bundled on purpose: it is the release Figma renders this file with, and 4.x has
different widths. Inter and IBM Plex Mono are under the SIL Open Font License; the licences are in
`crates/blitz-ui/assets/fonts`. Icons are Figma's SVG exports stored locally under
`crates/blitz-ui/assets/icons`. The GitHub, Figma, Canvas, and Gmail marks belong to their owners.
