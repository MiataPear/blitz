//! Bridge between the interface and the core backend.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use blitz_assistant::{Details, Turn};
use blitz_runtime::blitz_config::{AssistantConfig, BlitzConfig};
use blitz_runtime::blitz_engine::{EngineConfig, MockEngine};
use blitz_runtime::blitz_storage::{ChatMessage, Storage, StorageError};
use blitz_runtime::{BrowserCommand, BrowserController, RuntimeError};
use blitz_ui::{NEW_TAB_URL, UiModel};

const HISTORY_LIMIT: usize = 50;

/// Owns the backend controller and keeps a [`UiModel`] in step with it.
#[derive(Debug)]
pub struct Backend {
    // `MockEngine` until `blitz-engine` ships its Servo implementation of `WebEngine`.
    controller: BrowserController<MockEngine>,
    config: BlitzConfig,
    config_path: Option<PathBuf>,
    pub model: UiModel,
}

impl Backend {
    /// Open the user's profile and restore their last session.
    pub fn open() -> Self {
        let dir = profile_dir();
        let config_path = dir.as_ref().map(|dir| dir.join("config.toml"));
        let config = config_path
            .as_deref()
            .map_or_else(first_run_config, load_config);
        let storage = dir
            .and_then(|dir| match Storage::open(dir.join("blitz.db")) {
                Ok(storage) => Some(storage),
                Err(error) => {
                    eprintln!("blitz: history and bookmarks won't be saved this session: {error}");
                    None
                }
            })
            .unwrap_or_else(in_memory);
        let mut backend = Self::with(config, storage, config_path);
        if let Err(error) = backend.controller.restore_session(unix_now()) {
            eprintln!("blitz: could not restore the last session: {error}");
        }
        if backend.controller.snapshot().tabs.is_empty() {
            backend.open_new_tab();
        }
        backend.refresh();
        backend
    }

    /// Build a backend around explicit storage.
    pub fn with(config: BlitzConfig, storage: Storage, config_path: Option<PathBuf>) -> Self {
        let engine = MockEngine::new(EngineConfig::from(&config.security));
        let mut backend = Self {
            model: UiModel {
                show_bookmarks_bar: config.ui.show_bookmarks_bar,
                ..UiModel::default()
            },
            controller: BrowserController::new(config.clone(), storage, engine),
            config,
            config_path,
        };
        backend.refresh();
        backend.list_chats();
        backend
    }

    pub const fn window_size(&self) -> (u32, u32) {
        (self.config.ui.window_width, self.config.ui.window_height)
    }

    fn open_new_tab(&mut self) {
        self.dispatch(BrowserCommand::OpenTab {
            url: NEW_TAB_URL.to_string(),
            title: Some("New tab".to_string()),
            activate: true,
        });
    }

    /// Run a command and refresh the model. Failures are logged; the interface keeps going.
    pub fn dispatch(&mut self, command: BrowserCommand) {
        let saves_session = matches!(
            command,
            BrowserCommand::OpenTab { .. }
                | BrowserCommand::CloseTab(_)
                | BrowserCommand::ActivateTab(_)
                | BrowserCommand::Navigate { .. }
                | BrowserCommand::GoBack(_)
                | BrowserCommand::GoForward(_)
        );
        self.run(command);
        if saves_session {
            // Saved as tabs change, so a crash does not lose them.
            self.run(BrowserCommand::SaveSession);
        }
        self.refresh();
    }

    fn run(&mut self, command: BrowserCommand) {
        if let Err(error) = self.controller.dispatch(command, unix_now()) {
            eprintln!("blitz: {error}");
        }
    }

    /// Show or hide the bookmarks bar and remember the choice.
    pub fn show_bookmarks_bar(&mut self, show: bool) {
        self.model.show_bookmarks_bar = show;
        self.config.ui.show_bookmarks_bar = show;
        self.save_config();
    }

    /// The model people connected earlier.
    pub fn assistant(&self) -> Option<Details> {
        let saved = &self.config.assistant;
        (!saved.address.is_empty()).then(|| Details {
            address: saved.address.clone(),
            model: saved.model.clone(),
            has_key: saved.has_key,
        })
    }

    /// Remember the connected model for the next launch, or forget it.
    pub fn save_assistant(&mut self, details: Option<Details>) {
        self.config.assistant =
            details.map_or_else(AssistantConfig::default, |details| AssistantConfig {
                address: details.address,
                model: details.model,
                has_key: details.has_key,
            });
        self.save_config();
    }

    /// Keep the chat being shown, under a stand-in title if it is new. Returns `false` if it
    /// couldn't be saved. `sent` marks it as just used.
    pub fn save_chat(&mut self, turns: &[Turn], sent: bool) -> bool {
        let Some(first) = turns.first() else {
            return true;
        };
        let messages: Vec<ChatMessage> = turns
            .iter()
            .map(|turn| ChatMessage {
                from_user: turn.from_user,
                text: turn.text.clone(),
                tabs: turn.tabs.clone(),
                stopped: turn.stopped,
            })
            .collect();
        let now = i64::try_from(unix_now()).unwrap_or(i64::MAX);
        let chat = self.model.chat;
        let storage = self.controller.storage_mut();
        let saved = chat
            .map_or_else(
                || storage.create_chat(&stand_in_title(&first.text), now),
                Ok,
            )
            .and_then(|id| {
                storage.save_chat(id, &messages, sent.then_some(now))?;
                Ok(id)
            });
        if let Ok(id) = saved {
            self.model.chat = Some(id);
        }
        self.list_chats();
        logged(saved).is_some()
    }

    /// Make a saved chat the one being shown, and return what was said in it.
    pub fn open_chat(&mut self, id: i64) -> Option<Vec<Turn>> {
        let messages = logged(self.controller.storage_mut().load_chat(id))?;
        self.model.chat = Some(id);
        let turns = messages.into_iter().map(|message| Turn {
            from_user: message.from_user,
            text: message.text,
            tabs: message.tabs,
            stopped: message.stopped,
        });
        Some(turns.collect())
    }

    /// The chat being shown, if it still needs a real name.
    pub fn unnamed_chat(&self) -> Option<i64> {
        let shown = self.model.chat?;
        let mut unnamed = self.model.chats.iter().filter(|chat| !chat.named);
        unnamed.any(|chat| chat.id == shown).then_some(shown)
    }

    pub fn name_chat(&mut self, id: i64, name: &str) {
        logged(self.controller.storage_mut().name_chat(id, name));
        self.list_chats();
    }

    /// Delete a saved chat. Returns `false` if that failed.
    pub fn delete_chat(&mut self, id: i64) -> bool {
        let deleted = logged(self.controller.storage_mut().delete_chat(id)).is_some();
        if self.model.chat == Some(id) {
            self.model.chat = None;
        }
        self.list_chats();
        deleted
    }

    fn list_chats(&mut self) {
        if let Some(chats) = logged(self.controller.storage_mut().list_chats()) {
            self.model.chats = chats;
        }
    }

    fn save_config(&self) {
        if let Some(path) = &self.config_path
            && let Err(error) = self.config.save(path)
        {
            eprintln!("blitz: could not save settings: {error}");
        }
    }

    /// Remember the window size for the next launch.
    pub fn save_window_size(&mut self, width: u32, height: u32) {
        self.config.ui.window_width = width;
        self.config.ui.window_height = height;
        self.show_bookmarks_bar(self.model.show_bookmarks_bar);
    }

    fn refresh(&mut self) {
        self.model.apply_snapshot(self.controller.snapshot());
        match self.load_lists() {
            Ok(()) => {}
            Err(error) => eprintln!("blitz: could not read bookmarks or history: {error}"),
        }
    }

    fn load_lists(&mut self) -> Result<(), RuntimeError> {
        let mut bookmarks = self.controller.list_bookmarks()?;
        // Storage lists the newest first; the bar reads oldest to newest.
        bookmarks.reverse();
        self.model.bookmarks = bookmarks;
        self.model.history = self.controller.recent_history(HISTORY_LIMIT)?;
        // The backend records visits to the start page too; people don't think of it as a page.
        self.model
            .history
            .retain(|entry| !entry.url.starts_with("about:"));
        Ok(())
    }
}

fn logged<T>(result: Result<T, StorageError>) -> Option<T> {
    result
        .inspect_err(|error| eprintln!("blitz: saved chats: {error}"))
        .ok()
}

/// Start of the first message, until the model gives the chat a name.
fn stand_in_title(message: &str) -> String {
    let mut words = message.split_whitespace();
    let mut title = words.next().unwrap_or("New chat").to_string();
    for word in words {
        if title.chars().count() + word.chars().count() >= 60 {
            title.push('…');
            break;
        }
        title.push(' ');
        title.push_str(word);
    }
    title
}

/// Defaults for a new profile: the design shows the bookmarks bar.
fn first_run_config() -> BlitzConfig {
    let mut config = BlitzConfig::default();
    config.ui.show_bookmarks_bar = true;
    config
}

fn load_config(path: &Path) -> BlitzConfig {
    if !path.exists() {
        return first_run_config();
    }
    BlitzConfig::load_or_default(path).unwrap_or_else(|error| {
        eprintln!("blitz: using default settings: {error}");
        first_run_config()
    })
}

pub fn in_memory() -> Storage {
    Storage::open_in_memory().expect("SQLite can always open an in-memory database")
}

/// Per-user data folder, following each platform's convention.
fn profile_dir() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    if let Some(dir) = var("BLITZ_PROFILE") {
        return Some(dir);
    }
    if cfg!(target_os = "windows") {
        var("LOCALAPPDATA").map(|dir| dir.join("Blitz"))
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|dir| dir.join("Library/Application Support/Blitz"))
    } else {
        var("XDG_DATA_HOME")
            .or_else(|| var("HOME").map(|dir| dir.join(".local/share")))
            .map(|dir| dir.join("blitz"))
    }
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connected_model_is_remembered_until_it_is_disconnected() {
        let mut backend = Backend::with(first_run_config(), in_memory(), None);
        assert_eq!(backend.assistant(), None);
        let details = Details {
            address: "https://api.example.com/v1".to_string(),
            model: "small".to_string(),
            has_key: true,
        };
        backend.save_assistant(Some(details.clone()));
        let saved = backend.config.to_toml_string().expect("settings");
        backend.config = BlitzConfig::from_toml_str(&saved).expect("settings");
        assert_eq!(backend.assistant(), Some(details));
        backend.save_assistant(None);
        assert_eq!(backend.assistant(), None);
    }

    #[test]
    fn chats_are_saved_named_reopened_and_deleted() {
        let mut backend = Backend::with(first_run_config(), in_memory(), None);
        assert!(backend.save_chat(&[], false) && backend.model.chats.is_empty());
        let turn = |from_user, text: &str| Turn {
            from_user,
            text: text.to_string(),
            tabs: String::new(),
            stopped: false,
        };
        let turns = [turn(true, " Why is\nthe sky blue?"), turn(false, "Air.")];
        assert!(backend.save_chat(&turns[..1], true));
        assert_eq!(backend.model.chat_title(), Some("Why is the sky blue?"));
        assert!(backend.save_chat(&turns, true));
        assert_eq!(backend.model.chats.len(), 1, "the same chat grows");

        let id = backend.unnamed_chat().expect("no name yet");
        backend.name_chat(id, "Blue skies");
        assert_eq!(backend.unnamed_chat(), None);
        backend.model.chat = None;
        assert_eq!(backend.open_chat(id).as_deref(), Some(turns.as_slice()));
        assert_eq!(backend.model.chat_title(), Some("Blue skies"));

        assert!(backend.delete_chat(id));
        assert!(backend.model.chats.is_empty() && backend.model.chat.is_none());
        assert!(stand_in_title(&"word ".repeat(40)).chars().count() <= 61);
    }

    #[test]
    fn model_follows_navigation_and_bookmarks() {
        let mut backend = Backend::with(first_run_config(), in_memory(), None);
        backend.open_new_tab();
        assert!(backend.model.on_new_tab_page());
        assert!(
            backend.model.history.is_empty(),
            "the start page is not history"
        );

        let tab_id = backend.model.active_tab.expect("active tab");
        backend.dispatch(BrowserCommand::Navigate {
            tab_id,
            input: "servo.org".to_string(),
        });
        assert!(!backend.model.on_new_tab_page());
        assert_eq!(backend.model.history.len(), 1);

        for (url, expected) in [("https://a.example", 1), ("https://b.example", 2)] {
            backend.dispatch(BrowserCommand::ToggleBookmark {
                url: url.to_string(),
                title: url.to_string(),
                folder: "default".to_string(),
            });
            assert_eq!(backend.model.bookmarks.len(), expected);
        }
        assert_eq!(backend.model.bookmarks[0].url, "https://a.example");

        backend.dispatch(BrowserCommand::GoBack(tab_id));
        assert!(backend.model.on_new_tab_page());
    }
}
