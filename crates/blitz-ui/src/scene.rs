//! Layout for one frame: where everything is, and what can be clicked, focused, or announced.
//!
//! Taffy places the bands of the window. Positions inside each band come from the Figma frames,
//! which use fixed offsets at 1440 x 900.

use accesskit::Role;
use blitz_runtime::blitz_config::SearchEngine;
use blitz_runtime::blitz_core::TabId;
use taffy::prelude::*;

use crate::geometry::Rect;
use crate::icons::Icon;
use crate::model::{SHORTCUTS, UiModel, display_url, site_icon, tab_title};
use crate::state::{PopoverKind, UiState};
use crate::text::{Face, TextEngine, TextStyle};
use crate::theme;

pub const LABEL: TextStyle = TextStyle::new(Face::Medium, 13.0);
pub const ADDRESS_TEXT: TextStyle = TextStyle::new(Face::Regular, 14.0);
pub const SEARCH_TEXT: TextStyle = TextStyle::new(Face::Regular, 19.0);
pub const PROMPT_TEXT: TextStyle = TextStyle::new(Face::Regular, 15.0);
pub const MESSAGE_TEXT: TextStyle = TextStyle::new(Face::Regular, 14.0);

/// Smallest window the layout supports.
pub const MIN_WINDOW: (f32, f32) = (820.0, 600.0);

const TAB_WIDTH: f32 = 195.0;
const TAB_MIN_WIDTH: f32 = 44.0;
/// The selected tab is this much wider than the others, to fit its angled shoulders.
const TAB_SELECTED_EXTRA: f32 = 12.0;
const TAB_GAP: f32 = 4.0;
const WINDOW_BUTTONS_WIDTH: f32 = 138.0;
/// Empty strip kept free so the window can always be dragged.
const DRAG_STRIP: f32 = 44.0;
const ROW_HEIGHT: f32 = 36.0;
const MAX_LIST_ROWS: usize = 10;

/// Anything the pointer, keyboard, or a screen reader can act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    Tab(TabId),
    CloseTab(TabId),
    NewTab,
    Minimize,
    Maximize,
    CloseWindow,
    Back,
    Forward,
    Reload,
    Address,
    Star,
    Shield,
    Ai,
    Downloads,
    Menu,
    Bookmark(usize),
    Folder(usize),
    Search,
    Shortcut(usize),
    ToggleMotion,
    EditStartPage,
    ClosePopover,
    ToggleBlocking,
    Row(usize),
    CloseAi,
    Suggestion(usize),
    AddTab,
    Prompt,
    Send,
}

impl Target {
    /// Text fields take typed input and show a gold outline while focused.
    #[must_use]
    pub const fn is_field(self) -> bool {
        matches!(self, Self::Address | Self::Search | Self::Prompt)
    }
}

/// What choosing a popover row does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowAction {
    NewTab,
    StartPage,
    ShowHistory,
    ShowSearchEngines,
    SetSearchEngine(SearchEngine),
    ToggleBookmarksBar,
    ToggleReducedMotion,
    ToggleMinimalShortcuts,
    ToggleWallpaper,
    Quit,
    Open(String),
    ShareTab(TabId),
}

/// One row of a list popover.
#[derive(Debug, Clone)]
pub struct Row {
    pub rect: Rect,
    pub label: String,
    pub detail: &'static str,
    pub icon: Option<Icon>,
    pub checked: Option<bool>,
    pub action: RowAction,
}

/// An interactive area, in tab order; later regions are on top of earlier ones.
#[derive(Debug, Clone)]
pub struct Region {
    /// `None` marks a surface that swallows clicks.
    pub target: Option<Target>,
    pub rect: Rect,
    pub role: Role,
    pub label: String,
    pub enabled: bool,
    pub selected: Option<bool>,
}

/// A tab in the title bar.
#[derive(Debug, Clone)]
pub struct TabItem {
    pub id: TabId,
    pub rect: Rect,
    pub close: Option<Rect>,
    pub title: String,
    pub icon: Icon,
    pub selected: bool,
    /// A hairline between this tab and the previous one.
    pub separator: bool,
}

/// A bookmark or folder on the bookmarks bar.
#[derive(Debug, Clone)]
pub struct BarItem {
    pub rect: Rect,
    pub label: String,
    pub icon: Icon,
    pub target: Target,
}

/// New tab page positions.
#[derive(Debug, Clone, Default)]
pub struct StartPage {
    pub clock_top: f32,
    pub search: Rect,
    pub shortcuts: Vec<Rect>,
    pub controls: Rect,
}

/// AI panel positions.
#[derive(Debug, Clone, Default)]
pub struct AiPanel {
    pub rect: Rect,
    pub close: Rect,
    pub suggestions: Vec<Rect>,
    pub conversation: Rect,
    pub shared_label: String,
    pub composer: Rect,
    pub prompt: Rect,
    pub add_tab: Rect,
    pub send: Rect,
}

/// The open popover.
#[derive(Debug, Clone)]
pub struct PopoverView {
    pub kind: PopoverKind,
    pub rect: Rect,
    /// Point the popover grows out of.
    pub origin: (f32, f32),
    pub title: String,
    pub close: Rect,
    pub rows: Vec<Row>,
    pub empty: &'static str,
}

/// Everything needed to paint and interact with one frame.
#[derive(Debug, Clone, Default)]
pub struct Scene {
    pub size: (f32, f32),
    pub title_bar: Rect,
    pub toolbar: Rect,
    pub address: Rect,
    pub bookmarks_bar: Option<Rect>,
    pub page: Rect,
    pub tab_clip: Rect,
    pub tabs: Vec<TabItem>,
    pub new_tab: Rect,
    pub bar_items: Vec<BarItem>,
    pub folder_divider: Option<f32>,
    pub start: Option<StartPage>,
    pub ai: Option<AiPanel>,
    pub popover: Option<PopoverView>,
    pub regions: Vec<Region>,
}

/// Suggested prompts in the AI panel.
pub const SUGGESTIONS: [&str; 3] = [
    "Summarize a page",
    "Compare two tabs",
    "Explain selected text",
];

impl Scene {
    /// Lay out a frame for a window of `width` x `height` logical pixels.
    #[must_use]
    pub fn build(
        width: f32,
        height: f32,
        model: &UiModel,
        state: &UiState,
        text: &mut TextEngine,
    ) -> Self {
        let mut scene = place_bands(width, height, model.show_bookmarks_bar, state.ai_open);
        scene.place_tabs(model, text);
        scene.place_toolbar(model, state);
        scene.place_bookmarks(model, text);
        if model.on_new_tab_page() {
            scene.place_start_page(state);
        }
        if state.ai_open {
            scene.place_ai(model, state);
        }
        if let Some(kind) = state.open_popover() {
            scene.place_popover(kind, model, state, text);
        }
        scene
    }

    /// Topmost interactive region under a point.
    #[must_use]
    pub fn hit(&self, x: f32, y: f32) -> Option<&Region> {
        self.regions.iter().rev().find(|r| r.rect.contains(x, y))
    }

    #[must_use]
    pub fn region(&self, target: Target) -> Option<&Region> {
        self.regions.iter().find(|r| r.target == Some(target))
    }

    /// Left edge, width, and style of the text inside a single-line field.
    #[must_use]
    pub fn field_text(&self, target: Target) -> (f32, f32, TextStyle) {
        if target == Target::Search {
            let search = self.start.as_ref().map(|s| s.search).unwrap_or_default();
            (search.x + 62.0, search.w - 90.0, SEARCH_TEXT)
        } else {
            (self.address.x + 20.0, self.address.w - 70.0, ADDRESS_TEXT)
        }
    }

    fn add(&mut self, target: Target, rect: Rect, role: Role, label: impl Into<String>) {
        self.regions.push(Region {
            target: Some(target),
            rect,
            role,
            label: label.into(),
            enabled: true,
            selected: None,
        });
    }

    fn set_last(&mut self, enabled: bool, selected: Option<bool>) {
        if let Some(last) = self.regions.last_mut() {
            last.enabled = enabled;
            last.selected = selected;
        }
    }

    fn place_tabs(&mut self, model: &UiModel, text: &mut TextEngine) {
        let bar = self.title_bar;
        let mac_controls = model.window_controls == crate::model::WindowControlsStyle::MacOs;
        let buttons_x = if mac_controls {
            bar.right() - 10.0
        } else {
            bar.right() - WINDOW_BUTTONS_WIDTH
        };
        let left = if mac_controls { 84.0 } else { 10.0 };
        // Room for tabs after the new tab button (30 px plus a 10 px gap) and the drag strip.
        let room = (buttons_x - DRAG_STRIP - 40.0 - left).max(TAB_MIN_WIDTH);
        let count = model.tabs.len().max(1) as f32;
        let ideal = (room - TAB_SELECTED_EXTRA - TAB_GAP * (count - 1.0)) / count;
        let width = ideal.clamp(TAB_MIN_WIDTH, TAB_WIDTH);
        self.tab_clip = Rect::new(
            if mac_controls { left - 10.0 } else { 0.0 },
            bar.y,
            if mac_controls {
                room + 20.0
            } else {
                left + room + 10.0
            },
            bar.h,
        );

        let active = model
            .tabs
            .iter()
            .position(|t| Some(t.id) == model.active_tab);
        // With more tabs than fit at minimum width, slide the strip so the active one shows.
        let overflow = active.map_or(0.0, |index| {
            let end = index as f32 * (width + TAB_GAP) + width + TAB_SELECTED_EXTRA;
            (end - room).max(0.0)
        });

        let mut x = left - overflow;
        for (index, tab) in model.tabs.iter().enumerate() {
            let selected = active == Some(index);
            let w = if selected {
                width + TAB_SELECTED_EXTRA
            } else {
                width
            };
            let rect = Rect::new(x, bar.y + 7.0, w, bar.h - 7.0);
            let text_x = 36.0;
            let close = (selected || width >= 90.0)
                .then(|| rect.child(w - if selected { 48.0 } else { 33.0 }, 0.0, 36.0, 41.0));
            let title_room = close.map_or(w - 8.0, |c| c.x - rect.x + 8.0) - text_x;
            let title = text.fit(tab_title(tab), LABEL, title_room.max(0.0));
            self.tabs.push(TabItem {
                id: tab.id,
                rect,
                close,
                title,
                icon: site_icon(&tab.url),
                selected,
                separator: index > 0 && !selected && active != Some(index - 1),
            });
            self.add(Target::Tab(tab.id), rect, Role::Tab, tab_title(tab));
            self.set_last(true, Some(selected));
            if let Some(close) = close {
                let label = format!("Close {}", tab_title(tab));
                self.add(Target::CloseTab(tab.id), close, Role::Button, label);
            }
            x += w + TAB_GAP;
        }

        let new_tab_x = (x - TAB_GAP).min(left + room) + 10.0;
        self.new_tab = Rect::new(new_tab_x, bar.y + 11.0, 30.0, 30.0);
        // Tabs scrolled under the new tab button must not be clickable there.
        let clip_left = self.tab_clip.x;
        let clip_right = self.tab_clip.right();
        self.regions.retain_mut(|region| {
            let right = region.rect.right().min(clip_right);
            let start = region.rect.x.max(clip_left);
            region.rect.x = start;
            region.rect.w = right - start;
            region.rect.w > 0.0
        });
        let new_tab = self.new_tab;
        self.add(Target::NewTab, new_tab, Role::Button, "New tab");

        let maximize = if model.maximized {
            "Restore"
        } else {
            "Maximize"
        };
        if mac_controls {
            // Native macOS top-left traffic light order: Close, Minimize, Zoom.
            for (index, (target, label)) in [
                (Target::CloseWindow, "Close window"),
                (Target::Minimize, "Minimize"),
                (Target::Maximize, maximize),
            ]
            .into_iter()
            .enumerate()
            {
                let rect = Rect::new(14.0 + index as f32 * 20.0, bar.y + 15.0, 18.0, 18.0);
                self.add(target, rect, Role::Button, label);
            }
        } else {
            for (index, (target, label)) in [
                (Target::Minimize, "Minimize"),
                (Target::Maximize, maximize),
                (Target::CloseWindow, "Close window"),
            ]
            .into_iter()
            .enumerate()
            {
                let rect = Rect::new(buttons_x + index as f32 * 46.0, bar.y, 46.0, bar.h);
                self.add(target, rect, Role::Button, label);
            }
        }
    }

    fn place_toolbar(&mut self, model: &UiModel, state: &UiState) {
        let bar = self.toolbar;
        let active = model.active();
        let on_page = !model.on_new_tab_page();

        self.add(
            Target::Back,
            bar.child(14.0, 6.0, 39.0, 44.0),
            Role::Button,
            "Back",
        );
        self.set_last(active.is_some_and(|t| t.can_go_back), None);
        self.add(
            Target::Forward,
            bar.child(53.0, 6.0, 39.0, 44.0),
            Role::Button,
            "Forward",
        );
        self.set_last(active.is_some_and(|t| t.can_go_forward), None);
        self.add(
            Target::Reload,
            bar.child(97.0, 6.0, 44.0, 44.0),
            Role::Button,
            "Refresh",
        );
        self.set_last(on_page, None);

        let address = self.address;
        let url = active.map_or("New tab", |t| display_url(&t.url));
        self.add(
            Target::Address,
            address,
            Role::UrlInput,
            format!("Address: {url}"),
        );
        if let Some(tab) = active.filter(|_| on_page) {
            let saved = model.is_bookmarked(&tab.url);
            let star = Rect::centered(address.right() - 24.0, address.center().1, 40.0, 40.0);
            let label = if saved {
                "Remove bookmark"
            } else {
                "Bookmark this page"
            };
            self.add(Target::Star, star, Role::Button, label);
            self.set_last(true, Some(saved));
        }

        let shield = if state.blocking_paused {
            "Ad blocker, paused"
        } else {
            "Ad blocker"
        };
        for (index, (target, label)) in [
            (Target::Shield, shield),
            (Target::Ai, "Blitz AI"),
            (Target::Downloads, "Downloads"),
            (Target::Menu, "More options"),
        ]
        .into_iter()
        .enumerate()
        {
            let cx = bar.right() - 161.0 + index as f32 * 46.0;
            let rect = Rect::centered(cx, bar.center().1, 44.0, 44.0);
            self.add(target, rect, Role::Button, label);
        }
    }

    fn place_bookmarks(&mut self, model: &UiModel, text: &mut TextEngine) {
        let Some(bar) = self.bookmarks_bar else {
            return;
        };
        let limit = bar.right() - 16.0;
        let mut x = bar.x + 16.0;
        let mut push = |x: f32, label: &str, icon: Icon, target: Target| -> Option<f32> {
            let label = text.fit(label, LABEL, 160.0);
            // Figma sizes these frames from the rounded-up text box; folders have less padding.
            let padding = if icon == Icon::Folder { 36.0 } else { 38.0 };
            let width = padding + text.width(&label, LABEL).ceil();
            let rect = Rect::new(x, bar.y + 2.0, width, 30.0);
            (rect.right() <= limit).then(|| {
                self.bar_items.push(BarItem {
                    rect,
                    label,
                    icon,
                    target,
                });
                rect.right()
            })
        };

        for (index, bookmark) in model.bar_bookmarks().enumerate() {
            let target = Target::Bookmark(index);
            let icon = site_icon(&bookmark.url);
            let Some(right) = push(x, &bookmark.title, icon, target) else {
                break;
            };
            x = right + 10.0;
        }
        let folders = model.folders();
        if !folders.is_empty() {
            let has_bookmarks = x > bar.x + 16.0;
            let divider = x + 1.0;
            if has_bookmarks {
                x = divider + 19.0;
            }
            for (index, name) in folders.iter().enumerate() {
                let Some(right) = push(x, name, Icon::Folder, Target::Folder(index)) else {
                    break;
                };
                if has_bookmarks {
                    self.folder_divider = Some(divider);
                }
                x = right + 19.0;
            }
        }

        for item in self.bar_items.clone() {
            let role = match item.target {
                Target::Folder(_) => Role::Button,
                _ => Role::Link,
            };
            self.add(item.target, item.rect, role, item.label);
        }
    }

    fn place_start_page(&mut self, state: &UiState) {
        let page = self.page;
        // Figma's page is 758 px tall. Taller windows push the block down, shorter ones pull it up.
        let shift = ((page.h - 758.0) * 0.4).max(-140.0);
        let cx = page.center().0;
        let search_w = (page.w - 48.0).min(658.0);
        let search = Rect::new(cx - search_w / 2.0, page.y + 300.0 + shift, search_w, 70.0);
        self.add(
            Target::Search,
            search,
            Role::SearchInput,
            "Search or enter address",
        );

        let pitch = ((page.w - 40.0) / 5.0).min(110.0);
        let mut shortcuts = Vec::new();
        for (index, shortcut) in SHORTCUTS.iter().enumerate() {
            let center = cx + (index as f32 - 2.0) * pitch;
            let height = if state.minimal_shortcuts { 78.0 } else { 94.0 };
            let rect = Rect::new(center - 39.0, page.y + 408.0 + shift, 78.0, height);
            shortcuts.push(rect);
            self.add(Target::Shortcut(index), rect, Role::Link, shortcut.label);
        }

        let controls = Rect::new(page.right() - 284.0, page.bottom() - 63.0, 252.0, 46.0);
        let motion = if state.motion_paused {
            "Play motion"
        } else {
            "Pause motion"
        };
        let motion_rect = controls.child(0.0, 0.0, 144.0, 46.0);
        self.add(Target::ToggleMotion, motion_rect, Role::Button, motion);
        let edit_rect = controls.child(144.0, 0.0, 108.0, 46.0);
        self.add(
            Target::EditStartPage,
            edit_rect,
            Role::Button,
            "Edit new tab page",
        );

        self.start = Some(StartPage {
            clock_top: page.y + 172.0 + shift,
            search,
            shortcuts,
            controls,
        });
    }

    fn place_ai(&mut self, model: &UiModel, state: &UiState) {
        let Some(panel) = self.ai.as_mut() else {
            return;
        };
        let rect = panel.rect;
        panel.close = rect.child(327.0, 8.0, 44.0, 44.0);
        panel.composer = rect.child(20.0, rect.h - 167.0, 340.0, 142.0);
        panel.prompt = panel.composer.child(17.0, 18.0, 306.0, 60.0);
        panel.add_tab = panel.composer.child(14.0, 91.0, 107.0, 36.0);
        panel.send = panel.composer.child(287.0, 89.0, 38.0, 38.0);
        panel.conversation = Rect::new(rect.x + 20.0, rect.y + 78.0, 340.0, rect.h - 290.0);
        panel.shared_label = match state.shared_tabs.as_slice() {
            [] => "No tabs shared".to_string(),
            [only] => format!("Sharing {}", model.tab(*only).map_or("1 tab", tab_title)),
            many => format!("Sharing {} tabs", many.len()),
        };
        // Suggestions make way for the conversation, and for the composer in short windows.
        if state.conversation.is_empty() {
            panel.suggestions = (0..SUGGESTIONS.len())
                .map(|i| rect.child(22.0, 257.0 + i as f32 * 54.0, 336.0, 45.0))
                .filter(|r| r.bottom() < rect.bottom() - 205.0)
                .collect();
        }

        let panel = panel.clone();
        self.regions.push(Region {
            target: None,
            rect,
            role: Role::Pane,
            label: "Blitz AI".to_string(),
            enabled: true,
            selected: None,
        });
        self.add(Target::CloseAi, panel.close, Role::Button, "Close Blitz AI");
        for (index, (rect, label)) in panel.suggestions.iter().zip(SUGGESTIONS).enumerate() {
            self.add(Target::Suggestion(index), *rect, Role::Button, label);
        }
        // The whole composer focuses the prompt; its buttons sit on top.
        self.add(
            Target::Prompt,
            panel.composer,
            Role::MultilineTextInput,
            "Ask Blitz anything",
        );
        self.add(Target::AddTab, panel.add_tab, Role::Button, "Add tab");
        self.add(Target::Send, panel.send, Role::Button, "Send");
        self.set_last(!state.prompt.text().trim().is_empty(), None);
    }

    fn place_popover(
        &mut self,
        kind: PopoverKind,
        model: &UiModel,
        state: &UiState,
        text: &mut TextEngine,
    ) {
        let (width, height) = self.size;
        let below_toolbar = self.toolbar.bottom() - 5.0;
        let center_of = |scene: &Self, target| {
            scene
                .region(target)
                .map_or((width / 2.0, below_toolbar), |r| r.rect.center())
        };

        if kind == PopoverKind::Shield {
            let rect = Rect::new(width - 480.0, below_toolbar, 364.0, 244.0);
            let origin = (center_of(self, Target::Shield).0, rect.y);
            let view = PopoverView {
                kind,
                rect,
                origin,
                title: "Ad blocker".to_string(),
                close: rect.child(311.0, 8.0, 44.0, 44.0),
                rows: Vec::new(),
                empty: "",
            };
            self.add_popover_surface(&view);
            let label = if state.blocking_paused {
                "Blocking paused"
            } else {
                "Blocking active"
            };
            let toggle = rect.child(16.0, 61.0, 332.0, 67.0);
            self.add(Target::ToggleBlocking, toggle, Role::Switch, label);
            self.set_last(true, Some(!state.blocking_paused));
            self.popover = Some(view);
            return;
        }

        let (title, empty, w, rows) = popover_rows(kind, model, state);
        let body = if rows.is_empty() {
            44.0
        } else {
            rows.len() as f32 * ROW_HEIGHT
        };
        let h = 56.0 + body + 12.0;
        let anchor = match kind {
            PopoverKind::Menu | PopoverKind::History | PopoverKind::SearchEngines => Target::Menu,
            PopoverKind::Downloads => Target::Downloads,
            PopoverKind::Folder(index) => Target::Folder(index),
            PopoverKind::EditStartPage => Target::EditStartPage,
            PopoverKind::TabPicker => Target::AddTab,
            PopoverKind::Shield => Target::Shield,
        };
        let anchor_rect = self
            .region(anchor)
            .map_or(Rect::new(width / 2.0, below_toolbar, 0.0, 0.0), |r| r.rect);
        let opens_up = matches!(kind, PopoverKind::EditStartPage | PopoverKind::TabPicker);
        let y = if opens_up {
            (anchor_rect.y - 8.0 - h).max(8.0)
        } else {
            below_toolbar
                .max(anchor_rect.bottom() - 4.0)
                .min((height - h - 8.0).max(8.0))
        };
        let x = if matches!(kind, PopoverKind::Folder(_) | PopoverKind::TabPicker) {
            anchor_rect.x
        } else {
            anchor_rect.right() - w
        };
        let rect = Rect::new(x.clamp(8.0, (width - w - 12.0).max(8.0)), y, w, h);
        let origin = (
            anchor_rect.center().0,
            if opens_up { rect.bottom() } else { rect.y },
        );

        let mut view = PopoverView {
            kind,
            rect,
            origin,
            title,
            close: rect.child(w - 53.0, 8.0, 44.0, 44.0),
            rows,
            empty,
        };
        self.add_popover_surface(&view);
        for (index, row) in view.rows.iter_mut().enumerate() {
            row.rect = rect.child(8.0, 56.0 + index as f32 * ROW_HEIGHT, w - 16.0, ROW_HEIGHT);
            let role = if row.checked.is_some() {
                Role::CheckBox
            } else {
                Role::MenuItem
            };
            self.add(Target::Row(index), row.rect, role, row.label.clone());
            self.set_last(true, row.checked);
            let label_x = if row.icon.is_some() { 38.0 } else { 14.0 };
            let detail = text.width(row.detail, LABEL);
            let trailing = if row.checked.is_some() { 60.0 } else { 20.0 };
            row.label = text.fit(&row.label, LABEL, row.rect.w - label_x - detail - trailing);
        }
        self.popover = Some(view);
    }

    fn add_popover_surface(&mut self, view: &PopoverView) {
        self.regions.push(Region {
            target: None,
            rect: view.rect,
            role: Role::Dialog,
            label: view.title.clone(),
            enabled: true,
            selected: None,
        });
        let label = format!("Close {}", view.title);
        self.add(Target::ClosePopover, view.close, Role::Button, label);
    }
}

fn popover_rows(
    kind: PopoverKind,
    model: &UiModel,
    state: &UiState,
) -> (String, &'static str, f32, Vec<Row>) {
    let row = |label: &str, detail, checked, action| Row {
        rect: Rect::default(),
        label: label.to_string(),
        detail,
        icon: None,
        checked,
        action,
    };
    let link = |title: &str, url: &str| Row {
        icon: Some(site_icon(url)),
        ..row(title, "", None, RowAction::Open(url.to_string()))
    };
    match kind {
        PopoverKind::Shield => (String::new(), "", 364.0, Vec::new()),
        PopoverKind::Menu => (
            "Blitz".to_string(),
            "",
            300.0,
            vec![
                row("New tab", NEW_TAB_KEYS, None, RowAction::NewTab),
                row("Start page", START_PAGE_KEYS, None, RowAction::StartPage),
                row("History", HISTORY_KEYS, None, RowAction::ShowHistory),
                row(
                    "Search engine",
                    model.search_engine.label(),
                    None,
                    RowAction::ShowSearchEngines,
                ),
                row(
                    "Bookmarks bar",
                    "",
                    Some(model.show_bookmarks_bar),
                    RowAction::ToggleBookmarksBar,
                ),
                row(
                    "Reduce motion",
                    "",
                    Some(state.reduced_motion),
                    RowAction::ToggleReducedMotion,
                ),
                row("Exit", "", None, RowAction::Quit),
            ],
        ),
        PopoverKind::History => (
            "History".to_string(),
            "Pages you visit will show up here.",
            380.0,
            model
                .history
                .iter()
                .take(MAX_LIST_ROWS)
                .map(|entry| link(display_url(&entry.url), &entry.url))
                .collect(),
        ),
        PopoverKind::SearchEngines => (
            "Search engine".to_string(),
            "",
            280.0,
            SearchEngine::ALL
                .into_iter()
                .map(|engine| {
                    row(
                        engine.label(),
                        "",
                        Some(model.search_engine == engine),
                        RowAction::SetSearchEngine(engine),
                    )
                })
                .collect(),
        ),
        PopoverKind::Downloads => (
            "Downloads".to_string(),
            "No downloads yet.",
            300.0,
            Vec::new(),
        ),
        PopoverKind::Folder(index) => {
            let name = model.folders().get(index).copied().unwrap_or_default();
            let rows = model
                .bookmarks
                .iter()
                .filter(|bookmark| bookmark.folder == name)
                .take(MAX_LIST_ROWS)
                .map(|bookmark| link(&bookmark.title, &bookmark.url))
                .collect();
            (name.to_string(), "This folder is empty.", 280.0, rows)
        }
        PopoverKind::EditStartPage => (
            "New tab page".to_string(),
            "",
            280.0,
            vec![
                row(
                    "Butterfly wallpaper",
                    "",
                    Some(state.wallpaper),
                    RowAction::ToggleWallpaper,
                ),
                row(
                    "Minimal shortcuts",
                    "",
                    Some(state.minimal_shortcuts),
                    RowAction::ToggleMinimalShortcuts,
                ),
            ],
        ),
        PopoverKind::TabPicker => {
            let rows = model
                .tabs
                .iter()
                .filter(|tab| tab.url != crate::model::NEW_TAB_URL)
                .take(MAX_LIST_ROWS)
                .map(|tab| Row {
                    icon: Some(site_icon(&tab.url)),
                    ..row(
                        tab_title(tab),
                        "",
                        Some(state.shared_tabs.contains(&tab.id)),
                        RowAction::ShareTab(tab.id),
                    )
                })
                .collect();
            (
                "Share tabs".to_string(),
                "Open a page first, then share it here.",
                320.0,
                rows,
            )
        }
    }
}

const NEW_TAB_KEYS: &str = if cfg!(target_os = "macos") {
    "⌘T"
} else {
    "Ctrl+T"
};
const START_PAGE_KEYS: &str = if cfg!(target_os = "macos") {
    "⌘⇧H"
} else {
    "Alt+Home"
};
const HISTORY_KEYS: &str = if cfg!(target_os = "macos") {
    "⌘Y"
} else {
    "Ctrl+H"
};

/// Solve the window's bands and the toolbar's flexible address field with Taffy.
fn place_bands(width: f32, height: f32, bookmarks: bool, ai: bool) -> Scene {
    // Allocation is the only way these calls fail, and an empty scene is a safe fallback.
    try_place_bands(width, height, bookmarks, ai).unwrap_or_default()
}

fn try_place_bands(
    width: f32,
    height: f32,
    bookmarks: bool,
    ai: bool,
) -> Result<Scene, taffy::TaffyError> {
    let mut tree: TaffyTree<()> = TaffyTree::new();
    let band = |h: f32| Style {
        size: Size {
            width: percent(1.0),
            height: length(h),
        },
        flex_shrink: 0.0,
        ..Style::default()
    };
    // Side groups give up space before the address field does, down to what their buttons need.
    let side = |min: f32| Style {
        flex_basis: length(266.0),
        flex_shrink: 1.0,
        min_size: Size {
            width: length(min),
            height: auto(),
        },
        ..Style::default()
    };

    let title = tree.new_leaf(band(theme::TITLE_BAR_HEIGHT))?;
    let left = tree.new_leaf(side(150.0))?;
    let address = tree.new_leaf(Style {
        flex_basis: length(240.0),
        flex_grow: 1.0,
        flex_shrink: 0.0,
        size: Size {
            width: auto(),
            height: length(40.0),
        },
        ..Style::default()
    })?;
    let right = tree.new_leaf(side(196.0))?;
    let toolbar = tree.new_with_children(
        Style {
            align_items: AlignItems::CENTER,
            ..band(theme::TOOLBAR_HEIGHT)
        },
        &[left, address, right],
    )?;
    let bar = tree.new_leaf(band(if bookmarks {
        theme::BOOKMARKS_HEIGHT
    } else {
        0.0
    }))?;
    let page = tree.new_leaf(Style {
        flex_grow: 1.0,
        ..Style::default()
    })?;
    let side_panel = tree.new_leaf(Style {
        size: Size {
            width: length(if ai { theme::AI_PANEL_WIDTH } else { 0.0 }),
            height: auto(),
        },
        flex_shrink: 0.0,
        ..Style::default()
    })?;
    let content = tree.new_with_children(
        Style {
            flex_grow: 1.0,
            size: Size {
                width: percent(1.0),
                height: auto(),
            },
            ..Style::default()
        },
        &[page, side_panel],
    )?;
    let root = tree.new_with_children(
        Style {
            flex_direction: FlexDirection::Column,
            size: Size {
                width: length(width),
                height: length(height),
            },
            ..Style::default()
        },
        &[title, toolbar, bar, content],
    )?;
    tree.compute_layout(root, Size::MAX_CONTENT)?;

    let rect = |node: NodeId, parent: Rect| -> Result<Rect, taffy::TaffyError> {
        let layout = tree.layout(node)?;
        Ok(parent.child(
            layout.location.x,
            layout.location.y,
            layout.size.width,
            layout.size.height,
        ))
    };
    let window = Rect::new(0.0, 0.0, width, height);
    let toolbar_rect = rect(toolbar, window)?;
    let content_rect = rect(content, window)?;
    let bookmarks_rect = rect(bar, window)?;
    let ai_rect = rect(side_panel, content_rect)?;
    Ok(Scene {
        size: (width, height),
        title_bar: rect(title, window)?,
        toolbar: toolbar_rect,
        address: rect(address, toolbar_rect)?,
        bookmarks_bar: bookmarks.then_some(bookmarks_rect),
        page: rect(page, content_rect)?,
        ai: ai.then(|| AiPanel {
            rect: ai_rect,
            ..AiPanel::default()
        }),
        ..Scene::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{NEW_TAB_URL, UiModel};
    use blitz_runtime::TabSnapshot;
    use blitz_runtime::blitz_core::TabState;

    fn model(tabs: u64) -> UiModel {
        UiModel {
            tabs: (1..=tabs)
                .map(|id| TabSnapshot {
                    id: TabId(id),
                    url: NEW_TAB_URL.to_string(),
                    title: "New tab".to_string(),
                    state: TabState::Background,
                    pinned: false,
                    can_go_back: false,
                    can_go_forward: false,
                })
                .collect(),
            active_tab: Some(TabId(1)),
            show_bookmarks_bar: true,
            ..UiModel::default()
        }
    }

    fn build(w: f32, h: f32, model: &UiModel, state: &UiState) -> Scene {
        Scene::build(w, h, model, state, &mut TextEngine::new())
    }

    #[test]
    fn matches_figma_positions_at_the_design_size() {
        let mut state = UiState::default();
        let scene = build(1440.0, 900.0, &model(6), &state);
        assert_eq!(scene.address, Rect::new(266.0, 56.0, 908.0, 40.0));
        assert_eq!(scene.page, Rect::new(0.0, 142.0, 1440.0, 758.0));
        assert_eq!(scene.tabs[0].rect, Rect::new(10.0, 7.0, 207.0, 41.0));
        assert_eq!(scene.tabs[1].rect.x.to_bits(), 221.0_f32.to_bits());
        assert_eq!(scene.tabs[5].rect.x.to_bits(), 1017.0_f32.to_bits());
        assert_eq!(scene.new_tab, Rect::new(1222.0, 11.0, 30.0, 30.0));
        let start = scene.start.expect("start page");
        assert_eq!(start.search, Rect::new(391.0, 442.0, 658.0, 70.0));
        assert_eq!(start.shortcuts[0], Rect::new(461.0, 550.0, 78.0, 94.0));
        assert_eq!(start.controls, Rect::new(1156.0, 837.0, 252.0, 46.0));

        state.ai_open = true;
        let scene = build(1440.0, 900.0, &model(6), &state);
        assert_eq!(scene.page.w.to_bits(), 1060.0_f32.to_bits());
        let ai = scene.ai.expect("ai panel");
        assert_eq!(ai.composer, Rect::new(1080.0, 733.0, 340.0, 142.0));
        assert_eq!(ai.suggestions[0], Rect::new(1082.0, 399.0, 336.0, 45.0));
    }

    #[test]
    fn toolbar_targets_never_overlap_at_the_minimum_size() {
        let state = UiState {
            ai_open: true,
            ..UiState::default()
        };
        let (w, h) = MIN_WINDOW;
        let scene = build(w, h, &model(3), &state);
        let toolbar: Vec<_> = scene
            .regions
            .iter()
            .filter(|r| r.rect.y >= 48.0 && r.rect.bottom() <= 104.0)
            // The star sits inside the address field on purpose.
            .filter(|r| r.target != Some(Target::Star))
            .collect();
        assert!(toolbar.len() >= 8);
        for (i, a) in toolbar.iter().enumerate() {
            for b in &toolbar[i + 1..] {
                let apart = a.rect.right() <= b.rect.x + 0.01 || b.rect.right() <= a.rect.x + 0.01;
                assert!(apart, "{} overlaps {}", a.label, b.label);
            }
        }
    }

    #[test]
    fn many_tabs_keep_the_active_tab_and_buttons_reachable() {
        let mut model = model(60);
        model.active_tab = Some(TabId(60));
        let scene = build(1000.0, 700.0, &model, &UiState::default());
        let active = scene.region(Target::Tab(TabId(60))).expect("active tab");
        assert!(active.rect.w > 40.0 && active.rect.right() <= scene.new_tab.x);
        assert!(scene.new_tab.right() < 1000.0 - WINDOW_BUTTONS_WIDTH);
        for region in &scene.regions {
            if let Some(Target::Tab(_) | Target::CloseTab(_)) = region.target {
                assert!(region.rect.right() <= scene.new_tab.x + 0.01);
            }
        }
    }
}
