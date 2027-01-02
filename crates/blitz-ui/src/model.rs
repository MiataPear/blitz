//! Read-only data the chrome draws, assembled by the app from the backend each time it changes.

use blitz_runtime::blitz_config::{SearchEngine, Shortcut};
use blitz_runtime::blitz_core::page::{Choice, ControlId, DialogKind};
use blitz_runtime::blitz_core::{AddressState, TabId, TabState};
use blitz_runtime::blitz_storage::{Bookmark, Chat, HistoryEntry};
use blitz_runtime::{BrowserSnapshot, TabSnapshot};

use crate::chat::ModelInfo;
use crate::expenses::ExpensesPage;
use crate::geometry::Rect;
use crate::icons::Icon;

/// URL of the native start page. The backend treats `about:` URLs as opaque, so it round-trips.
pub const NEW_TAB_URL: &str = "about:newtab";

/// Bookmarks stored in this folder sit directly on the bookmarks bar; others become folders.
pub const BOOKMARKS_BAR_FOLDER: &str = "default";

/// Whether the backend can block requests, and what it has blocked this session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Protection {
    /// `false` until the web engine cancels the requests the blocker rejects.
    pub connected: bool,
    /// `false` until the filter lists are downloaded.
    pub filters_ready: bool,
    pub ads_blocked: u32,
    pub trackers_blocked: u32,
}

/// Current state of a download item.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DownloadState {
    Downloading { progress: f32 },
    Done,
    Failed,
}

/// One row in the Downloads panel.
#[derive(Debug, Clone, PartialEq)]
pub struct DownloadItem {
    pub id: u64,
    pub filename: String,
    pub detail: String,
    pub state: DownloadState,
}

/// Error shown in place of a page that could not load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageError {
    pub host: String,
    pub detail: String,
}

/// A page's dropdown that is waiting for a choice. See [`crate::Ui::open_dropdown`].
#[derive(Debug, Clone, PartialEq)]
pub struct PageDropdown {
    pub id: ControlId,
    /// Where its field is, in window coordinates.
    pub at: Rect,
    pub choices: Vec<Choice>,
    /// The [`Choice::id`]s that are chosen now.
    pub chosen: Vec<usize>,
    /// Whether several can be chosen at once.
    pub several: bool,
}

/// A page's pop-up that waits for an answer, over that page only.
#[derive(Debug, Clone, PartialEq)]
pub struct PageDialog {
    pub id: ControlId,
    pub tab: TabId,
    /// The host that asks, as the engine knows it. Empty if there is none.
    pub site: String,
    pub kind: DialogKind,
    pub message: String,
}

/// An item of a web page that an agent points at.
#[derive(Debug, Clone, PartialEq)]
pub struct PageItem {
    pub tab: TabId,
    /// The name that [`crate::AgentEvent::Point`] uses for it.
    pub element: String,
    /// Relative to the page. The page decides it, so it can be anything.
    pub rect: Rect,
}

/// Platform layout for custom borderless window buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindowControlsStyle {
    /// Windows / Linux: Minimize, Maximize, Close on the top-right.
    #[default]
    Windows,
    /// macOS: Close, Minimize, Zoom circular traffic lights on the top-left.
    MacOs,
}

/// Everything the chrome needs to draw a frame.
#[derive(Debug, Clone, Default)]
#[allow(clippy::struct_excessive_bools)] // Independent feature and window flags.
pub struct UiModel {
    pub tabs: Vec<TabSnapshot>,
    pub active_tab: Option<TabId>,
    /// Oldest first, so the bar grows to the right.
    pub bookmarks: Vec<Bookmark>,
    pub history: Vec<HistoryEntry>,
    pub downloads: Vec<DownloadItem>,
    pub loading_tabs: Vec<TabId>,
    /// The page that shows wants the whole screen.
    pub full_screen: bool,
    pub page_error: Option<PageError>,
    /// Why there is no web engine to show pages with, if it is more than that it still has to start.
    pub engine_problem: Option<String>,
    pub show_bookmarks_bar: bool,
    /// The sites on the new tab page, at most [`MAX_SHORTCUTS`].
    pub shortcuts: Vec<Shortcut>,
    pub search_engine: SearchEngine,
    pub protection: Protection,
    /// `false` until an AI model backend is connected.
    pub ai_connected: bool,
    /// The model Bolt chats with, if people connected one themselves.
    pub assistant: Option<ModelInfo>,
    /// Saved chats, the most recently used first.
    pub chats: Vec<Chat>,
    /// The saved chat being shown, if it is one.
    pub chat: Option<i64>,
    /// `true` when something can run tasks, so messages start or steer one. Otherwise they chat.
    /// The demo's switch: every message is a task of its own.
    pub agents_ready: bool,
    /// `true` when the connected model can read and use shared pages. Messages go to the chat, which
    /// may turn one into a task. See [`crate::Ui::start_task`].
    pub pages_ready: bool,
    /// Where the items of web pages are that the agents' cursors point at.
    pub page_items: Vec<PageItem>,
    /// `true` when this build can record speech and turn it into text.
    pub voice_ready: bool,
    /// Local time as `HH:MM`.
    pub clock: String,
    /// Current Unix timestamp in seconds, used for History day grouping.
    pub now_unix_secs: i64,
    pub maximized: bool,
    /// Contents of the sample page, when there is one.
    pub expenses: Option<ExpensesPage>,
    /// The page's dropdown that Blitz is showing, if any.
    pub dropdown: Option<PageDropdown>,
    /// A page's pop-up. It shows while its tab does.
    pub dialog: Option<PageDialog>,
    pub window_controls: WindowControlsStyle,
    /// `true` once the engine draws the page area itself.
    pub engine_paints_page: bool,
}

impl UiModel {
    /// Copy tab and ad blocker state out of a backend snapshot.
    pub fn apply_snapshot(&mut self, snapshot: BrowserSnapshot) {
        self.tabs = snapshot.tabs;
        self.active_tab = snapshot.active_tab;
        self.search_engine = snapshot.search_engine;
        self.loading_tabs = snapshot.loading_tabs;
        self.full_screen = snapshot.full_screen;
        self.protection = Protection {
            connected: snapshot.protection.connected,
            filters_ready: snapshot.protection.filters_ready,
            ads_blocked: snapshot.protection.ads_blocked,
            trackers_blocked: snapshot.protection.trackers_blocked,
        };
    }

    #[must_use]
    pub fn active(&self) -> Option<&TabSnapshot> {
        self.tab(self.active_tab?)
    }

    /// Name of the chat being shown.
    #[must_use]
    pub fn chat_title(&self) -> Option<&str> {
        let id = self.chat?;
        let chat = self.chats.iter().find(|chat| chat.id == id)?;
        Some(&chat.title)
    }

    #[must_use]
    pub fn tab(&self, id: TabId) -> Option<&TabSnapshot> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    #[must_use]
    pub fn is_tab_loading(&self, id: TabId) -> bool {
        self.loading_tabs.contains(&id)
    }

    #[must_use]
    pub fn is_tab_sleeping(&self, tab: &TabSnapshot) -> bool {
        Some(tab.id) != self.active_tab
            && tab.url != NEW_TAB_URL
            && matches!(tab.state, TabState::Hibernated | TabState::Unloaded)
    }

    #[must_use]
    pub fn active_download_progress(&self) -> Option<f32> {
        let mut count = 0u32;
        let mut sum = 0.0_f32;
        for item in &self.downloads {
            if let DownloadState::Downloading { progress } = item.state {
                count += 1;
                sum += progress.clamp(0.0, 1.0);
            }
        }
        (count > 0).then(|| sum / count as f32)
    }

    #[must_use]
    pub fn on_new_tab_page(&self) -> bool {
        self.active().is_none_or(|tab| tab.url == NEW_TAB_URL)
    }

    #[must_use]
    pub fn is_bookmarked(&self, url: &str) -> bool {
        self.bookmarks.iter().any(|bookmark| bookmark.url == url)
    }

    /// Bookmarks shown directly on the bar.
    pub fn bar_bookmarks(&self) -> impl Iterator<Item = &Bookmark> {
        self.bookmarks
            .iter()
            .filter(|bookmark| bookmark.folder == BOOKMARKS_BAR_FOLDER)
    }

    /// Folder names in the order they were first used.
    #[must_use]
    pub fn folders(&self) -> Vec<&str> {
        let mut folders = Vec::new();
        for bookmark in &self.bookmarks {
            let name = bookmark.folder.as_str();
            if name != BOOKMARKS_BAR_FOLDER && !folders.contains(&name) {
                folders.push(name);
            }
        }
        folders
    }
}

/// Said instead of an address that the page in place may not have.
const DOUBTFUL_ADDRESS: &str = "Address can’t be confirmed";

/// Whether the page in place may be of another site than the engine says.
#[must_use]
pub fn is_doubtful(tab: &TabSnapshot) -> bool {
    tab.address == AddressState::Doubtful
}

/// Address-bar text for a tab, or what is said if its address is in doubt.
#[must_use]
pub fn shown_address(tab: &TabSnapshot) -> &str {
    if is_doubtful(tab) {
        DOUBTFUL_ADDRESS
    } else {
        display_url(&tab.url)
    }
}

/// Title shown for a tab.
#[must_use]
pub fn tab_title(tab: &TabSnapshot) -> &str {
    if tab.url == NEW_TAB_URL {
        "New tab"
    } else if is_doubtful(tab) && tab.title.trim().is_empty() {
        DOUBTFUL_ADDRESS
    } else if tab.title.trim().is_empty() {
        host(&tab.url)
    } else {
        &tab.title
    }
}

/// Host part of a URL without `www.`.
#[must_use]
pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    host.strip_prefix("www.").unwrap_or(host)
}

/// Address-bar text for a URL that is not being edited.
#[must_use]
pub fn display_url(url: &str) -> &str {
    if url == NEW_TAB_URL {
        return "New tab";
    }
    // `http://` stays visible because it tells people the page is not encrypted.
    url.strip_prefix("https://")
        .unwrap_or(url)
        .trim_end_matches('/')
}

/// Small icon for a site. Real favicons can replace this once the engine reports them.
#[must_use]
pub fn site_icon(url: &str) -> Icon {
    let host = host(url);
    let is = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    if is("github.com") {
        Icon::GitHub
    } else if is("figma.com") {
        Icon::Figma
    } else if is("instructure.com") || is("canvas.edu") {
        Icon::Canvas
    } else if host == "mail.google.com" {
        Icon::Mail
    } else if host == "keep.google.com" {
        Icon::Notes
    } else if is("typejournal.design") || is("typejournal.example") {
        Icon::Type
    } else {
        Icon::Web
    }
}

/// Most shortcuts the new tab page can hold.
pub const MAX_SHORTCUTS: usize = 10;

/// The shortcuts from the main Figma frame, until people change them.
#[must_use]
pub fn default_shortcuts() -> Vec<Shortcut> {
    [
        ("GitHub", "https://github.com"),
        ("Figma", "https://www.figma.com"),
        ("Canvas", "https://canvas.instructure.com"),
        ("Mail", "https://mail.google.com"),
        ("Notes", "https://keep.google.com"),
    ]
    .map(|(name, url)| Shortcut {
        name: name.to_string(),
        url: url.to_string(),
    })
    .to_vec()
}

/// Large icon for a site, if Blitz has one.
#[must_use]
pub fn shortcut_icon(url: &str) -> Option<Icon> {
    match site_icon(url) {
        Icon::GitHub => Some(Icon::GitHubLarge),
        Icon::Figma => Some(Icon::FigmaLarge),
        Icon::Canvas => Some(Icon::CanvasLarge),
        Icon::Mail => Some(Icon::MailLarge),
        Icon::Notes => Some(Icon::NotesLarge),
        Icon::Web => None,
        icon => Some(icon),
    }
}

/// The full address of a site as people type it, or `None` if it can't be one.
#[must_use]
pub fn web_address(input: &str) -> Option<String> {
    let input = input.trim();
    if input.contains(|c: char| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let (scheme, rest) = match input.split_once("://") {
        Some((scheme, rest)) => (Some(scheme.to_ascii_lowercase()), rest),
        None => (None, input),
    };
    let site = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let name = match site.rsplit_once(':') {
        Some((name, port)) => {
            port.parse::<u16>().ok()?;
            name
        }
        None => site,
    };
    let local = name.eq_ignore_ascii_case("localhost");
    let label = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
    };
    let site = name.contains('.') && name.split('.').all(label);
    if !(local || site) {
        return None;
    }
    match scheme.as_deref() {
        Some(scheme @ ("http" | "https")) => Some(format!("{scheme}://{rest}")),
        Some(_) => None,
        None if local => Some(format!("http://{rest}")),
        None => Some(format!("https://{rest}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_shortened_for_display() {
        assert_eq!(display_url(NEW_TAB_URL), "New tab");
        assert_eq!(display_url("https://servo.org/"), "servo.org");
        assert_eq!(display_url("http://servo.org"), "http://servo.org");
        assert_eq!(host("https://www.figma.com/design/x?y#z"), "figma.com");
    }

    #[test]
    fn addresses_are_completed_and_anything_else_is_refused() {
        let full = |input| web_address(input).unwrap_or_default();
        assert_eq!(full(" servo.org "), "https://servo.org");
        assert_eq!(full("HTTP://servo.org/a?b"), "http://servo.org/a?b");
        assert_eq!(full("localhost:3000/x"), "http://localhost:3000/x");
        for wrong in [
            "",
            "servo",
            "two words.com",
            "javascript:alert(1)",
            "file:///c:/a.b",
            "https://",
            ".com",
        ] {
            assert_eq!(web_address(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn lookalike_hosts_do_not_get_a_brand_icon() {
        assert_eq!(site_icon("https://gist.github.com/x"), Icon::GitHub);
        assert_eq!(site_icon("https://notgithub.com"), Icon::Web);
        assert_eq!(site_icon("https://github.com.evil.example"), Icon::Web);
        assert_eq!(site_icon("https://typejournal.design/shape"), Icon::Type);
        assert_eq!(site_icon("https://typejournal.example/shape"), Icon::Type);
    }
}
