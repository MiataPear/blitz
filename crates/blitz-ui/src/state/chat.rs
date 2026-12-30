//! Connecting a model and chatting with it.

use std::time::Instant;

use super::{AiNotice, AiStatus, Message, PopoverKind, STOPPED, Ui, UiCommand};
use crate::chat::{ChatCommand, ChatEvent, ConnectRequest, ConnectStatus};
use crate::field::Motion;
use crate::model::UiModel;
use crate::scene::Target;

impl Ui {
    /// Show news from the model.
    pub fn chat_event(&mut self, event: ChatEvent, now: Instant) {
        match event {
            ChatEvent::Connected => {
                self.state.connect = crate::chat::ConnectForm::default();
                if self.state.ai_open {
                    self.focus = Some(Target::Prompt);
                    self.focus_visible = false;
                    self.caret_since = now;
                }
            }
            ChatEvent::ConnectFailed(why) => {
                self.state.connect.status = ConnectStatus::Failed(why);
            }
            ChatEvent::Text(text) => {
                if self.state.ai_status == AiStatus::Writing
                    && let Some(reply) = self.state.conversation.last_mut()
                {
                    reply.text.push_str(&text);
                } else if self.state.ai_status == AiStatus::Waiting {
                    self.state.ai_status = AiStatus::Writing;
                    self.state.conversation.push(Message {
                        text,
                        ..Message::default()
                    });
                }
            }
            ChatEvent::Finished => {
                self.state.ai_status = AiStatus::Idle;
                if let Some(reply) = self.state.conversation.last_mut() {
                    reply.text.truncate(reply.text.trim_end().len());
                    reply.show_actions = !reply.from_user;
                }
            }
            ChatEvent::Failed {
                title,
                detail,
                needs_edit,
            } => {
                self.state.ai_status = AiStatus::Idle;
                self.state.ai_notices.push(AiNotice::Failed {
                    title,
                    detail,
                    needs_edit,
                });
            }
        }
    }

    pub(super) fn connect(&mut self, model: &UiModel) -> Vec<UiCommand> {
        let form = &mut self.state.connect;
        if form.is_checking() {
            return Vec::new();
        }
        form.status = ConnectStatus::Checking;
        let request = ConnectRequest {
            address: form.address.text().trim().to_string(),
            model: form.model.text().trim().to_string(),
            key: form.key.text().trim().to_string(),
            keep_key: form.editing && model.assistant.as_ref().is_some_and(|info| info.has_key),
        };
        if self.focus_visible {
            self.focus = Some(Target::ConnectCancel);
        }
        vec![UiCommand::Chat(ChatCommand::Connect(request))]
    }

    /// Stop checking, or leave the form if nothing is being checked.
    pub(super) fn cancel_connect(&mut self) -> Vec<UiCommand> {
        let form = &mut self.state.connect;
        if form.is_checking() {
            form.status = ConnectStatus::Idle;
            return vec![UiCommand::Chat(ChatCommand::CancelConnect)];
        }
        *form = crate::chat::ConnectForm::default();
        Vec::new()
    }

    /// Open the form with the current connection filled in. The key itself never comes back. The
    /// form hides what the agents do and ask, so they pause.
    pub(super) fn edit_connection(&mut self, model: &UiModel, now: Instant) -> Vec<UiCommand> {
        self.close_popover(now);
        self.fill_form(model);
        self.state.connect.editing = true;
        let first = if self.state.ai_notices.iter().any(|notice| {
            matches!(
                notice,
                AiNotice::Failed {
                    needs_edit: true,
                    ..
                }
            )
        }) {
            Target::ConnectKey
        } else {
            Target::ConnectModel
        };
        self.focus_on(first, false, model, now);
        self.state.pause_task().into_iter().collect()
    }

    fn fill_form(&mut self, model: &UiModel) {
        let form = &mut self.state.connect;
        *form = crate::chat::ConnectForm::default();
        if let Some(info) = &model.assistant {
            form.address.set(info.address.as_str());
            form.model.set(info.model.as_str());
            form.model.go(Motion::End, false);
        }
    }

    pub(super) fn disconnect(&mut self, model: &UiModel, now: Instant) -> Vec<UiCommand> {
        self.close_popover(now);
        let mut commands = Vec::from_iter(self.state.stop_task(STOPPED));
        self.clear_chat();
        self.state.shared_tabs.clear();
        self.fill_form(model);
        commands.push(UiCommand::Chat(ChatCommand::Disconnect));
        commands
    }

    pub(super) fn clear_chat(&mut self) {
        self.state.chats_open = false;
        self.state.conversation.clear();
        self.state.ai_notices.clear();
        self.state.tasks.clear();
        self.state.ai_scroll = None;
        self.state.composer_note = None;
        self.state.ai_status = AiStatus::Idle;
        self.copied_until = None;
    }

    /// Show a saved chat in place of the current one.
    pub fn open_chat(&mut self, messages: Vec<Message>) {
        self.clear_chat();
        self.state.had_task = true;
        self.state.conversation = messages;
    }

    pub(super) fn toggle_chats(&mut self) {
        self.state.chats_open = !self.state.chats_open;
        self.state.chats_scroll = 0.0;
    }

    pub(super) fn choose_chat(&mut self, index: usize, model: &UiModel) -> Vec<UiCommand> {
        self.state.chats_open = false;
        match model.chats.get(index) {
            Some(chat) if model.chat != Some(chat.id) => {
                // Nobody could see what the agents do from another chat.
                let mut commands = Vec::from_iter(self.state.stop_task(STOPPED));
                commands.push(UiCommand::Chat(ChatCommand::Open(chat.id)));
                commands
            }
            // Already there, perhaps with an answer still being written.
            _ => Vec::new(),
        }
    }

    /// Ask whether to delete a chat, or stop asking.
    pub(super) fn ask_to_delete(&mut self, index: usize, model: &UiModel) {
        let chat = model.chats.get(index).map(|chat| chat.id);
        let asking = self.state.deleting_chat == chat;
        self.state.deleting_chat = chat.filter(|_| !asking);
    }

    pub(super) fn delete_chat(&mut self, index: usize, model: &UiModel) -> Vec<UiCommand> {
        let Some(chat) = model.chats.get(index) else {
            return Vec::new();
        };
        let mut commands = Vec::new();
        if model.chat == Some(chat.id) {
            commands.extend(self.state.stop_task(STOPPED));
            self.clear_chat();
        }
        self.state.chats_open = model.chats.len() > 1;
        commands.push(UiCommand::Chat(ChatCommand::Delete(chat.id)));
        commands
    }

    /// Move between saved chats with the arrow keys. Returns `false` if none has focus.
    pub(super) fn move_in_chats(&mut self, down: bool, model: &UiModel, now: Instant) -> bool {
        let Some(Target::AiChat(index)) = self.focus else {
            return false;
        };
        let Some(ai) = &self.scene.ai else {
            return false;
        };
        let Some(list) = &ai.chats else {
            return false;
        };
        let last = list.offsets.len().saturating_sub(1);
        let to = if down {
            (index + 1).min(last)
        } else {
            index.saturating_sub(1)
        };
        self.state.chats_scroll = list.scroll_to(to, ai.scroll, ai.conversation.h);
        self.focus_on(Target::AiChat(to), true, model, now);
        true
    }

    pub(super) fn toggle_model_menu(&mut self, model: &UiModel, now: Instant) -> Vec<UiCommand> {
        self.toggle_popover(PopoverKind::Assistant, Target::AiMenu, now);
        let unknown = model
            .assistant
            .as_ref()
            .is_some_and(|i| i.models.is_empty());
        if unknown && self.state.open_popover() == Some(PopoverKind::Assistant) {
            return vec![UiCommand::Chat(ChatCommand::ListModels)];
        }
        Vec::new()
    }

    /// Ask for another answer to the last message.
    pub(super) fn retry_chat(&mut self) -> Vec<UiCommand> {
        let last = self.state.conversation.iter().rposition(|m| m.from_user);
        let busy = self.state.ai_status.is_answering() || self.state.active_task().is_some();
        let Some(last) = last.filter(|_| !busy) else {
            return Vec::new();
        };
        let answers = &self.state.conversation[last + 1..];
        if answers.iter().any(|answer| answer.is_final) {
            return Vec::new();
        }
        self.state.conversation.truncate(last + 1);
        self.start_waiting();
        vec![UiCommand::Chat(ChatCommand::Retry)]
    }

    pub(super) fn start_waiting(&mut self) {
        let old = |notice: &AiNotice| matches!(notice, AiNotice::Failed { .. });
        self.state.ai_notices.retain(|notice| !old(notice));
        self.state.ai_scroll = None;
        self.state.chats_open = false;
        self.state.ai_status = AiStatus::Waiting;
    }

    /// End a reply or a check because the panel is closing.
    pub(super) fn close_chat(&mut self) -> Vec<UiCommand> {
        let mut commands = Vec::new();
        self.state.chats_open = false;
        if matches!(self.state.ai_status, AiStatus::Waiting | AiStatus::Writing) {
            self.state.ai_status = AiStatus::Stopped;
            commands.push(UiCommand::Chat(ChatCommand::Stop));
        }
        let form = &mut self.state.connect;
        if form.is_checking() {
            commands.push(UiCommand::Chat(ChatCommand::CancelConnect));
        }
        // A key that was typed but not used should not wait around on screen.
        form.key.clear();
        form.status = ConnectStatus::Idle;
        form.editing = false;
        commands
    }
}
