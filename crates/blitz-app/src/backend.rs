//! Bridge between the interface and the core backend.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use blitz_runtime::blitz_adblock::{FilterStore, FilterUpdate, FilterUpdater, HttpSource};
use blitz_runtime::blitz_config::BlitzConfig;
use blitz_runtime::blitz_engine::{EngineConfig, MockEngine};
use blitz_runtime::blitz_storage::Storage;
use blitz_runtime::{BrowserCommand, BrowserController, RuntimeError};
use blitz_ui::{NEW_TAB_URL, UiModel, WindowControlsStyle};

const HISTORY_LIMIT: usize = 50;

/// Owns the backend controller and keeps a [`UiModel`] in step with it.
#[derive(Debug)]
pub struct Backend {
    // `MockEngine` until `blitz-engine` ships its Servo implementation of `WebEngine`.
    controller: BrowserController<MockEngine>,
    config: BlitzConfig,
    config_path: Option<PathBuf>,
    filter_updater: Option<FilterUpdater>,
    pub model: UiModel,
    /// Numbers to show instead of the real ones in design screenshots.
    #[cfg(feature = "capture")]
    pub sample_protection: Option<blitz_ui::Protection>,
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
                window_controls: if cfg!(target_os = "macos") {
                    WindowControlsStyle::MacOs
                } else {
                    WindowControlsStyle::Windows
                },
                ..UiModel::default()
            },
            controller: BrowserController::new(config.clone(), storage, engine),
            config,
            config_path,
            filter_updater: None,
            #[cfg(feature = "capture")]
            sample_protection: None,
        };
        backend.refresh();
        backend
    }

    /// Download the filter lists and keep them fresh, once the web engine can use them.
    pub fn start_filter_updates(&mut self, deliver: impl FnMut(FilterUpdate) + Send + 'static) {
        if self.filter_updater.is_some() || !self.model.protection.connected {
            return;
        }
        let store = profile_dir().map(|dir| FilterStore::new(dir.join("filters")));
        match FilterUpdater::start(HttpSource::default(), store, deliver) {
            Ok(updater) => self.filter_updater = Some(updater),
            Err(error) => eprintln!("blitz: ads won't be blocked this session: {error}"),
        }
    }

    /// Use a filter list that arrived from the background, or log why it did not.
    pub fn apply_filter_update(&mut self, update: FilterUpdate) {
        match update {
            Ok(filters) => {
                if let Err(error) = self.controller.load_filters(&filters) {
                    eprintln!("blitz: {error}");
                }
            }
            Err(error) => eprintln!("blitz: {error}"),
        }
        self.refresh();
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
                | BrowserCommand::SetPinned { .. }
        );
        self.run(command);
        self.controller.spin_engine();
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

    /// Reclaim idle SQLite, tab metadata, and engine DNS memory.
    pub fn reclaim_memory(&mut self) {
        self.controller.reclaim_memory();
    }

    /// Remember the window size for the next launch.
    pub fn save_window_size(&mut self, width: u32, height: u32) {
        self.config.ui.window_width = width;
        self.config.ui.window_height = height;
        self.save_config();
    }

    fn save_config(&self) {
        if let Some(path) = &self.config_path
            && let Err(error) = self.config.save(path)
        {
            eprintln!("blitz: could not save settings: {error}");
        }
    }

    fn refresh(&mut self) {
        self.model.apply_snapshot(self.controller.snapshot());
        #[cfg(feature = "capture")]
        if let Some(sample) = self.sample_protection {
            self.model.protection = sample;
        }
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
        Ok(())
    }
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
    let mut config = BlitzConfig::load_or_default(path).unwrap_or_else(|error| {
        eprintln!("blitz: using default settings: {error}");
        first_run_config()
    });
    if config.migrate_legacy_defaults()
        && let Err(error) = config.save(path)
    {
        eprintln!("blitz: could not save migrated settings: {error}");
    }
    config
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
