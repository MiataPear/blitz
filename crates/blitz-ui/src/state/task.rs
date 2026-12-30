//! The task that Bolt's agents work on: how it starts, pauses and ends, and the card with their
//! question.

use std::time::Instant;

use super::{AiStatus, Key, Message, Ui, UiCommand, UiState};
use crate::agent::{AgentCommand, Approval, Task, TaskStatus};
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
    pub fn start_task(&mut self, now: Instant) {
        if self.state.active_task().is_some() {
            return;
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
        self.sync_cursors(now);
    }

    /// Take the question away without an answer, if there is one. For whenever the agents no longer
    /// ask, such as when the page took back what they asked about.
    pub fn clear_approval(&mut self) {
        if let Some(task) = self.state.active_task_mut() {
            task.clear_approval();
        }
    }

    /// Take up the question that waits, before a frame is laid out.
    pub(super) fn sync_card(&mut self, window: f32) {
        let task = self.state.tasks.last();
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

    fn scroll_card(&mut self, by: f32) -> bool {
        let view = self.scene.ai.as_ref().and_then(|ai| ai.approval.as_ref());
        let (Some(card), Some(view)) = (&mut self.state.card, view) else {
            return false;
        };
        if card.approval.id != view.id {
            return false;
        }
        let to = (view.scroll + by).clamp(0.0, view.max_scroll);
        card.scroll = to;
        (to - view.scroll).abs() >= 0.5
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
        let on_card = matches!(
            self.focus,
            Some(Target::AiApprove(_) | Target::AiDecline(_))
        );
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
