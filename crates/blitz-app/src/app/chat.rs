//! Carries messages between Bolt's panel and the model it is connected to.

use std::time::Instant;

use blitz_assistant::{Assistant, Details, Event, News, Problem, Secret, SharedTab};
use blitz_runtime::blitz_core::TabId;
use blitz_ui::{ChatCommand, ChatEvent, Message, ModelInfo, UiModel};

use super::App;

const KEY_NOT_SAVED: &str = "Your key couldn’t be saved on this PC. \
     Bolt works until you close Blitz, then you’ll need to enter it again.";
const KEY_NOT_DELETED: &str = "Your old key couldn’t be deleted from this PC. \
     Look for “Blitz browser” in your system’s saved passwords to remove it.";
const CHAT_NOT_SAVED: &str = "This chat couldn’t be saved. It is gone once you leave it.";
const CHAT_NOT_OPENED: &str = "That chat couldn’t be opened.";
const CHAT_NOT_DELETED: &str = "That chat couldn’t be deleted. Try again.";

impl App {
    /// Go back to the model people connected earlier.
    pub(super) fn resume_chat(&mut self) {
        if let Some(details) = self.backend.assistant()
            && self.assistant.resume(&details)
        {
            show_connection(&mut self.backend.model, details, Vec::new());
        }
    }

    pub(super) fn chat_command(&mut self, command: ChatCommand) {
        let bolt = &mut self.assistant;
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
            }
            ChatCommand::Ask { text, tabs } => {
                bolt.ask(&text, &shared_tabs(&self.backend.model, &tabs));
                // Saved before the answer, so a crash doesn't lose the question.
                self.save_chat(true);
            }
            ChatCommand::Retry => {
                bolt.retry();
                self.save_chat(true);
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
                }
                if !self.backend.delete_chat(id) {
                    self.ui.show_note(CHAT_NOT_DELETED.to_string());
                }
            }
        }
    }

    /// Save the chat as it is now. `sent` moves it to the top of the list.
    fn save_chat(&mut self, sent: bool) {
        if !self.backend.save_chat(self.assistant.turns(), sent) {
            self.ui.show_note(CHAT_NOT_SAVED.to_string());
        }
    }

    /// End any answer still being written, keep what arrived, and leave the chat.
    pub(super) fn put_chat_away(&mut self) {
        self.assistant.stop();
        self.save_chat(false);
        self.assistant.clear();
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
                ChatEvent::Connected
            }
            Event::ConnectFailed(problem) => ChatEvent::ConnectFailed(in_full(&problem)),
            Event::Models(models) => {
                if let Some(info) = &mut self.backend.model.assistant {
                    info.models = models;
                }
                self.stale = true;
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
                self.stale = true;
                return;
            }
            Event::Failed(problem) => ChatEvent::Failed {
                title: problem.title().to_string(),
                detail: problem.detail(),
                needs_edit: problem.needs_edit(),
            },
            Event::KeyNotSaved => {
                self.ui.show_note(KEY_NOT_SAVED.to_string());
                self.stale = true;
                return;
            }
            // After disconnecting, only the connect form is there to say it.
            Event::KeyNotDeleted if !self.backend.model.ai_connected => {
                ChatEvent::ConnectFailed(KEY_NOT_DELETED.to_string())
            }
            Event::KeyNotDeleted => {
                self.ui.show_note(KEY_NOT_DELETED.to_string());
                self.stale = true;
                return;
            }
            // Nothing offers tools or opens a line yet.
            Event::Called(_)
            | Event::Replied { .. }
            | Event::LineFailed { .. }
            | Event::NoTools => return,
        };
        self.ui.chat_event(event, Instant::now());
        self.stale = true;
    }
}

/// The form has one line of status, so the title and detail become one text.
fn in_full(problem: &Problem) -> String {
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
