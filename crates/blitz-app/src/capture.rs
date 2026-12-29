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
use blitz_ui::{NEW_TAB_URL, PopoverKind, Protection, Target, Ui};
#[cfg(not(feature = "servo-backend"))]
use femtovg::Canvas;
#[cfg(not(feature = "servo-backend"))]
use femtovg::renderer::OpenGl;

use crate::backend::{Backend, in_memory};

/// Tabs in the main Figma frame.
const TABS: [(&str, &str); 6] = [
    ("New tab", NEW_TAB_URL),
    ("The shape of letters", "https://typejournal.example/shape"),
    (
        "Blitz / Issues",
        "https://github.com/MiataPear/blitz/issues",
    ),
    (
        "Browser studies",
        "https://www.figma.com/design/browser-studies",
    ),
    ("Inbox (3)", "https://mail.google.com/mail"),
    ("Course dashboard", "https://canvas.instructure.com/courses"),
];

/// Bookmarks in the main Figma frame.
const BOOKMARKS: [(&str, &str, &str); 9] = [
    ("GitHub", "https://github.com", "default"),
    ("Figma", "https://www.figma.com", "default"),
    ("Canvas", "https://canvas.instructure.com", "default"),
    ("Gmail", "https://mail.google.com", "default"),
    ("Notes", "https://keep.google.com", "default"),
    ("Type Journal", "https://typejournal.example", "default"),
    ("Servo Docs", "https://book.servo.org", "default"),
    ("VinUniversity", "https://vinuni.edu.vn", "University"),
    ("Repository", "https://github.com/MiataPear/blitz", "Blitz"),
];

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
        Some(Self {
            file,
            scene: value("--scene").unwrap_or_else(|| "new-tab".to_string()),
            url: value("--url"),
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
        backend
    }

    /// Put the interface into the requested scene.
    pub fn stage(&self, ui: &mut Ui, backend: &mut Backend) {
        if self.file.is_none() || self.url.is_some() {
            return;
        }
        // Far enough back that every transition has already finished.
        let past = Instant::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap_or_else(Instant::now);
        let tab = match self.scene.as_str() {
            "address" => 2,
            "page" => 1,
            _ => 0,
        };
        let id = backend.model.tabs[tab].id;
        backend.sample_protection = self.url.is_none().then_some(Protection {
            connected: true,
            filters_ready: true,
            ads_blocked: 24,
            trackers_blocked: 12,
        });
        backend.dispatch(BrowserCommand::ActivateTab(id));
        let model = &mut backend.model;
        model.clock = "21:08".to_string();
        ui.state.motion_paused = false;
        ui.layout(self.size.0 as f32, self.size.1 as f32, model);
        match self.scene.as_str() {
            "shield" => ui.open_popover(PopoverKind::Shield, past),
            "shield-paused" => {
                ui.activate(Target::ToggleBlocking, model, past);
                ui.open_popover(PopoverKind::Shield, past);
            }
            "ai" => ui.set_ai_open(true, past),
            "ai-chat" => {
                ui.set_ai_open(true, past);
                ui.activate(Target::Suggestion(0), model, past);
                ui.activate(Target::Send, model, past);
                ui.state.shared_tabs.push(model.tabs[1].id);
                ui.open_popover(PopoverKind::TabPicker, past);
                ui.focus_on(Target::Prompt, false, model, Instant::now());
                ui.text_input(
                    "Compare the two articles I have open and tell me where they disagree",
                    model,
                    Instant::now(),
                );
            }
            "menu" => ui.open_popover(PopoverKind::Menu, past),
            "search-engines" => ui.open_popover(PopoverKind::SearchEngines, past),
            "edit" => {
                ui.state.minimal_shortcuts = true;
                ui.open_popover(PopoverKind::EditStartPage, past);
            }
            "address" => ui.focus_on(Target::Address, false, model, Instant::now()),
            "page" => ui.open_popover(PopoverKind::Folder(1), past),
            "typing" => ui.text_input("Tiếng Việt 日本語 rust", model, Instant::now()),
            _ => {}
        }
    }

    /// Write the frame just rendered. Returns `None` when only `--demo` was asked for.
    #[cfg(not(feature = "servo-backend"))]
    pub fn save(&self, canvas: &mut Canvas<OpenGl>) -> Option<Result<(), Box<dyn Error>>> {
        let file = self.file.as_ref()?;
        Some(write_png(canvas, file))
    }

    /// Write raw composited RGB pixels from the window framebuffer.
    #[cfg(feature = "servo-backend")]
    pub fn save_rgb(
        &self,
        width: u32,
        height: u32,
        pixels: &[u8],
    ) -> Option<Result<(), Box<dyn Error>>> {
        let file = self.file.as_ref()?;
        Some(write_rgb_png(width, height, pixels, file))
    }

    /// Returns `true` when running a static one-frame Figma `--capture` without a live `--url`.
    #[must_use]
    pub const fn is_static_screenshot(&self) -> bool {
        self.file.is_some() && self.url.is_none()
    }

    /// Optional URL to load in live Servo before saving a `--capture` screenshot.
    #[must_use]
    pub fn live_url(&self) -> Option<&str> {
        self.url.as_deref()
    }
}

#[cfg(not(feature = "servo-backend"))]
fn write_png(canvas: &mut Canvas<OpenGl>, file: &PathBuf) -> Result<(), Box<dyn Error>> {
    let image = canvas.screenshot()?;
    let (width, height) = (
        u32::try_from(image.width())?,
        u32::try_from(image.height())?,
    );
    let pixels: Vec<u8> = image.pixels().flat_map(|p| [p.r, p.g, p.b]).collect();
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
