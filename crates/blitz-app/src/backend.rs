//! Bridge between the interface and the core backend.

use std::path::{Path, PathBuf};
#[cfg(feature = "servo-backend")]
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use blitz_assistant::{Details, Turn};
use blitz_runtime::blitz_adblock::{FilterStore, FilterUpdate, FilterUpdater, HttpSource};
use blitz_runtime::blitz_config::{AssistantConfig, BlitzConfig, SearchEngine};
use blitz_runtime::blitz_engine::{EngineConfig, MockEngine};
#[cfg(feature = "servo-backend")]
use blitz_runtime::blitz_engine::{
    PageCursor, ServoEngine,
    servo::{ClipboardDelegate, EventLoopWaker, InputEvent, OffscreenRenderingContext},
};
use blitz_runtime::blitz_storage::{ChatMessage, Storage, StorageError};
use blitz_runtime::{BrowserCommand, BrowserController, EngineSync, RuntimeError};
use blitz_ui::{NEW_TAB_URL, Shortcut, UiModel, WindowControlsStyle, default_shortcuts};

const HISTORY_LIMIT: usize = 50;

/// Active backend controller: starts as lightweight `MockEngine` before the window exists
/// (and stays on `MockEngine` for tests / `--capture`), upgrading to live `ServoEngine`
/// once the window's shared GPU context is ready.
#[derive(Debug)]
enum EngineController {
    Mock(BrowserController<MockEngine>),
    #[cfg(feature = "servo-backend")]
    Servo(BrowserController<ServoEngine>),
}

/// Owns the backend controller and keeps a [`UiModel`] in step with it.
#[derive(Debug)]
pub struct Backend {
    controller: Option<EngineController>,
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
        if let Err(error) = backend.restore_session() {
            eprintln!("blitz: could not restore the last session: {error}");
        }
        if backend.snapshot().tabs.is_empty() {
            backend.open_new_tab();
        }
        backend.refresh();
        backend
    }

    /// Build a backend around explicit storage (using `MockEngine` until Servo attaches).
    pub fn with(config: BlitzConfig, storage: Storage, config_path: Option<PathBuf>) -> Self {
        let engine = MockEngine::new(EngineConfig::from(&config.security));
        let mut backend = Self {
            model: UiModel {
                show_bookmarks_bar: config.ui.show_bookmarks_bar,
                shortcuts: config
                    .ui
                    .shortcuts
                    .clone()
                    .unwrap_or_else(default_shortcuts),
                search_engine: config.general.search_engine(),
                window_controls: if cfg!(target_os = "macos") {
                    WindowControlsStyle::MacOs
                } else {
                    WindowControlsStyle::Windows
                },
                ..UiModel::default()
            },
            controller: Some(EngineController::Mock(BrowserController::new(
                config.clone(),
                storage,
                engine,
            ))),
            config,
            config_path,
            filter_updater: None,
            #[cfg(feature = "capture")]
            sample_protection: None,
        };
        backend.refresh();
        backend.list_chats();
        backend
    }

    /// Upgrade the live window backend from pre-window `MockEngine` to real `ServoEngine`,
    /// preserving open tabs, history, bookmarks, and SQLite storage.
    #[cfg(feature = "servo-backend")]
    pub fn attach_servo(
        &mut self,
        offscreen: Rc<OffscreenRenderingContext>,
        waker: Box<dyn EventLoopWaker>,
        scale_factor: f32,
        on_frame_ready: Rc<dyn Fn()>,
        clipboard: Rc<dyn ClipboardDelegate>,
    ) {
        if matches!(self.controller, Some(EngineController::Servo(_))) {
            return;
        }
        // Snapshot open tabs into SQLite before swapping engines so the exact tab list transfers.
        self.run(BrowserCommand::SaveSession);
        let Some(EngineController::Mock(mock_ctrl)) = self.controller.take() else {
            return;
        };
        let (config, storage) = mock_ctrl.into_parts();
        let mut engine_config = EngineConfig::from(&config.security);
        if let Some(dir) = self
            .config_path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(profile_dir)
            && std::fs::create_dir_all(&dir).is_ok()
        {
            engine_config = engine_config.with_http_disk_cache(dir.join("http-cache.sqlite3"));
        }
        let mut servo_engine = ServoEngine::new(
            &engine_config,
            offscreen,
            waker,
            scale_factor,
            on_frame_ready,
        );
        servo_engine.set_clipboard_delegate(clipboard);

        let mut servo_ctrl = BrowserController::new(config, storage, servo_engine);
        if let Err(error) = servo_ctrl.restore_session(unix_now()) {
            eprintln!("blitz: could not hydrate session in Servo: {error}");
        }
        let empty = servo_ctrl.snapshot().tabs.is_empty();
        self.controller = Some(EngineController::Servo(servo_ctrl));
        if empty {
            self.open_new_tab();
        }
        self.model.engine_paints_page = true;
        self.refresh();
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
                let result = match self.controller.as_ref() {
                    Some(EngineController::Mock(ctrl)) => ctrl.load_filters(&filters),
                    #[cfg(feature = "servo-backend")]
                    Some(EngineController::Servo(ctrl)) => ctrl.load_filters(&filters),
                    None => Ok(()),
                };
                if let Err(error) = result {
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
        // Comes with every frame while the window or Bolt's panel changes size. The model knows
        // nothing about it, and reading bookmarks and history again would take longer than the rest.
        let only_resizes = matches!(command, BrowserCommand::ResizeViewport(_));
        self.run(command);
        let _ = self.spin_and_sync();
        if saves_session {
            // Saved as tabs change, so a crash does not lose them.
            self.run(BrowserCommand::SaveSession);
        }
        if !only_resizes {
            self.refresh();
        }
    }

    /// Pump the rendering engine event loop and reconcile page title/URL/cursor/frame events.
    pub fn spin_and_sync(&mut self) -> EngineSync {
        let now = unix_now();
        let result = match self.controller.as_mut() {
            Some(EngineController::Mock(ctrl)) => ctrl.spin_and_sync(now),
            #[cfg(feature = "servo-backend")]
            Some(EngineController::Servo(ctrl)) => ctrl.spin_and_sync(now),
            None => return EngineSync::default(),
        };
        match result {
            Ok(sync) => {
                if sync.ui_changed {
                    self.refresh();
                }
                sync
            }
            Err(error) => {
                eprintln!("blitz: engine sync error: {error}");
                EngineSync::default()
            }
        }
    }

    /// Update the `HiDPI` scale factor on the rendering engine.
    pub fn set_scale_factor(&mut self, scale: f32) {
        match self.controller.as_mut() {
            Some(EngineController::Mock(ctrl)) => ctrl.set_scale_factor(scale),
            #[cfg(feature = "servo-backend")]
            Some(EngineController::Servo(ctrl)) => ctrl.set_scale_factor(scale),
            None => {}
        }
    }

    /// Whether the active tab has a live Servo WebView ready to composite.
    #[must_use]
    pub fn has_live_webview(&self) -> bool {
        match self.controller.as_ref() {
            #[cfg(feature = "servo-backend")]
            Some(EngineController::Servo(ctrl)) => ctrl.engine().has_active_webview(),
            _ => false,
        }
    }

    /// Paint the active Servo WebView into its offscreen GPU framebuffer.
    #[must_use]
    pub fn paint_active_webview(&self) -> bool {
        match self.controller.as_ref() {
            #[cfg(feature = "servo-backend")]
            Some(EngineController::Servo(ctrl)) => ctrl.engine().paint_active(),
            _ => false,
        }
    }

    /// Zero-copy GPU blit of the active Servo WebView onto the parent window framebuffer.
    #[allow(clippy::unused_self)] // No-op when `servo-backend` is disabled.
    pub fn blit_active_webview(&self, target_rect: (i32, i32, i32, i32)) {
        #[cfg(feature = "servo-backend")]
        if let Some(EngineController::Servo(ctrl)) = self.controller.as_ref() {
            ctrl.engine().blit_to_parent(target_rect);
        }
        #[cfg(not(feature = "servo-backend"))]
        let _ = target_rect;
    }

    /// Notify the active Servo WebView whether page content has keyboard focus.
    #[allow(clippy::unused_self)] // No-op when `servo-backend` is disabled.
    pub fn set_page_focused(&self, focused: bool) {
        #[cfg(feature = "servo-backend")]
        if let Some(EngineController::Servo(ctrl)) = self.controller.as_ref() {
            ctrl.engine().set_active_focused(focused);
        }
        #[cfg(not(feature = "servo-backend"))]
        let _ = focused;
    }

    /// Forward an input event directly to the active Servo WebView.
    #[cfg(feature = "servo-backend")]
    pub fn send_page_input(&self, event: InputEvent) {
        if let Some(EngineController::Servo(ctrl)) = self.controller.as_ref() {
            ctrl.engine().send_input_event(event);
        }
    }

    /// Latest cursor requested by the active web page.
    #[cfg(feature = "servo-backend")]
    #[must_use]
    pub fn page_cursor(&self) -> PageCursor {
        match self.controller.as_ref() {
            Some(EngineController::Servo(ctrl)) => ctrl.engine().active_cursor(),
            _ => PageCursor::Default,
        }
    }

    fn restore_session(&mut self) -> Result<usize, RuntimeError> {
        let now = unix_now();
        match self.controller.as_mut() {
            Some(EngineController::Mock(ctrl)) => ctrl.restore_session(now),
            #[cfg(feature = "servo-backend")]
            Some(EngineController::Servo(ctrl)) => ctrl.restore_session(now),
            None => Ok(0),
        }
    }

    fn run(&mut self, command: BrowserCommand) {
        let now = unix_now();
        let res = match self.controller.as_mut() {
            Some(EngineController::Mock(ctrl)) => ctrl.dispatch(command, now),
            #[cfg(feature = "servo-backend")]
            Some(EngineController::Servo(ctrl)) => ctrl.dispatch(command, now),
            None => return,
        };
        if let Err(error) = res {
            eprintln!("blitz: {error}");
        }
    }

    /// Show or hide the bookmarks bar and remember the choice.
    pub fn show_bookmarks_bar(&mut self, show: bool) {
        self.model.show_bookmarks_bar = show;
        self.config.ui.show_bookmarks_bar = show;
        self.save_config();
    }

    /// Change the sites on the new tab page, and remember them.
    pub fn set_shortcuts(&mut self, shortcuts: Vec<Shortcut>) {
        self.config.ui.shortcuts = Some(shortcuts.clone());
        self.model.shortcuts = shortcuts;
        self.save_config();
    }

    /// Switch the active search engine (Google or `DuckDuckGo`) and persist to `config.toml`.
    pub fn set_search_engine(&mut self, engine: SearchEngine) {
        self.config.general.set_search_engine(engine);
        self.run(BrowserCommand::SetSearchEngine(engine));
        self.save_config();
        self.refresh();
    }

    /// Reclaim idle SQLite, tab metadata, and engine DNS memory.
    pub fn reclaim_memory(&mut self) {
        match self.controller.as_mut() {
            Some(EngineController::Mock(ctrl)) => ctrl.reclaim_memory(),
            #[cfg(feature = "servo-backend")]
            Some(EngineController::Servo(ctrl)) => ctrl.reclaim_memory(),
            None => {}
        }
    }

    /// Free page textures and unused heap. The page stays on screen.
    pub fn release_idle_memory(&mut self) {
        match self.controller.as_mut() {
            Some(EngineController::Mock(ctrl)) => ctrl.release_idle_memory(),
            #[cfg(feature = "servo-backend")]
            Some(EngineController::Servo(ctrl)) => ctrl.release_idle_memory(),
            None => {}
        }
    }

    /// Tell pages about the screen, and where on it the window is.
    #[cfg(feature = "servo-backend")]
    pub fn set_screen(
        &mut self,
        screen: winit::dpi::PhysicalSize<u32>,
        position: winit::dpi::PhysicalPosition<i32>,
        window: winit::dpi::PhysicalSize<u32>,
    ) {
        if let Some(EngineController::Servo(ctrl)) = self.controller.as_mut() {
            ctrl.engine_mut().set_screen(screen, position, window);
        }
    }

    /// Put a background tab to sleep if Blitz uses too much memory. Says whether it did.
    #[cfg(feature = "servo-backend")]
    pub fn sleep_tab_over_budget(&mut self) -> bool {
        let Some(used) = blitz_runtime::blitz_engine::memory_in_use() else {
            return false;
        };
        let slept = match self.controller.as_mut() {
            Some(EngineController::Mock(ctrl)) => ctrl.sleep_tab_over_budget(used, unix_now()),
            Some(EngineController::Servo(ctrl)) => ctrl.sleep_tab_over_budget(used, unix_now()),
            None => false,
        };
        if slept {
            self.refresh();
        }
        slept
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
        let storage = self.storage_mut();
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
        let messages = logged(self.storage_mut().load_chat(id))?;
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
        logged(self.storage_mut().name_chat(id, name));
        self.list_chats();
    }

    /// Delete a saved chat. Returns `false` if that failed.
    pub fn delete_chat(&mut self, id: i64) -> bool {
        let deleted = logged(self.storage_mut().delete_chat(id)).is_some();
        if self.model.chat == Some(id) {
            self.model.chat = None;
        }
        self.list_chats();
        deleted
    }

    fn list_chats(&mut self) {
        if let Some(chats) = logged(self.storage_mut().list_chats()) {
            self.model.chats = chats;
        }
    }

    fn storage_mut(&mut self) -> &mut Storage {
        match self.controller.as_mut() {
            Some(EngineController::Mock(ctrl)) => ctrl.storage_mut(),
            #[cfg(feature = "servo-backend")]
            Some(EngineController::Servo(ctrl)) => ctrl.storage_mut(),
            None => unreachable!("controller is always present"),
        }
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

    fn snapshot(&self) -> blitz_runtime::BrowserSnapshot {
        match self.controller.as_ref() {
            Some(EngineController::Mock(ctrl)) => ctrl.snapshot(),
            #[cfg(feature = "servo-backend")]
            Some(EngineController::Servo(ctrl)) => ctrl.snapshot(),
            None => unreachable!("controller is always present"),
        }
    }

    fn refresh(&mut self) {
        self.model.apply_snapshot(self.snapshot());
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
        let (mut bookmarks, history) = match self.controller.as_ref() {
            Some(EngineController::Mock(ctrl)) => {
                (ctrl.list_bookmarks()?, ctrl.recent_history(HISTORY_LIMIT)?)
            }
            #[cfg(feature = "servo-backend")]
            Some(EngineController::Servo(ctrl)) => {
                (ctrl.list_bookmarks()?, ctrl.recent_history(HISTORY_LIMIT)?)
            }
            None => return Ok(()),
        };
        // Storage lists the newest first; the bar reads oldest to newest.
        bookmarks.reverse();
        self.model.bookmarks = bookmarks;
        self.model.history = history;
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
    fn shortcuts_are_remembered_even_when_all_are_gone() {
        let mut backend = Backend::with(first_run_config(), in_memory(), None);
        assert_eq!(backend.model.shortcuts.len(), 5);
        let servo = Shortcut {
            name: "Servo".to_string(),
            url: "https://servo.org".to_string(),
        };
        for shortcuts in [vec![servo], Vec::new()] {
            backend.set_shortcuts(shortcuts.clone());
            let saved = backend.config.to_toml_string().expect("settings");
            let config = BlitzConfig::from_toml_str(&saved).expect("settings");
            let next = Backend::with(config, in_memory(), None);
            assert_eq!(next.model.shortcuts, shortcuts);
        }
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

        backend.set_search_engine(SearchEngine::DuckDuckGo);
        assert_eq!(backend.model.search_engine, SearchEngine::DuckDuckGo);
        backend.dispatch(BrowserCommand::Navigate {
            tab_id,
            input: "hello chat".to_string(),
        });
        assert_eq!(
            backend.model.active().expect("active tab").url,
            "https://duckduckgo.com/?q=hello+chat"
        );

        backend.set_search_engine(SearchEngine::Google);
        assert_eq!(backend.model.search_engine, SearchEngine::Google);
        backend.dispatch(BrowserCommand::Navigate {
            tab_id,
            input: "hello chat".to_string(),
        });
        assert_eq!(
            backend.model.active().expect("active tab").url,
            "https://www.google.com/search?q=hello+chat"
        );
    }
}
