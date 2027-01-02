//! Bridge between the interface and the core backend.

use std::path::{Path, PathBuf};
#[cfg(servo)]
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(pages)]
use crate::input::PageInput;
use blitz_assistant::{Details, Turn};
use blitz_runtime::blitz_adblock::{FilterStore, FilterUpdate, FilterUpdater, HttpSource};
use blitz_runtime::blitz_config::{AssistantConfig, BlitzConfig, SearchEngine};
use blitz_runtime::blitz_core::TabId;
use blitz_runtime::blitz_core::page::{
    ControlId, DialogAnswer, HeldId, PageNews, PageRequest, RequestId,
};
#[cfg(feature = "capture")]
use blitz_runtime::blitz_engine::EngineEvent;
#[cfg(pages)]
use blitz_runtime::blitz_engine::PageCursor;
use blitz_runtime::blitz_engine::{EngineConfig, MockEngine, WebEngine};
#[cfg(webview2)]
use blitz_runtime::blitz_engine::{
    EngineError, PageShortcut, Stage, WebView2Engine, installed_version,
};
#[cfg(servo)]
use blitz_runtime::blitz_engine::{
    ServoEngine,
    servo::{ClipboardDelegate, EventLoopWaker, OffscreenRenderingContext},
};
use blitz_runtime::blitz_storage::{ChatMessage, Storage, StorageError};
use blitz_runtime::{BrowserCommand, BrowserController, EngineSync, RuntimeError};
use blitz_ui::{NEW_TAB_URL, Shortcut, UiModel, WindowControlsStyle, default_shortcuts};

const HISTORY_LIMIT: usize = 50;

/// When the engine gives up on a page that was asked something, or on one that doesn't come. It only
/// notices when it is pumped, and nothing else may wake the app then.
const PATIENCE: Duration = Duration::from_millis(15_050);
/// When the engine looks whether a page it asked for is on its way at all.
#[cfg(pages)]
const FIRST_LOOK: Duration = Duration::from_millis(2_050);

/// Active backend controller: starts as lightweight `MockEngine` before the window exists
/// (and stays on `MockEngine` for tests / `--capture`), upgrading to the live `WebView2Engine` on
/// Windows or `ServoEngine` elsewhere once the window is ready.
#[derive(Debug)]
enum EngineController {
    Mock(BrowserController<MockEngine>),
    #[cfg(servo)]
    Servo(BrowserController<ServoEngine>),
    #[cfg(webview2)]
    WebView2(BrowserController<WebView2Engine>),
}

/// Do the same with the controller of any engine.
macro_rules! each {
    ($controller:expr, $ctrl:ident => $do:expr) => {
        match $controller {
            EngineController::Mock($ctrl) => $do,
            #[cfg(servo)]
            EngineController::Servo($ctrl) => $do,
            #[cfg(webview2)]
            EngineController::WebView2($ctrl) => $do,
        }
    };
}

/// Owns the backend controller and keeps a [`UiModel`] in step with it.
#[derive(Debug)]
pub struct Backend {
    controller: Option<EngineController>,
    config: BlitzConfig,
    config_path: Option<PathBuf>,
    /// News from pages that arrived while a command ran, for the next [`Self::spin_and_sync`].
    unread: Vec<PageNews>,
    /// The engine was told something that it can have answered already.
    may_have_answered: bool,
    /// When to pump the engine at the latest, and for the answer to which request.
    deadlines: Vec<(Instant, Option<RequestId>)>,
    /// See [`Self::front`].
    front: Option<TabId>,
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
            unread: Vec::new(),
            may_have_answered: false,
            deadlines: Vec::new(),
            front: None,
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
    #[cfg(servo)]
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
        let mut engine_config = EngineConfig::from(&self.config.security);
        // A throwaway profile, such as the demo's or a test's, has no file and leaves none behind.
        if let Some(dir) = self.config_path.as_deref().and_then(Path::parent)
            && std::fs::create_dir_all(dir).is_ok()
        {
            engine_config = engine_config.with_http_disk_cache(dir.join("http-cache.sqlite3"));
        }
        let mut engine = ServoEngine::new(
            engine_config,
            offscreen,
            waker,
            scale_factor,
            on_frame_ready,
        );
        engine.set_clipboard_delegate(clipboard);
        self.attach(engine, EngineController::Servo);
    }

    /// `WebView2` isn't there or didn't start. Say so wherever a page would be.
    #[cfg(webview2)]
    pub fn miss_webview2(&mut self) {
        let why = if installed_version().is_some() {
            "Microsoft Edge WebView2 didn’t start. Restart Blitz, or repair WebView2 in Windows’ settings."
        } else {
            "Blitz needs Microsoft Edge WebView2. Install it from microsoft.com, then restart Blitz."
        };
        self.model.engine_problem = Some(why.to_string());
    }

    /// Upgrade to real pages by `WebView2`, and keep everything. If that fails, nothing has changed.
    #[cfg(webview2)]
    pub fn attach_webview2(
        &mut self,
        stage: Stage,
        wake: Box<dyn Fn()>,
        scale_factor: f32,
    ) -> Result<(), EngineError> {
        let dir = self.config_path.as_deref().and_then(Path::parent);
        // `WebView2` can't do without a folder, not even for the sample session.
        let throwaway = || std::env::temp_dir().join(format!("blitz-demo-{}", std::process::id()));
        let dir = dir.map_or_else(throwaway, |dir| dir.join("webview2"));
        let mut engine = WebView2Engine::start(stage, &dir, wake)?;
        engine.set_scale_factor(scale_factor);
        self.attach(engine, EngineController::WebView2);
        Ok(())
    }

    /// Hand everything over to an engine with real pages.
    #[cfg(pages)]
    fn attach<E: WebEngine>(
        &mut self,
        engine: E,
        wrap: fn(BrowserController<E>) -> EngineController,
    ) {
        let tabs = &self.model.tabs;
        let active = tabs
            .iter()
            .position(|tab| Some(tab.id) == self.model.active_tab);
        // Snapshot open tabs into SQLite before swapping engines so the exact tab list transfers.
        self.run(BrowserCommand::SaveSession);
        let Some(EngineController::Mock(mock_ctrl)) = self.controller.take() else {
            return;
        };
        let (config, storage) = mock_ctrl.into_parts();
        let mut ctrl = BrowserController::new(config, storage, engine);
        if let Err(error) = ctrl.restore_session(unix_now()) {
            eprintln!("blitz: could not bring the tabs over to the web engine: {error}");
        }
        let empty = ctrl.snapshot().tabs.is_empty();
        self.controller = Some(wrap(ctrl));
        if empty {
            self.open_new_tab();
        }
        self.model.engine_paints_page = true;
        self.refresh();
        // Restoring shows the first tab; go back to the one that was showing.
        if let Some(tab) = active.and_then(|index| self.model.tabs.get(index))
            && Some(tab.id) != self.model.active_tab
        {
            self.dispatch(BrowserCommand::ActivateTab(tab.id));
        }
    }

    /// Real pages without a window.
    #[cfg(all(test, servo))]
    pub fn headless(
        config: BlitzConfig,
        context: Rc<dyn blitz_runtime::blitz_engine::servo::RenderingContext>,
        waker: Box<dyn EventLoopWaker>,
    ) -> Self {
        let size = context.size();
        let engine = ServoEngine::headless(EngineConfig::from(&config.security), context, waker);
        let ctrl = BrowserController::new(config.clone(), in_memory(), engine);
        let mut backend = Self::with(config, in_memory(), None);
        backend.controller = Some(EngineController::Servo(ctrl));
        backend.model.engine_paints_page = true;
        backend.dispatch(BrowserCommand::ResizeViewport(
            blitz_runtime::blitz_engine::ViewportRect {
                x: 0,
                y: 0,
                width: size.width,
                height: size.height,
            },
        ));
        backend
    }

    /// Real pages of `WebView2`, in a window that only the test knows.
    #[cfg(all(test, webview2))]
    #[allow(unsafe_code)] // Windows is foreign code.
    pub fn webview2(config: BlitzConfig) -> Self {
        use blitz_runtime::blitz_engine::windows::Win32::Graphics::DirectComposition::{
            DCompositionCreateDevice, IDCompositionDevice,
        };
        use blitz_runtime::blitz_engine::windows::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, CoInitializeEx,
        };
        use blitz_runtime::blitz_engine::windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, WINDOW_EX_STYLE, WS_POPUP, WS_VISIBLE,
        };
        use blitz_runtime::blitz_engine::windows::core::w;
        // SAFETY: plain calls.
        let stage = unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let (style, kind) = (WS_POPUP | WS_VISIBLE, WINDOW_EX_STYLE(0));
            let (class, name) = (w!("STATIC"), w!("Blitz test"));
            let window = CreateWindowExW(
                kind, class, name, style, 0, 0, 1000, 800, None, None, None, None,
            )
            .expect("a window");
            let composition: IDCompositionDevice =
                DCompositionCreateDevice(None).expect("DirectComposition");
            let target = composition
                .CreateTargetForHwnd(window, true)
                .expect("a target");
            let pages = composition.CreateVisual().expect("a layer");
            target.SetRoot(&pages).expect("a root");
            // The window needs it until the test is over.
            std::mem::forget(target);
            Stage {
                window,
                composition,
                pages,
            }
        };
        let profile = format!("blitz-webview2-app-{}", std::process::id());
        let profile = std::env::temp_dir().join(profile);
        let engine = WebView2Engine::start(stage, &profile, Box::new(|| {})).expect("WebView2");
        let ctrl = BrowserController::new(config.clone(), in_memory(), engine);
        let mut backend = Self::with(config, in_memory(), None);
        backend.controller = Some(EngineController::WebView2(ctrl));
        backend.model.engine_paints_page = true;
        backend.dispatch(BrowserCommand::ResizeViewport(
            blitz_runtime::blitz_engine::ViewportRect {
                x: 0,
                y: 0,
                width: 1000,
                height: 800,
            },
        ));
        backend
    }

    /// Without a window of Blitz nobody else runs the message loop, which `WebView2` lives in.
    #[cfg(all(test, webview2))]
    #[allow(unsafe_code)] // Windows is foreign code.
    fn pump_messages(&self) {
        use blitz_runtime::blitz_engine::windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
        };
        if !matches!(self.controller, Some(EngineController::WebView2(_))) {
            return;
        }
        let mut message = MSG::default();
        // SAFETY: plain calls.
        unsafe {
            while PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&raw const message);
                DispatchMessageW(&raw const message);
            }
        }
    }

    /// The engine without pages, to look at what it was told and to play the pages.
    #[cfg(test)]
    pub fn mock(&mut self) -> &mut MockEngine {
        match self.controller.as_mut() {
            Some(EngineController::Mock(ctrl)) => ctrl.engine_mut(),
            _ => panic!("the engine has real pages"),
        }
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
                    Some(controller) => each!(controller, ctrl => ctrl.load_filters(&filters)),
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

    pub fn open_new_tab(&mut self) {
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
        let goes_somewhere = matches!(
            command,
            BrowserCommand::Navigate { .. }
                | BrowserCommand::GoBack(_)
                | BrowserCommand::GoForward(_)
                | BrowserCommand::Reload(_)
        );
        // Comes with every frame while the window or Bolt's panel changes size. The model knows
        // nothing about it, and reading bookmarks and history again would take longer than the rest.
        let only_resizes = matches!(command, BrowserCommand::ResizeViewport(_));
        self.run(command);
        if goes_somewhere {
            self.expect_page();
        }
        self.unread = self.spin_and_sync().page;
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
        #[cfg(all(test, webview2))]
        self.pump_messages();
        let now = unix_now();
        self.may_have_answered = false;
        self.note_front();
        let started = Instant::now();
        self.deadlines.retain(|(at, _)| *at > started);
        let result = match self.controller.as_mut() {
            Some(controller) => each!(controller, ctrl => ctrl.spin_and_sync(now)),
            None => return EngineSync::default(),
        };
        match result {
            Ok(mut sync) => {
                for news in &sync.page {
                    if let PageNews::Answer { request, .. } = news {
                        self.deadlines.retain(|(_, of)| *of != Some(*request));
                    }
                }
                let mut page = std::mem::take(&mut self.unread);
                page.append(&mut sync.page);
                sync.page = page;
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

    /// The tab that showed last without a page having opened it just now. Such a window shows at
    /// once, also in the middle of a command, and only its news say whose it is.
    pub const fn front(&self) -> Option<TabId> {
        self.front
    }

    /// Call this before the engine can open another window.
    fn note_front(&mut self) {
        let active = match self.controller.as_ref() {
            Some(controller) => each!(controller, ctrl => ctrl.active_tab()),
            None => return,
        };
        let is_active =
            |news: &PageNews| matches!(news, PageNews::Opened { tab, .. } if Some(*tab) == active);
        if !self.unread.iter().any(is_active) {
            self.front = active;
        }
    }

    /// Have the engine of the demo report something, to capture what follows from it.
    #[cfg(feature = "capture")]
    pub fn report(&mut self, events: impl IntoIterator<Item = EngineEvent>) {
        if let Some(EngineController::Mock(ctrl)) = self.controller.as_mut() {
            ctrl.engine_mut().report(events);
        }
        self.unread = self.spin_and_sync().page;
        self.refresh();
    }

    /// Whether to call [`Self::spin_and_sync`] now, because something may have come that nobody has
    /// heard yet, or because the engine has to give up on something.
    pub fn needs_sync(&self) -> bool {
        self.may_have_answered
            || !self.unread.is_empty()
            || self.wakes_at().is_some_and(|at| at <= Instant::now())
    }

    /// When [`Self::needs_sync`] says yes at the latest.
    pub fn wakes_at(&self) -> Option<Instant> {
        let engine = match self.controller.as_ref() {
            #[cfg(servo)]
            Some(EngineController::Servo(ctrl)) => ctrl.engine().wakes_at(),
            _ => None,
        };
        let deadlines = self.deadlines.iter().map(|(at, _)| *at);
        deadlines.chain(engine).min()
    }

    /// Look in time whether a page that was asked for comes.
    #[allow(clippy::unused_self)] // Without real pages, every one is there at once.
    fn expect_page(&mut self) {
        #[cfg(pages)]
        if !matches!(self.controller, Some(EngineController::Mock(_))) {
            let now = Instant::now();
            self.deadlines.push((now + FIRST_LOOK, None));
            self.deadlines.push((now + PATIENCE, None));
        }
    }

    fn engine_mut(&mut self) -> Option<&mut dyn WebEngine> {
        match self.controller.as_mut()? {
            EngineController::Mock(ctrl) => Some(ctrl.engine_mut()),
            #[cfg(servo)]
            EngineController::Servo(ctrl) => Some(ctrl.engine_mut()),
            #[cfg(webview2)]
            EngineController::WebView2(ctrl) => Some(ctrl.engine_mut()),
        }
    }

    /// See [`WebEngine::page_request`].
    pub fn page_request(&mut self, tab: TabId, request: RequestId, what: PageRequest) {
        self.may_have_answered = true;
        self.deadlines
            .push((Instant::now() + PATIENCE, Some(request)));
        if let Some(engine) = self.engine_mut() {
            engine.page_request(tab, request, what);
        }
    }

    /// See [`WebEngine::set_guarded`].
    pub fn set_guarded(&mut self, tab: TabId, guarded: bool) {
        self.may_have_answered = true;
        if let Some(engine) = self.engine_mut() {
            engine.set_guarded(tab, guarded);
        }
    }

    /// See [`WebEngine::answer_held`].
    pub fn answer_held(&mut self, id: HeldId, allow: bool) {
        self.may_have_answered = true;
        if allow {
            self.expect_page();
        }
        if let Some(engine) = self.engine_mut() {
            engine.answer_held(id, allow);
        }
    }

    /// See [`WebEngine::answer_dialog`].
    pub fn answer_dialog(&mut self, id: ControlId, answer: DialogAnswer) {
        self.may_have_answered = true;
        if let Some(engine) = self.engine_mut() {
            engine.answer_dialog(id, answer);
        }
    }

    /// See [`WebEngine::answer_dropdown`].
    pub fn answer_dropdown(&mut self, id: ControlId, chosen: Option<Vec<usize>>) {
        self.may_have_answered = true;
        if let Some(engine) = self.engine_mut() {
            engine.answer_dropdown(id, chosen);
        }
    }

    /// Update the `HiDPI` scale factor on the rendering engine.
    pub fn set_scale_factor(&mut self, scale: f32) {
        if let Some(controller) = self.controller.as_mut() {
            each!(controller, ctrl => ctrl.set_scale_factor(scale));
        }
    }

    /// Whether the active tab has a live Servo WebView ready to composite.
    #[must_use]
    pub fn has_live_webview(&self) -> bool {
        match self.controller.as_ref() {
            #[cfg(servo)]
            Some(EngineController::Servo(ctrl)) => ctrl.engine().has_active_webview(),
            #[cfg(webview2)]
            Some(EngineController::WebView2(ctrl)) => ctrl.engine().has_active_webview(),
            _ => false,
        }
    }

    /// Paint the active Servo WebView into its offscreen GPU framebuffer.
    #[must_use]
    pub fn paint_active_webview(&self) -> bool {
        match self.controller.as_ref() {
            #[cfg(servo)]
            Some(EngineController::Servo(ctrl)) => ctrl.engine().paint_active(),
            _ => false,
        }
    }

    /// Zero-copy GPU blit of the active Servo WebView onto the parent window framebuffer.
    #[allow(clippy::unused_self)] // No-op when `servo-backend` is disabled.
    pub fn blit_active_webview(&self, target_rect: (i32, i32, i32, i32)) {
        #[cfg(servo)]
        if let Some(EngineController::Servo(ctrl)) = self.controller.as_ref() {
            ctrl.engine().blit_to_parent(target_rect);
        }
        #[cfg(not(servo))]
        let _ = target_rect;
    }

    /// Whether the active Servo WebView currently has CSS/RAF animations running.
    #[cfg(servo)]
    #[must_use]
    pub fn is_engine_animating(&self) -> bool {
        match self.controller.as_ref() {
            Some(EngineController::Servo(ctrl)) => ctrl.engine().is_animating(),
            _ => false,
        }
    }

    /// These tabs don't go to sleep while they are in the list. Each call replaces the one before.
    pub fn keep_awake(&mut self, tabs: Vec<TabId>) {
        if let Some(controller) = self.controller.as_mut() {
            each!(controller, ctrl => ctrl.keep_awake(tabs));
        }
    }

    /// Notify the active Servo WebView whether page content has keyboard focus.
    #[allow(clippy::unused_self)] // No-op when `servo-backend` is disabled.
    pub fn set_page_focused(&self, focused: bool) {
        #[cfg(servo)]
        if let Some(EngineController::Servo(ctrl)) = self.controller.as_ref() {
            ctrl.engine().set_active_focused(focused);
        }
        #[cfg(webview2)]
        if let Some(EngineController::WebView2(ctrl)) = self.controller.as_ref() {
            ctrl.engine().set_active_focused(focused);
        }
        #[cfg(not(pages))]
        let _ = focused;
    }

    /// Pass on what a person does to the page that shows.
    #[cfg(pages)]
    pub fn send_page_input(&mut self, input: PageInput) {
        match self.controller.as_mut() {
            #[cfg(servo)]
            Some(EngineController::Servo(ctrl)) => {
                let event = crate::servo_input::translate(input);
                ctrl.engine_mut().send_input_event(event);
            }
            #[cfg(webview2)]
            Some(EngineController::WebView2(ctrl)) => {
                if let Some((input, at)) = crate::input::for_webview2(input) {
                    ctrl.engine_mut().mouse_input(input, at);
                }
            }
            _ => {}
        }
    }

    /// What people did while the page had the keyboard: the tabs they typed in, and Blitz's own
    /// shortcuts.
    #[cfg(webview2)]
    pub fn take_page_keys(&mut self) -> (Vec<TabId>, Vec<PageShortcut>) {
        match self.controller.as_mut() {
            Some(EngineController::WebView2(ctrl)) => {
                let engine = ctrl.engine_mut();
                (engine.take_typed_in(), engine.take_shortcuts())
            }
            _ => Default::default(),
        }
    }

    /// Whether the window only lost the keyboard to the page in it.
    #[allow(clippy::unused_self)] // Servo's pages have no keyboard of their own.
    #[must_use]
    pub fn page_took_keyboard(&self) -> bool {
        #[cfg(webview2)]
        if let Some(EngineController::WebView2(ctrl)) = self.controller.as_ref() {
            return ctrl.engine().is_window_in_front();
        }
        false
    }

    /// Move the keyboard if the page has it and shouldn't, or the other way around.
    #[cfg(webview2)]
    pub fn settle_page_focus(&self, focused: bool) {
        if let Some(EngineController::WebView2(ctrl)) = self.controller.as_ref()
            && ctrl.engine().is_active_focused() != focused
        {
            ctrl.engine().set_active_focused(focused);
        }
    }

    /// The window is somewhere else now.
    #[allow(clippy::unused_self)] // Servo's pages don't care.
    pub fn window_moved(&self) {
        #[cfg(webview2)]
        if let Some(EngineController::WebView2(ctrl)) = self.controller.as_ref() {
            ctrl.engine().window_moved();
        }
    }

    /// Latest cursor requested by the active web page.
    #[cfg(pages)]
    #[must_use]
    pub fn page_cursor(&self) -> PageCursor {
        match self.controller.as_ref() {
            #[cfg(servo)]
            Some(EngineController::Servo(ctrl)) => ctrl.engine().active_cursor(),
            #[cfg(webview2)]
            Some(EngineController::WebView2(ctrl)) => ctrl.engine().active_cursor(),
            _ => PageCursor::Default,
        }
    }

    fn restore_session(&mut self) -> Result<usize, RuntimeError> {
        let now = unix_now();
        match self.controller.as_mut() {
            Some(controller) => each!(controller, ctrl => ctrl.restore_session(now)),
            None => Ok(0),
        }
    }

    fn run(&mut self, command: BrowserCommand) {
        let now = unix_now();
        let res = match self.controller.as_mut() {
            Some(controller) => each!(controller, ctrl => ctrl.dispatch(command, now)),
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
        if let Some(controller) = self.controller.as_mut() {
            each!(controller, ctrl => ctrl.reclaim_memory());
        }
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
                has_record: turn.has_record,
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
            has_record: message.has_record,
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

    fn storage_mut(&mut self) -> &mut Storage {
        match self.controller.as_mut() {
            Some(controller) => each!(controller, ctrl => ctrl.storage_mut()),
            None => unreachable!("controller is always present"),
        }
    }

    fn snapshot(&self) -> blitz_runtime::BrowserSnapshot {
        match self.controller.as_ref() {
            Some(controller) => each!(controller, ctrl => ctrl.snapshot()),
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
            Some(controller) => each!(controller, ctrl => {
                (ctrl.list_bookmarks()?, ctrl.recent_history(HISTORY_LIMIT)?)
            }),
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
            has_record: !from_user,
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
