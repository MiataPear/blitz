//! Layout for one frame: where everything is, and what can be clicked, focused, or announced.
//!
//! Taffy places the bands of the window. Positions inside each band come from the Figma frames
//! in "Browser Studies — Split B" (`Desktop`, `Components`, `Foundations`).

use accesskit::Role;
use blitz_runtime::blitz_core::TabId;
use chrono::{DateTime, Datelike, Local, TimeZone};
use taffy::prelude::*;

use crate::geometry::Rect;
use crate::icons::Icon;
use crate::model::{
    DownloadState, NEW_TAB_URL, PageError, SHORTCUTS, UiModel, display_url, host, site_icon,
    tab_title,
};
use crate::state::{AiNotice, AiStatus, PopoverKind, UiState};
use crate::text::{Face, TextEngine, TextStyle};
use crate::theme;

pub const LABEL: TextStyle = TextStyle::new(Face::Medium, 13.0);
pub const ADDRESS_TEXT: TextStyle = TextStyle::new(Face::Regular, 14.0);
pub const SEARCH_TEXT: TextStyle = TextStyle::new(Face::Regular, 19.0);
pub const READING_TEXT: TextStyle = TextStyle::new(Face::Regular, 14.0);
pub const BODY_TEXT: TextStyle = TextStyle::new(Face::Medium, 14.0);
pub const CAPTION_TEXT: TextStyle = TextStyle::new(Face::Regular, 13.0);
pub const SECTION_TEXT: TextStyle = TextStyle::new(Face::Mono, 11.0);
pub const PANEL_TITLE: TextStyle = TextStyle::new(Face::SemiBold, 18.0);
pub const PANEL_HEADING: TextStyle = TextStyle::new(Face::Medium, 22.0).tracked(-0.22);
pub const HEADING_TEXT: TextStyle = TextStyle::new(Face::Medium, 28.0);
pub const CLOCK_TEXT: TextStyle = TextStyle::new(Face::Medium, 84.0).tracked(-4.0);
pub const STATUS_TEXT: TextStyle = TextStyle::new(Face::SemiBold, 15.0);
pub const PROMPT_TEXT: TextStyle = READING_TEXT;
pub const MESSAGE_TEXT: TextStyle = READING_TEXT;

pub const READING_LINE: f32 = 21.0;

/// Smallest window the layout supports.
pub const MIN_WINDOW: (f32, f32) = (820.0, 600.0);

const TAB_WIDTH: f32 = 195.0;
const TAB_NARROW_THRESHOLD: f32 = 90.0;
const TAB_NARROW_WIDTH: f32 = 48.0;
const TAB_NARROW_SELECTED_WIDTH: f32 = 164.0;
/// The selected tab is this much wider than inactive tabs to fit its angled shoulders.
const TAB_SELECTED_EXTRA: f32 = 12.0;
const TAB_GAP: f32 = 4.0;
const WINDOW_BUTTONS_WIDTH: f32 = 138.0;
/// Empty strip kept free so the window can always be dragged.
const DRAG_STRIP: f32 = 44.0;
const ROW_HEIGHT: f32 = 44.0;
const DOWNLOAD_ROW_HEIGHT: f32 = 64.0;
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
    MoreBookmarks,
    Search,
    Shortcut(usize),
    ToggleMotion,
    EditStartPage,
    RetryPage,
    SuggestionRow(usize),
    ClosePopover,
    ToggleBlocking,
    Row(usize),
    DownloadAction(usize),
    CloseAi,
    AiClearChat,
    AiTabCheck(TabId),
    AiSuggestion(usize),
    AiDockedTab(usize),
    AiRemoveTab(TabId),
    AiQuote(usize),
    AiCopy(usize),
    AiRetry(usize),
    AiNoticeAction(usize, usize),
    AddTab,
    Prompt,
    Send,
}

impl Target {
    /// Text fields take typed input and show a white outline while focused.
    #[must_use]
    pub const fn is_field(self) -> bool {
        matches!(self, Self::Address | Self::Search | Self::Prompt)
    }
}

/// What choosing a popover row does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowAction {
    NewTab,
    ShowHistory,
    ShowDownloads,
    ToggleBookmarksBar,
    ToggleReducedMotion,
    ToggleMinimalShortcuts,
    ToggleWallpaper,
    Quit,
    Open(String),
    SwitchTab(TabId),
    ShareTab(TabId),
    CancelDownload(u64),
    OpenDownload(u64),
    RetryDownload(u64),
}

/// One row of a list popover or section header/separator.
#[derive(Debug, Clone)]
pub enum PopoverEntry {
    Section(String),
    Separator,
    Row(Row),
}

/// One row of a list popover.
#[derive(Debug, Clone)]
pub struct Row {
    pub rect: Rect,
    pub label: String,
    pub detail: String,
    pub icon: Option<Icon>,
    /// Checkbox state (used for Share tabs multi-select).
    pub checkbox: Option<bool>,
    /// Switch state (used for boolean settings).
    pub switch: Option<bool>,
    pub action: RowAction,
}

/// One item in the address/search autocomplete suggestions dropdown.
#[derive(Debug, Clone)]
pub struct SuggestionItem {
    pub rect: Rect,
    pub icon: Icon,
    pub title: String,
    pub address: String,
    pub source: &'static str,
    pub selected: bool,
    pub action: RowAction,
}

/// Suggestions dropdown anchored below the Address or Search field.
#[derive(Debug, Clone)]
pub struct SuggestionsView {
    pub anchor: Target,
    pub rect: Rect,
    pub rows: Vec<SuggestionItem>,
    pub inline_completion: Option<String>,
}

/// A download row in the Downloads panel.
#[derive(Debug, Clone)]
pub struct DownloadRowView {
    pub rect: Rect,
    pub action_rect: Rect,
    pub filename: String,
    pub detail: String,
    pub state: DownloadState,
    pub action_label: &'static str,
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
#[allow(clippy::struct_excessive_bools)] // Independent visual state flags from the Figma spec.
pub struct TabItem {
    pub id: TabId,
    pub rect: Rect,
    pub close: Option<Rect>,
    pub title: String,
    pub icon: Icon,
    pub selected: bool,
    pub narrow: bool,
    pub sleeping: bool,
    pub loading: bool,
    pub shared_with_ai: bool,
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

/// A docked tab sitting on top of the Blitz AI message box.
#[derive(Debug, Clone)]
pub struct DockedTab {
    pub rect: Rect,
    pub tab_id: Option<TabId>,
    pub remove: Option<Rect>,
    pub icon: Option<Icon>,
    pub label: String,
    pub full_title: String,
    pub icon_only: bool,
    pub overflow: bool,
    pub reading: bool,
}

/// One row of the inline open-tab checklist inside the AI panel.
#[derive(Debug, Clone)]
pub struct AiCheckRow {
    pub tab_id: TabId,
    pub rect: Rect,
    pub icon: Icon,
    pub title: String,
    pub host: String,
    pub checked: bool,
}

/// One contextual suggestion chip in the AI panel.
#[derive(Debug, Clone)]
pub struct AiChip {
    pub rect: Rect,
    pub label: String,
}

/// A clickable quote card in an AI answer.
#[derive(Debug, Clone)]
pub struct AiQuoteView {
    pub rect: Rect,
    pub quote: String,
    pub tab_id: Option<TabId>,
    pub tab_title: String,
    pub icon: Icon,
}

/// Precomputed hit areas for one conversation message inside the AI panel.
#[derive(Debug, Clone, Default)]
pub struct AiMessageLayout {
    pub quote: Option<AiQuoteView>,
    pub copy_rect: Option<Rect>,
    pub retry_rect: Option<Rect>,
}

/// A rendered AI notice card.
#[derive(Debug, Clone)]
pub struct AiNoticeView {
    pub rect: Rect,
    pub title: String,
    pub body: String,
    pub actions: Vec<(Rect, String)>,
}

/// AI panel positions.
#[derive(Debug, Clone, Default)]
pub struct AiPanel {
    pub rect: Rect,
    pub overlay: bool,
    pub header: Rect,
    pub clear: Option<Rect>,
    pub close: Rect,
    pub connected: bool,
    pub question_top: Option<f32>,
    pub check_rows: Vec<AiCheckRow>,
    pub hint_rect: Option<Rect>,
    pub hint_text: &'static str,
    pub chips: Vec<AiChip>,
    pub conversation: Rect,
    pub message_layouts: Vec<AiMessageLayout>,
    pub notice_views: Vec<AiNoticeView>,
    pub status_y: Option<f32>,
    pub docked_strip: Rect,
    pub docked_tabs: Vec<DockedTab>,
    pub add_tab: Option<Rect>,
    pub composer: Rect,
    pub prompt: Rect,
    pub send: Rect,
    pub send_ready: bool,
    pub status: AiStatus,
    pub ai_notices: Vec<AiNotice>,
}

/// The open popover.
#[derive(Debug, Clone)]
pub struct PopoverView {
    pub kind: PopoverKind,
    pub rect: Rect,
    /// Point the popover grows out of.
    pub origin: (f32, f32),
    /// Headerless menus (`MainMenu`, `Folder`, `MoreBookmarks`) omit title & close button.
    pub has_header: bool,
    pub title: String,
    pub subtitle: &'static str,
    pub close: Option<Rect>,
    pub entries: Vec<PopoverEntry>,
    pub rows: Vec<Row>,
    pub downloads: Vec<DownloadRowView>,
    pub empty: &'static str,
}

/// Floating tooltip for toolbar buttons and icon-only docked AI tabs.
#[derive(Debug, Clone)]
pub struct TooltipView {
    pub rect: Rect,
    pub label: String,
    pub shortcut: Option<&'static str>,
}

/// Everything needed to paint and interact with one frame.
#[derive(Debug, Clone, Default)]
pub struct Scene {
    pub size: (f32, f32),
    pub title_bar: Rect,
    pub toolbar: Rect,
    pub address: Rect,
    pub nav_pill: Rect,
    pub refresh_rect: Rect,
    pub bookmarks_bar: Option<Rect>,
    pub page: Rect,
    pub page_error: Option<PageError>,
    pub retry_button: Option<Rect>,
    pub tab_clip: Rect,
    pub tabs: Vec<TabItem>,
    pub new_tab: Rect,
    pub bar_items: Vec<BarItem>,
    pub folder_divider: Option<f32>,
    pub more_bookmarks: Option<Rect>,
    pub overflow_bookmarks: Vec<(String, String, String)>,
    pub start: Option<StartPage>,
    pub suggestions: Option<SuggestionsView>,
    pub ai: Option<AiPanel>,
    pub popover: Option<PopoverView>,
    pub tooltip: Option<TooltipView>,
    pub regions: Vec<Region>,
}

/// Contextual suggestion chips when 1 tab is shared.
pub const AI_CHIPS_ONE: [&str; 2] = ["Summarize it", "Find the main idea"];
/// Contextual suggestion chips when 2+ tabs are shared.
pub const AI_CHIPS_MANY: [&str; 2] = ["Compare them", "Summarize both"];

/// Default suggestion chips helper.
#[must_use]
pub const fn ai_chips(shared_count: usize) -> &'static [&'static str] {
    match shared_count {
        0 => &[],
        1 => &AI_CHIPS_ONE,
        _ => &AI_CHIPS_MANY,
    }
}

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
        let ai_overlay = state.ai_open && width < theme::AI_OVERLAY_BREAKPOINT;
        let mut scene = place_bands(
            width,
            height,
            model.show_bookmarks_bar,
            state.ai_open && !ai_overlay,
        );
        if ai_overlay {
            let panel_w = theme::AI_PANEL_WIDTH.min(width);
            scene.ai = Some(AiPanel {
                rect: Rect::new(width - panel_w, scene.page.y, panel_w, scene.page.h),
                overlay: true,
                ..AiPanel::default()
            });
        }
        scene.place_tabs(model, state, text);
        scene.place_toolbar(model, state);
        scene.place_bookmarks(model, text);
        if model.on_new_tab_page() {
            scene.place_start_page(state);
        } else if let Some(err) = &model.page_error {
            scene.page_error = Some(err.clone());
            let (cx, cy) = scene.page.center();
            let btn_w = (text.width("Try again", BODY_TEXT) + 36.0).ceil();
            let retry = Rect::centered(cx, cy + 72.0, btn_w.max(99.0), 44.0);
            scene.retry_button = Some(retry);
            scene.add(Target::RetryPage, retry, Role::Button, "Try again");
        }
        if state.ai_open {
            scene.place_ai(model, state, text);
        }
        if let Some(kind) = state.open_popover() {
            scene.place_popover(kind, model, state, text);
        }
        if !state.suggestions_dismissed && state.open_popover().is_none() {
            scene.place_suggestions(model, state, text);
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
            (search.x + 59.0, search.w - 86.0, SEARCH_TEXT)
        } else {
            (self.address.x + 46.0, self.address.w - 72.0, ADDRESS_TEXT)
        }
    }

    /// Build a tooltip positioned near `target`, if that target has one.
    #[must_use]
    pub fn build_tooltip(
        &self,
        target: Target,
        model: &UiModel,
        state: &UiState,
        text: &mut TextEngine,
    ) -> Option<TooltipView> {
        let (label, shortcut): (String, Option<&'static str>) = match target {
            Target::Back => ("Back".to_string(), Some(BACK_KEYS)),
            Target::Forward => ("Forward".to_string(), Some(FORWARD_KEYS)),
            Target::Reload if model.active_tab.is_some_and(|id| model.is_tab_loading(id)) => {
                ("Stop".to_string(), Some("Esc"))
            }
            Target::Reload => ("Refresh".to_string(), Some(REFRESH_KEYS)),
            Target::Star => (
                if model.active().is_some_and(|t| model.is_bookmarked(&t.url)) {
                    "Remove bookmark".to_string()
                } else {
                    "Bookmark".to_string()
                },
                Some(STAR_KEYS),
            ),
            Target::Shield => (
                if state.blocking_paused {
                    "Ad blocker, paused".to_string()
                } else {
                    "Ad blocker".to_string()
                },
                None,
            ),
            Target::Ai => ("Blitz AI".to_string(), Some(AI_KEYS)),
            Target::Downloads => ("Downloads".to_string(), Some(DOWNLOADS_KEYS)),
            Target::Menu => ("More options".to_string(), None),
            Target::NewTab => ("New tab".to_string(), Some(NEW_TAB_KEYS)),
            Target::AiDockedTab(index) => {
                let docked = self.ai.as_ref()?.docked_tabs.get(index)?;
                if !docked.icon_only {
                    return None;
                }
                (docked.full_title.clone(), None)
            }
            _ => return None,
        };

        let anchor = self.region(target)?.rect;
        let label_w = text.width(&label, LABEL);
        let shortcut_w = shortcut.map_or(0.0, |s| 8.0 + text.width(s, LABEL));
        let w = (20.0 + label_w + shortcut_w).ceil();
        let h = 30.0;
        let opens_above = matches!(target, Target::AiDockedTab(_));
        let x = (anchor.center().0 - w / 2.0).clamp(8.0, (self.size.0 - w - 8.0).max(8.0));
        let y = if opens_above {
            (anchor.y - h - 6.0).max(8.0)
        } else {
            (anchor.bottom() + 6.0).min((self.size.1 - h - 8.0).max(8.0))
        };
        Some(TooltipView {
            rect: Rect::new(x, y, w, h),
            label,
            shortcut,
        })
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

    fn place_tabs(&mut self, model: &UiModel, state: &UiState, text: &mut TextEngine) {
        let bar = self.title_bar;
        let buttons_x = bar.right() - WINDOW_BUTTONS_WIDTH;
        let left = 10.0;
        // Room for tabs after the new tab button (30 px plus 10 px gap) and the drag strip.
        let room = (buttons_x - DRAG_STRIP - 40.0 - left).max(TAB_NARROW_WIDTH);
        let count = model.tabs.len().max(1);
        let active = model
            .tabs
            .iter()
            .position(|t| Some(t.id) == model.active_tab);

        let ideal =
            (room - TAB_SELECTED_EXTRA - TAB_GAP * (count.saturating_sub(1) as f32)) / count as f32;
        let narrow_mode = count > 1 && ideal < TAB_NARROW_THRESHOLD;
        let (inactive_w, selected_w, gap) = if narrow_mode {
            let sel = TAB_NARROW_SELECTED_WIDTH.min(room);
            (TAB_NARROW_WIDTH, sel, 0.0)
        } else {
            let w = ideal.clamp(TAB_NARROW_WIDTH, TAB_WIDTH);
            (w, w + TAB_SELECTED_EXTRA, TAB_GAP)
        };

        self.tab_clip = Rect::new(0.0, bar.y, left + room + 10.0, bar.h);

        let tab_width = |index: usize| {
            if active == Some(index) {
                selected_w
            } else {
                inactive_w
            }
        };
        let extra_gap = |index: usize| {
            if narrow_mode
                && (active == Some(index) || (index + 1 < count && active == Some(index + 1)))
            {
                8.0
            } else {
                gap
            }
        };

        let overflow = active.map_or(0.0, |idx| {
            let mut end = 0.0;
            for i in 0..=idx {
                end += tab_width(i);
                if i < idx {
                    end += extra_gap(i);
                }
            }
            (end - room).max(0.0)
        });

        let mut x = left - overflow;
        for (index, tab) in model.tabs.iter().enumerate() {
            let selected = active == Some(index);
            let w = tab_width(index);
            let narrow = narrow_mode && !selected;
            let sleeping = model.is_tab_sleeping(tab);
            let loading = model.is_tab_loading(tab.id);
            let shared_with_ai = state.shared_tabs.contains(&tab.id);
            let rect = Rect::new(x, bar.y + 7.0, w, bar.h - 7.0);
            let close = (!narrow && !sleeping)
                .then(|| rect.child(w - if selected { 48.0 } else { 33.0 }, 0.0, 36.0, 41.0));
            let title_room = if narrow {
                0.0
            } else if sleeping {
                w - 36.0 - 34.0
            } else {
                close.map_or(w - 8.0, |c| c.x - rect.x + 8.0) - 36.0
            };
            let title = if narrow {
                String::new()
            } else {
                text.fit(tab_title(tab), LABEL, title_room.max(0.0))
            };
            let mut a11y_label = tab_title(tab).to_string();
            if sleeping {
                a11y_label.push_str(", sleeping");
            }
            if shared_with_ai {
                a11y_label.push_str(", shared with Blitz AI");
            }
            self.tabs.push(TabItem {
                id: tab.id,
                rect,
                close,
                title,
                icon: site_icon(&tab.url),
                selected,
                narrow,
                sleeping,
                loading,
                shared_with_ai,
                separator: !narrow_mode && index > 0 && !selected && active != Some(index - 1),
            });
            self.add(Target::Tab(tab.id), rect, Role::Tab, a11y_label);
            self.set_last(true, Some(selected));
            if let Some(close) = close {
                let label = format!("Close {}", tab_title(tab));
                self.add(Target::CloseTab(tab.id), close, Role::Button, label);
            }
            x += w + extra_gap(index);
        }

        let new_tab_x = (x - if count > 0 { gap } else { 0.0 }).min(left + room)
            + if narrow_mode { 8.0 } else { 10.0 };
        self.new_tab = Rect::new(
            new_tab_x.min(buttons_x - DRAG_STRIP - 30.0),
            bar.y + 11.0,
            30.0,
            30.0,
        );
        // Tabs scrolled under the new tab button must not be clickable there.
        let clip_right = self.new_tab.x - 4.0;
        self.regions.retain_mut(|region| {
            if matches!(region.target, Some(Target::Tab(_) | Target::CloseTab(_))) {
                region.rect.w = region.rect.w.min(clip_right - region.rect.x);
                region.rect.w > 0.0 && region.rect.right() > 0.0
            } else {
                true
            }
        });
        let new_tab = self.new_tab;
        self.add(Target::NewTab, new_tab, Role::Button, "New tab");

        let maximize = if model.maximized {
            "Restore"
        } else {
            "Maximize"
        };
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

    fn place_toolbar(&mut self, model: &UiModel, state: &UiState) {
        let bar = self.toolbar;
        let active = model.active();
        let on_page = !model.on_new_tab_page();
        let loading = active.is_some_and(|t| model.is_tab_loading(t.id));

        self.nav_pill = bar.child(14.0, 9.0, 88.0, 38.0);
        self.add(
            Target::Back,
            bar.child(14.0, 6.0, 44.0, 44.0),
            Role::Button,
            "Back",
        );
        self.set_last(active.is_some_and(|t| t.can_go_back), None);
        self.add(
            Target::Forward,
            bar.child(58.0, 6.0, 44.0, 44.0),
            Role::Button,
            "Forward",
        );
        self.set_last(active.is_some_and(|t| t.can_go_forward), None);

        self.refresh_rect = bar.child(110.0, 9.0, 38.0, 38.0);
        self.add(
            Target::Reload,
            bar.child(107.0, 6.0, 44.0, 44.0),
            Role::Button,
            if loading { "Stop" } else { "Refresh" },
        );
        self.set_last(on_page || loading, None);

        let address = self.address;
        let url = active.map_or("New tab", |t| display_url(&t.url));
        self.add(
            Target::Address,
            address,
            Role::UrlInput,
            format!("Address: {url}"),
        );
        let typing_address = state.address_focused();
        if let Some(tab) = active.filter(|_| on_page && !typing_address) {
            let saved = model.is_bookmarked(&tab.url);
            let star = Rect::centered(address.right() - 23.0, address.center().1, 40.0, 40.0);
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
            let x = bar.right() - 183.0 + index as f32 * 46.0;
            let rect = Rect::new(x, bar.y + 6.0, 44.0, 44.0);
            self.add(target, rect, Role::Button, label);
        }
    }

    fn place_bookmarks(&mut self, model: &UiModel, text: &mut TextEngine) {
        let Some(bar) = self.bookmarks_bar else {
            return;
        };
        let full_limit = bar.right() - 16.0;
        let overflow_limit = bar.right() - 56.0;
        let mut x = bar.x + 16.0;
        let mut overflow = Vec::new();
        let mut has_bookmarks = false;

        let bar_bms: Vec<_> = model.bar_bookmarks().collect();
        let folders = model.folders();

        // First check whether everything fits without the More bookmarks button.
        let mut probe_x = x;
        let mut needs_more = false;
        for bm in &bar_bms {
            let label = text.fit(&bm.title, LABEL, 160.0);
            let width = 8.0 + 16.0 + 8.0 + text.width(&label, LABEL).ceil() + 8.0;
            if probe_x + width > full_limit {
                needs_more = true;
                break;
            }
            probe_x += width + 11.0;
        }
        if !needs_more && !folders.is_empty() {
            if probe_x > bar.x + 16.0 {
                probe_x += 12.0;
            }
            for name in &folders {
                let label = text.fit(name, LABEL, 160.0);
                let width = 8.0 + 18.0 + 8.0 + text.width(&label, LABEL).ceil() + 8.0;
                if probe_x + width > full_limit {
                    needs_more = true;
                    break;
                }
                probe_x += width + 11.0;
            }
        }
        let limit = if needs_more {
            overflow_limit
        } else {
            full_limit
        };

        for (index, bookmark) in bar_bms.iter().enumerate() {
            let label = text.fit(&bookmark.title, LABEL, 160.0);
            let width = 8.0 + 16.0 + 8.0 + text.width(&label, LABEL).ceil() + 8.0;
            let rect = Rect::new(x, bar.y + 2.0, width, 30.0);
            if rect.right() <= limit {
                self.bar_items.push(BarItem {
                    rect,
                    label,
                    icon: site_icon(&bookmark.url),
                    target: Target::Bookmark(index),
                });
                has_bookmarks = true;
                x = rect.right() + 11.0;
            } else {
                overflow.push((
                    "BOOKMARKS".to_string(),
                    bookmark.title.clone(),
                    bookmark.url.clone(),
                ));
            }
        }

        if !folders.is_empty() {
            let divider_x = x;
            let mut folder_x = if has_bookmarks { divider_x + 12.0 } else { x };
            let mut placed_folder = false;
            for (index, name) in folders.iter().enumerate() {
                let label = text.fit(name, LABEL, 160.0);
                let width = 8.0 + 18.0 + 8.0 + text.width(&label, LABEL).ceil() + 8.0;
                let rect = Rect::new(folder_x, bar.y + 2.0, width, 30.0);
                if rect.right() <= limit {
                    if has_bookmarks && !placed_folder {
                        self.folder_divider = Some(divider_x);
                    }
                    self.bar_items.push(BarItem {
                        rect,
                        label,
                        icon: Icon::Folder,
                        target: Target::Folder(index),
                    });
                    placed_folder = true;
                    folder_x = rect.right() + 11.0;
                } else {
                    for bm in model.bookmarks.iter().filter(|b| b.folder == *name) {
                        overflow.push((name.to_uppercase(), bm.title.clone(), bm.url.clone()));
                    }
                }
            }
        }

        for item in self.bar_items.clone() {
            let role = match item.target {
                Target::Folder(_) => Role::Button,
                _ => Role::Link,
            };
            self.add(item.target, item.rect, role, item.label);
        }

        if needs_more && !overflow.is_empty() {
            let more = Rect::new(bar.right() - 52.0, bar.y, 44.0, bar.h);
            self.more_bookmarks = Some(more);
            self.overflow_bookmarks = overflow;
            self.add(Target::MoreBookmarks, more, Role::Button, "More bookmarks");
        }
    }

    fn place_start_page(&mut self, state: &UiState) {
        let page = self.page;
        // Figma's page is 758 px tall. Taller windows push the block down, shorter ones pull it up.
        let shift = ((page.h - 758.0) * 0.4).max(-140.0);
        let cx = page.center().0;
        let search_w = (page.w - 48.0).min(658.0);
        let search = Rect::new(cx - search_w / 2.0, page.y + 304.0 + shift, search_w, 56.0);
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
            let rect = Rect::new(center - 39.0, page.y + 400.0 + shift, 78.0, height);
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
            clock_top: page.y + 176.0 + shift,
            search,
            shortcuts,
            controls,
        });
    }

    fn place_suggestions(&mut self, model: &UiModel, state: &UiState, text: &mut TextEngine) {
        let anchor = if state.address_focused() {
            Target::Address
        } else if state.search_focused() {
            Target::Search
        } else {
            return;
        };
        let query = if anchor == Target::Address {
            state.address.text().trim()
        } else {
            state.search.text().trim()
        };
        if query.is_empty() {
            return;
        }
        let needle = query.to_ascii_lowercase();

        let mut rows = Vec::new();
        let mut seen = Vec::new();
        let mut push_match = |icon: Icon,
                              title: String,
                              address: String,
                              source: &'static str,
                              action: RowAction| {
            if rows.len() >= 5 || seen.contains(&address) {
                return;
            }
            seen.push(address.clone());
            rows.push(SuggestionItem {
                rect: Rect::default(),
                icon,
                title,
                address,
                source,
                selected: false,
                action,
            });
        };

        // 1. Bookmarks
        for bm in &model.bookmarks {
            let short = display_url(&bm.url).to_string();
            if bm.title.to_ascii_lowercase().contains(&needle)
                || short.to_ascii_lowercase().contains(&needle)
            {
                push_match(
                    site_icon(&bm.url),
                    bm.title.clone(),
                    short,
                    "Bookmark",
                    RowAction::Open(bm.url.clone()),
                );
            }
        }
        // 2. Open tabs
        for tab in &model.tabs {
            if tab.url == NEW_TAB_URL {
                continue;
            }
            let title = tab_title(tab);
            let short = display_url(&tab.url).to_string();
            if title.to_ascii_lowercase().contains(&needle)
                || short.to_ascii_lowercase().contains(&needle)
            {
                push_match(
                    site_icon(&tab.url),
                    title.to_string(),
                    short,
                    "Switch to tab",
                    RowAction::SwitchTab(tab.id),
                );
            }
        }
        // 3. History
        for entry in &model.history {
            let short = display_url(&entry.url).to_string();
            let title = if entry.title.trim().is_empty() {
                host(&entry.url).to_string()
            } else {
                entry.title.clone()
            };
            if title.to_ascii_lowercase().contains(&needle)
                || short.to_ascii_lowercase().contains(&needle)
            {
                push_match(
                    site_icon(&entry.url),
                    title,
                    short,
                    "History",
                    RowAction::Open(entry.url.clone()),
                );
            }
        }

        // Always offer web search as the last row.
        rows.push(SuggestionItem {
            rect: Rect::default(),
            icon: Icon::SearchSmall,
            title: format!("Search the web for “{query}”"),
            address: String::new(),
            source: "",
            selected: false,
            action: RowAction::Open(query.to_string()),
        });

        let selected_idx = state.selected_suggestion.min(rows.len() - 1);
        rows[selected_idx].selected = true;

        let inline_completion = rows.first().and_then(|first| {
            if first.address.is_empty() {
                return None;
            }
            let addr_lower = first.address.to_ascii_lowercase();
            let host_only = host(&first.address);
            let host_lower = host_only.to_ascii_lowercase();
            if addr_lower.starts_with(&needle) && first.address.len() > query.len() {
                Some(first.address[query.len()..].to_string())
            } else if host_lower.starts_with(&needle) && host_only.len() > query.len() {
                Some(host_only[query.len()..].to_string())
            } else {
                None
            }
        });

        let (x, y, w) = if anchor == Target::Address {
            (self.address.x, self.toolbar.bottom(), self.address.w)
        } else {
            let s = self.start.as_ref().map(|st| st.search).unwrap_or_default();
            (s.x, s.bottom() + 8.0, s.w)
        };
        let h = 16.0 + rows.len() as f32 * ROW_HEIGHT;
        let rect = Rect::new(x, y, w, h);

        self.regions.push(Region {
            target: None,
            rect,
            role: Role::ListBox,
            label: "Suggestions".to_string(),
            enabled: true,
            selected: None,
        });
        for (index, row) in rows.iter_mut().enumerate() {
            row.rect = rect.child(8.0, 8.0 + index as f32 * ROW_HEIGHT, w - 16.0, ROW_HEIGHT);
            let source_w = if row.source.is_empty() {
                0.0
            } else {
                text.width(row.source, LABEL) + 12.0
            };
            let title_room = (row.rect.w - 28.0 - 24.0 - source_w).max(60.0);
            row.title = text.fit(&row.title, BODY_TEXT, title_room);
            let a11y = if row.source.is_empty() {
                row.title.clone()
            } else {
                format!("{}, {}, {}", row.title, row.address, row.source)
            };
            self.add(
                Target::SuggestionRow(index),
                row.rect,
                Role::ListBoxOption,
                a11y,
            );
            self.set_last(true, Some(row.selected));
        }
        self.suggestions = Some(SuggestionsView {
            anchor,
            rect,
            rows,
            inline_completion,
        });
    }

    fn place_ai(&mut self, model: &UiModel, state: &UiState, text: &mut TextEngine) {
        let Some(panel) = self.ai.as_mut() else {
            return;
        };
        let rect = panel.rect;
        panel.header = rect.child(0.0, 0.0, rect.w, 60.0);
        panel.close = rect.child(rect.w - 50.0, 8.0, 44.0, 44.0);
        panel.connected = model.ai_connected;
        panel.status = state.ai_status;
        panel.ai_notices.clone_from(&state.ai_notices);

        let has_conversation = !state.conversation.is_empty() || !state.ai_notices.is_empty();
        if model.ai_connected && has_conversation {
            let clear_w = (text.width("Clear chat", LABEL) + 24.0).ceil();
            panel.clear = Some(rect.child(rect.w - 50.0 - clear_w, 8.0, clear_w, 44.0));
        }

        // Dynamic message box height (1..=5 lines of 21px + padding, min 56px).
        let box_w = rect.w - 40.0;
        let prompt_max_w = box_w - 16.0 - 6.0 - 4.0 - 44.0;
        let prompt_lines = text.wrap(&state.prompt.display(), PROMPT_TEXT, prompt_max_w);
        let visible_lines = prompt_lines.len().clamp(1, 5);
        let composer_h = (visible_lines as f32 * READING_LINE + 35.0).max(56.0);
        let composer_y = rect.bottom() - 20.0 - composer_h;
        panel.composer = Rect::new(rect.x + 20.0, composer_y, box_w, composer_h);
        panel.prompt = panel
            .composer
            .child(16.0, 12.0, prompt_max_w, composer_h - 23.0);
        panel.send = panel
            .composer
            .child(box_w - 50.0, composer_h - 50.0, 44.0, 44.0);
        panel.send_ready = model.ai_connected
            && !state.prompt.text().trim().is_empty()
            && !state.shared_tabs.is_empty();

        // Docked tabs strip sitting right on top of the message box.
        panel.docked_strip = Rect::new(panel.composer.x, panel.composer.y - 44.0, box_w, 44.0);
        let is_reading = matches!(state.ai_status, AiStatus::Reading | AiStatus::Writing);

        if model.ai_connected {
            let mut dx = panel.docked_strip.x + 10.0;
            let dy = panel.docked_strip.y;
            let shared = &state.shared_tabs;
            match shared.len() {
                0 => {
                    panel.docked_tabs.push(DockedTab {
                        rect: Rect::new(dx, dy, 150.0, 44.0),
                        tab_id: None,
                        remove: None,
                        icon: None,
                        label: "No tabs picked".to_string(),
                        full_title: "No tabs picked".to_string(),
                        icon_only: false,
                        overflow: false,
                        reading: false,
                    });
                }
                1 => {
                    let id = shared[0];
                    if let Some(tab) = model.tab(id) {
                        let w = 196.0;
                        let title = tab_title(tab);
                        let fitted = text.fit(title, LABEL, 126.0);
                        panel.docked_tabs.push(DockedTab {
                            rect: Rect::new(dx, dy, w, 44.0),
                            tab_id: Some(id),
                            remove: Some(Rect::new(dx + w - 44.0, dy, 44.0, 44.0)),
                            icon: Some(site_icon(&tab.url)),
                            label: fitted,
                            full_title: title.to_string(),
                            icon_only: false,
                            overflow: false,
                            reading: is_reading,
                        });
                        dx += w;
                    }
                    panel.add_tab = Some(Rect::new(dx, dy, 44.0, 44.0));
                }
                2 => {
                    let w = 143.0;
                    for &id in shared {
                        if let Some(tab) = model.tab(id) {
                            let title = tab_title(tab);
                            let fitted = text.fit(title, LABEL, 79.0);
                            panel.docked_tabs.push(DockedTab {
                                rect: Rect::new(dx, dy, w, 44.0),
                                tab_id: Some(id),
                                remove: Some(Rect::new(dx + w - 44.0, dy, 44.0, 44.0)),
                                icon: Some(site_icon(&tab.url)),
                                label: fitted,
                                full_title: title.to_string(),
                                icon_only: false,
                                overflow: false,
                                reading: is_reading,
                            });
                            dx += w;
                        }
                    }
                    panel.add_tab = Some(Rect::new(dx, dy, 44.0, 44.0));
                }
                n => {
                    let show_count = if n > 5 { 4 } else { n };
                    for &id in &shared[..show_count] {
                        if let Some(tab) = model.tab(id) {
                            let title = tab_title(tab);
                            panel.docked_tabs.push(DockedTab {
                                rect: Rect::new(dx, dy, 48.0, 44.0),
                                tab_id: Some(id),
                                remove: None,
                                icon: Some(site_icon(&tab.url)),
                                label: String::new(),
                                full_title: title.to_string(),
                                icon_only: true,
                                overflow: false,
                                reading: is_reading,
                            });
                            dx += 48.0;
                        }
                    }
                    if n > 5 {
                        let extra = n - 4;
                        panel.docked_tabs.push(DockedTab {
                            rect: Rect::new(dx, dy, 48.0, 44.0),
                            tab_id: None,
                            remove: None,
                            icon: None,
                            label: format!("+{extra}"),
                            full_title: format!("{extra} more shared tabs"),
                            icon_only: false,
                            overflow: true,
                            reading: false,
                        });
                        dx += 48.0;
                    }
                    panel.add_tab = Some(Rect::new(dx, dy, 44.0, 44.0));
                }
            }
        }

        // Content area above the docked tab strip.
        let content_top = rect.y + 60.0;
        let content_bottom = if model.ai_connected {
            panel.docked_strip.y
        } else {
            panel.composer.y
        };
        panel.conversation = Rect::new(
            rect.x + 20.0,
            content_top + 8.0,
            box_w,
            (content_bottom - content_top - 16.0).max(0.0),
        );

        if model.ai_connected && !has_conversation {
            let hint_h = 56.0;
            let hint_y = content_bottom - hint_h;
            panel.hint_rect = Some(Rect::new(rect.x, hint_y, rect.w, hint_h));
            let chips = ai_chips(state.shared_tabs.len());
            if chips.is_empty() {
                panel.hint_text = "It sees nothing until you pick a tab.";
            } else {
                let mut cx = rect.x + 20.0;
                for label in chips {
                    let w = (text.width(label, LABEL) + 28.0).ceil();
                    panel.chips.push(AiChip {
                        rect: Rect::new(cx, hint_y + 8.0, w, 44.0),
                        label: (*label).to_string(),
                    });
                    cx += w + 8.0;
                }
            }

            let open_tabs: Vec<_> = model
                .tabs
                .iter()
                .filter(|t| t.url != NEW_TAB_URL)
                .take(6)
                .collect();
            let list_h = open_tabs.len() as f32 * ROW_HEIGHT;
            let mut ry = hint_y - list_h;
            panel.question_top = Some(ry - 8.0 - 28.0);
            for tab in open_tabs {
                let row_rect = Rect::new(rect.x + 6.0, ry, rect.w - 12.0, ROW_HEIGHT);
                let host_str = host(&tab.url).to_string();
                let host_w = text.width(&host_str, LABEL);
                let title_room = (row_rect.w - 28.0 - 26.0 - 24.0 - host_w - 8.0).max(60.0);
                let title = text.fit(tab_title(tab), LABEL, title_room);
                panel.check_rows.push(AiCheckRow {
                    tab_id: tab.id,
                    rect: row_rect,
                    icon: site_icon(&tab.url),
                    title,
                    host: host_str,
                    checked: state.shared_tabs.contains(&tab.id),
                });
                ry += ROW_HEIGHT;
            }
        } else if model.ai_connected && has_conversation {
            let area = panel.conversation;
            let mut y = area.y;
            for message in &state.conversation {
                let mut layout = AiMessageLayout::default();
                if message.from_user {
                    let lines = text.wrap(&message.text, MESSAGE_TEXT, 256.0);
                    let bubble_h = lines.len() as f32 * READING_LINE + 20.0;
                    y += bubble_h + 16.0;
                } else {
                    let lines = text.wrap(&message.text, MESSAGE_TEXT, area.w);
                    y += lines.len() as f32 * READING_LINE + 16.0;

                    if let Some(quote) = &message.quote {
                        let qlines = text.wrap(&quote.quote, READING_TEXT, area.w - 32.0);
                        let card_h = 14.0 + qlines.len() as f32 * READING_LINE + 10.0 + 16.0 + 12.0;
                        let card = Rect::new(area.x, y, area.w, card_h);
                        layout.quote = Some(AiQuoteView {
                            rect: card,
                            quote: quote.quote.clone(),
                            tab_id: quote.tab_id,
                            tab_title: quote.tab_title.clone(),
                            icon: site_icon(&quote.url),
                        });
                        y += card_h + 16.0;
                    }

                    if let Some(follow) = &message.follow_up {
                        let flines = text.wrap(follow, MESSAGE_TEXT, area.w);
                        y += flines.len() as f32 * READING_LINE + 16.0;
                    }

                    if message.show_actions {
                        y += 18.0;
                        let copy_rect = Rect::new(area.x - 12.0, y, 84.0, 44.0);
                        let retry_rect = Rect::new(copy_rect.right(), y, 106.0, 44.0);
                        layout.copy_rect = Some(copy_rect);
                        layout.retry_rect = Some(retry_rect);
                        y += 52.0;
                    }
                }
                panel.message_layouts.push(layout);
            }

            if panel.status != AiStatus::Idle {
                panel.status_y = Some(y);
                y += 32.0;
            }

            for notice in &panel.ai_notices {
                let (title, body, actions): (String, &str, &[&str]) = match notice {
                    AiNotice::TabClosed { title, .. } => (
                        format!("You closed {title}"),
                        "Blitz AI answered from the tab that is still open.",
                        &["Open it again"],
                    ),
                    AiNotice::SignedOut { title, .. } => (
                        format!("Couldn’t read {title}"),
                        "That tab is asking you to sign in. Sign in there, then try again.",
                        &["Go to the tab", "Try again"],
                    ),
                    AiNotice::ConnectionLost => (
                        "The answer stopped halfway".to_string(),
                        "The connection dropped. What arrived is still here.",
                        &["Try again"],
                    ),
                };
                let body_lines = text.wrap(body, READING_TEXT, area.w - 32.0);
                let card_h = 14.0 + 21.0 + body_lines.len() as f32 * READING_LINE + 44.0 + 8.0;
                let card = Rect::new(area.x, y, area.w, card_h);
                let mut ax = card.x + 16.0;
                let ay = card.bottom() - 32.0;
                let mut action_views = Vec::new();
                for action in actions {
                    let aw = text.width(action, LABEL).ceil();
                    let hit = Rect::new(ax - 6.0, ay - 12.0, aw + 12.0, 40.0);
                    action_views.push((hit, (*action).to_string()));
                    ax += aw + 20.0;
                }
                panel.notice_views.push(AiNoticeView {
                    rect: card,
                    title,
                    body: body.to_string(),
                    actions: action_views,
                });
                y += card_h + 12.0;
            }
        }

        // Register interactive regions in tab order.
        let panel = panel.clone();
        self.regions.push(Region {
            target: None,
            rect,
            role: Role::Pane,
            label: "Blitz AI".to_string(),
            enabled: true,
            selected: None,
        });
        if let Some(clear) = panel.clear {
            self.add(Target::AiClearChat, clear, Role::Button, "Clear chat");
        }
        self.add(Target::CloseAi, panel.close, Role::Button, "Close Blitz AI");
        for row in &panel.check_rows {
            self.add(
                Target::AiTabCheck(row.tab_id),
                row.rect,
                Role::CheckBox,
                format!("Share {}, {}", row.title, row.host),
            );
            self.set_last(true, Some(row.checked));
        }
        for (index, chip) in panel.chips.iter().enumerate() {
            self.add(
                Target::AiSuggestion(index),
                chip.rect,
                Role::Button,
                chip.label.clone(),
            );
        }
        let conv_clip = panel.conversation;
        let clip_visible = |r: Rect| -> Option<Rect> {
            let x = r.x.max(conv_clip.x - 16.0);
            let y = r.y.max(conv_clip.y);
            let right = r.right().min(conv_clip.right() + 16.0);
            let bottom = r.bottom().min(conv_clip.bottom());
            (right > x && bottom > y).then(|| Rect::new(x, y, right - x, bottom - y))
        };
        for (index, msg_layout) in panel.message_layouts.iter().enumerate() {
            if let Some(quote) = &msg_layout.quote
                && quote.tab_id.is_some()
                && let Some(rect) = clip_visible(quote.rect)
            {
                self.add(
                    Target::AiQuote(index),
                    rect,
                    Role::Button,
                    format!("Open source tab {}", quote.tab_title),
                );
            }
            if let Some(copy) = msg_layout.copy_rect.and_then(clip_visible) {
                self.add(Target::AiCopy(index), copy, Role::Button, "Copy answer");
            }
            if let Some(retry) = msg_layout.retry_rect.and_then(clip_visible) {
                self.add(Target::AiRetry(index), retry, Role::Button, "Try again");
            }
        }
        for (notice_idx, notice) in panel.notice_views.iter().enumerate() {
            for (action_idx, (action_rect, label)) in notice.actions.iter().enumerate() {
                if let Some(rect) = clip_visible(*action_rect) {
                    self.add(
                        Target::AiNoticeAction(notice_idx, action_idx),
                        rect,
                        Role::Button,
                        label.clone(),
                    );
                }
            }
        }
        for (index, docked) in panel.docked_tabs.iter().enumerate() {
            if docked.tab_id.is_some() || docked.overflow || state.shared_tabs.is_empty() {
                self.add(
                    Target::AiDockedTab(index),
                    docked.rect,
                    Role::Button,
                    docked.full_title.clone(),
                );
            }
            if let (Some(tab_id), Some(remove)) = (docked.tab_id, docked.remove) {
                self.add(
                    Target::AiRemoveTab(tab_id),
                    remove,
                    Role::Button,
                    format!("Stop sharing {}", docked.full_title),
                );
            }
        }
        if let Some(add) = panel.add_tab {
            self.add(Target::AddTab, add, Role::Button, "Add tab");
        }
        self.add(
            Target::Prompt,
            panel.composer,
            Role::MultilineTextInput,
            if model.ai_connected {
                "Ask Blitz AI"
            } else {
                "Sending is off for now"
            },
        );
        self.set_last(model.ai_connected, None);
        self.add(
            Target::Send,
            panel.send,
            Role::Button,
            if is_reading { "Stop" } else { "Send" },
        );
        self.set_last(panel.send_ready || is_reading, None);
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

        // Ad blocker panel (special card layout with header & toggle switch).
        if kind == PopoverKind::Shield {
            let w = 364.0;
            let h = 244.0;
            let x = (width - 480.0).clamp(8.0, (width - w - 12.0).max(8.0));
            let rect = Rect::new(x, below_toolbar, w, h);
            let origin = (center_of(self, Target::Shield).0, rect.y);
            let close = rect.child(w - 52.0, 8.0, 44.0, 44.0);
            let view = PopoverView {
                kind,
                rect,
                origin,
                has_header: true,
                title: "Ad blocker".to_string(),
                subtitle: "",
                close: Some(close),
                entries: Vec::new(),
                rows: Vec::new(),
                downloads: Vec::new(),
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

        // Downloads panel.
        if kind == PopoverKind::Downloads {
            let w = 360.0;
            let mut items = model.downloads.clone();
            // Files that are still saving stay at the top.
            items.sort_by_key(|d| !matches!(d.state, DownloadState::Downloading { .. }));
            let h = if items.is_empty() {
                95.0
            } else {
                8.0 + 44.0 + items.len() as f32 * DOWNLOAD_ROW_HEIGHT + 8.0
            };
            let anchor_rect = self
                .region(Target::Downloads)
                .map_or(Rect::new(width - 91.0, below_toolbar, 44.0, 44.0), |r| {
                    r.rect
                });
            let x = (anchor_rect.right() - w).clamp(8.0, (width - w - 12.0).max(8.0));
            let rect = Rect::new(x, below_toolbar, w, h);
            let close = rect.child(w - 52.0, 8.0, 44.0, 44.0);
            let mut downloads = Vec::new();
            let mut view = PopoverView {
                kind,
                rect,
                origin: (anchor_rect.center().0, rect.y),
                has_header: true,
                title: "Downloads".to_string(),
                subtitle: "",
                close: Some(close),
                entries: Vec::new(),
                rows: Vec::new(),
                downloads: Vec::new(),
                empty: "Files you save will show up here.",
            };
            self.add_popover_surface(&view);
            for (index, item) in items.iter().enumerate() {
                let row_rect = rect.child(
                    8.0,
                    52.0 + index as f32 * DOWNLOAD_ROW_HEIGHT,
                    w - 16.0,
                    DOWNLOAD_ROW_HEIGHT,
                );
                let (action_label, action, action_w) = match item.state {
                    DownloadState::Downloading { .. } => {
                        ("Cancel", RowAction::CancelDownload(item.id), 44.0)
                    }
                    DownloadState::Done => ("Open", RowAction::OpenDownload(item.id), 56.0),
                    DownloadState::Failed => ("Retry", RowAction::RetryDownload(item.id), 56.0),
                };
                let action_rect = row_rect.child(row_rect.w - action_w - 4.0, 10.0, action_w, 44.0);
                downloads.push(DownloadRowView {
                    rect: row_rect,
                    action_rect,
                    filename: item.filename.clone(),
                    detail: item.detail.clone(),
                    state: item.state,
                    action_label,
                    action,
                });
                self.add(
                    Target::DownloadAction(index),
                    action_rect,
                    Role::Button,
                    format!("{action_label} {}", item.filename),
                );
            }
            view.downloads = downloads;
            self.popover = Some(view);
            return;
        }

        let spec = popover_spec(kind, model, state, &self.overflow_bookmarks);
        let has_header = spec.has_header;
        let subtitle_h = if spec.subtitle.is_empty() { 0.0 } else { 31.0 };
        let header_h = if has_header { 44.0 } else { 0.0 };
        let mut body_h = 0.0;
        if spec.entries.is_empty() {
            body_h = 44.0;
        } else {
            for entry in &spec.entries {
                body_h += match entry {
                    PopoverEntry::Section(_) => 32.0,
                    PopoverEntry::Separator => 13.0,
                    PopoverEntry::Row(_) => ROW_HEIGHT,
                };
            }
        }
        let h = 16.0 + header_h + subtitle_h + body_h;
        let w = spec.width;

        let opens_up = matches!(kind, PopoverKind::EditStartPage | PopoverKind::TabPicker);
        let anchor_rect = match kind {
            PopoverKind::Menu | PopoverKind::History => self.region(Target::Menu).map(|r| r.rect),
            PopoverKind::Downloads => self.region(Target::Downloads).map(|r| r.rect),
            PopoverKind::Folder(index) => self.region(Target::Folder(index)).map(|r| r.rect),
            PopoverKind::MoreBookmarks => self.region(Target::MoreBookmarks).map(|r| r.rect),
            PopoverKind::EditStartPage => self
                .start
                .as_ref()
                .map(|s| s.controls)
                .or_else(|| self.region(Target::EditStartPage).map(|r| r.rect)),
            PopoverKind::TabPicker => self.region(Target::AddTab).map(|r| r.rect),
            PopoverKind::Shield => self.region(Target::Shield).map(|r| r.rect),
        }
        .unwrap_or_else(|| Rect::new(width - 45.0, below_toolbar, 44.0, 44.0));

        let y = if opens_up {
            if kind == PopoverKind::TabPicker {
                let top = self
                    .ai
                    .as_ref()
                    .map_or(anchor_rect.y, |ai| ai.docked_strip.y);
                (top - 8.0 - h).max(8.0)
            } else {
                (anchor_rect.y - 8.0 - h).max(8.0)
            }
        } else if matches!(kind, PopoverKind::Folder(_) | PopoverKind::MoreBookmarks) {
            self.bookmarks_bar
                .map_or(below_toolbar, |b| b.bottom() - 4.0)
        } else {
            below_toolbar.min((height - h - 8.0).max(8.0))
        };

        let x = match kind {
            PopoverKind::Menu | PopoverKind::History | PopoverKind::MoreBookmarks => {
                width - w - 12.0
            }
            PopoverKind::Folder(_) => anchor_rect.x,
            PopoverKind::EditStartPage => self
                .start
                .as_ref()
                .map_or(anchor_rect.right() - w, |s| s.controls.right() - w),
            PopoverKind::TabPicker => self
                .ai
                .as_ref()
                .map_or(anchor_rect.x, |ai| ai.composer.center().0 - w / 2.0),
            _ => anchor_rect.right() - w,
        };
        let rect = Rect::new(x.clamp(8.0, (width - w - 12.0).max(8.0)), y, w, h);
        let origin = (
            anchor_rect.center().0.clamp(rect.x, rect.right()),
            if opens_up { rect.bottom() } else { rect.y },
        );

        let close = has_header.then(|| rect.child(w - 52.0, 8.0, 44.0, 44.0));
        let mut view = PopoverView {
            kind,
            rect,
            origin,
            has_header,
            title: spec.title,
            subtitle: spec.subtitle,
            close,
            entries: Vec::new(),
            rows: Vec::new(),
            downloads: Vec::new(),
            empty: spec.empty,
        };
        self.add_popover_surface(&view);

        let mut ey = rect.y + 8.0 + header_h + subtitle_h;
        let mut entries = spec.entries;
        for entry in &mut entries {
            match entry {
                PopoverEntry::Section(_) => ey += 32.0,
                PopoverEntry::Separator => ey += 13.0,
                PopoverEntry::Row(row) => {
                    let index = view.rows.len();
                    row.rect = Rect::new(rect.x + 8.0, ey, w - 16.0, ROW_HEIGHT);
                    let role = if row.checkbox.is_some() {
                        Role::CheckBox
                    } else if row.switch.is_some() {
                        Role::Switch
                    } else {
                        Role::MenuItem
                    };
                    let checked = row.checkbox.or(row.switch);
                    let detail_w = if row.detail.is_empty() {
                        0.0
                    } else {
                        text.width(&row.detail, LABEL) + 12.0
                    };
                    let leading = 14.0
                        + if row.checkbox.is_some() { 26.0 } else { 0.0 }
                        + if row.icon.is_some() { 24.0 } else { 0.0 };
                    let trailing = if row.switch.is_some() { 54.0 } else { 14.0 };
                    row.label = text.fit(
                        &row.label,
                        LABEL,
                        (row.rect.w - leading - detail_w - trailing).max(40.0),
                    );
                    self.add(Target::Row(index), row.rect, role, row.label.clone());
                    self.set_last(true, checked);
                    view.rows.push(row.clone());
                    ey += ROW_HEIGHT;
                }
            }
        }
        view.entries = entries;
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
        if let Some(close) = view.close {
            let label = format!("Close {}", view.title);
            self.add(Target::ClosePopover, close, Role::Button, label);
        }
    }
}

struct PopoverSpec {
    has_header: bool,
    title: String,
    subtitle: &'static str,
    empty: &'static str,
    width: f32,
    entries: Vec<PopoverEntry>,
}

fn popover_spec(
    kind: PopoverKind,
    model: &UiModel,
    state: &UiState,
    overflow_bookmarks: &[(String, String, String)],
) -> PopoverSpec {
    let row = |label: &str, detail: String, icon: Option<Icon>, checkbox, switch, action| {
        PopoverEntry::Row(Row {
            rect: Rect::default(),
            label: label.to_string(),
            detail,
            icon,
            checkbox,
            switch,
            action,
        })
    };
    let link = |title: &str, url: &str, detail: String| {
        row(
            title,
            detail,
            Some(site_icon(url)),
            None,
            None,
            RowAction::Open(url.to_string()),
        )
    };
    match kind {
        PopoverKind::Shield | PopoverKind::Downloads => PopoverSpec {
            has_header: true,
            title: String::new(),
            subtitle: "",
            empty: "",
            width: 360.0,
            entries: Vec::new(),
        },
        PopoverKind::Menu => PopoverSpec {
            has_header: false,
            title: "Blitz".to_string(),
            subtitle: "",
            empty: "",
            width: 300.0,
            entries: vec![
                row(
                    "New tab",
                    NEW_TAB_KEYS.to_string(),
                    None,
                    None,
                    None,
                    RowAction::NewTab,
                ),
                row(
                    "History",
                    HISTORY_KEYS.to_string(),
                    None,
                    None,
                    None,
                    RowAction::ShowHistory,
                ),
                row(
                    "Downloads",
                    DOWNLOADS_KEYS.to_string(),
                    None,
                    None,
                    None,
                    RowAction::ShowDownloads,
                ),
                PopoverEntry::Separator,
                row(
                    "Bookmarks bar",
                    String::new(),
                    None,
                    None,
                    Some(model.show_bookmarks_bar),
                    RowAction::ToggleBookmarksBar,
                ),
                row(
                    "Reduce motion",
                    String::new(),
                    None,
                    None,
                    Some(state.reduced_motion),
                    RowAction::ToggleReducedMotion,
                ),
                PopoverEntry::Separator,
                row("Exit", String::new(), None, None, None, RowAction::Quit),
            ],
        },
        PopoverKind::History => {
            let mut entries = Vec::new();
            let mut last_group = String::new();
            for entry in model.history.iter().take(MAX_LIST_ROWS) {
                let (group, time) = history_group_and_time(entry.visited_at, model.now_unix_secs);
                if group != last_group {
                    entries.push(PopoverEntry::Section(group.clone()));
                    last_group = group;
                }
                let title = if entry.title.trim().is_empty() {
                    display_url(&entry.url).to_string()
                } else {
                    entry.title.clone()
                };
                entries.push(link(&title, &entry.url, time));
            }
            PopoverSpec {
                has_header: true,
                title: "History".to_string(),
                subtitle: "",
                empty: "Pages you visit will show up here.",
                width: 380.0,
                entries,
            }
        }
        PopoverKind::Folder(index) => {
            let name = model.folders().get(index).copied().unwrap_or_default();
            let entries = model
                .bookmarks
                .iter()
                .filter(|bookmark| bookmark.folder == name)
                .take(MAX_LIST_ROWS)
                .map(|bookmark| link(&bookmark.title, &bookmark.url, String::new()))
                .collect();
            PopoverSpec {
                has_header: false,
                title: name.to_string(),
                subtitle: "",
                empty: "This folder is empty.",
                width: 260.0,
                entries,
            }
        }
        PopoverKind::MoreBookmarks => {
            let mut entries = Vec::new();
            let mut last_group = String::new();
            for (group, title, url) in overflow_bookmarks.iter().take(MAX_LIST_ROWS) {
                if *group != last_group {
                    entries.push(PopoverEntry::Section(group.clone()));
                    last_group.clone_from(group);
                }
                entries.push(link(title, url, String::new()));
            }
            PopoverSpec {
                has_header: false,
                title: "More bookmarks".to_string(),
                subtitle: "",
                empty: "No extra bookmarks.",
                width: 260.0,
                entries,
            }
        }
        PopoverKind::EditStartPage => PopoverSpec {
            has_header: true,
            title: "New tab page".to_string(),
            subtitle: "",
            empty: "",
            width: 300.0,
            entries: vec![
                row(
                    "Butterfly wallpaper",
                    String::new(),
                    None,
                    None,
                    Some(state.wallpaper),
                    RowAction::ToggleWallpaper,
                ),
                row(
                    "Minimal shortcuts",
                    String::new(),
                    None,
                    None,
                    Some(state.minimal_shortcuts),
                    RowAction::ToggleMinimalShortcuts,
                ),
            ],
        },
        PopoverKind::TabPicker => {
            let entries = model
                .tabs
                .iter()
                .filter(|tab| tab.url != NEW_TAB_URL)
                .take(MAX_LIST_ROWS)
                .map(|tab| {
                    row(
                        tab_title(tab),
                        host(&tab.url).to_string(),
                        Some(site_icon(&tab.url)),
                        Some(state.shared_tabs.contains(&tab.id)),
                        None,
                        RowAction::ShareTab(tab.id),
                    )
                })
                .collect();
            PopoverSpec {
                has_header: true,
                title: "Share tabs".to_string(),
                subtitle: "Blitz AI sees only the tabs you check.",
                empty: "Open a page first, then share it here.",
                width: 352.0,
                entries,
            }
        }
    }
}

fn history_group_and_time(visited_at: i64, now_unix: i64) -> (String, String) {
    if visited_at <= 0 {
        return ("RECENT".to_string(), String::new());
    }
    let dt: DateTime<Local> = match Local.timestamp_opt(visited_at, 0).single() {
        Some(dt) => dt,
        None => return ("RECENT".to_string(), String::new()),
    };
    let time = dt.format("%H:%M").to_string();
    let reference = if now_unix > 0 {
        Local
            .timestamp_opt(now_unix, 0)
            .single()
            .unwrap_or_else(Local::now)
    } else {
        Local::now()
    };
    let days = (reference.date_naive() - dt.date_naive()).num_days();
    let group = if days <= 0 {
        "TODAY".to_string()
    } else if days == 1 {
        "YESTERDAY".to_string()
    } else if dt.year() == reference.year() {
        dt.format("%b %e").to_string().to_uppercase()
    } else {
        dt.format("%b %e, %Y").to_string().to_uppercase()
    };
    (group, time)
}

const NEW_TAB_KEYS: &str = if cfg!(target_os = "macos") {
    "⌘T"
} else {
    "Ctrl+T"
};
const HISTORY_KEYS: &str = if cfg!(target_os = "macos") {
    "⌘Y"
} else {
    "Ctrl+H"
};
const DOWNLOADS_KEYS: &str = if cfg!(target_os = "macos") {
    "⌘J"
} else {
    "Ctrl+J"
};
const REFRESH_KEYS: &str = if cfg!(target_os = "macos") {
    "⌘R"
} else {
    "Ctrl+R"
};
const STAR_KEYS: &str = if cfg!(target_os = "macos") {
    "⌘D"
} else {
    "Ctrl+D"
};
const AI_KEYS: &str = if cfg!(target_os = "macos") {
    "⌘I"
} else {
    "Ctrl+I"
};
const BACK_KEYS: &str = if cfg!(target_os = "macos") {
    "⌘["
} else {
    "Alt+Left"
};
const FORWARD_KEYS: &str = if cfg!(target_os = "macos") {
    "⌘]"
} else {
    "Alt+Right"
};

/// Solve the window's bands and the toolbar's flexible address field with Taffy.
fn place_bands(width: f32, height: f32, bookmarks: bool, ai: bool) -> Scene {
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
    let left = tree.new_leaf(side(160.0))?;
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
    let right = tree.new_leaf(side(195.0))?;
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
        assert_eq!(scene.nav_pill, Rect::new(14.0, 57.0, 88.0, 38.0));
        assert_eq!(scene.refresh_rect, Rect::new(110.0, 57.0, 38.0, 38.0));
        assert_eq!(scene.page, Rect::new(0.0, 142.0, 1440.0, 758.0));
        assert_eq!(scene.tabs[0].rect, Rect::new(10.0, 7.0, 207.0, 41.0));
        assert_eq!(scene.tabs[1].rect.x.to_bits(), 221.0_f32.to_bits());
        assert_eq!(scene.tabs[5].rect.x.to_bits(), 1017.0_f32.to_bits());
        assert_eq!(scene.new_tab, Rect::new(1222.0, 11.0, 30.0, 30.0));
        let start = scene.start.expect("start page");
        assert_eq!(start.search, Rect::new(391.0, 446.0, 658.0, 56.0));
        assert_eq!(start.shortcuts[0], Rect::new(461.0, 542.0, 78.0, 94.0));
        assert_eq!(start.controls, Rect::new(1156.0, 837.0, 252.0, 46.0));

        state.ai_open = true;
        let scene = build(1440.0, 900.0, &model(6), &state);
        assert_eq!(scene.page.w.to_bits(), 1060.0_f32.to_bits());
        let ai = scene.ai.expect("ai panel");
        assert!(!ai.overlay);
        assert_eq!(ai.rect, Rect::new(1060.0, 142.0, 380.0, 758.0));
    }

    #[test]
    fn ai_panel_overlays_below_1000px() {
        let state = UiState {
            ai_open: true,
            ..UiState::default()
        };
        let scene = build(900.0, 700.0, &model(2), &state);
        assert_eq!(scene.page.w.to_bits(), 900.0_f32.to_bits());
        let ai = scene.ai.expect("ai overlay");
        assert!(ai.overlay);
        assert_eq!(ai.rect.x.to_bits(), 520.0_f32.to_bits());
    }

    #[test]
    fn narrow_window_collapses_inactive_tabs_to_icons() {
        let scene = build(820.0, 600.0, &model(9), &UiState::default());
        assert_eq!(scene.address, Rect::new(266.0, 56.0, 288.0, 40.0));
        assert_eq!(scene.tabs[0].rect.w.to_bits(), 164.0_f32.to_bits());
        assert!(!scene.tabs[0].narrow);
        assert!(scene.tabs[1].narrow);
        assert_eq!(scene.tabs[1].rect.w.to_bits(), 48.0_f32.to_bits());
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
