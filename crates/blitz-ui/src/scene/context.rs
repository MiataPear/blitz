//! Right-click menus: what each one offers, and where it opens.

use blitz_runtime::BrowserCommand;
use blitz_runtime::blitz_core::TabId;

use super::{PopoverEntry, PopoverSpec, Row, RowAction, Scene, Target};
use crate::geometry::Rect;
use crate::model::{
    BOOKMARKS_BAR_FOLDER, MAX_SHORTCUTS, NEW_TAB_URL, UiModel, is_doubtful, tab_title,
};
use crate::state::UiState;

const WIDTH: f32 = 260.0;
/// Space kept between a menu and the edge of the window.
const MARGIN: f32 = 8.0;

/// What a right-click menu is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextMenu {
    Tab(TabId),
    /// A bookmark on the bar, by its place there.
    Bookmark(usize),
    Shortcut(usize),
    /// A text field.
    Field(Target),
    /// The page being shown.
    Page,
    /// The empty area of the new tab page.
    StartPage,
}

/// Editing commands in a text field's menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldAction {
    Cut,
    Copy,
    Paste,
    PasteAndGo,
    SelectAll,
}

impl ContextMenu {
    /// The menu for a control, if it has one.
    #[must_use]
    pub const fn for_target(target: Target) -> Option<Self> {
        match target {
            Target::Tab(id) | Target::CloseTab(id) => Some(Self::Tab(id)),
            Target::Bookmark(index) => Some(Self::Bookmark(index)),
            Target::Shortcut(index) => Some(Self::Shortcut(index)),
            _ if target.is_field() => Some(Self::Field(target)),
            _ => None,
        }
    }

    /// Whether what the menu is about still exists.
    #[must_use]
    pub fn applies(self, model: &UiModel) -> bool {
        match self {
            Self::Tab(id) => model.tab(id).is_some(),
            Self::Bookmark(index) => model.bar_bookmarks().nth(index).is_some(),
            Self::Page => !model.on_new_tab_page(),
            Self::Shortcut(index) => model.on_new_tab_page() && index < model.shortcuts.len(),
            Self::StartPage => model.on_new_tab_page(),
            Self::Field(_) => true,
        }
    }
}

impl Scene {
    /// The right-click menu for a point, if there is one.
    #[must_use]
    pub fn context_menu_at(&self, x: f32, y: f32) -> Option<ContextMenu> {
        let page = match self.hit(x, y) {
            Some(region) if !region.enabled => return None,
            Some(region) => match region.target {
                // These sit on the page, and have no menu of their own.
                Some(Target::RetryPage | Target::ToggleMotion | Target::EditStartPage) => true,
                Some(target) => return ContextMenu::for_target(target),
                None => return None,
            },
            None => self.visible_page().contains(x, y),
        };
        page.then_some(if self.start.is_some() {
            ContextMenu::StartPage
        } else {
            ContextMenu::Page
        })
    }

    /// Where a `w` x `h` menu goes, and the corner it grows from: below and to the right of
    /// what it belongs to, or on the other side where it would not fit.
    pub(super) fn beside(&self, anchor: Rect, w: f32, h: f32) -> (Rect, (f32, f32)) {
        let (width, height) = self.size;
        let left = anchor.x + w > width - MARGIN;
        let up = anchor.bottom() + h > height - MARGIN;
        let x = if left { anchor.right() - w } else { anchor.x };
        let y = if up { anchor.y - h } else { anchor.bottom() };
        let rect = Rect::new(
            x.clamp(MARGIN, (width - w - MARGIN).max(MARGIN)),
            y.clamp(MARGIN, (height - h - MARGIN).max(MARGIN)),
            w,
            h,
        );
        let origin = (
            if left { rect.right() } else { rect.x },
            if up { rect.bottom() } else { rect.y },
        );
        (rect, origin)
    }
}

pub(super) fn spec(menu: ContextMenu, model: &UiModel, state: &UiState) -> PopoverSpec {
    let (title, entries) = match menu {
        ContextMenu::Tab(id) => ("Tab menu", tab_menu(id, model, state)),
        ContextMenu::Bookmark(index) => {
            let bookmark = model.bar_bookmarks().nth(index);
            let entries = bookmark.map(|bookmark| {
                let mut entries = link_menu(&bookmark.url);
                entries.push(PopoverEntry::Separator);
                entries.push(run(
                    "Remove bookmark",
                    true,
                    vec![BrowserCommand::ToggleBookmark {
                        url: bookmark.url.clone(),
                        title: bookmark.title.clone(),
                        folder: bookmark.folder.clone(),
                    }],
                ));
                entries
            });
            ("Bookmark menu", entries.unwrap_or_default())
        }
        ContextMenu::Shortcut(index) => {
            let shortcut = model.shortcuts.get(index);
            let entries = shortcut.map(|shortcut| {
                let mut entries = link_menu(&shortcut.url);
                entries.extend([
                    PopoverEntry::Separator,
                    row("Edit shortcut", true, RowAction::EditShortcut(Some(index))),
                    row("Remove shortcut", true, RowAction::RemoveShortcut(index)),
                ]);
                entries
            });
            ("Shortcut menu", entries.unwrap_or_default())
        }
        ContextMenu::Field(target) => ("Text menu", field_menu(target, model, state)),
        ContextMenu::Page => ("Page menu", page_menu(model, state)),
        ContextMenu::StartPage => {
            let motion = if state.motion_paused {
                "Play motion"
            } else {
                "Pause motion"
            };
            let moves = state.wallpaper && !state.reduced_motion;
            let mut bar = row("Bookmarks bar", true, RowAction::ToggleBookmarksBar);
            if let PopoverEntry::Row(bar) = &mut bar {
                bar.switch = Some(model.show_bookmarks_bar);
            }
            let room = model.shortcuts.len() < MAX_SHORTCUTS;
            let entries = vec![
                row("Add shortcut", room, RowAction::EditShortcut(None)),
                row("Edit new tab page", true, RowAction::EditStartPage),
                row(motion, moves, RowAction::ToggleMotion),
                PopoverEntry::Separator,
                bar,
            ];
            ("New tab page menu", entries)
        }
    };
    PopoverSpec {
        has_header: false,
        title: title.to_string(),
        subtitle: "",
        empty: "",
        width: WIDTH,
        entries,
    }
}

fn row(label: &str, enabled: bool, action: RowAction) -> PopoverEntry {
    PopoverEntry::Row(Row {
        rect: Rect::default(),
        label: label.to_string(),
        detail: String::new(),
        icon: None,
        checkbox: None,
        switch: None,
        enabled,
        action,
    })
}

fn run(label: &str, enabled: bool, commands: Vec<BrowserCommand>) -> PopoverEntry {
    row(label, enabled, RowAction::Run(commands))
}

fn open(url: &str, title: Option<&str>, activate: bool) -> BrowserCommand {
    BrowserCommand::OpenTab {
        url: url.to_string(),
        title: title.map(str::to_string),
        activate,
    }
}

fn link_menu(url: &str) -> Vec<PopoverEntry> {
    vec![
        row("Open", true, RowAction::Open(url.to_string())),
        run("Open in new tab", true, vec![open(url, None, false)]),
        row("Copy address", true, RowAction::Copy(url.to_string())),
    ]
}

/// Offered only when Bolt could read the tab.
fn share_row(id: TabId, model: &UiModel, state: &UiState) -> Option<PopoverEntry> {
    let readable = model.tab(id).is_some_and(|tab| tab.url != NEW_TAB_URL);
    let label = if state.shared_tabs.contains(&id) {
        "Stop sharing with Bolt"
    } else {
        "Share with Bolt"
    };
    (model.ai_connected && readable).then(|| row(label, true, RowAction::ShareWithBolt(id)))
}

fn tab_menu(id: TabId, model: &UiModel, state: &UiState) -> Vec<PopoverEntry> {
    let Some(at) = model.tabs.iter().position(|tab| tab.id == id) else {
        return Vec::new();
    };
    let tab = &model.tabs[at];
    let close = |label: &str, ids: Vec<TabId>| {
        let mut commands = Vec::new();
        // Show the tab that stays first, so closing does not pass through the others.
        if model.active_tab.is_some_and(|active| ids.contains(&active)) {
            commands.push(BrowserCommand::ActivateTab(id));
        }
        let enabled = !ids.is_empty();
        commands.extend(ids.into_iter().map(BrowserCommand::CloseTab));
        run(label, enabled, commands)
    };
    let ids = |tabs: &[blitz_runtime::TabSnapshot]| -> Vec<TabId> {
        tabs.iter().map(|tab| tab.id).collect()
    };
    let right = ids(&model.tabs[at + 1..]);
    let mut others = ids(&model.tabs[..at]);
    others.extend(&right);

    let mut entries = vec![
        run("Reload", true, vec![BrowserCommand::Reload(id)]),
        run(
            "Duplicate",
            !is_doubtful(tab),
            vec![open(&tab.url, Some(tab_title(tab)), true)],
        ),
    ];
    entries.extend(share_row(id, model, state));
    entries.extend([
        PopoverEntry::Separator,
        run("Close tab", true, vec![BrowserCommand::CloseTab(id)]),
        close("Close other tabs", others),
        close("Close tabs to the right", right),
    ]);
    entries
}

fn page_menu(model: &UiModel, state: &UiState) -> Vec<PopoverEntry> {
    let Some(tab) = model.active() else {
        return Vec::new();
    };
    let certain = !is_doubtful(tab);
    let bookmark = if certain && model.is_bookmarked(&tab.url) {
        "Remove bookmark"
    } else {
        "Bookmark this page"
    };
    let mut entries = vec![
        run(
            "Back",
            tab.can_go_back,
            vec![BrowserCommand::GoBack(tab.id)],
        ),
        run(
            "Forward",
            tab.can_go_forward,
            vec![BrowserCommand::GoForward(tab.id)],
        ),
        run("Reload", true, vec![BrowserCommand::Reload(tab.id)]),
        PopoverEntry::Separator,
        run(
            bookmark,
            certain,
            vec![BrowserCommand::ToggleBookmark {
                url: tab.url.clone(),
                title: tab_title(tab).to_string(),
                folder: BOOKMARKS_BAR_FOLDER.to_string(),
            }],
        ),
        row("Copy address", certain, RowAction::Copy(tab.url.clone())),
    ];
    entries.extend(share_row(tab.id, model, state));
    entries
}

fn field_menu(target: Target, model: &UiModel, state: &UiState) -> Vec<PopoverEntry> {
    let field = state.field(target);
    let edit = |label, enabled, action| row(label, enabled, RowAction::Edit(target, action));
    let selected = !field.selection().is_empty();
    let paste = state.can_paste && (target != Target::Prompt || model.ai_connected);
    let mut entries = Vec::new();
    // Keys can be replaced, but not copied back out.
    if target != Target::ConnectKey {
        entries.push(edit("Cut", selected, FieldAction::Cut));
        entries.push(edit("Copy", selected, FieldAction::Copy));
    }
    entries.push(edit("Paste", paste, FieldAction::Paste));
    if matches!(target, Target::Address | Target::Search) {
        entries.push(edit("Paste and go", paste, FieldAction::PasteAndGo));
    }
    entries.push(PopoverEntry::Separator);
    let any = !field.text().is_empty();
    entries.push(edit("Select all", any, FieldAction::SelectAll));
    entries
}
