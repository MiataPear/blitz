//! The task that Bolt's agents work on: how it starts, pauses and ends, and the card with their
//! question.

use std::time::Instant;

use super::{AiStatus, Key, Message, Ui, UiCommand, UiState};
use crate::agent::{AgentCommand, Approval, Task, TaskStatus};
use crate::model::UiModel;
use crate::scene::{BODY_TEXT, READING_LINE, READING_TEXT, Target, approval_text_width};

/// The question on screen, with its text broken into lines. Layout happens far more often than a
/// new question, and a page decides how long this is.
#[derive(Debug, Clone)]
pub(crate) struct Card {
    pub(crate) approval: Approval,
    /// The width that the lines are for.
    width: f32,
    pub(crate) title: Vec<String>,
    pub(crate) detail: Vec<String>,
    pub(crate) scroll: f32,
}

impl UiState {
    /// Pause the active task, unless it is paused already.
    pub(super) fn pause_task(&mut self) -> Option<UiCommand> {
        let task = self.active_task_mut()?;
        if task.status() == TaskStatus::Paused {
            return None;
        }
        task.set_paused(true);
        Some(UiCommand::Agent(AgentCommand::Pause))
    }

    /// End the active task, saying `why`.
    pub(super) fn stop_task(&mut self, why: &str) -> Option<UiCommand> {
        self.active_task_mut()?.finish(why);
        Some(UiCommand::Agent(AgentCommand::Stop))
    }
}

impl Ui {
    /// The chat's latest message became a task. It is already in the conversation, so nothing is
    /// added there. Messages steer the task until it ends.
    ///
    /// Agents never work unseen: the task starts paused if the panel is closed or shows the
    /// connection. The commands returned say so to whoever runs them.
    #[must_use]
    pub fn start_task(&mut self, now: Instant) -> Vec<UiCommand> {
        if self.state.active_task().is_some() {
            return Vec::new();
        }
        // The model may use its tools without saying a word.
        let is_blank = |message: &Message| {
            !message.from_user && message.quote.is_none() && message.text.trim().is_empty()
        };
        self.state.conversation.pop_if(|last| is_blank(last));
        self.state.ai_status = AiStatus::Idle;
        self.state.ai_scroll = None;
        self.state.had_task = true;
        let after = self.state.conversation.len();
        self.state.tasks.push(Task::new(after));
        let is_hidden = !self.state.ai_open || self.state.connect.editing;
        let command = is_hidden.then(|| self.state.pause_task()).flatten();
        self.sync_cursors(now);
        command.into_iter().collect()
    }

    /// Bolt is about to say something more, after a task or a tool. It gets a message of its own.
    pub fn await_reply(&mut self) {
        if self.state.active_task().is_none() {
            self.start_waiting();
        }
    }

    /// Share a tab with Bolt’s agents, if it isn’t shared already. Used for tabs Bolt opens or
    /// that open from its guarded clicks.
    pub fn share_tab(&mut self, tab: blitz_runtime::blitz_core::TabId) {
        if !self.state.shared_tabs.contains(&tab) {
            self.state.shared_tabs.push(tab);
        }
    }

    /// Take the question away without an answer, if there is one. For whenever the agents no longer
    /// ask, such as when the page took back what they asked about.
    pub fn clear_approval(&mut self) {
        if let Some(task) = self.state.active_task_mut() {
            task.clear_approval();
        }
    }

    /// Take up the question that waits, before a frame is laid out. There is none where it can't be
    /// seen.
    pub(super) fn sync_card(&mut self, window: f32, model: &UiModel) {
        let is_shown = self.state.ai_open && !self.state.connect.is_shown(model);
        let task = self.state.tasks.last().filter(|_| is_shown);
        let Some(approval) = task.and_then(Task::approval) else {
            self.state.card = None;
            return;
        };
        let width = approval_text_width(window);
        let old = self.state.card.as_ref();
        let is_same = old.is_some_and(|card| card.approval == *approval);
        if is_same && old.is_some_and(|card| card.width.to_bits() == width.to_bits()) {
            return;
        }
        let scroll = old.filter(|_| is_same).map_or(0.0, |card| card.scroll);
        let mut lines = |text: &str, style| -> Vec<String> {
            if text.is_empty() {
                return Vec::new();
            }
            let lines = self.text.wrap(text, style, width).into_iter();
            lines
                .map(|line| text[line].trim_end().to_string())
                .collect()
        };
        self.state.card = Some(Card {
            title: lines(&approval.title, BODY_TEXT),
            detail: lines(&approval.detail, READING_TEXT),
            approval: approval.clone(),
            width,
            scroll,
        });
    }

    /// Whether to ignore a key press because the key has been down since before: it answered a
    /// question already, or it would answer one that it wasn't pressed for. Ask before the press goes
    /// anywhere, the page included.
    pub fn key_is_spent(&mut self, key: Key, repeat: bool) -> bool {
        if !repeat {
            self.answered_with = None;
            return false;
        }
        let answers = matches!(key, Key::Enter | Key::Space);
        self.answered_with == Some(key) || answers && self.focus.is_some_and(Target::is_answer)
    }

    /// A key came up. Returns whether to keep that from the page, which never saw it go down.
    pub fn key_released(&mut self, key: Key) -> bool {
        self.answered_with.take_if(|with| *with == key).is_some()
    }

    /// Enter or Space on one of the answers. Neither counts behind a menu.
    pub(super) fn answer_by_key(
        &mut self,
        key: Key,
        target: Target,
        model: &UiModel,
        now: Instant,
    ) -> Vec<UiCommand> {
        if self.state.popover.is_some() {
            return Vec::new();
        }
        let commands = self.activate(target, model, now);
        if !commands.is_empty() {
            self.answered_with = Some(key);
        }
        commands
    }

    /// Move the focus off a control that is gone. If that was an answer, the keyboard stays in the
    /// panel: what follows was meant for the question, and the page must not get it.
    pub(super) fn leave_gone_focus(&mut self) {
        let Some(gone) = self.focus.filter(|t| self.scene.region(*t).is_none()) else {
            return;
        };
        let panel = self.scene.region(Target::AiPanel);
        self.focus = panel.filter(|_| gone.is_answer()).map(|_| Target::AiPanel);
        self.state.address_active = false;
        self.state.search_active = false;
    }

    /// Whether typing goes to a web page on screen: nothing of Blitz's own has the keyboard.
    #[must_use]
    pub fn leaves_keyboard_to_page(&self) -> bool {
        self.focus.is_none() && self.state.popover.is_none() && self.scene.dialog.is_none()
    }

    fn scroll_card(&mut self, by: f32) -> bool {
        let view = self.scene.ai.as_ref().and_then(|ai| ai.approval.as_ref());
        let (Some(card), Some(view)) = (&mut self.state.card, view) else {
            return false;
        };
        // Smaller steps than a line add up here.
        let from = card.scroll.clamp(0.0, view.max_scroll);
        card.scroll = (from + by).clamp(0.0, view.max_scroll);
        (card.scroll - from).abs() > 0.01
    }

    /// Scroll the card if the pointer is over it. `None` if it is not.
    pub(super) fn scroll_card_under_pointer(&mut self, by: f32) -> Option<bool> {
        let (x, y) = self.pointer;
        let view = self.scene.ai.as_ref()?.approval.as_ref()?;
        view.rect.contains(x, y).then(|| self.scroll_card(by))
    }

    /// Keys that scroll the card while one of its buttons has the focus. Returns whether this was
    /// one.
    pub(super) fn card_key(&mut self, key: Key) -> bool {
        let on_card = self.focus.is_some_and(Target::is_answer);
        if !on_card || self.state.popover.is_some() {
            return false;
        }
        let view = self.scene.ai.as_ref().and_then(|ai| ai.approval.as_ref());
        let page = view.map_or(0.0, |view| (view.text.h * 0.85).max(READING_LINE));
        let by = match key {
            Key::Up => -READING_LINE,
            Key::Down => READING_LINE,
            Key::PageUp => -page,
            Key::PageDown => page,
            _ => return false,
        };
        self.scroll_card(by);
        true
    }
}
