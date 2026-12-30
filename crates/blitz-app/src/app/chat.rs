//! Carries messages between Bolt's panel and the model it is connected to.

use blitz_assistant::{Assistant, Details, Event, News, Problem, Secret, SharedTab};
use blitz_runtime::blitz_core::TabId;
use blitz_ui::{ChatCommand, ChatEvent, Message, ModelInfo, UiModel};

use super::agents::Bolt;

const KEY_NOT_SAVED: &str = "Your key couldn’t be saved on this PC. \
     Bolt works until you close Blitz, then you’ll need to enter it again.";
const KEY_NOT_DELETED: &str = "Your old key couldn’t be deleted from this PC. \
     Look for “Blitz browser” in your system’s saved passwords to remove it.";
const CHAT_NOT_SAVED: &str = "This chat couldn’t be saved. It is gone once you leave it.";
const CHAT_NOT_OPENED: &str = "That chat couldn’t be opened.";
const MODEL_CHANGED: &str = "This task stopped, because the model was changed.";
/// True whether or not it then connects.
const CONNECTING: &str = "This task stopped, because you pressed Connect.";
const CHAT_NOT_DELETED: &str = "That chat couldn’t be deleted. Try again.";

impl Bolt<'_> {
    /// Go back to the model people connected earlier.
    pub(super) fn resume_chat(&mut self) {
        self.assistant.offer(vec![blitz_agent::start_task()]);
        if let Some(details) = self.backend.assistant()
            && self.assistant.resume(&details)
        {
            show_connection(&mut self.backend.model, details, Vec::new());
            self.show_pages_ready();
        }
    }

    /// Whether the model can use pages, as far as is known.
    fn show_pages_ready(&mut self) {
        let model = &mut self.backend.model;
        model.pages_ready = model.ai_connected && self.assistant.uses_tools();
    }

    pub(super) fn chat_command(&mut self, command: ChatCommand) {
        // A task belongs to its message and its model, so it ends before either changes.
        match &command {
            ChatCommand::Connect(_) => self.stop_task(CONNECTING),
            ChatCommand::UseModel(_) => self.stop_task(MODEL_CHANGED),
            ChatCommand::Ask { .. } | ChatCommand::Retry | ChatCommand::Stop => self.stop_task(""),
            ChatCommand::Delete(id) if self.backend.model.chat == Some(*id) => self.stop_task(""),
            // Putting the chat away does it, and the others change nothing about it.
            _ => {}
        }
        let bolt = &mut *self.assistant;
        match command {
            ChatCommand::Connect(form) => {
                let key = Secret::new(&form.key);
                bolt.connect(&form.address, &form.model, key, form.keep_key);
            }
            ChatCommand::CancelConnect => bolt.cancel_connect(),
            ChatCommand::Disconnect => {
                self.put_chat_away();
                self.assistant.disconnect();
                self.backend.model.ai_connected = false;
                self.backend.model.assistant = None;
                self.show_pages_ready();
                self.backend.save_assistant(None);
            }
            ChatCommand::ListModels => bolt.list_models(),
            ChatCommand::UseModel(name) => {
                bolt.use_model(&name);
                if let Some(info) = &mut self.backend.model.assistant {
                    info.model = name;
                }
                let details = bolt.details();
                self.backend.save_assistant(details);
                self.show_pages_ready();
            }
            ChatCommand::Ask { text, tabs } => {
                self.runner.message_sent(&text);
                bolt.ask(&text, &shared_tabs(&self.backend.model, &tabs));
                // Saved before the answer, so a crash doesn't lose the question.
                self.save_chat(true);
            }
            ChatCommand::Retry => {
                self.runner.answer_wanted_again();
                // Not saved before there is another answer: what a task did would be missing.
                bolt.retry();
            }
            ChatCommand::Stop => {
                bolt.stop();
                self.save_chat(false);
            }
            ChatCommand::New => self.put_chat_away(),
            ChatCommand::Open(id) => self.open_chat(id),
            ChatCommand::Delete(id) => {
                if self.backend.model.chat == Some(id) {
                    self.assistant.clear();
                    self.runner.chat_changed();
                }
                if !self.backend.delete_chat(id) {
                    self.ui.show_note(CHAT_NOT_DELETED.to_string());
                }
            }
        }
    }

    /// Save the chat as it is now. `sent` moves it to the top of the list.
    pub(super) fn save_chat(&mut self, sent: bool) {
        if !self.backend.save_chat(self.assistant.turns(), sent) {
            self.ui.show_note(CHAT_NOT_SAVED.to_string());
        }
    }

    /// End any answer still being written, keep what arrived, and leave the chat.
    pub(super) fn put_chat_away(&mut self) {
        self.stop_task("");
        self.assistant.stop();
        self.save_chat(false);
        self.assistant.clear();
        self.runner.chat_changed();
        self.backend.model.chat = None;
    }

    fn open_chat(&mut self, id: i64) {
        self.put_chat_away();
        let Some(turns) = self.backend.open_chat(id) else {
            self.ui.open_chat(Vec::new());
            self.ui.show_note(CHAT_NOT_OPENED.to_string());
            return;
        };
        let messages = turns.iter().map(|turn| Message {
            from_user: turn.from_user,
            text: turn.text.trim_end().to_string(),
            show_actions: !turn.from_user,
            is_final: turn.has_record,
            ..Message::default()
        });
        self.ui.open_chat(messages.collect());
        self.assistant.open(turns);
    }

    /// Take in news from the model. The screen catches up once, after everything that is waiting.
    pub(super) fn chat_news(&mut self, news: News) {
        let Some(event) = self.assistant.receive(news) else {
            return;
        };
        let event = match event {
            Event::Connected { details, models } => {
                self.backend.save_assistant(Some(details.clone()));
                show_connection(&mut self.backend.model, details, models);
                self.show_pages_ready();
                ChatEvent::Connected
            }
            Event::ConnectFailed(problem) => ChatEvent::ConnectFailed(in_full(&problem)),
            Event::Models(models) => {
                if let Some(info) = &mut self.backend.model.assistant {
                    info.models = models;
                }
                *self.stale = true;
                return;
            }
            Event::Text(text) => ChatEvent::Text(text),
            Event::Finished => {
                self.save_chat(true);
                if let Some(id) = self.backend.unnamed_chat() {
                    self.assistant.name_chat(id);
                }
                ChatEvent::Finished
            }
            Event::Named { chat, name } => {
                self.backend.name_chat(chat, &name);
                *self.stale = true;
                return;
            }
            Event::Failed(problem) => {
                // What a task did is in the chat, even without closing words.
                self.save_chat(false);
                ChatEvent::Failed {
                    title: problem.title().to_string(),
                    detail: problem.detail(),
                    needs_edit: problem.needs_edit(),
                }
            }
            Event::KeyNotSaved => {
                self.ui.show_note(KEY_NOT_SAVED.to_string());
                *self.stale = true;
                return;
            }
            // After disconnecting, only the connect form is there to say it.
            Event::KeyNotDeleted if !self.backend.model.ai_connected => {
                ChatEvent::ConnectFailed(KEY_NOT_DELETED.to_string())
            }
            Event::KeyNotDeleted => {
                self.ui.show_note(KEY_NOT_DELETED.to_string());
                *self.stale = true;
                return;
            }
            Event::Called(call) => {
                self.called(&call);
                *self.stale = true;
                return;
            }
            Event::Replied { line, reply } => return self.replied(line, reply),
            Event::LineFailed { line, problem } => return self.line_failed(line, &problem),
            Event::NoTools => {
                self.show_pages_ready();
                self.no_tools();
                *self.stale = true;
                return;
            }
        };
        self.ui.chat_event(event, self.now);
        *self.stale = true;
    }
}

/// The form has one line of status, so the title and detail become one text.
pub(super) fn in_full(problem: &Problem) -> String {
    let title = problem.title();
    let mark = if title.ends_with('?') { "" } else { "." };
    format!("{title}{mark} {}", problem.detail())
}

fn show_connection(model: &mut UiModel, details: Details, models: Vec<String>) {
    model.ai_connected = true;
    model.assistant = Some(ModelInfo {
        address: details.address,
        model: details.model,
        has_key: details.has_key,
        models,
    });
}

fn shared_tabs(model: &UiModel, ids: &[TabId]) -> Vec<SharedTab> {
    let tabs = model.tabs.iter().filter(|tab| ids.contains(&tab.id));
    tabs.map(|tab| SharedTab {
        title: tab.title.clone(),
        address: tab.url.clone(),
    })
    .collect()
}

/// An assistant that reports to the event loop and keeps keys in the system's store.
pub(super) fn assistant(proxy: winit::event_loop::EventLoopProxy<super::UserEvent>) -> Assistant {
    let proxy = std::sync::Mutex::new(proxy);
    Assistant::new(blitz_assistant::SystemStore, move |news| {
        if let Ok(proxy) = proxy.lock() {
            // Fails only when the browser is closing.
            let _ = proxy.send_event(super::UserEvent::Assistant(news));
        }
    })
}
