//! Layout for one frame: where everything is, and what can be clicked, focused, or announced.
//!
//! Taffy places the bands of the window. Positions inside each band come from the Figma frames
//! in "Browser Studies — Split B" (`Desktop`, `Components`, `Foundations`).

mod ai;
mod chats;
mod connect;
mod context;
mod expenses;
pub(crate) mod page_controls;
mod shortcuts;

use accesskit::Role;
use blitz_runtime::BrowserCommand;
use blitz_runtime::blitz_config::SearchEngine;
use blitz_runtime::blitz_core::TabId;
use chrono::{DateTime, Datelike, Local, TimeZone};
use taffy::prelude::*;

use crate::cursor::PageCursor;
use crate::expenses::EXPENSES_URL;
use crate::geometry::Rect;
use crate::icons::Icon;
use crate::model::{
    DownloadState, NEW_TAB_URL, PageError, PageItem, UiModel, WindowControlsStyle, display_url,
    host, is_doubtful, shown_address, site_icon, tab_title,
};
use crate::state::{PopoverKind, UiState};
use crate::text::{Face, TextEngine, TextStyle};
use crate::theme::{self, bar};

pub use ai::{
    AiMessageLayout, AiNoticeView, AiPanel, ApprovalView, AttachmentChip, ButterflyView,
    HeaderButton, RichBlock, TaskView, TextBlock,
};
pub(crate) use ai::{MORE_BELOW, approval_text_width};
pub(crate) use chats::can_list_chats;
pub use chats::{ChatList, ChatRow};
pub use connect::{ConnectView, FormField};
pub use context::{ContextMenu, FieldAction};
pub use expenses::ExpensesView;
pub use page_controls::{DialogView, PagePillView};
pub(crate) use shortcuts::TILE;
pub use shortcuts::{ShortcutFormView, ShortcutTile};

pub const LABEL: TextStyle = TextStyle::new(Face::Medium, 13.0);
/// The names of tabs and bookmarks.
pub(crate) const BAR_LABEL: TextStyle = TextStyle::new(Face::Medium, bar(13.0));
pub(crate) const BAR_ADDRESS: TextStyle = TextStyle::new(Face::Regular, bar(14.0));
pub const ADDRESS_TEXT: TextStyle = TextStyle::new(Face::Regular, 14.0);
/// The clock on the start page.
pub(crate) const CLOCK_TEXT: TextStyle = TextStyle::new(Face::Medium, 90.0).tracked(-4.3);
pub const SEARCH_TEXT: TextStyle = TextStyle::new(Face::Regular, 17.0);
pub const READING_TEXT: TextStyle = TextStyle::new(Face::Regular, 14.0);
pub const BODY_TEXT: TextStyle = TextStyle::new(Face::Medium, 14.0);
pub const CAPTION_TEXT: TextStyle = TextStyle::new(Face::Regular, 13.0);
pub const SECTION_TEXT: TextStyle = TextStyle::new(Face::Mono, 11.0);
pub const PANEL_TITLE: TextStyle = TextStyle::new(Face::SemiBold, 18.0);
pub const PANEL_HEADING: TextStyle = TextStyle::new(Face::Medium, 22.0).tracked(-0.22);
pub const HEADING_TEXT: TextStyle = TextStyle::new(Face::Medium, 28.0);
pub const STATUS_TEXT: TextStyle = TextStyle::new(Face::SemiBold, 15.0);
pub const PROMPT_TEXT: TextStyle = READING_TEXT;
pub const MESSAGE_TEXT: TextStyle = READING_TEXT;

pub const READING_LINE: f32 = 21.0;

/// Smallest window the layout supports.
pub const MIN_WINDOW: (f32, f32) = (820.0, 600.0);

pub(crate) const TAB_WIDTH: f32 = bar(197.0);
const TAB_MIN_WIDTH: f32 = bar(48.0);
/// Narrower tabs show no title.
const TAB_NARROW_THRESHOLD: f32 = bar(90.0);
/// In narrower tabs the site icon turns into the close button, which leaves its room to the title.
const TAB_CROWDED_THRESHOLD: f32 = bar(120.0);
pub(crate) const TAB_GAP: f32 = bar(4.0);
const WINDOW_BUTTONS_WIDTH: f32 = bar(138.0);
/// Empty strip kept free so the window can always be dragged.
const DRAG_STRIP: f32 = 44.0;
/// The buttons in the toolbar are this high.
const BAR_CONTROL: f32 = bar(38.0);
/// How tall the search field of the start page is.
const SEARCH_HEIGHT: f32 = 52.0;
const SEARCH_WIDTH: f32 = 560.0;
/// Height of the clock's digits: 0.727 of the font size in Inter.
const CLOCK_HEIGHT: f32 = 65.0;
const ROW_HEIGHT: f32 = 44.0;
const DOWNLOAD_ROW_HEIGHT: f32 = 64.0;
const MAX_LIST_ROWS: usize = 10;
/// Longer lists of models are left out of the menu; people type the name instead.
const MAX_MODELS: usize = 7;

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
    AddShortcut,
    ShortcutName,
    ShortcutAddress,
    /// Keep what the shortcut form says.
    SaveShortcut,
    /// Remove the shortcut being edited.
    RemoveShortcut,
    ToggleMotion,
    EditStartPage,
    RetryPage,
    SuggestionRow(usize),
    ClosePopover,
    ToggleBlocking,
    Row(usize),
    DownloadAction(usize),
    CloseAi,
    AiNewChat,
    /// Show the saved chats, or go back to the current one.
    AiChats,
    /// A saved chat, by its place in `UiModel::chats`.
    AiChat(usize),
    /// Ask whether to delete a saved chat, or keep it after all.
    AiDeleteChat(usize),
    AiConfirmDelete(usize),
    AiTabCheck(TabId),
    AiSuggestion(usize),
    AiDockedTab(usize),
    AiRemoveTab(TabId),
    AiQuote(usize),
    AiCopy(usize),
    AiRetry(usize),
    AiNoticeAction(usize, usize),
    AddTab,
    /// Pause the running task, or resume it.
    AiPause,
    AiStop,
    /// The answers to the question with this number, so that a press or a key meant for one never
    /// counts for the next.
    AiApprove(u64),
    AiDecline(u64),
    /// The panel itself. It takes the keyboard when a focused answer goes, does nothing with it, and
    /// can't be clicked.
    AiPanel,
    /// A file made by a task: task index, then file index.
    AiTaskFile(usize, usize),
    AiAttach,
    AiRemoveAttachment(usize),
    AiMic,
    AiVoiceCancel,
    /// Bolt's name, which opens the model menu.
    AiMenu,
    ConnectAddress,
    ConnectKey,
    ConnectModel,
    Connect,
    ConnectCancel,
    Prompt,
    Send,
    /// The parts of a page's pop-up.
    DialogField,
    DialogOk,
    DialogCancel,
    /// Pause or resume the active task from the pill on the page.
    PagePause,
}

impl Target {
    /// Text fields take typed input and show a white outline while focused.
    #[must_use]
    pub const fn is_field(self) -> bool {
        matches!(
            self,
            Self::Address | Self::Search | Self::Prompt | Self::DialogField
        ) || self.is_connect_field()
            || self.is_shortcut_field()
    }

    /// The buttons that answer a question of the agents.
    #[must_use]
    pub const fn is_answer(self) -> bool {
        matches!(self, Self::AiApprove(_) | Self::AiDecline(_))
    }

    /// Parts of Bolt's panel.
    #[must_use]
    pub const fn is_in_panel(self) -> bool {
        matches!(
            self,
            Self::CloseAi
                | Self::AiNewChat
                | Self::AiChats
                | Self::AiChat(_)
                | Self::AiDeleteChat(_)
                | Self::AiConfirmDelete(_)
                | Self::AiTabCheck(_)
                | Self::AiSuggestion(_)
                | Self::AiDockedTab(_)
                | Self::AiRemoveTab(_)
                | Self::AiQuote(_)
                | Self::AiCopy(_)
                | Self::AiRetry(_)
                | Self::AiNoticeAction(..)
                | Self::AddTab
                | Self::AiPause
                | Self::AiStop
                | Self::AiPanel
                | Self::AiTaskFile(..)
                | Self::AiAttach
                | Self::AiRemoveAttachment(_)
                | Self::AiMic
                | Self::AiVoiceCancel
                | Self::AiMenu
                | Self::Connect
                | Self::ConnectCancel
                | Self::Prompt
                | Self::Send
        ) || self.is_connect_field()
            || self.is_answer()
    }

    /// Parts of a page's pop-up.
    #[must_use]
    pub const fn is_in_dialog(self) -> bool {
        matches!(
            self,
            Self::DialogField | Self::DialogOk | Self::DialogCancel
        )
    }

    /// Fields of the form for shortcuts.
    #[must_use]
    pub const fn is_shortcut_field(self) -> bool {
        matches!(self, Self::ShortcutName | Self::ShortcutAddress)
    }

    /// Fields of the form that connects a model.
    #[must_use]
    pub const fn is_connect_field(self) -> bool {
        matches!(
            self,
            Self::ConnectAddress | Self::ConnectKey | Self::ConnectModel
        )
    }
}

/// What choosing a popover row does.
#[derive(Debug, Clone, PartialEq)]
pub enum RowAction {
    NewTab,
    StartPage,
    ShowHistory,
    ShowDownloads,
    ShowSearchEngines,
    SetSearchEngine(SearchEngine),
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
    UseModel(String),
    EditConnection,
    Disconnect,
    /// Things the browser does without help from the interface.
    Run(Vec<BrowserCommand>),
    Copy(String),
    /// Share a tab and show Bolt's panel, or stop sharing it.
    ShareWithBolt(TabId),
    Edit(Target, FieldAction),
    EditStartPage,
    ToggleMotion,
    /// A choice of a page's dropdown, by its place in [`PageDropdown::choices`].
    ///
    /// [`PageDropdown::choices`]: crate::model::PageDropdown::choices
    Choice(usize),
    /// Open the form for the shortcut at this place, or for a new one.
    EditShortcut(Option<usize>),
    RemoveShortcut(usize),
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
    /// `false` shows the row in gray and skips it.
    pub enabled: bool,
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
    /// Where the close button is, whether or not it shows right now.
    pub close: Rect,
    pub title: String,
    pub icon: Icon,
    /// Where the icon starts inside the tab.
    pub icon_x: f32,
    pub selected: bool,
    /// The close button takes the place of the icon.
    pub crowded: bool,
    pub narrow: bool,
    pub sleeping: bool,
    pub loading: bool,
    pub shared_with_ai: bool,
    /// A hairline between this tab and the previous one.
    pub separator: bool,
}

impl TabItem {
    /// How far from the right edge of the tab its title ends.
    pub(crate) const fn title_end(&self) -> f32 {
        title_end(self.crowded, self.sleeping)
    }
}

const fn title_end(crowded: bool, sleeping: bool) -> f32 {
    bar(if crowded {
        14.0
    } else if sleeping {
        // The moon is wider than the cross.
        34.0
    } else {
        30.0
    })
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
    pub clock: Rect,
    pub search: Rect,
    pub shortcuts: Vec<ShortcutTile>,
    pub controls: Rect,
}

/// A docked tab sitting on top of the Bolt message box.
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

impl DockedTab {
    /// The part of its place that is painted, down to the top of the message box.
    pub(crate) fn shape(&self) -> Rect {
        Rect::new(self.rect.x, self.rect.y + 3.0, self.rect.w, 41.0)
    }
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
    pub quote: TextBlock,
    pub tab_id: Option<TabId>,
    pub tab_title: String,
    pub icon: Icon,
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
    /// The fields and buttons for a shortcut.
    pub form: Option<ShortcutFormView>,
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
    /// The page has the whole window, without any of the bars.
    pub full_screen: bool,
    pub size: (f32, f32),
    pub title_bar: Rect,
    pub toolbar: Rect,
    pub address: Rect,
    /// Back and forward.
    pub nav_pill: Rect,
    pub refresh_rect: Rect,
    pub bookmarks_bar: Option<Rect>,
    pub page: Rect,
    pub page_error: Option<PageError>,
    pub retry_button: Option<Rect>,
    pub tab_clip: Rect,
    pub tabs: Vec<TabItem>,
    /// How far the tab strip has slid to the left.
    pub tab_scroll: f32,
    pub new_tab: Rect,
    pub bar_items: Vec<BarItem>,
    pub folder_divider: Option<f32>,
    pub more_bookmarks: Option<Rect>,
    pub overflow_bookmarks: Vec<(String, String, String)>,
    pub start: Option<StartPage>,
    pub expenses: Option<ExpensesView>,
    /// The active tab, while its page is a web page that shows.
    pub web_tab: Option<TabId>,
    /// The items of [`UiModel::page_items`] that show, in window coordinates.
    pub page_items: Vec<PageItem>,
    pub page_pill: Option<PagePillView>,
    pub dialog: Option<DialogView>,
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
        if let Some(scene) = Self::full_screen(width, height, model, state, text) {
            return scene;
        }
        let ai_overlay = state.ai_open && width < theme::AI_OVERLAY_BREAKPOINT;
        let mut scene = place_bands(
            width,
            height,
            state.scale,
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
            scene.place_start_page(model, state, text);
        } else if let Some(err) = &model.page_error {
            scene.page_error = Some(err.clone());
            let (cx, cy) = scene.page.center();
            let btn_w = (text.width("Try again", BODY_TEXT) + 36.0).ceil();
            let retry = Rect::centered(cx, cy + 72.0, btn_w.max(99.0), 44.0);
            scene.retry_button = Some(retry);
            scene.add(Target::RetryPage, retry, Role::Button, "Try again");
        } else if let Some(page) = &model.expenses
            && let Some(tab) = model.active().filter(|tab| tab.url == EXPENSES_URL)
        {
            let visible = scene.visible_page();
            scene.expenses = Some(ExpensesView::build(tab.id, visible, page, text));
        }
        if scene.shows_web_page() {
            scene.web_tab = model.active_tab;
            let page = scene.visible_page();
            let shown = |item: &&PageItem| Some(item.tab) == model.active_tab;
            let placed = |item: &PageItem| {
                let rect = on_page(item.rect, page)?;
                Some(PageItem {
                    rect,
                    ..item.clone()
                })
            };
            scene.page_items = model
                .page_items
                .iter()
                .filter(shown)
                .filter_map(placed)
                .collect();
        }
        // Above the page, and below all that is Blitz's own.
        scene.place_page_pill(model, state, text);
        scene.place_dialog(state);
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

    /// The frame for a page that wants the whole screen, if there is one. Only what the page itself
    /// asks for goes on top of it.
    fn full_screen(
        width: f32,
        height: f32,
        model: &UiModel,
        state: &UiState,
        text: &mut TextEngine,
    ) -> Option<Self> {
        if !model.full_screen || model.on_new_tab_page() || model.page_error.is_some() {
            return None;
        }
        let mut scene = Self {
            full_screen: true,
            size: (width, height),
            page: Rect::new(0.0, 0.0, width, height),
            web_tab: model.active_tab,
            ..Self::default()
        };
        scene.place_dialog(state);
        if state.open_popover() == Some(PopoverKind::PageDropdown) {
            scene.place_popover(PopoverKind::PageDropdown, model, state, text);
        }
        Some(scene)
    }

    /// Whether the page area belongs to a web page, not to something Blitz draws itself.
    #[must_use]
    pub const fn shows_web_page(&self) -> bool {
        self.start.is_none() && self.page_error.is_none() && self.expenses.is_none()
    }

    /// The part of the page that Bolt's panel does not cover.
    #[must_use]
    pub fn visible_page(&self) -> Rect {
        let covered = self.ai.as_ref().filter(|ai| ai.overlay);
        let covered = covered.map_or(0.0, |ai| ai.rect.w);
        Rect {
            w: self.page.w - covered,
            ..self.page
        }
    }

    /// Where an element of a tab's page is, if that page is showing.
    ///
    /// The sample page knows its own. For web pages, [`UiModel::page_items`] says it.
    #[must_use]
    pub fn page_element(&self, tab: TabId, name: &str) -> Option<Rect> {
        let sample = self.expenses.as_ref().filter(|page| page.tab == tab);
        sample.and_then(|page| page.element(name)).or_else(|| {
            let mut items = self.page_items.iter();
            let item = items.find(|item| item.tab == tab && item.element == name)?;
            Some(item.rect)
        })
    }

    /// How large the part of the page is that can be seen.
    pub(crate) fn page_size(&self) -> (f32, f32) {
        let view = self.visible_page();
        (view.w, view.h)
    }

    /// Where the element of a cursor is on the page, if that is known.
    pub(crate) fn cursor_goal(&self, cursor: &PageCursor) -> Option<(f32, f32)> {
        let rect = self.page_element(cursor.tab, cursor.element()?)?;
        let is_sound = [rect.x, rect.y, rect.w, rect.h]
            .into_iter()
            .all(f32::is_finite)
            && rect.w > 0.0
            && rect.h > 0.0;
        let (x, y) = PageCursor::tip(rect);
        is_sound.then_some((x - self.page.x, y - self.page.y))
    }

    /// Topmost interactive region under a point.
    #[must_use]
    pub fn hit(&self, x: f32, y: f32) -> Option<&Region> {
        let mut regions = self.regions.iter().rev();
        regions.find(|r| r.rect.contains(x, y) && r.target != Some(Target::AiPanel))
    }

    #[must_use]
    pub fn region(&self, target: Target) -> Option<&Region> {
        self.regions.iter().find(|r| r.target == Some(target))
    }

    /// Left edge, width, and style of the text inside a single-line field.
    #[must_use]
    pub fn field_text(&self, target: Target) -> (f32, f32, TextStyle) {
        if target.is_connect_field() {
            let form = self.ai.as_ref().and_then(|ai| ai.connect.as_ref());
            let field = form.and_then(|form| form.fields.iter().find(|f| f.target == target));
            let rect = field.map(|field| field.rect).unwrap_or_default();
            return form_text(rect);
        }
        if target.is_shortcut_field() {
            let form = self.popover.as_ref().and_then(|p| p.form.as_ref());
            let field = form.and_then(|form| form.fields.iter().find(|f| f.target == target));
            return form_text(field.map(|field| field.rect).unwrap_or_default());
        }
        if target == Target::DialogField {
            let field = self.dialog.as_ref().and_then(|dialog| dialog.field);
            let rect = field.unwrap_or_default().inset(14.0);
            return (rect.x, rect.w, READING_TEXT);
        }
        if target == Target::Search {
            let search = self.start.as_ref().map(|s| s.search).unwrap_or_default();
            (search.x + 54.0, search.w - 80.0, SEARCH_TEXT)
        } else {
            (
                self.address.x + bar(46.0),
                self.address.w - bar(72.0),
                BAR_ADDRESS,
            )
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
            Target::Ai => ("Bolt".to_string(), Some(AI_KEYS)),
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
        let strip = self.title_bar;
        let mac_controls = model.window_controls == WindowControlsStyle::MacOs;
        let (left, buttons_x) = if mac_controls {
            (84.0, strip.right() - 10.0)
        } else {
            (bar(10.0), strip.right() - WINDOW_BUTTONS_WIDTH)
        };
        // Room for tabs after the new tab button, the gap before it, and the drag strip.
        let room = (buttons_x - DRAG_STRIP - bar(40.0) - left).max(TAB_MIN_WIDTH);
        let count = model.tabs.len().max(1) as f32;
        let active = model
            .tabs
            .iter()
            .position(|t| Some(t.id) == model.active_tab);

        // Every tab is equally wide, so selecting one moves nothing.
        let held = state.tab_hold.as_ref().map(|hold| hold.fit(count, left));
        let ideal = (room - TAB_GAP * (count - 1.0)) / count;
        let width = held.map_or(ideal.clamp(TAB_MIN_WIDTH, TAB_WIDTH), |(width, _)| width);
        let step = width + TAB_GAP;
        let (crowded, narrow) = state.tab_hold.as_ref().map_or(
            (width < TAB_CROWDED_THRESHOLD, width < TAB_NARROW_THRESHOLD),
            |hold| (hold.crowded, hold.narrow),
        );

        let clip_left = if mac_controls { left - 10.0 } else { 0.0 };
        self.tab_clip = Rect::new(clip_left, strip.y, left + room + 10.0 - clip_left, strip.h);

        // With more tabs than fit at minimum width, slide the strip only as far as it takes to show
        // the active one. A tab that is already visible stays where it is.
        let scroll = active.map_or(state.tab_scroll, |index| {
            let start = index as f32 * step;
            state.tab_scroll.min(start).max(start + width - room)
        });
        // Tabs that fill the room exactly can come out a hair wider than it.
        let hidden = count * step - TAB_GAP - room;
        let scroll = if hidden < 0.01 {
            0.0
        } else {
            scroll.clamp(0.0, hidden)
        };
        self.tab_scroll = held.map_or(scroll, |(_, scroll)| scroll);

        let mut x = left - self.tab_scroll;
        for (index, tab) in model.tabs.iter().enumerate() {
            let selected = active == Some(index);
            let sleeping = model.is_tab_sleeping(tab);
            let loading = model.is_tab_loading(tab.id);
            let shared_with_ai = state.shared_tabs.contains(&tab.id);
            let rect = Rect::new(x, strip.y, width, strip.h);
            let icon_x = if narrow {
                (width - bar(16.0)) / 2.0
            } else {
                bar(14.0)
            };
            let (close_x, close_width) = if crowded {
                // No wider than it has to be, so that the rest of the tab still selects it.
                (icon_x - bar(6.0), bar(28.0))
            } else {
                (width - bar(38.0), bar(36.0))
            };
            let close = rect.child(close_x, 0.0, close_width, rect.h);
            let title = if narrow {
                String::new()
            } else {
                let room = width - bar(36.0) - title_end(crowded, sleeping);
                text.fit(tab_title(tab), BAR_LABEL, room.max(0.0))
            };
            let mut a11y_label = tab_title(tab).to_string();
            if sleeping {
                a11y_label.push_str(", sleeping");
            }
            if shared_with_ai {
                a11y_label.push_str(", shared with Bolt");
            }
            self.tabs.push(TabItem {
                id: tab.id,
                rect,
                close,
                title,
                icon: site_icon(&tab.url),
                icon_x,
                selected,
                crowded,
                narrow,
                sleeping,
                loading,
                shared_with_ai,
                separator: !narrow && index > 0 && !selected && active != Some(index - 1),
            });
            self.add(Target::Tab(tab.id), rect, Role::Tab, a11y_label);
            self.set_last(true, Some(selected));
            let label = format!("Close {}", tab_title(tab));
            self.add(Target::CloseTab(tab.id), close, Role::Button, label);
            x += step;
        }

        let new_tab_x = (x - TAB_GAP).min(left + room) + bar(10.0);
        self.new_tab = Rect::new(new_tab_x, strip.y + bar(9.0), bar(30.0), bar(30.0));
        // Tabs scrolled under the new tab button or the window buttons must not be clickable there.
        let new_tab = Rect {
            y: strip.y,
            h: strip.h,
            ..self.new_tab.inset(-5.0)
        };
        let clip_right = new_tab.x;
        self.regions.retain_mut(|region| {
            let right = region.rect.right().min(clip_right);
            region.rect.x = region.rect.x.max(clip_left);
            region.rect.w = right - region.rect.x;
            region.rect.w > 0.0
        });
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
                let rect = Rect::new(
                    14.0 + index as f32 * 20.0,
                    strip.y + (strip.h - 18.0) / 2.0,
                    18.0,
                    18.0,
                );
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
                let rect = Rect::new(
                    buttons_x + index as f32 * bar(46.0),
                    strip.y,
                    bar(46.0),
                    strip.h,
                );
                self.add(target, rect, Role::Button, label);
            }
        }
    }

    fn place_toolbar(&mut self, model: &UiModel, state: &UiState) {
        let row = self.toolbar;
        let active = model.active();
        let on_page = !model.on_new_tab_page();
        let loading = active.is_some_and(|t| model.is_tab_loading(t.id));

        let sharp = |length: f32| (length * state.scale).round() / state.scale;
        let side = sharp(BAR_CONTROL);
        let top = row.y + sharp((row.h - side) / 2.0);
        self.nav_pill = Rect::new(sharp(bar(10.0)), top, bar(88.0), side);
        self.refresh_rect = Rect::new(sharp(bar(106.0)), top, side, side);
        // Buttons can be hit over the full height of the bar.
        let button = |x: f32| Rect::new(x, row.y, bar(44.0), row.h);

        let nav = self.nav_pill.x;
        self.add(Target::Back, button(nav), Role::Button, "Back");
        self.set_last(active.is_some_and(|t| t.can_go_back), None);
        let forward = button(nav + bar(44.0));
        self.add(Target::Forward, forward, Role::Button, "Forward");
        self.set_last(active.is_some_and(|t| t.can_go_forward), None);
        self.add(
            Target::Reload,
            Rect {
                y: row.y,
                h: row.h,
                ..self.refresh_rect.inset(bar(-3.0))
            },
            Role::Button,
            if loading { "Stop" } else { "Refresh" },
        );
        self.set_last(on_page || loading, None);

        let address = self.address;
        let url = active.map_or("New tab", shown_address);
        let label = if active.is_some_and(is_doubtful) {
            url.to_string()
        } else {
            format!("Address: {url}")
        };
        self.add(Target::Address, address, Role::UrlInput, label);
        let typing_address = state.address_focused();
        if let Some(tab) = active.filter(|tab| on_page && !typing_address && !is_doubtful(tab)) {
            let saved = model.is_bookmarked(&tab.url);
            let star = Rect::centered(address.right() - bar(23.0), address.center().1, 40.0, row.h);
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
            (Target::Ai, "Bolt"),
            (Target::Downloads, "Downloads"),
            (Target::Menu, "More options"),
        ]
        .into_iter()
        .enumerate()
        {
            let x = row.right() - bar(183.0) + index as f32 * bar(46.0);
            self.add(target, button(x), Role::Button, label);
        }
    }

    fn place_bookmarks(&mut self, model: &UiModel, text: &mut TextEngine) {
        let Some(row) = self.bookmarks_bar else {
            return;
        };
        let place = |x: f32, width: f32| Rect::new(x, row.y + bar(1.0), width, bar(30.0));
        let gap = bar(11.0);
        let full_limit = row.right() - bar(16.0);
        let overflow_limit = row.right() - bar(56.0);
        let mut x = row.x + bar(16.0);
        let mut overflow = Vec::new();
        let mut has_bookmarks = false;

        let bar_bms: Vec<_> = model.bar_bookmarks().collect();
        let folders = model.folders();

        // First check whether everything fits without the More bookmarks button.
        let mut probe_x = x;
        let mut needs_more = false;
        for bm in &bar_bms {
            let label = text.fit(&bm.title, BAR_LABEL, bar(160.0));
            let width = bar(40.0) + text.width(&label, BAR_LABEL).ceil();
            if probe_x + width > full_limit {
                needs_more = true;
                break;
            }
            probe_x += width + gap;
        }
        if !needs_more && !folders.is_empty() {
            if probe_x > row.x + bar(16.0) {
                probe_x += bar(12.0);
            }
            for name in &folders {
                let label = text.fit(name, BAR_LABEL, bar(160.0));
                let width = bar(42.0) + text.width(&label, BAR_LABEL).ceil();
                if probe_x + width > full_limit {
                    needs_more = true;
                    break;
                }
                probe_x += width + gap;
            }
        }
        let limit = if needs_more {
            overflow_limit
        } else {
            full_limit
        };

        for (index, bookmark) in bar_bms.iter().enumerate() {
            let label = text.fit(&bookmark.title, BAR_LABEL, bar(160.0));
            let width = bar(40.0) + text.width(&label, BAR_LABEL).ceil();
            let rect = place(x, width);
            if rect.right() <= limit {
                self.bar_items.push(BarItem {
                    rect,
                    label,
                    icon: site_icon(&bookmark.url),
                    target: Target::Bookmark(index),
                });
                has_bookmarks = true;
                x = rect.right() + gap;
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
            let mut folder_x = if has_bookmarks {
                divider_x + bar(12.0)
            } else {
                x
            };
            let mut placed_folder = false;
            for (index, name) in folders.iter().enumerate() {
                let label = text.fit(name, BAR_LABEL, bar(160.0));
                let width = bar(42.0) + text.width(&label, BAR_LABEL).ceil();
                let rect = place(folder_x, width);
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
                    folder_x = rect.right() + gap;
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
            let more = place(row.right() - bar(45.0), bar(44.0));
            self.more_bookmarks = Some(more);
            self.overflow_bookmarks = overflow;
            self.add(Target::MoreBookmarks, more, Role::Button, "More bookmarks");
        }
    }

    fn place_start_page(&mut self, model: &UiModel, state: &UiState, text: &mut TextEngine) {
        let page = self.page;
        // Room to breathe above and below the search field, on pages tall enough for it.
        let air = ((page.h - 600.0) * 0.12).clamp(0.0, 20.0);
        let cx = page.center().0;
        let clock_w = text.width(&model.clock, CLOCK_TEXT);

        // The clock, the search field and the shortcuts stand in the middle of the page together.
        // Short pages move them up, so the shortcuts don't run into the controls at the bottom.
        let controls = Rect::new(page.right() - 250.0, page.bottom() - 66.0, 230.0, 46.0);
        let shortcut_h = shortcuts::height(model, state);
        let (above, below) = (32.0 + air, 32.0 + air);
        let block = CLOCK_HEIGHT + above + SEARCH_HEIGHT + below + shortcut_h;
        let top = (page.center().1 - block / 2.0)
            .min(controls.y - 12.0 - block)
            .max(page.y + 12.0);
        // On whole device pixels, so the outline of the field is sharp.
        let sharp = |at: f32| (at * state.scale).round() / state.scale;
        let search_y = sharp(top + CLOCK_HEIGHT + above);
        let clock_y = search_y - above - CLOCK_HEIGHT;
        let clock = Rect::new(cx - clock_w / 2.0, clock_y, clock_w, CLOCK_HEIGHT);
        let search_w = (page.w - 48.0).min(SEARCH_WIDTH);
        let search = Rect::new(cx - search_w / 2.0, search_y, search_w, SEARCH_HEIGHT);
        self.add(
            Target::Search,
            search,
            Role::SearchInput,
            model.search_engine.search_placeholder(),
        );

        let shortcuts = self.place_shortcuts((search, search.bottom() + below), model, state, text);

        let motion = if state.motion_paused {
            "Play motion"
        } else {
            "Pause motion"
        };
        let motion_rect = controls.child(0.0, 0.0, 144.0, 46.0);
        self.add(Target::ToggleMotion, motion_rect, Role::Button, motion);
        let edit_rect = controls.child(144.0, 0.0, 86.0, 46.0);
        self.add(
            Target::EditStartPage,
            edit_rect,
            Role::Button,
            "Edit new tab page",
        );

        self.start = Some(StartPage {
            clock,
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

        let (x, y, w) = if anchor == Target::Address {
            (self.address.x, self.toolbar.bottom(), self.address.w)
        } else {
            let s = self.start.as_ref().map(|st| st.search).unwrap_or_default();
            (s.x, s.bottom() + 8.0, s.w)
        };
        // As many as fit above the bottom of the window, with the web search as the last one.
        let room = self.page.bottom() - y - 16.0 - 12.0;
        let most = (room / ROW_HEIGHT - 1.0).clamp(1.0, 5.0) as usize;

        let mut rows = Vec::new();
        let mut seen = Vec::new();
        let mut push_match = |icon: Icon,
                              title: String,
                              address: String,
                              source: &'static str,
                              action: RowAction| {
            if rows.len() >= most || seen.contains(&address) {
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
            let short = shown_address(tab).to_string();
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

        // Enter opens the first row, so what was typed comes first unless a suggestion completes it.
        let typed = SuggestionItem {
            rect: Rect::default(),
            icon: Icon::SearchSmall,
            title: format!("Search the web for “{query}”"),
            address: String::new(),
            source: "",
            selected: false,
            action: RowAction::Open(query.to_string()),
        };
        let place = if inline_completion.is_some() {
            rows.len()
        } else {
            0
        };
        rows.insert(place, typed);
        let selected_idx = state.selected_suggestion.min(rows.len() - 1);
        rows[selected_idx].selected = true;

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

    fn place_popover(
        &mut self,
        kind: PopoverKind,
        model: &UiModel,
        state: &UiState,
        text: &mut TextEngine,
    ) {
        let (width, height) = self.size;
        let below_toolbar = self.toolbar.bottom();
        let center_of = |scene: &Self, target| {
            scene
                .region(target)
                .map_or((width / 2.0, below_toolbar), |r| r.rect.center())
        };

        if kind == PopoverKind::PageDropdown {
            self.place_dropdown(model, state, text);
            return;
        }

        if let PopoverKind::Shortcut(editing) = kind {
            self.place_shortcut_form(editing, state, text);
            return;
        }

        // Ad blocker panel (special card layout with header & toggle switch).
        if kind == PopoverKind::Shield {
            let w = 364.0;
            let h = 244.0;
            let end = self
                .region(Target::Shield)
                .map_or(width, |r| r.rect.right());
            let x = (end - w).max(8.0);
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
                form: None,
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
            let end = self
                .region(Target::Downloads)
                .map_or(width, |r| r.rect.right());
            let x = (end - w).max(8.0);
            let rect = Rect::new(x, below_toolbar, w, h);
            let close = rect.child(w - 52.0, 8.0, 44.0, 44.0);
            let mut downloads = Vec::new();
            let mut view = PopoverView {
                kind,
                rect,
                origin: (center_of(self, Target::Downloads).0, rect.y),
                has_header: true,
                title: "Downloads".to_string(),
                subtitle: "",
                close: Some(close),
                entries: Vec::new(),
                rows: Vec::new(),
                downloads: Vec::new(),
                empty: "Files you save will show up here.",
                form: None,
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
            PopoverKind::Menu | PopoverKind::History | PopoverKind::SearchEngines => {
                self.region(Target::Menu).map(|r| r.rect)
            }
            PopoverKind::Downloads => self.region(Target::Downloads).map(|r| r.rect),
            PopoverKind::Folder(index) => self.region(Target::Folder(index)).map(|r| r.rect),
            PopoverKind::MoreBookmarks => self.region(Target::MoreBookmarks).map(|r| r.rect),
            PopoverKind::EditStartPage => self
                .start
                .as_ref()
                .map(|s| s.controls)
                .or_else(|| self.region(Target::EditStartPage).map(|r| r.rect)),
            PopoverKind::TabPicker => self.region(Target::AddTab).map(|r| r.rect),
            PopoverKind::Assistant => self.region(Target::AiMenu).map(|r| r.rect),
            PopoverKind::Shield => self.region(Target::Shield).map(|r| r.rect),
            PopoverKind::Context(_) => Some(state.menu_anchor),
            PopoverKind::PageDropdown | PopoverKind::Shortcut(_) => None,
        }
        .or_else(|| self.region(Target::Menu).map(|r| r.rect))
        .unwrap_or_default();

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
            self.bookmarks_bar.map_or(below_toolbar, |b| b.bottom())
        } else {
            let top = if kind == PopoverKind::Assistant {
                anchor_rect.bottom()
            } else {
                below_toolbar
            };
            top.min((height - h - 8.0).max(8.0))
        };

        let x = match kind {
            PopoverKind::Menu
            | PopoverKind::History
            | PopoverKind::SearchEngines
            | PopoverKind::MoreBookmarks => width - w - 12.0,
            PopoverKind::Folder(_) | PopoverKind::Assistant => anchor_rect.x,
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
        let (rect, origin) = if matches!(kind, PopoverKind::Context(_)) {
            self.beside(anchor_rect, w, h)
        } else {
            (rect, origin)
        };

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
            form: None,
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
                    self.set_last(row.enabled, checked);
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
            role: match view.kind {
                PopoverKind::Context(_) => Role::Menu,
                PopoverKind::PageDropdown => Role::ListBox,
                _ => Role::Dialog,
            },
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

/// Left edge, width, and style of the text in a field that starts with a label.
pub(crate) fn form_text(field: Rect) -> (f32, f32, TextStyle) {
    let x = field.x + connect::LABEL_WIDTH;
    (x, field.right() - 14.0 - x, READING_TEXT)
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
            enabled: true,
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
        // These four are laid out on their own.
        PopoverKind::Shield
        | PopoverKind::Downloads
        | PopoverKind::PageDropdown
        | PopoverKind::Shortcut(_) => PopoverSpec {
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
                    "Start page",
                    START_PAGE_KEYS.to_string(),
                    None,
                    None,
                    None,
                    RowAction::StartPage,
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
                    "Search engine",
                    model.search_engine.label().to_string(),
                    None,
                    None,
                    None,
                    RowAction::ShowSearchEngines,
                ),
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
        PopoverKind::SearchEngines => PopoverSpec {
            has_header: true,
            title: "Search engine".to_string(),
            subtitle: "",
            empty: "",
            width: 280.0,
            entries: SearchEngine::ALL
                .into_iter()
                .map(|engine| {
                    row(
                        engine.label(),
                        String::new(),
                        None,
                        Some(model.search_engine == engine),
                        None,
                        RowAction::SetSearchEngine(engine),
                    )
                })
                .collect(),
        },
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
        PopoverKind::Context(menu) => context::spec(menu, model, state),
        PopoverKind::Assistant => PopoverSpec {
            has_header: false,
            title: "Bolt’s model".to_string(),
            subtitle: "",
            empty: "",
            width: 300.0,
            entries: model_menu(model),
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
                subtitle: "Bolt sees only the tabs you check.",
                empty: "Open a page first, then share it here.",
                width: 352.0,
                entries,
            }
        }
    }
}

/// The models to choose from, when they fit, and what else can be done with the connection.
fn model_menu(model: &UiModel) -> Vec<PopoverEntry> {
    let Some(info) = &model.assistant else {
        return Vec::new();
    };
    let row = |label: &str, checkbox, action| {
        PopoverEntry::Row(Row {
            rect: Rect::default(),
            label: label.to_string(),
            detail: String::new(),
            icon: None,
            checkbox,
            switch: None,
            enabled: true,
            action,
        })
    };
    let mut names = vec![info.model.as_str()];
    if info.models.len() <= MAX_MODELS {
        names.extend(info.models.iter().map(String::as_str));
        names.sort_unstable();
        names.dedup();
    }
    let mut entries = vec![PopoverEntry::Section("Model".to_string())];
    entries.extend(names.into_iter().map(|name| {
        let used = Some(name == info.model);
        row(name, used, RowAction::UseModel(name.to_string()))
    }));
    entries.push(PopoverEntry::Separator);
    entries.push(row("Edit connection", None, RowAction::EditConnection));
    entries.push(row("Disconnect", None, RowAction::Disconnect));
    entries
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

/// The part of `rect` that shows in `page`, in window coordinates. A page says where its items are,
/// so `rect` can be anything.
fn on_page(rect: Rect, page: Rect) -> Option<Rect> {
    let is_sound = [
        rect.x, rect.y, rect.w, rect.h, page.x, page.y, page.w, page.h,
    ]
    .into_iter()
    .all(f32::is_finite);
    if !is_sound || rect.w <= 0.0 || rect.h <= 0.0 || page.w <= 0.0 || page.h <= 0.0 {
        return None;
    }
    let left = f64::from(rect.x).max(0.0);
    let top = f64::from(rect.y).max(0.0);
    let right = (f64::from(rect.x) + f64::from(rect.w)).min(f64::from(page.w));
    let bottom = (f64::from(rect.y) + f64::from(rect.h)).min(f64::from(page.h));
    (right > left && bottom > top).then(|| {
        page.child(
            left as f32,
            top as f32,
            (right - left) as f32,
            (bottom - top) as f32,
        )
    })
}

/// Solve the window's bands and the toolbar's flexible address field with Taffy.
///
/// At `scale` device pixels per logical pixel, all edges between bands are between two of them.
fn place_bands(width: f32, height: f32, scale: f32, bookmarks: bool, ai: bool) -> Scene {
    try_place_bands(width, height, scale, bookmarks, ai).unwrap_or_default()
}

fn try_place_bands(
    width: f32,
    height: f32,
    scale: f32,
    bookmarks: bool,
    ai: bool,
) -> Result<Scene, taffy::TaffyError> {
    let mut tree: TaffyTree<()> = TaffyTree::new();
    // It would round to logical pixels.
    tree.disable_rounding();
    let sharp = |length: f32| (length * scale).round() / scale;
    let field = sharp(bar(40.0));
    let band = |h: f32| Style {
        size: Size {
            width: percent(1.0),
            height: length(sharp(h)),
        },
        flex_shrink: 0.0,
        ..Style::default()
    };
    // Side groups give up space before the address field does, down to what their buttons need.
    let side = |min: f32| Style {
        flex_basis: length(sharp(bar(266.0))),
        flex_shrink: 1.0,
        min_size: Size {
            width: length(sharp(bar(min))),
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
            height: length(field),
        },
        margin: taffy::Rect {
            top: length(sharp(bar(8.0))),
            ..taffy::Rect::zero()
        },
        ..Style::default()
    })?;
    let right = tree.new_leaf(side(195.0))?;
    let toolbar = tree.new_with_children(
        Style {
            align_items: AlignItems::FLEX_START,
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
    use crate::model::{MAX_SHORTCUTS, NEW_TAB_URL, UiModel, default_shortcuts};
    use blitz_runtime::TabSnapshot;
    use blitz_runtime::blitz_core::{AddressState, TabState};

    fn model(tabs: u64) -> UiModel {
        UiModel {
            tabs: (1..=tabs)
                .map(|id| TabSnapshot {
                    id: TabId(id),
                    url: NEW_TAB_URL.to_string(),
                    address: AddressState::Confirmed,
                    title: "New tab".to_string(),
                    state: TabState::Background,
                    pinned: false,
                    can_go_back: false,
                    can_go_forward: false,
                })
                .collect(),
            active_tab: Some(TabId(1)),
            show_bookmarks_bar: true,
            shortcuts: default_shortcuts(),
            ..UiModel::default()
        }
    }

    fn build(w: f32, h: f32, model: &UiModel, state: &UiState) -> Scene {
        Scene::build(w, h, model, state, &mut TextEngine::new())
    }

    #[test]
    fn everything_in_a_row_of_the_top_bar_is_at_one_height() {
        let mut model = model(3);
        model.tabs[1].url = "https://example.com".to_string();
        model.active_tab = Some(TabId(2));
        for width in [MIN_WINDOW.0, 1024.0, 1440.0, 1920.0] {
            let scene = build(width, 900.0, &model, &UiState::default());
            let region = |target| scene.region(target).expect("button").rect;
            let row = scene.title_bar.center().1;
            let titles = [
                Target::NewTab,
                Target::Minimize,
                Target::Maximize,
                Target::CloseWindow,
            ];
            for target in titles {
                assert!((region(target).center().1 - row).abs() < 0.01, "{target:?}");
            }
            let row = scene.toolbar.center().1;
            assert!((scene.address.center().1 - row).abs() <= 0.5);
            assert!((scene.nav_pill.center().1 - row).abs() <= 0.5);
            for target in [
                Target::Back,
                Target::Forward,
                Target::Reload,
                Target::Star,
                Target::Shield,
                Target::Menu,
            ] {
                let button = region(target);
                assert!((button.center().1 - row).abs() <= 0.5, "{target:?}");
                assert!(button.w >= 39.0, "{target:?} is easy to hit");
            }
            // The address field leaves room to the buttons on both sides.
            assert!(scene.address.x > region(Target::Reload).right());
            assert!(scene.address.right() < region(Target::Shield).x);
            assert!(region(Target::Menu).right() <= width);
        }
    }

    #[test]
    fn matches_figma_positions_at_the_design_size() {
        // The bars are a smaller version of the design's. Edges go to the closest whole pixel.
        let near = |rect: Rect, x: f32, y: f32, w: f32, h: f32| {
            let off = [
                rect.x - bar(x),
                rect.y - bar(y),
                rect.w - bar(w),
                rect.h - bar(h),
            ];
            assert!(off.iter().all(|off| off.abs() < 1.0), "{rect:?}: {off:?}");
        };
        let mut state = UiState::default();
        let size = (bar(1440.0), 900.0);
        let scene = build(size.0, size.1, &model(6), &state);
        near(scene.nav_pill, 10.0, 57.0, 88.0, 38.0);
        near(scene.refresh_rect, 106.0, 57.0, 38.0, 38.0);
        near(scene.address, 266.0, 56.0, 908.0, 40.0);
        near(scene.tabs[0].rect, 10.0, 0.0, 197.0, 48.0);
        near(scene.tabs[1].rect, 211.0, 0.0, 197.0, 48.0);
        near(scene.tabs[5].rect, 1015.0, 0.0, 197.0, 48.0);
        near(scene.new_tab, 1222.0, 9.0, 30.0, 30.0);

        let scene = build(1440.0, 900.0, &model(6), &state);
        assert_eq!(scene.page, Rect::new(0.0, 127.0, 1440.0, 773.0));
        let start = scene.start.expect("start page");
        assert_eq!(start.search.x.to_bits(), 440.0_f32.to_bits());
        assert_eq!(start.controls, Rect::new(1190.0, 834.0, 230.0, 46.0));

        state.ai_open = true;
        let scene = build(1440.0, 900.0, &model(6), &state);
        assert_eq!(scene.page.w.to_bits(), 1060.0_f32.to_bits());
        let ai = scene.ai.expect("ai panel");
        assert!(!ai.overlay);
        assert_eq!(ai.rect, Rect::new(1060.0, 127.0, 380.0, 773.0));
    }

    #[test]
    fn the_start_page_is_in_the_middle() {
        // Tall pages: as much room above the clock as below the shortcuts.
        for (width, height) in [(1440.0, 900.0), (1536.0, 816.0), (1920.0, 1040.0)] {
            let scene = build(width, height, &model(2), &UiState::default());
            let (page, start) = (scene.page, scene.start.expect("start page"));
            let above = start.clock.y - page.y;
            let below = page.bottom() - start.shortcuts[0].rect.bottom();
            assert!((above - below).abs() <= 1.0, "{above} and {below}");
        }
        // The smallest window: nothing runs into anything else, or out of the page.
        let mut state = UiState::default();
        let mut full = model(2);
        while full.shortcuts.len() < MAX_SHORTCUTS {
            full.shortcuts.push(full.shortcuts[0].clone());
            let scene = build(MIN_WINDOW.0, MIN_WINDOW.1, &full, &state);
            let start = scene.start.expect("start page");
            assert!(start.clock.y >= scene.page.y + 12.0);
            let tiles = &start.shortcuts;
            let add = tiles.last().expect("a tile").target == Target::AddShortcut;
            assert_eq!(add, full.shortcuts.len() < MAX_SHORTCUTS);
            for (index, tile) in tiles.iter().enumerate() {
                assert!(tile.rect.bottom() < start.controls.y);
                let (cx, cy) = tile.rect.center();
                let over = |other: &ShortcutTile| other.rect.contains(cx, cy);
                assert!(!tiles[index + 1..].iter().any(over));
            }
        }
        // Suggestions end above the bottom of the window, however many match.
        state.search.set("e");
        state.search_active = true;
        for (width, height) in [MIN_WINDOW, (1440.0, 900.0)] {
            let scene = build(width, height, &model(8), &state);
            let list = scene.suggestions.expect("suggestions");
            assert!(list.rect.bottom() <= height, "{:?}", list.rect);
        }
    }

    #[test]
    fn the_edges_of_the_bars_are_sharp_at_every_scale() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            let state = UiState {
                scale,
                ..UiState::default()
            };
            let scene = build(1536.0, 816.0, &model(2), &state);
            let (address, page) = (scene.address, scene.page);
            for edge in [scene.toolbar.y, address.y, address.bottom(), page.y] {
                let pixels = edge * scale;
                assert!((pixels - pixels.round()).abs() < 0.01, "{edge} at {scale}");
            }
        }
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
    fn narrow_window_collapses_tabs_to_icons() {
        let scene = build(820.0, 600.0, &model(14), &UiState::default());
        assert!(scene.address.w > 340.0, "{:?}", scene.address);
        for tab in &scene.tabs {
            assert_eq!(tab.rect.w.to_bits(), TAB_MIN_WIDTH.to_bits());
            assert!(tab.crowded && tab.narrow && tab.title.is_empty());
            // The rest have scrolled out of reach.
            if tab.rect.right() > scene.new_tab.x {
                continue;
            }
            // The close button is where the icon is. Both sides of it select the tab.
            let hit = |x| scene.hit(x, tab.rect.y + 20.0).and_then(|r| r.target);
            let icon = tab.rect.x + tab.icon_x + bar(8.0);
            assert!((tab.close.center().0 - icon).abs() < 0.01);
            assert_eq!(hit(icon), Some(Target::CloseTab(tab.id)));
            assert_eq!(hit(tab.rect.x + 8.0), Some(Target::Tab(tab.id)));
            assert_eq!(hit(tab.rect.right() - 8.0), Some(Target::Tab(tab.id)));
        }
    }

    #[test]
    fn selecting_a_visible_tab_moves_nothing() {
        // Few tabs, shrunken tabs, and more tabs than fit.
        for count in [6, 14, 60] {
            let mut model = model(count);
            let mut state = UiState::default();
            model.active_tab = Some(TabId(count));
            let before = build(1000.0, 700.0, &model, &state);
            state.tab_scroll = before.tab_scroll;
            for id in count - 5..count {
                model.active_tab = Some(TabId(id));
                let after = build(1000.0, 700.0, &model, &state);
                assert_eq!(after.new_tab, before.new_tab);
                for (a, b) in after.tabs.iter().zip(&before.tabs) {
                    assert_eq!(a.rect, b.rect);
                }
            }
        }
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
            .filter(|r| r.rect.y >= scene.toolbar.y && r.rect.bottom() <= scene.toolbar.bottom())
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
    fn a_sleeping_tab_can_be_closed_where_its_moon_is() {
        let mut model = model(3);
        model.tabs[1].state = TabState::Hibernated;
        model.tabs[1].url = "https://example.com".to_string();
        let scene = build(1440.0, 900.0, &model, &UiState::default());
        let tab = &scene.tabs[1];
        assert!(tab.sleeping && !tab.narrow);
        let hit = scene.hit(tab.rect.right() - 20.0, tab.rect.y + 20.0);
        assert_eq!(hit.and_then(|r| r.target), Some(Target::CloseTab(tab.id)));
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
