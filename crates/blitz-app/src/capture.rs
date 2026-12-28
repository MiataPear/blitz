//! Sample content and screenshots for comparing the interface with Figma.
//!
//! `blitz --demo` opens the design's sample session in a throwaway profile.
//! `blitz --capture <file.png> [--scene <name>] [--size <W>x<H>]` renders one frame and exits.

use std::error::Error;
use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use blitz_runtime::BrowserCommand;
use blitz_runtime::blitz_config::BlitzConfig;
use blitz_ui::{
    AiNotice, AiQuote, AiStatus, DownloadItem, DownloadState, Message, NEW_TAB_URL, PageError,
    PopoverKind, Protection, Target, Ui,
};
use femtovg::Canvas;
use femtovg::renderer::OpenGl;

use crate::backend::{Backend, in_memory};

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

/// Options parsed from the command line.
#[derive(Debug)]
pub struct Capture {
    file: Option<PathBuf>,
    scene: String,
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
        Some(Self {
            file,
            scene: value("--scene").unwrap_or_else(|| "new-tab".to_string()),
            size: size.unwrap_or((1440, 900)),
        })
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
            backend.dispatch(BrowserCommand::OpenTab {
                url: url.to_string(),
                title: Some(title.to_string()),
                activate: index == 0,
            });
        }
        if self.scene == "narrow" {
            for (title, url) in EXTRA_TABS {
                backend.dispatch(BrowserCommand::OpenTab {
                    url: url.to_string(),
                    title: Some(title.to_string()),
                    activate: false,
                });
            }
        }
        backend
    }

    /// Put the interface into the requested scene.
    pub fn stage(&self, ui: &mut Ui, backend: &mut Backend) {
        if self.file.is_none() {
            return;
        }
        // Far enough back that every transition has already finished.
        let past = Instant::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap_or_else(Instant::now);
        let tab = match self.scene.as_str() {
            "typing-address" | "address" => 2,
            "page" | "page-error" | "ai-one-tab" | "ai-two-tabs" | "ai-reading" | "ai-answer"
            | "ai-error" => 1,
            _ => 0,
        };
        let id = backend.model.tabs[tab].id;
        backend.dispatch(BrowserCommand::ActivateTab(id));
        let model = &mut backend.model;
        model.clock = "21:08".to_string();
        model.now_unix_secs = chrono::Local::now().timestamp();
        model.protection = Protection {
            connected: true,
            ads_blocked: 24,
            trackers_blocked: 12,
        };
        model.ai_connected = self.scene != "ai-disconnected";
        ui.state.motion_paused = false;
        ui.layout(self.size.0 as f32, self.size.1 as f32, model);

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
            scene => stage_ai(ui, model, past, scene),
        }
    }

    /// Write the frame just rendered. Returns `None` when only `--demo` was asked for.
    pub fn save(&self, canvas: &mut Canvas<OpenGl>) -> Option<Result<(), Box<dyn Error>>> {
        let file = self.file.as_ref()?;
        Some(write_png(canvas, file))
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

fn stage_ai(ui: &mut Ui, model: &mut blitz_ui::UiModel, past: Instant, scene: &str) {
    match scene {
        "ai-disconnected" => {
            model.ai_connected = false;
            ui.set_ai_open(true, past);
        }
        "ai" => ui.set_ai_open(true, past),
        "ai-one-tab" => {
            ui.set_ai_open(true, past);
            ui.state.shared_tabs = vec![model.tabs[1].id];
        }
        "ai-two-tabs" => {
            ui.set_ai_open(true, past);
            ui.state.shared_tabs = vec![model.tabs[1].id, model.tabs[2].id];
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
                },
            ];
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

fn write_png(canvas: &mut Canvas<OpenGl>, file: &PathBuf) -> Result<(), Box<dyn Error>> {
    let image = canvas.screenshot()?;
    let (width, height) = (
        u32::try_from(image.width())?,
        u32::try_from(image.height())?,
    );
    let pixels: Vec<u8> = image.pixels().flat_map(|p| [p.r, p.g, p.b]).collect();
    let mut encoder = png::Encoder::new(BufWriter::new(File::create(file)?), width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&pixels)?;
    Ok(())
}
