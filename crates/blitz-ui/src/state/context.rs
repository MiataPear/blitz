//! Opening, closing and running right-click menus.

use std::time::Instant;

use blitz_runtime::BrowserCommand;
use blitz_runtime::blitz_core::TabId;

use super::{Key, Modifiers, PopoverKind, Ui, UiCommand};
use crate::geometry::Rect;
use crate::model::UiModel;
use crate::scene::{ContextMenu, FieldAction, Target};

/// Focus around a right-click menu.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct MenuFocus {
    /// Where focus was before the menu opened, and whether it was outlined.
    before: Option<Target>,
    outlined: bool,
    /// Opened from the keyboard, so the first row gets focus once laid out.
    take: bool,
}

impl Ui {
    /// The right-click menu that is open, if any.
    #[must_use]
    pub const fn context_menu(&self) -> Option<ContextMenu> {
        match self.state.popover {
            Some(PopoverKind::Context(menu)) => Some(menu),
            _ => None,
        }
    }

    /// Release the secondary button: open the menu for what is under the pointer.
    pub fn right_click(&mut self, model: &UiModel, now: Instant) {
        self.release(now);
        let (x, y) = self.pointer;
        let popover = self.scene.popover.as_ref();
        if popover.is_some_and(|popover| popover.rect.contains(x, y)) {
            return;
        }
        self.close_popover(now);
        let Some(menu) = self.scene.context_menu_at(x, y) else {
            return;
        };
        if let ContextMenu::Field(field) = menu {
            let already = self.focus == Some(field);
            self.focus_on(field, false, model, now);
            // Entering the address bar selects all of it, which is what the menu should act on.
            if already || field != Target::Address {
                let byte = self.byte_under_pointer(field);
                let selection = self.field(field).selection();
                if selection.is_empty() || !(selection.start..=selection.end).contains(&byte) {
                    self.field_mut(field).place(byte, false);
                }
            }
        }
        self.open_context_menu(menu, Rect::new(x, y, 0.0, 0.0), now);
    }

    /// Shift+F10 or the Menu key: open the focused control's menu, or close the open one.
    pub(super) fn context_menu_key(&mut self, now: Instant) {
        if self.context_menu().is_some() {
            self.close_popover(now);
            return;
        }
        if self.state.popover.is_some() {
            return;
        }
        let page = self.scene.page;
        let (menu, anchor) = match self.focus {
            Some(target) => (
                ContextMenu::for_target(target),
                self.scene.region(target).map(|region| region.rect),
            ),
            None => (
                self.scene.context_menu_at(page.x + 1.0, page.y + 1.0),
                Some(Rect::new(page.x + 24.0, page.y + 24.0, 0.0, 0.0)),
            ),
        };
        if let (Some(menu), Some(anchor)) = (menu, anchor) {
            self.open_context_menu(menu, anchor, now);
            self.menu_focus.take = true;
        }
    }

    fn open_context_menu(&mut self, menu: ContextMenu, anchor: Rect, now: Instant) {
        self.open_popover(PopoverKind::Context(menu), now);
        self.popover_trigger = None;
        self.state.menu_anchor = anchor;
        self.menu_focus = MenuFocus {
            before: self.focus,
            outlined: self.focus_visible,
            take: false,
        };
    }

    /// Give focus back to where it was before the right-click menu took it.
    pub(super) fn leave_context_menu(&mut self) {
        if self.context_menu().is_some() && matches!(self.focus, Some(Target::Row(_)) | None) {
            self.refocus(self.menu_focus.before, self.menu_focus.outlined);
        }
        self.menu_focus.take = false;
    }

    /// Move focus without reloading a field's text, which would lose an edit.
    fn refocus(&mut self, focus: Option<Target>, visible: bool) {
        self.focus = focus;
        self.focus_visible = visible;
        self.state.address_active = focus == Some(Target::Address);
        self.state.search_active = focus == Some(Target::Search);
    }

    pub(super) fn close_context_menu(&mut self, now: Instant) -> bool {
        let open = self.context_menu().is_some();
        if open {
            self.close_popover(now);
        }
        open
    }

    /// The first row takes focus in a menu opened from the keyboard.
    pub(super) fn focus_first_row(&mut self) {
        if std::mem::take(&mut self.menu_focus.take) {
            let rows = self.scene.popover.as_ref().map(|popover| &popover.rows);
            let first = rows.and_then(|rows| rows.iter().position(|row| row.enabled));
            self.refocus(first.map(Target::Row), true);
        }
    }

    /// The field being edited, also while its right-click menu has the focus.
    #[must_use]
    pub(crate) fn editing(&self) -> Option<Target> {
        match self.context_menu() {
            Some(ContextMenu::Field(field)) => Some(field),
            _ => self.focused_field(),
        }
    }

    pub(super) fn edit_from_menu(
        &mut self,
        field: Target,
        action: FieldAction,
        model: &UiModel,
        now: Instant,
    ) -> Vec<UiCommand> {
        self.refocus(Some(field), false);
        let shortcut = Modifiers {
            primary: true,
            ..Modifiers::default()
        };
        let key = match action {
            FieldAction::Cut => 'x',
            FieldAction::Copy => 'c',
            FieldAction::SelectAll => 'a',
            FieldAction::Paste => return vec![UiCommand::Paste { go: false }],
            FieldAction::PasteAndGo => return vec![UiCommand::Paste { go: true }],
        };
        let commands = self.edit(field, Key::Char(key), shortcut, model, now);
        commands.unwrap_or_default()
    }

    /// Replace the focused field with clipboard text and go there.
    pub fn paste_and_go(&mut self, text: &str, model: &UiModel, now: Instant) -> Vec<UiCommand> {
        let Some(field) = self.focused_field() else {
            return Vec::new();
        };
        self.field_mut(field).select_all();
        self.text_input(text, model, now);
        let input = self.field(field).text().trim().to_string();
        if input.is_empty() {
            return Vec::new();
        }
        self.navigate(input, model)
    }

    /// Share a tab with Bolt and show the panel, or stop sharing it. Nothing is sent.
    pub(super) fn share_with_bolt(
        &mut self,
        id: TabId,
        model: &UiModel,
        now: Instant,
    ) -> Vec<UiCommand> {
        let mut commands = Vec::new();
        if !self.state.shared_tabs.contains(&id) {
            if !self.state.ai_open {
                commands = self.set_ai_open(true, now);
            }
            self.state.chats_open = false;
        }
        self.toggle_shared_tab(id, model, now);
        commands
    }

    pub(super) fn run_all(
        &mut self,
        commands: Vec<BrowserCommand>,
        now: Instant,
    ) -> Vec<UiCommand> {
        let leaves = |command: &BrowserCommand| {
            matches!(
                command,
                BrowserCommand::ActivateTab(_) | BrowserCommand::OpenTab { activate: true, .. }
            )
        };
        if commands.iter().any(leaves) {
            self.leave_page(now);
        }
        commands.into_iter().map(UiCommand::Browser).collect()
    }
}
