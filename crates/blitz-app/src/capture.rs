//! Sample content and screenshots for comparing the interface with Figma.
//!
//! `blitz --demo` opens the design's sample session in a throwaway profile.
//! `blitz --capture <file.png> [--scene <name>] [--size <W>x<H>]` renders one frame and exits.
//! With `--url <address>` it loads that page in the engine first. Neither shows a window.

use std::error::Error;
use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use blitz_runtime::BrowserCommand;
use blitz_runtime::blitz_config::BlitzConfig;
use blitz_runtime::blitz_core::page::{Choice, ControlId, DialogKind};
use blitz_runtime::blitz_engine::EngineEvent;
use blitz_runtime::blitz_storage::Chat;
use blitz_ui::geometry::Rect;
use blitz_ui::{
    Agent, AgentEvent, AiNotice, AiQuote, AiStatus, Approval, ConnectStatus, CursorStyle,
    DownloadItem, DownloadState, EXPENSES_URL, ExpensesPage, Key, Message, ModelInfo, Modifiers,
    NEW_TAB_URL, PageDialog, PageDropdown, PageError, PageItem, PopoverKind, Protection, Roam,
    StepState, Target, Ui,
};
#[cfg(not(servo))]
use femtovg::Canvas;
#[cfg(not(servo))]
use femtovg::renderer::OpenGl;

use crate::backend::{Backend, in_memory};
use crate::demo::{self, Cue, PageChange, SAMPLE_TASK};

/// Tabs in the main Figma frame.
const TABS: [(&str, &str); 6] = [
    ("New tab", NEW_TAB_URL),
    ("The shape of letters", "https://typejournal.design/shape"),
    (
        "Blitz / Issues",
        "https://github.com/MiataPear/blitz/issues",
    ),
    (
        "Browser studies",
        "https://www.figma.com/design/browser-studies",
    ),
    ("Inbox (3)", "https://mail.google.com/mail"),
    ("Course dashboard", "https://canvas.edu/courses"),
];

/// Extra tabs used when demonstrating narrow icon-only tab collapse.
const EXTRA_TABS: [(&str, &str); 3] = [
    ("Servo Book", "https://book.servo.org"),
    ("Design notes", "https://keep.google.com/notes"),
    ("Typography spec", "https://typejournal.design/spec"),
];

/// Bookmarks in the main Figma frame.
const BOOKMARKS: [(&str, &str, &str); 9] = [
    ("GitHub", "https://github.com", "default"),
    ("Figma", "https://www.figma.com", "default"),
    ("Canvas", "https://canvas.edu", "default"),
    ("Gmail", "https://mail.google.com", "default"),
    ("Notes", "https://keep.google.com", "default"),
    ("Type Journal", "https://typejournal.design", "default"),
    ("Servo Docs", "https://book.servo.org", "default"),
    ("VinUniversity", "https://vinuni.edu.vn", "University"),
    ("Repository", "https://github.com/MiataPear/blitz", "Blitz"),
];

/// What the shield shows in design screenshots.
const SAMPLE_PROTECTION: Protection = Protection {
    connected: true,
    filters_ready: true,
    ads_blocked: 24,
    trackers_blocked: 12,
};

/// Options parsed from the command line.
#[derive(Debug)]
pub struct Capture {
    file: Option<PathBuf>,
    scene: String,
    url: Option<String>,
    size: (u32, u32),
}

impl Capture {
    /// Returns `None` when neither `--demo` nor `--capture` was given.
    pub fn from_args(args: &[String]) -> Option<Self> {
        let value = |flag: &str| {
            let at = args.iter().position(|arg| arg == flag)?;
            args.get(at + 1).cloned()
        };
        let file = value("--capture").map(PathBuf::from);
        if file.is_none() && !args.iter().any(|arg| arg == "--demo") {
            return None;
        }
        let size = value("--size").and_then(|size| {
            let (width, height) = size.split_once('x')?;
            Some((width.parse().ok()?, height.parse().ok()?))
        });
        let url = value("--url");
        if cfg!(not(servo)) && file.is_some() && url.is_some() {
            eprintln!("blitz: only builds with Servo can take pictures of real pages");
        }
        Some(Self {
            file,
            scene: value("--scene").unwrap_or_else(|| "new-tab".to_string()),
            url,
            size: size.unwrap_or((1440, 900)),
        })
    }

    /// Whether this only writes a file. Nothing may then show on screen or take the focus.
    pub const fn is_windowless(&self) -> bool {
        self.file.is_some()
    }

    /// The design's sample session, kept in memory only.
    pub fn backend(&self) -> Backend {
        let mut config = BlitzConfig::default();
        config.ui.show_bookmarks_bar = true;
        (config.ui.window_width, config.ui.window_height) = self.size;
        let mut backend = Backend::with(config, in_memory(), None);
        for (title, url, folder) in BOOKMARKS {
            backend.dispatch(BrowserCommand::ToggleBookmark {
                url: url.to_string(),
                title: title.to_string(),
                folder: folder.to_string(),
            });
        }
        for (index, (title, url)) in TABS.into_iter().enumerate() {
            let (title, url) = match (&self.url, index) {
                (Some(live), 1) => ("Receipt check", live.as_str()),
                _ => (title, url),
            };
            backend.dispatch(BrowserCommand::OpenTab {
                url: url.to_string(),
                title: Some(title.to_string()),
                activate: index == 0,
            });
        }
        if self.scene.starts_with("narrow") {
            for (title, url) in EXTRA_TABS {
                backend.dispatch(BrowserCommand::OpenTab {
                    url: url.to_string(),
                    title: Some(title.to_string()),
                    activate: false,
                });
            }
        }
        if self.works_on_expenses() {
            backend.dispatch(BrowserCommand::OpenTab {
                url: EXPENSES_URL.to_string(),
                title: Some("Expense drafts".to_string()),
                activate: true,
            });
            backend.model.expenses = Some(ExpensesPage::default());
        }
        backend.model.ai_connected = true;
        backend.model.agents_ready = true;
        backend.model.voice_ready = cfg!(feature = "voice");
        backend
    }

    /// Whether the session has the sample page for Bolt's agents.
    fn works_on_expenses(&self) -> bool {
        self.file.is_none() || self.scene.starts_with("bolt-") || self.scene == "expenses"
    }

    /// Put the interface into the requested scene.
    pub fn stage(&self, ui: &mut Ui, backend: &mut Backend) {
        if self.file.is_none() {
            // One click on Send starts the sample task, once a tab is shared.
            ui.state.prompt.set(SAMPLE_TASK);
            return;
        }
        if self.url.is_some()
            && !matches!(
                self.scene.as_str(),
                "agents-three" | "agents-paused" | "agents-roaming"
            )
        {
            return;
        }
        // Far enough back that every transition has already finished.
        let past = Instant::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap_or_else(Instant::now);
        let tab = match self.scene.as_str() {
            "typing-address" | "address" => 2,
            "page" | "bookmarked" | "right-page" | "address-in-doubt" | "page-error"
            | "ai-one-tab" | "ai-two-tabs" | "ai-typing" | "ai-reading" | "ai-answer"
            | "ai-markdown" | "ai-error" | "page-dropdown" | "page-dialog" | "task-start"
            | "task-cursor" | "task-approval" | "task-approval-long" | "task-answered"
            | "agents-three" | "agents-paused" | "agents-roaming" => 1,
            _ if self.works_on_expenses() => backend.model.tabs.len() - 1,
            _ => 0,
        };
        let id = backend.model.tabs[tab].id;
        backend.sample_protection = Some(SAMPLE_PROTECTION);
        backend.dispatch(BrowserCommand::ActivateTab(id));
        if self.scene == "address-in-doubt" {
            let title = backend.model.tabs[tab].title.clone();
            let claimed = backend.model.tabs[tab].url.clone();
            backend.report([
                EngineEvent::AddressInDoubt {
                    tab_id: id,
                    claimed,
                    replace_current: true,
                },
                EngineEvent::TitleChanged { tab_id: id, title },
            ]);
        }
        if self.scene == "bookmarked" {
            let (title, url) = TABS[tab];
            backend.dispatch(BrowserCommand::ToggleBookmark {
                url: url.to_string(),
                title: title.to_string(),
                folder: "Reading".to_string(),
            });
        }
        let model = &mut backend.model;
        model.clock = "21:08".to_string();
        model.now_unix_secs = chrono::Local::now().timestamp();
        model.ai_connected = self.scene != "ai-disconnected";
        model.voice_ready = true;
        ui.state.motion_paused = false;
        ui.layout(self.size.0 as f32, self.size.1 as f32, model);
        self.show_scene(ui, model, id, past);
    }

    /// What the scene shows besides its tab, which is `tab`.
    fn show_scene(
        &self,
        ui: &mut Ui,
        model: &mut blitz_ui::UiModel,
        tab: blitz_runtime::blitz_core::TabId,
        past: Instant,
    ) {
        let now = Instant::now();
        match self.scene.as_str() {
            "typing-address" | "address" => {
                ui.focus_on(Target::Address, false, model, now);
                ui.text_input("type", model, now);
            }
            "typing-search" => {
                ui.focus_on(Target::Search, false, model, now);
                ui.text_input("git", model, now);
            }
            "menu" => ui.open_popover(PopoverKind::Menu, past),
            "search-engines" => ui.open_popover(PopoverKind::SearchEngines, past),
            "history" => stage_history(ui, model, past),
            "downloads-empty" => {
                model.downloads.clear();
                ui.open_popover(PopoverKind::Downloads, past);
            }
            "downloads" => stage_downloads(ui, model, past),
            "folder" => ui.open_popover(PopoverKind::Folder(0), past),
            "more-bookmarks" => ui.open_popover(PopoverKind::MoreBookmarks, past),
            "edit" => {
                ui.state.minimal_shortcuts = true;
                ui.open_popover(PopoverKind::EditStartPage, past);
            }
            "shortcut-add" => {
                ui.activate(Target::AddShortcut, model, past);
            }
            "shortcuts" | "shortcut-edit" => stage_shortcuts(ui, model, past, &self.scene),
            "shield" => ui.open_popover(PopoverKind::Shield, past),
            "shield-paused" => {
                ui.activate(Target::ToggleBlocking, model, past);
                ui.open_popover(PopoverKind::Shield, past);
            }
            "page-error" => {
                model.page_error = Some(PageError {
                    host: "typejournal.design".to_string(),
                    detail: "Check your internet connection or try again in a moment.".to_string(),
                });
            }
            "expenses" | "address-in-doubt" | "bookmarked" => {}
            "page-dropdown" => stage_dropdown(ui, model, past),
            "page-dialog" => {
                model.dialog = Some(PageDialog {
                    id: ControlId(1),
                    tab,
                    site: "typejournal.design".to_string(),
                    kind: DialogKind::Prompt {
                        value: "Ada".to_string(),
                    },
                    message: "What name should appear on your subscription?".to_string(),
                });
            }
            scene if scene.starts_with("agents-") => stage_agents(ui, model, past, scene),
            "tab-hover" | "narrow-hover" => {
                let hovered = ui.scene().region(Target::Tab(model.tabs[3].id));
                let (x, y) = hovered.map_or((0.0, 0.0), |tab| tab.rect.center());
                ui.pointer_moved(x, y, past);
            }
            // The moon of a sleeping tab, turned into its close button.
            "moon-hover" => {
                let asleep = ui.scene().tabs.iter().find(|tab| tab.sleeping);
                let close = asleep.map(|tab| tab.close);
                let (x, y) = close.map_or((0.0, 0.0), |close| close.center());
                ui.pointer_moved(x, y, past);
            }
            scene if scene.starts_with("right-") => stage_right_click(ui, model, past, scene),
            scene if scene.starts_with("bolt-") => stage_bolt(ui, model, past, scene),
            scene if scene.starts_with("task-") => stage_task(ui, model, past, scene),
            scene if scene.starts_with("chat") => stage_chat(ui, model, past, scene),
            scene => stage_ai(ui, model, past, scene),
        }
    }

    /// Write the frame just rendered. Returns `None` when only `--demo` was asked for.
    #[cfg(not(servo))]
    pub fn save(
        &self,
        canvas: &mut Canvas<OpenGl>,
        size: (u32, u32),
    ) -> Option<Result<(), Box<dyn Error>>> {
        let file = self.file.as_ref()?;
        Some(write_png(canvas, size, file))
    }

    /// Write raw composited RGB pixels from the window framebuffer.
    #[cfg(servo)]
    pub fn save_rgb(
        &self,
        width: u32,
        height: u32,
        pixels: &[u8],
    ) -> Option<Result<(), Box<dyn Error>>> {
        let file = self.file.as_ref()?;
        Some(write_rgb_png(width, height, pixels, file))
    }

    /// Whether this ends with a picture, instead of being for people to try.
    #[must_use]
    pub const fn saves_a_picture(&self) -> bool {
        self.file.is_some()
    }

    /// Returns `true` when running a static one-frame Figma `--capture` without a live `--url`.
    #[cfg(pages)]
    #[must_use]
    pub const fn is_static_screenshot(&self) -> bool {
        // Only Servo hands over its pictures.
        self.file.is_some() && (self.url.is_none() || cfg!(not(servo)))
    }

    /// Optional URL to load in live Servo before saving a `--capture` screenshot.
    #[must_use]
    pub fn live_url(&self) -> Option<&str> {
        self.url.as_deref()
    }
}

/// Open the list of a dropdown in the page.
fn stage_dropdown(ui: &mut Ui, model: &mut blitz_ui::UiModel, past: Instant) {
    let page = ui.scene().page;
    let choice = |(id, label): (usize, &str)| Choice {
        id,
        label: label.to_string(),
        group: None,
        enabled: label != "Sold out",
    };
    let labels = ["Weekly", "Monthly", "Every season", "Sold out", "Yearly"];
    model.dropdown = Some(PageDropdown {
        id: ControlId(1),
        at: Rect::new(page.x + 80.0, page.y + 120.0, 220.0, 36.0),
        choices: labels.into_iter().enumerate().map(choice).collect(),
        chosen: vec![1],
        several: false,
    });
    ui.open_dropdown(model, past);
}

/// Right-click something, or a corner of the page to see the menu turn around.
fn stage_right_click(ui: &mut Ui, model: &mut blitz_ui::UiModel, past: Instant, scene: &str) {
    let page = ui.scene().page;
    let middle = |ui: &Ui, target| {
        let region = ui.scene().region(target);
        region.map_or((0.0, 0.0), |region| region.rect.center())
    };
    let (x, y) = match scene {
        "right-tab" => middle(ui, Target::Tab(model.tabs[1].id)),
        "right-shortcut" => middle(ui, Target::Shortcut(1)),
        "right-bookmark" => middle(ui, Target::Bookmark(0)),
        "right-field" => {
            ui.focus_on(Target::Address, false, model, past);
            ui.text_input("typejournal", model, past);
            ui.layout(ui.scene().size.0, ui.scene().size.1, model);
            middle(ui, Target::Address)
        }
        "right-corner" => (page.right() - 20.0, page.bottom() - 90.0),
        _ => (page.x + 200.0, page.y + 120.0),
    };
    ui.pointer_moved(x, y, past);
    ui.right_click(model, past);
}

/// More shortcuts than fit in a row, and one being changed to something that is not an address.
fn stage_shortcuts(ui: &mut Ui, model: &mut blitz_ui::UiModel, past: Instant, scene: &str) {
    for (name, url) in [
        ("Servo", "https://servo.org"),
        ("Rust", "https://www.rust-lang.org"),
        ("A name that is too long", "https://long.example"),
    ] {
        let (name, url) = (name.to_string(), url.to_string());
        model.shortcuts.push(blitz_ui::Shortcut { name, url });
    }
    ui.layout(ui.scene().size.0, ui.scene().size.1, model);
    if scene == "shortcut-edit" {
        ui.open_popover(PopoverKind::Shortcut(Some(5)), past);
        ui.state.shortcut.name.set("Servo");
        ui.state.shortcut.address.set("servo");
        ui.activate(Target::SaveShortcut, model, past);
    }
}

fn stage_history(ui: &mut Ui, model: &mut blitz_ui::UiModel, past: Instant) {
    let now_ts = model.now_unix_secs;
    for (offset_secs, title, url) in [
        (
            300_i64,
            "The shape of letters",
            "https://typejournal.design/shape",
        ),
        (
            3600_i64,
            "Blitz / Issues",
            "https://github.com/MiataPear/blitz/issues",
        ),
        (
            90_000_i64,
            "Browser studies",
            "https://www.figma.com/design/browser-studies",
        ),
    ] {
        model
            .history
            .push(blitz_runtime::blitz_storage::HistoryEntry {
                id: offset_secs,
                url: url.to_string(),
                title: title.to_string(),
                visited_at: now_ts - offset_secs,
                visit_count: 1,
            });
    }
    ui.open_popover(PopoverKind::History, past);
}

fn stage_downloads(ui: &mut Ui, model: &mut blitz_ui::UiModel, past: Instant) {
    model.downloads = vec![
        DownloadItem {
            id: 1,
            filename: "type-specimen-2026.pdf".to_string(),
            detail: "4.2 of 10.0 MB · 12 sec left".to_string(),
            state: DownloadState::Downloading { progress: 0.42 },
        },
        DownloadItem {
            id: 2,
            filename: "blitz-release-notes.md".to_string(),
            detail: "18 KB · Done".to_string(),
            state: DownloadState::Done,
        },
        DownloadItem {
            id: 3,
            filename: "font-archive.zip".to_string(),
            detail: "Connection interrupted".to_string(),
            state: DownloadState::Failed,
        },
    ];
    ui.open_popover(PopoverKind::Downloads, past);
}

/// A question, and an answer with all kinds of Markdown.
fn sample_answer() -> Vec<Message> {
    vec![
        Message {
            from_user: true,
            text: "What does this page say?".to_string(),
            ..Message::default()
        },
        Message {
            text: SAMPLE_MARKDOWN.to_string(),
            show_actions: true,
            ..Message::default()
        },
    ]
}

fn stage_ai(ui: &mut Ui, model: &mut blitz_ui::UiModel, past: Instant, scene: &str) {
    match scene {
        "ai-disconnected" => {
            model.ai_connected = false;
            ui.set_ai_open(true, past);
        }
        "ai" => {
            ui.set_ai_open(true, past);
        }
        "ai-one-tab" => {
            ui.set_ai_open(true, past);
            ui.state.shared_tabs = vec![model.tabs[1].id];
        }
        "ai-two-tabs" => {
            ui.set_ai_open(true, past);
            ui.state.shared_tabs = vec![model.tabs[1].id, model.tabs[2].id];
        }
        "ai-typing" => {
            ui.set_ai_open(true, past);
            ui.state.shared_tabs = vec![model.tabs[1].id, model.tabs[2].id];
            ui.focus_on(Target::Prompt, false, model, past);
            ui.text_input("Compare these", model, past);
        }
        "ai-reading" => {
            ui.set_ai_open(true, past);
            ui.state.shared_tabs = vec![model.tabs[1].id];
            ui.state.conversation.push(Message {
                from_user: true,
                text: "Summarize the key points on this page.".to_string(),
                quote: None,
                follow_up: None,
                show_actions: false,
                ..Message::default()
            });
            ui.state.ai_status = AiStatus::Reading;
        }
        "ai-answer" => {
            ui.set_ai_open(true, past);
            ui.state.shared_tabs = vec![model.tabs[1].id, model.tabs[2].id];
            ui.state.conversation = vec![
                Message {
                    from_user: true,
                    text: "What does this essay say about optical sizes?".to_string(),
                    quote: None,
                    follow_up: None,
                    show_actions: false,
                    ..Message::default()
                },
                Message {
                    from_user: false,
                    text: "It argues that smaller text needs slightly wider proportions and open apertures so letters stay distinct on low-density screens.".to_string(),
                    quote: Some(AiQuote {
                        quote: "“At 13 px, generous counters matter more than dramatic stroke contrast.”".to_string(),
                        tab_id: Some(model.tabs[1].id),
                        tab_title: "The shape of letters".to_string(),
                        url: "https://typejournal.design/shape".to_string(),
                    }),
                    follow_up: Some("In the Blitz issues tab, Inter 3.19 is pinned specifically to keep metrics aligned with the design.".to_string()),
                    show_actions: true,
                    ..Message::default()
                },
            ];
            ui.state.ai_status = AiStatus::Idle;
        }
        "ai-markdown" => {
            ui.set_ai_open(true, past);
            ui.state.shared_tabs = vec![model.tabs[1].id];
            ui.state.conversation = sample_answer();
            ui.state.ai_status = AiStatus::Idle;
        }
        "ai-error" => {
            ui.set_ai_open(true, past);
            ui.state.shared_tabs = vec![model.tabs[1].id];
            ui.state.conversation.push(Message {
                from_user: true,
                text: "Compare both tabs.".to_string(),
                quote: None,
                follow_up: None,
                show_actions: false,
                ..Message::default()
            });
            ui.state.ai_notices = vec![
                AiNotice::TabClosed {
                    title: "Blitz / Issues".to_string(),
                    url: "https://github.com/MiataPear/blitz/issues".to_string(),
                },
                AiNotice::ConnectionLost,
            ];
        }
        _ => {}
    }
}

/// Bolt with a model people connected themselves.
fn stage_chat(ui: &mut Ui, model: &mut blitz_ui::UiModel, past: Instant, scene: &str) {
    model.agents_ready = false;
    let connecting = scene.starts_with("chat-connect");
    model.ai_connected = !connecting;
    ui.set_ai_open(true, past);
    if connecting {
        let form = &mut ui.state.connect;
        form.address.set("https://api.example.com/v1");
        form.key.set("sample-key-0123456789");
        form.model.set("sample-large");
        if scene == "chat-connect-checking" {
            form.status = ConnectStatus::Checking;
        } else if scene == "chat-connect-failed" {
            let why = "Your key was refused. \
                       Check that it is right and still active, then enter it again.";
            form.status = ConnectStatus::Failed(why.to_string());
        }
        return;
    }
    model.assistant = Some(ModelInfo {
        address: "https://api.example.com/v1".to_string(),
        model: "sample-large".to_string(),
        has_key: true,
        models: vec!["sample-large".to_string(), "sample-small".to_string()],
    });
    ui.state.shared_tabs = vec![model.tabs[1].id];
    let message = |from_user, text: &str| Message {
        from_user,
        text: text.to_string(),
        show_actions: !from_user,
        ..Message::default()
    };
    let question = message(true, "Why do small sizes need wider letters?");
    let answer = "At small sizes there are few pixels for each letter, so tight shapes blur \
                  together. Wider letters and open counters keep them apart.";
    match scene {
        "chat" => ui.state.conversation = vec![question, message(false, answer)],
        "chat-waiting" => {
            ui.state.conversation = vec![question];
            ui.state.ai_status = AiStatus::Waiting;
        }
        "chat-writing" => {
            ui.state.conversation = vec![question, message(false, "At small sizes there are few")];
            ui.state.conversation[1].show_actions = false;
            ui.state.ai_status = AiStatus::Writing;
        }
        "chat-failed" => {
            ui.state.conversation = vec![question];
            ui.state.ai_notices = vec![AiNotice::Failed {
                title: "Your key was refused".to_string(),
                detail: "Check that it is right and still active, then enter it again.".to_string(),
                needs_edit: true,
            }];
        }
        "chats" | "chats-delete" | "chat-named" => {
            let hours = |n: i64| model.now_unix_secs - n * 3600;
            model.chats = [
                ("Wider letters at small sizes", 0),
                ("Planning a weekend in Đà Lạt", 2),
                ("Comparing three standing desks for a small room", 26),
                ("Rust lifetimes", 30),
                ("Email to the landlord", 80),
            ]
            .into_iter()
            .zip(1..)
            .map(|((title, ago), id)| Chat {
                id,
                title: title.to_string(),
                named: true,
                updated_at: hours(ago),
            })
            .collect();
            model.chat = Some(1);
            ui.state.conversation = vec![question, message(false, answer)];
            ui.state.chats_open = scene != "chat-named";
            ui.state.deleting_chat = (scene == "chats-delete").then_some(2);
        }
        "chat-menu" => ui.open_popover(PopoverKind::Assistant, past),
        _ => {}
    }
}

/// Everything an answer can have.
const SAMPLE_MARKDOWN: &str = "\
## The shape of letters

The essay argues that **smaller text** needs *wider* proportions, with `font-optical-sizing: auto`.

- **Counters** stay open, so letters are told apart on coarse screens
  - Most of all in `a`, `e` and `s`
- **Contrast** between strokes goes down

1. Pick a size
2. Compare it with [the specimen](https://typejournal.design/specimen)

> At 13 px, generous counters matter more than dramatic stroke contrast.

| Size | Tracking | Use |
|---|---|---|
| 13 px | +1% | Labels |
| 40 px | −2% | Headings of a page |

```css
p { font-size: 13px; }
```";

/// Three agents working on the same page with all three cursor styles and the page pill.
fn stage_agents(ui: &mut Ui, model: &mut blitz_ui::UiModel, past: Instant, scene: &str) {
    stage_chat(ui, model, past, scene);
    model.pages_ready = true;
    let tab = model.tabs[1].id;
    ui.state.shared_tabs = vec![tab];
    let size = ui.scene().size;
    settle(ui, model, size);
    ui.state.conversation = vec![
        Message {
            from_user: true,
            text: "Check the Q4 receipts and compare them against the travel policy.".to_string(),
            ..Message::default()
        },
        Message {
            text: "Three agents are checking the page together.".to_string(),
            ..Message::default()
        },
    ];
    let _ = ui.start_task(past);
    model.page_items = vec![
        PageItem {
            tab,
            element: "1:1".to_string(),
            rect: Rect::new(120.0, 140.0, 190.0, 40.0),
        },
        PageItem {
            tab,
            element: "1:2".to_string(),
            rect: Rect::new(410.0, 290.0, 210.0, 40.0),
        },
        PageItem {
            tab,
            element: "1:3".to_string(),
            rect: Rect::new(690.0, 440.0, 190.0, 40.0),
        },
    ];
    let events = vec![
        AgentEvent::Planned {
            agents: vec![
                Agent {
                    name: "Verifier".to_string(),
                    activity: "Matching totals".to_string(),
                    cursor: CursorStyle::Solid,
                },
                Agent {
                    name: "Exporter".to_string(),
                    activity: "Reading receipts".to_string(),
                    cursor: CursorStyle::Outlined,
                },
                Agent {
                    name: "Reviewer".to_string(),
                    activity: "Checking policy".to_string(),
                    cursor: CursorStyle::Half,
                },
            ],
            steps: vec![
                "Read receipts".to_string(),
                "Match totals".to_string(),
                "Prepare summary".to_string(),
            ],
        },
        AgentEvent::Step {
            index: 0,
            label: "Read receipts".to_string(),
            state: StepState::Done,
        },
        AgentEvent::Step {
            index: 1,
            label: "Match totals".to_string(),
            state: StepState::Running,
        },
        AgentEvent::Point {
            agent: 0,
            tab,
            element: "1:1".to_string(),
            click: false,
        },
        AgentEvent::Point {
            agent: 1,
            tab,
            element: "1:2".to_string(),
            click: false,
        },
        AgentEvent::Point {
            agent: 2,
            tab,
            element: "1:3".to_string(),
            click: false,
        },
    ];
    for event in events {
        ui.agent_event(event, past);
    }
    if scene == "agents-roaming" {
        stage_roaming(ui, tab, past);
    }
    settle(ui, model, size);
    if scene == "agents-paused" {
        ui.activate(Target::PagePause, model, past);
        settle(ui, model, size);
    }
}

/// Three agents in the middle of what they do.
fn stage_roaming(ui: &mut Ui, tab: blitz_runtime::blitz_core::TabId, past: Instant) {
    // One reads, one thinks beside the item it was at, and one has just clicked.
    let ago = |millis| {
        let then = Instant::now().checked_sub(Duration::from_millis(millis));
        then.unwrap_or(past)
    };
    let does = |agent, text: &str| AgentEvent::Activity {
        agent,
        text: text.to_string(),
    };
    let roam = |agent, how| AgentEvent::Roam { agent, tab, how };
    ui.agent_event(does(0, "Reading The shape of letters"), past);
    ui.agent_event(roam(0, Roam::Reading), ago(1_900));
    ui.agent_event(does(1, "Thinking"), past);
    ui.agent_event(roam(1, Roam::Thinking), ago(1_700));
    ui.agent_event(does(2, "Clicking “Specimen”"), past);
    let click = AgentEvent::Point {
        agent: 2,
        tab,
        element: "1:3".to_string(),
        click: true,
    };
    ui.agent_event(click, ago(700));
}

/// Bolt with a connected model that can use pages, and a task it was handed in the chat.
fn stage_task(ui: &mut Ui, model: &mut blitz_ui::UiModel, past: Instant, scene: &str) {
    stage_chat(ui, model, past, scene);
    model.pages_ready = true;
    let size = ui.scene().size;
    settle(ui, model, size);
    if scene == "task-start" {
        return;
    }
    let tab = model.tabs[1].id;
    ui.state.conversation = vec![
        Message {
            from_user: true,
            text: "Order the printed edition of this essay, one copy.".to_string(),
            ..Message::default()
        },
        Message {
            text: "I’ll look for the printed edition on the page you shared.".to_string(),
            ..Message::default()
        },
    ];
    let _ = ui.start_task(past);
    let step = |index, label: &str, state| AgentEvent::Step {
        index,
        label: label.to_string(),
        state,
    };
    let steps = ["Find the printed edition", "Fill in the order", "Order it"];
    model.page_items = vec![PageItem {
        tab,
        element: "1:12".to_string(),
        rect: Rect::new(90.0, 150.0, 150.0, 36.0),
    }];
    let mut events = vec![
        AgentEvent::Planned {
            agents: vec![Agent {
                name: "Buyer".to_string(),
                activity: String::new(),
                cursor: CursorStyle::Solid,
            }],
            steps: steps.map(str::to_string).to_vec(),
        },
        step(0, steps[0], StepState::Done),
        step(1, steps[1], StepState::Running),
        AgentEvent::Activity {
            agent: 0,
            text: "Filling in the order".to_string(),
        },
        AgentEvent::Point {
            agent: 0,
            tab,
            element: "1:12".to_string(),
            click: false,
        },
    ];
    let title = "Let the agent “Buyer” click “Order now” on typejournal.design?";
    let mut detail = "This sends a form.".to_string();
    match scene {
        "task-approval" | "task-answered" => detail += "\n“Edition”: “Printed”\n“Copies”: “1”",
        "task-approval-long" => {
            detail += "\nIts name doesn’t say what it does.\n“Name”: “Nguyễn Thị Minh Khai”\n\
                       “Address”: “227 Đường Nguyễn Văn Cừ, Phường 4, Quận 5, Thành phố Hồ Chí Minh”\n\
                       “Gift note”: “誕生日おめでとう！ I hope that you like it as much as I did.”\n\
                       “Donaudampfschifffahrtsgesellschaftskapitänsmützenabzeichennummer”: “7”\n\
                       “Edition”: “Printed”\n“Copies”: “1”\n“Wrapping”: “Brown paper”\n\
                       “Delivery”: “Weekdays after 17:00”\nAnd 3 more.\n\
                       Address: https://typejournal.design/shape/order?edition=printed&copies=1";
        }
        _ => detail.clear(),
    }
    if !detail.is_empty() {
        events.push(AgentEvent::ApprovalNeeded(Approval {
            id: 1,
            title: title.to_string(),
            detail,
            confirm: "Allow".to_string(),
        }));
    }
    for event in events {
        ui.agent_event(event, past);
    }
    if scene == "task-answered" {
        // By keyboard, which then stays in the panel.
        settle(ui, model, size);
        ui.focus_on(Target::AiDecline(1), true, model, past);
        ui.key(Key::Enter, Modifiers::default(), model, past);
    }
}

fn settle(ui: &mut Ui, model: &blitz_ui::UiModel, size: (f32, f32)) {
    ui.layout(size.0, size.1, model);
}

/// Bolt with the demo's task in the state the scene names.
fn stage_bolt(ui: &mut Ui, model: &mut blitz_ui::UiModel, past: Instant, scene: &str) {
    ui.set_ai_open(true, past);
    let tab = model.tabs[model.tabs.len() - 1].id;
    ui.state.shared_tabs = vec![tab];
    let size = ui.scene().size;
    match scene {
        "bolt-listening" | "bolt-transcribing" => {
            settle(ui, model, size);
            let started = past.checked_sub(Duration::from_secs(3)).unwrap_or(past);
            ui.activate(Target::AiMic, model, started);
            for n in 0..64_u8 {
                // Two short phrases with a breath between them.
                let phrase = (f32::from(n) / 64.0 * std::f32::consts::TAU).sin().abs();
                ui.voice_level(phrase * (0.55 + 0.45 * (f32::from(n) * 1.9).sin()));
            }
            if scene == "bolt-transcribing" {
                ui.voice_transcribing();
            }
            return;
        }
        "bolt-attachments" => {
            ui.attach(vec![
                "Travel policy.pdf".into(),
                "Receipts October to December.zip".into(),
                "Limits.xlsx".into(),
            ]);
            ui.state.prompt.set(SAMPLE_TASK);
            return;
        }
        "bolt-mic-problem" => {
            settle(ui, model, size);
            ui.activate(Target::AiMic, model, past);
            ui.voice_failed("No microphone found. Plug one in, then try again.", past);
            return;
        }
        _ => {}
    }

    ui.state.prompt.set(SAMPLE_TASK);
    ui.attach(vec!["Travel policy.pdf".into()]);
    settle(ui, model, size);
    ui.activate(Target::Send, model, past);
    let play = |ui: &mut Ui, model: &mut blitz_ui::UiModel, cues: Vec<_>, at: Instant| {
        for (_, cue) in cues {
            match cue {
                Cue::Agent(event) => ui.agent_event(event, at),
                Cue::Page(change) => change.apply(model.expenses.get_or_insert_default()),
            }
        }
        settle(ui, model, size);
    };
    let mut cues = demo::work(tab, 1);
    match scene {
        // Exporter has just set off for its last category, and Verifier has found the flight.
        "bolt-working" => {
            let flagged = |(_, cue): &_| *cue == Cue::Page(PageChange::Flagged(1));
            let found = cues.iter().position(flagged).unwrap_or_default();
            cues.truncate(found + 2);
            play(ui, model, cues, past);
        }
        // Both cursors part of the way to where they are going, and one that just clicked.
        "bolt-moving" => {
            let click = cues.iter().rposition(|(_, cue)| {
                matches!(cue, Cue::Agent(AgentEvent::Point { element, .. }) if element == "total")
            });
            let rest = cues.split_off(click.unwrap_or_default());
            play(ui, model, cues, past);
            let now = Instant::now();
            let moving = now.checked_sub(Duration::from_millis(200)).unwrap_or(now);
            play(ui, model, rest.into_iter().take(1).collect(), moving);
        }
        _ => play(ui, model, cues, past),
    }
    match scene {
        "bolt-paused" => {
            ui.activate(Target::AiDecline(1), model, past);
        }
        "bolt-finished" => {
            ui.activate(Target::AiApprove(1), model, past);
            play(ui, model, demo::submit(tab), past);
        }
        _ => {}
    }
}

#[cfg(not(servo))]
fn write_png(
    canvas: &mut Canvas<OpenGl>,
    (width, height): (u32, u32),
    file: &PathBuf,
) -> Result<(), Box<dyn Error>> {
    // The window is in the top left of the picture.
    let image = canvas.screenshot()?;
    let rows = image.rows().take(height as usize);
    let shown = rows.flat_map(|row| row.iter().take(width as usize));
    let pixels: Vec<u8> = shown.flat_map(|p| [p.r, p.g, p.b]).collect();
    write_rgb_png(width, height, &pixels, file)
}

fn write_rgb_png(
    width: u32,
    height: u32,
    pixels: &[u8],
    file: &PathBuf,
) -> Result<(), Box<dyn Error>> {
    let mut encoder = png::Encoder::new(BufWriter::new(File::create(file)?), width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(pixels)?;
    Ok(())
}
