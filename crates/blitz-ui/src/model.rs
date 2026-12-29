//! Read-only data the chrome draws, assembled by the app from the backend each time it changes.

use blitz_runtime::blitz_config::SearchEngine;
use blitz_runtime::blitz_core::TabId;
use blitz_runtime::blitz_storage::{Bookmark, HistoryEntry};
use blitz_runtime::{BrowserSnapshot, TabSnapshot};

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
pub struct UiModel {
    pub tabs: Vec<TabSnapshot>,
    pub active_tab: Option<TabId>,
    /// Oldest first, so the bar grows to the right.
    pub bookmarks: Vec<Bookmark>,
    pub history: Vec<HistoryEntry>,
    pub show_bookmarks_bar: bool,
    pub search_engine: SearchEngine,
    pub protection: Protection,
    /// Local time as `HH:MM`.
    pub clock: String,
    pub maximized: bool,
    pub window_controls: WindowControlsStyle,
    /// `true` once the engine draws the page area itself.
    pub engine_paints_page: bool,
}

impl UiModel {
    /// Copy tab and ad blocker state out of a backend snapshot.
    pub fn apply_snapshot(&mut self, snapshot: BrowserSnapshot) {
        self.tabs = snapshot.tabs;
        self.active_tab = snapshot.active_tab;
        self.protection = Protection {
            connected: snapshot.protection.connected,
            filters_ready: snapshot.protection.filters_ready,
            ads_blocked: snapshot.protection.ads_blocked,
            trackers_blocked: snapshot.protection.trackers_blocked,
        };
        self.search_engine = snapshot.search_engine;
    }

    #[must_use]
    pub fn active(&self) -> Option<&TabSnapshot> {
        self.tab(self.active_tab?)
    }

    #[must_use]
    pub fn tab(&self, id: TabId) -> Option<&TabSnapshot> {
        self.tabs.iter().find(|tab| tab.id == id)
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

/// Title shown for a tab.
#[must_use]
pub fn tab_title(tab: &TabSnapshot) -> &str {
    if tab.url == NEW_TAB_URL {
        "New tab"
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
    } else if is("instructure.com") {
        Icon::Canvas
    } else if host == "mail.google.com" {
        Icon::Mail
    } else if host == "keep.google.com" {
        Icon::Notes
    } else if host == "typejournal.example" {
        Icon::Type
    } else {
        Icon::Web
    }
}

/// A site tile on the new tab page.
#[derive(Debug, Clone, Copy)]
pub struct Shortcut {
    pub label: &'static str,
    pub url: &'static str,
    pub icon: Icon,
}

/// Default shortcuts from the main Figma frame.
pub const SHORTCUTS: [Shortcut; 5] = [
    Shortcut {
        label: "GitHub",
        url: "https://github.com",
        icon: Icon::GitHubLarge,
    },
    Shortcut {
        label: "Figma",
        url: "https://www.figma.com",
        icon: Icon::FigmaLarge,
    },
    Shortcut {
        label: "Canvas",
        url: "https://canvas.instructure.com",
        icon: Icon::CanvasLarge,
    },
    Shortcut {
        label: "Mail",
        url: "https://mail.google.com",
        icon: Icon::MailLarge,
    },
    Shortcut {
        label: "Notes",
        url: "https://keep.google.com",
        icon: Icon::NotesLarge,
    },
];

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
    fn lookalike_hosts_do_not_get_a_brand_icon() {
        assert_eq!(site_icon("https://gist.github.com/x"), Icon::GitHub);
        assert_eq!(site_icon("https://notgithub.com"), Icon::Web);
        assert_eq!(site_icon("https://github.com.evil.example"), Icon::Web);
    }
}
