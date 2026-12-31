//! Unified Core Backend controller facade for Blitz.
//!
//! UI layers (e.g. a future `blitz-ui` / `blitz-app` built from Figma designs) interact
//! exclusively with [`BrowserController`] by dispatching [`BrowserCommand`]s and reading
//! immutable [`BrowserSnapshot`] state without coupling to SQLite, hibernation rules,
//! or Servo engine internals.

use std::collections::HashMap;
use std::rc::Rc;

use blitz_adblock::{CompiledList, ContentBlocker, FilterError, FilterList};
use blitz_config::{BlitzConfig, SearchEngine};
use blitz_core::{BoundedCache, TabId, TabManager, TabPolicy, TabState};
use blitz_engine::{
    EngineError, EngineEvent, FindStep, Found, IsolationMode, PageCursor, ViewportRect, WebEngine,
};
use blitz_storage::{Bookmark, HistoryEntry, SavedSessionTab, Storage, StorageError};
use thiserror::Error;

/// Backend crates re-exported so UI crates only need to depend on `blitz-runtime`.
pub use {blitz_adblock, blitz_config, blitz_core, blitz_engine, blitz_storage};

/// Errors emitted by backend controller commands.
#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error("storage error: {0}")]
    Storage(#[from] StorageError),
    #[error("engine error: {0}")]
    Engine(#[from] EngineError),
    #[error("ad blocker error: {0}")]
    Filters(#[from] FilterError),
    #[error("tab {0:?} does not exist")]
    UnknownTab(TabId),
}

/// Commands sent from a UI shell (or CLI test harness) to the Blitz core backend.
#[derive(Debug, Clone, PartialEq)]
pub enum BrowserCommand {
    /// Open a new tab; when `activate` is `false` and lazy loading is enabled, no WebView is allocated yet.
    OpenTab {
        url: String,
        title: Option<String>,
        activate: bool,
    },
    /// Close a tab and tear down its WebView if live.
    CloseTab(TabId),
    /// Focus/activate a tab, hydrating it if unloaded or hibernated.
    ActivateTab(TabId),
    /// Navigate a tab using a raw omnibox input (URL or search query).
    Navigate { tab_id: TabId, input: String },
    /// Navigate one step backward in a tab's navigation stack.
    GoBack(TabId),
    /// Navigate one step forward in a tab's navigation stack.
    GoForward(TabId),
    /// Reload the active URL in a tab (hydrating it if needed).
    Reload(TabId),
    /// Pin or unpin a tab (pinned tabs are exempt from automatic hibernation).
    SetPinned { tab_id: TabId, pinned: bool },
    /// Update a tab's vertical scroll offset for hibernation/session restoration.
    SetScrollY { tab_id: TabId, scroll_y: f32 },
    /// Update the logical/physical viewport size reported by the UI layout engine.
    ResizeViewport(ViewportRect),
    /// Add a bookmark if absent, or remove it if already bookmarked.
    ToggleBookmark {
        url: String,
        title: String,
        folder: String,
    },
    /// Switch the active omnibox search engine (Google or `DuckDuckGo`).
    SetSearchEngine(SearchEngine),
    /// Make the active page larger or smaller, and other pages of its site with it. Lasts until
    /// Blitz restarts.
    Zoom(ZoomStep),
    /// Look for text in the active page and show a match. [`BrowserSnapshot::found`] has the result.
    Find { text: String, step: FindStep },
    /// Pause or resume the ad blocker for every site. Lasts until Blitz restarts.
    SetBlockingPaused(bool),
    /// Run an idle sweep to hibernate inactive background tabs and reclaim engine RAM.
    TickHibernation,
    /// Persist open tabs to SQLite for lazy startup restore.
    SaveSession,
}

/// How to change the size of a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoomStep {
    In,
    Out,
    Reset,
}

/// The sizes a page can have, in percent. The same steps as in other browsers.
const ZOOM_LEVELS: [u16; 15] = [
    30, 50, 67, 80, 90, 100, 110, 120, 133, 150, 170, 200, 240, 300, 500,
];
const NORMAL_ZOOM: u16 = 100;

impl ZoomStep {
    fn from(self, percent: u16) -> u16 {
        let mut levels = ZOOM_LEVELS.into_iter();
        match self {
            Self::In => levels.find(|level| *level > percent),
            Self::Out => levels.rfind(|level| *level < percent),
            Self::Reset => Some(NORMAL_ZOOM),
        }
        .unwrap_or(percent)
    }
}

/// Domain events returned after dispatching a [`BrowserCommand`].
#[derive(Debug, Clone, PartialEq)]
pub enum BrowserEvent {
    TabOpened(TabId),
    TabClosed(TabId),
    TabActivated {
        tab_id: TabId,
        restored_scroll_y: f32,
        hydrated: bool,
    },
    Navigated {
        tab_id: TabId,
        url: String,
    },
    TabsHibernated(Vec<TabId>),
    BookmarkToggled {
        url: String,
        bookmarked: bool,
    },
    SearchEngineChanged(SearchEngine),
    SessionSaved {
        tab_count: usize,
    },
}

/// Read-only view of a single tab exposed to the UI layer.
#[derive(Debug, Clone, PartialEq)]
pub struct TabSnapshot {
    pub id: TabId,
    pub url: String,
    pub title: String,
    pub state: TabState,
    pub pinned: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
}

/// What the ad blocker is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProtectionSnapshot {
    /// The web engine cancels the requests the blocker rejects.
    pub connected: bool,
    /// Every filter list is loaded.
    pub filters_ready: bool,
    /// Counts since Blitz started.
    pub ads_blocked: u32,
    pub trackers_blocked: u32,
}

/// Read-only snapshot of the entire backend state for UI rendering.
#[derive(Debug, Clone, PartialEq)]
pub struct BrowserSnapshot {
    pub tabs: Vec<TabSnapshot>,
    pub active_tab: Option<TabId>,
    pub active_url: String,
    /// Size of the active page in percent, or `None` if it is not a web page.
    pub zoom_percent: Option<u16>,
    /// Result of the last search in the active page, until that page changes.
    pub found: Option<Found>,
    pub search_engine: SearchEngine,
    pub live_tab_count: usize,
    pub live_webview_count: usize,
    pub engine_backend: &'static str,
    pub isolation_mode: IsolationMode,
    pub cache_entries: usize,
    pub cache_bytes: usize,
    pub cache_max_bytes: usize,
    pub protection: ProtectionSnapshot,
}

/// Summary of UI-relevant changes observed while pumping the live rendering engine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EngineSync {
    /// Tab metadata (URL, title, history) changed and UI layout should refresh.
    pub ui_changed: bool,
    /// The active web page produced a new GPU frame to repaint.
    pub frame_ready: bool,
    /// Updated cursor requested by web page content under the pointer.
    pub cursor: Option<PageCursor>,
}

/// Core backend orchestrator combining configuration, SQLite persistence,
/// tab hibernation, bounded memory caching, and the `WebEngine` boundary.
#[derive(Debug)]
pub struct BrowserController<E: WebEngine> {
    config: BlitzConfig,
    storage: Storage,
    tabs: TabManager,
    cache: BoundedCache<String, Vec<u8>>,
    engine: E,
    /// Shared with `engine`, which asks it about every request.
    blocker: Rc<ContentBlocker>,
    viewport: ViewportRect,
    /// Sites whose pages are not shown at their normal size, with the size in percent.
    zooms: HashMap<String, u16>,
    /// Result of the last search, and the tab it was in.
    found: Option<(TabId, Found)>,
}

impl<E: WebEngine> BrowserController<E> {
    /// Construct a new [`BrowserController`] backed by `config`, `storage`, and `engine`.
    #[must_use]
    pub fn new(config: BlitzConfig, storage: Storage, mut engine: E) -> Self {
        let blocker = Rc::new(ContentBlocker::default());
        engine.attach_blocker(Rc::clone(&blocker));
        let viewport = ViewportRect {
            x: 0,
            y: 0,
            width: config.ui.window_width,
            height: config.ui.window_height,
        };
        let tabs = TabManager::new(TabPolicy::from(&config.performance));
        let cache = BoundedCache::new(
            config.performance.max_cache_entries,
            config.max_memory_cache_bytes(),
        );
        Self {
            config,
            storage,
            tabs,
            cache,
            engine,
            blocker,
            viewport,
            zooms: HashMap::new(),
            found: None,
        }
    }

    /// Borrow active configuration.
    #[must_use]
    pub const fn config(&self) -> &BlitzConfig {
        &self.config
    }

    /// Consume this controller and return its configuration and open SQLite storage
    /// (used when upgrading from the pre-window mock shell to a live Servo engine).
    #[must_use]
    pub fn into_parts(self) -> (BlitzConfig, Storage) {
        (self.config, self.storage)
    }

    /// Borrow the underlying rendering engine.
    #[must_use]
    pub const fn engine(&self) -> &E {
        &self.engine
    }

    /// Mutably borrow the underlying rendering engine.
    #[must_use]
    pub const fn engine_mut(&mut self) -> &mut E {
        &mut self.engine
    }

    /// Whether the active engine paints live web pages into the viewport.
    #[must_use]
    pub fn engine_paints_page(&self) -> bool {
        self.engine.paints_page()
    }

    /// Update `HiDPI` scale factor across all live engine WebViews.
    pub fn set_scale_factor(&mut self, scale: f32) {
        self.engine.set_scale_factor(scale);
    }

    /// Restore previously saved session tabs lazily from SQLite (zero WebViews until focused).
    ///
    /// Activates the first restored tab automatically if any tabs were persisted.
    pub fn restore_session(&mut self, now_secs: u64) -> Result<usize, RuntimeError> {
        if !self.config.general.restore_session {
            return Ok(0);
        }
        let saved = self.storage.load_session_tabs()?;
        if saved.is_empty() {
            return Ok(0);
        }
        let mut first_id = None;
        for tab in &saved {
            let id = self.tabs.restore_lazy_tab_with_history(
                &tab.url,
                &tab.title,
                tab.pinned,
                tab.scroll_y,
                tab.history.clone(),
                tab.history_index,
                now_secs,
            );
            if first_id.is_none() {
                first_id = Some(id);
            }
        }
        if let Some(id) = first_id {
            let _ = self.dispatch(BrowserCommand::ActivateTab(id), now_secs)?;
        }
        Ok(saved.len())
    }

    /// Dispatch a [`BrowserCommand`] from the UI or host loop.
    pub fn dispatch(
        &mut self,
        command: BrowserCommand,
        now_secs: u64,
    ) -> Result<Vec<BrowserEvent>, RuntimeError> {
        self.update_typed_text();
        let events = self.run(command, now_secs);
        self.apply_zoom();
        events
    }

    fn run(
        &mut self,
        command: BrowserCommand,
        now_secs: u64,
    ) -> Result<Vec<BrowserEvent>, RuntimeError> {
        match command {
            BrowserCommand::OpenTab {
                url,
                title,
                activate,
            } => self.handle_open_tab(&url, title, activate, now_secs),
            BrowserCommand::CloseTab(id) => self.handle_close_tab(id, now_secs),
            BrowserCommand::ActivateTab(id) => self.handle_activate_tab(id, now_secs),
            BrowserCommand::Navigate { tab_id, input } => {
                self.handle_navigate(tab_id, &input, now_secs)
            }
            BrowserCommand::GoBack(id) => self.handle_history_step(id, true, now_secs),
            BrowserCommand::GoForward(id) => self.handle_history_step(id, false, now_secs),
            BrowserCommand::Reload(id) => self.handle_reload(id),
            BrowserCommand::SetPinned { tab_id, pinned } => {
                if !self.tabs.set_pinned(tab_id, pinned) {
                    return Err(RuntimeError::UnknownTab(tab_id));
                }
                Ok(Vec::new())
            }
            BrowserCommand::SetScrollY { tab_id, scroll_y } => {
                if !self.tabs.set_scroll_y(tab_id, scroll_y) {
                    return Err(RuntimeError::UnknownTab(tab_id));
                }
                Ok(Vec::new())
            }
            BrowserCommand::ResizeViewport(rect) => {
                self.viewport = rect;
                if let Some(active) = self.tabs.active_tab_id() {
                    let _ = self.engine.resize(active, rect);
                }
                Ok(Vec::new())
            }
            BrowserCommand::ToggleBookmark { url, title, folder } => {
                self.handle_toggle_bookmark(&url, &title, &folder, now_secs)
            }
            BrowserCommand::SetSearchEngine(engine) => {
                self.config.general.set_search_engine(engine);
                Ok(vec![BrowserEvent::SearchEngineChanged(engine)])
            }
            BrowserCommand::Zoom(step) => {
                self.zoom(step);
                Ok(Vec::new())
            }
            BrowserCommand::Find { text, step } => {
                if let (Some(tab_id), Some(_)) = (self.tabs.active_tab_id(), self.active_zoom()) {
                    self.engine.find(tab_id, &text, step);
                }
                Ok(Vec::new())
            }
            BrowserCommand::SetBlockingPaused(paused) => {
                self.blocker.set_paused(paused);
                Ok(Vec::new())
            }
            BrowserCommand::TickHibernation => Ok(self.handle_hibernation_tick(now_secs)),
            BrowserCommand::SaveSession => self.handle_save_session(),
        }
    }

    /// Pump the underlying rendering engine event loop.
    pub fn spin_engine(&mut self) {
        self.engine.spin_event_loop();
    }

    /// Pump the engine event loop and reconcile asynchronous WebView events (in-page link
    /// navigations, page titles, cursors, and frame readiness) into [`TabManager`] & SQLite.
    pub fn spin_and_sync(&mut self, now_secs: u64) -> Result<EngineSync, RuntimeError> {
        self.engine.spin_event_loop();
        let events = self.engine.drain_events();
        let mut sync = EngineSync::default();
        let mut session_dirty = false;

        for event in events {
            match event {
                EngineEvent::TitleChanged { tab_id, title } => {
                    if self.tabs.set_title(tab_id, title) {
                        sync.ui_changed = true;
                        session_dirty = true;
                    }
                }
                EngineEvent::UrlChanged {
                    tab_id,
                    url,
                    replace_current,
                } => {
                    if let Some(tab) = self.tabs.tab(tab_id)
                        && tab.url != url
                    {
                        let title = derive_title_from_url(&url);
                        if replace_current {
                            self.tabs.replace_current_url(tab_id, &url, &title);
                        } else {
                            self.tabs.navigate(tab_id, &url, &title);
                        }
                        self.record_visit_if_navigable(&url, &title, now_secs)?;
                        sync.ui_changed = true;
                        session_dirty = true;
                    }
                }
                EngineEvent::Found { tab_id, found } => {
                    self.found = Some((tab_id, found));
                    sync.ui_changed = true;
                }
                EngineEvent::LoadStatusChanged { tab_id, loading } => {
                    if loading && self.found.is_some_and(|(tab, _)| tab == tab_id) {
                        self.found = None;
                    }
                    sync.ui_changed = true;
                }
                EngineEvent::ContentBlocked => {
                    sync.ui_changed = true;
                }
                EngineEvent::CursorChanged { tab_id, cursor } => {
                    if self.tabs.active_tab_id() == Some(tab_id) {
                        sync.cursor = Some(cursor);
                    }
                }
                EngineEvent::NewFrameReady { tab_id } => {
                    if self.tabs.active_tab_id() == Some(tab_id) {
                        sync.frame_ready = true;
                    }
                }
                EngineEvent::OpenNewTab { url } => {
                    let _ = self.handle_open_tab(&url, None, true, now_secs)?;
                    sync.ui_changed = true;
                    session_dirty = true;
                }
            }
        }

        if session_dirty {
            self.apply_zoom();
            let _ = self.handle_save_session()?;
        }
        Ok(sync)
    }

    /// Build a UI-ready immutable snapshot of current backend state.
    #[must_use]
    pub fn snapshot(&self) -> BrowserSnapshot {
        let tabs = self
            .tabs
            .tabs()
            .iter()
            .map(|t| TabSnapshot {
                id: t.id,
                url: t.url.clone(),
                title: t.title.clone(),
                state: t.state,
                pinned: t.pinned,
                can_go_back: t.can_go_back(),
                can_go_forward: t.can_go_forward(),
            })
            .collect();
        let active_url = self
            .tabs
            .active_tab()
            .map(|t| t.url.clone())
            .unwrap_or_default();

        BrowserSnapshot {
            tabs,
            active_tab: self.tabs.active_tab_id(),
            active_url,
            zoom_percent: self.active_zoom(),
            found: self.active_found(),
            search_engine: self.config.general.search_engine(),
            live_tab_count: self.tabs.live_tab_count(),
            live_webview_count: self.engine.live_view_count(),
            engine_backend: self.engine.backend_name(),
            isolation_mode: self.engine.isolation_mode(),
            cache_entries: self.cache.len(),
            cache_bytes: self.cache.total_bytes(),
            cache_max_bytes: self.cache.max_bytes(),
            protection: ProtectionSnapshot {
                connected: self.engine.blocks_requests(),
                filters_ready: self.blocker.is_ready(),
                ads_blocked: self.blocker.blocked(FilterList::Ads),
                trackers_blocked: self.blocker.blocked(FilterList::Trackers),
            },
        }
    }

    /// Start blocking with `filters`, replacing an older version of the same list.
    pub fn load_filters(&self, filters: &CompiledList) -> Result<(), RuntimeError> {
        Ok(self.blocker.load(filters)?)
    }

    /// Store an asset (e.g. favicon or thumbnail bytes) inside the bounded memory cache.
    pub fn cache_put(&mut self, key: impl Into<String>, value: Vec<u8>) -> bool {
        self.cache.insert(key.into(), value)
    }

    /// Fetch a cached asset by key, updating LRU recency.
    pub fn cache_get(&mut self, key: &str) -> Option<&[u8]> {
        self.cache.get(&key.to_string()).map(Vec::as_slice)
    }

    /// The profile's storage, for features that keep data of their own.
    pub const fn storage_mut(&mut self) -> &mut Storage {
        &mut self.storage
    }

    /// List all persisted bookmarks from SQLite.
    pub fn list_bookmarks(&self) -> Result<Vec<Bookmark>, RuntimeError> {
        Ok(self.storage.list_bookmarks()?)
    }

    /// Search persisted browsing history in SQLite.
    pub fn search_history(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>, RuntimeError> {
        Ok(self.storage.search_history(query, limit)?)
    }

    /// Fetch most recent browsing history entries from SQLite.
    pub fn recent_history(&self, limit: usize) -> Result<Vec<HistoryEntry>, RuntimeError> {
        Ok(self.storage.recent_history(limit)?)
    }

    /// Load raw saved session tabs persisted in SQLite.
    pub fn saved_session_tabs(&self) -> Result<Vec<SavedSessionTab>, RuntimeError> {
        Ok(self.storage.load_session_tabs()?)
    }

    /// Resolve omnibox text into either a normalized URL or a configured search-engine URL.
    ///
    /// Classifies explicit schemes, `localhost`, IPv4/IPv6 + optional port, and valid domain
    /// labels (rejecting numeric strings like `3.14` or version strings like `v1.2`) as URLs,
    /// and RFC 3986 percent-encodes everything else into the configured search engine (Google by default).
    #[must_use]
    pub fn resolve_omnibox_input(&self, raw: &str) -> String {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return self.config.general.homepage.clone();
        }

        if let Some(scheme_url) = self.normalize_explicit_scheme(trimmed) {
            return scheme_url;
        }

        if looks_like_schemeless_url(trimmed) {
            if is_local_host(trimmed) {
                return format!("http://{trimmed}");
            }
            return format!("https://{trimmed}");
        }

        let encoded = encode_query_component(trimmed);
        self.config
            .general
            .search_engine_template
            .replace("{query}", &encoded)
    }

    fn normalize_explicit_scheme(&self, trimmed: &str) -> Option<String> {
        if trimmed.starts_with("https://")
            || trimmed.starts_with("about:")
            || trimmed.starts_with("data:")
            || trimmed.starts_with("file://")
        {
            return Some(trimmed.to_string());
        }
        if let Some(rest) = trimmed.strip_prefix("http://") {
            if self.config.security.https_first && !is_local_host(rest) {
                return Some(format!("https://{rest}"));
            }
            return Some(trimmed.to_string());
        }
        None
    }

    /// Reclaim idle memory across SQLite, hibernated tab metadata, and engine DNS/caches.
    pub fn reclaim_memory(&mut self) {
        self.tabs.shrink_hibernated_memory();
        self.engine.reclaim_memory();
        let _ = self.storage.reclaim_memory();
    }

    /// Free what the engine can build again, once the page has gone quiet or can't be seen.
    pub fn release_idle_memory(&mut self) {
        self.engine.release_idle_memory();
    }

    fn active_found(&self) -> Option<Found> {
        let (tab_id, found) = self.found?;
        (self.tabs.active_tab_id() == Some(tab_id)).then_some(found)
    }

    /// The size of the active page in percent, or `None` if it is not a web page.
    fn active_zoom(&self) -> Option<u16> {
        let site = site_of(&self.tabs.active_tab()?.url)?;
        Some(self.zooms.get(site).copied().unwrap_or(NORMAL_ZOOM))
    }

    fn zoom(&mut self, step: ZoomStep) {
        let Some(percent) = self.active_zoom() else {
            return;
        };
        let Some(site) = self.tabs.active_tab().and_then(|tab| site_of(&tab.url)) else {
            return;
        };
        match step.from(percent) {
            NORMAL_ZOOM => self.zooms.remove(site),
            other => self.zooms.insert(site.to_string(), other),
        };
    }

    /// Give the active page the size its site has. Other tabs get theirs once they are active.
    fn apply_zoom(&mut self) {
        if let (Some(tab_id), Some(percent)) = (self.tabs.active_tab_id(), self.active_zoom()) {
            self.engine.set_page_zoom(tab_id, percent);
        }
    }

    fn handle_open_tab(
        &mut self,
        raw_url: &str,
        title: Option<String>,
        activate: bool,
        now_secs: u64,
    ) -> Result<Vec<BrowserEvent>, RuntimeError> {
        let resolved = self.resolve_omnibox_input(raw_url);
        let tab_title = title.unwrap_or_else(|| derive_title_from_url(&resolved));
        let (tab_id, evicted) = self
            .tabs
            .open_tab(&resolved, &tab_title, activate, now_secs);

        let mut events = vec![BrowserEvent::TabOpened(tab_id)];
        if !evicted.is_empty() {
            for evicted_id in &evicted {
                self.engine.destroy_webview(*evicted_id);
            }
            self.reclaim_memory();
            events.push(BrowserEvent::TabsHibernated(evicted));
        }

        if activate {
            self.engine
                .create_webview(tab_id, &resolved, self.viewport)?;
            self.engine.set_active_tab(Some(tab_id));
            self.record_visit_if_navigable(&resolved, &tab_title, now_secs)?;
            events.push(BrowserEvent::TabActivated {
                tab_id,
                restored_scroll_y: 0.0,
                hydrated: true,
            });
        }

        Ok(events)
    }

    fn handle_close_tab(
        &mut self,
        id: TabId,
        now_secs: u64,
    ) -> Result<Vec<BrowserEvent>, RuntimeError> {
        if self.tabs.tab(id).is_none() {
            return Err(RuntimeError::UnknownTab(id));
        }
        self.engine.destroy_webview(id);
        let mut events = vec![BrowserEvent::TabClosed(id)];

        if let Some(next) = self.tabs.close_tab(id, now_secs) {
            if !next.hibernated_tabs.is_empty() {
                for evicted_id in &next.hibernated_tabs {
                    self.engine.destroy_webview(*evicted_id);
                }
                events.push(BrowserEvent::TabsHibernated(next.hibernated_tabs));
            }
            self.reclaim_memory();
            if next.needs_engine_load
                && let Some(tab) = self.tabs.tab(next.tab_id)
            {
                let url = tab.url.clone();
                self.engine
                    .create_webview(next.tab_id, &url, self.viewport)?;
            }
            self.engine.set_active_tab(Some(next.tab_id));
            events.push(BrowserEvent::TabActivated {
                tab_id: next.tab_id,
                restored_scroll_y: next.restored_scroll_y,
                hydrated: next.needs_engine_load,
            });
        } else {
            self.reclaim_memory();
            self.engine.set_active_tab(self.tabs.active_tab_id());
        }
        Ok(events)
    }

    fn handle_activate_tab(
        &mut self,
        id: TabId,
        now_secs: u64,
    ) -> Result<Vec<BrowserEvent>, RuntimeError> {
        let activation = self
            .tabs
            .activate_tab(id, now_secs)
            .ok_or(RuntimeError::UnknownTab(id))?;
        let mut events = Vec::new();

        if !activation.hibernated_tabs.is_empty() {
            for evicted_id in &activation.hibernated_tabs {
                self.engine.destroy_webview(*evicted_id);
            }
            self.reclaim_memory();
            events.push(BrowserEvent::TabsHibernated(activation.hibernated_tabs));
        }

        if activation.needs_engine_load
            && let Some(tab) = self.tabs.tab(id)
        {
            let url = tab.url.clone();
            let title = tab.title.clone();
            self.engine.create_webview(id, &url, self.viewport)?;
            self.record_visit_if_navigable(&url, &title, now_secs)?;
        }
        self.engine.set_active_tab(Some(id));

        events.push(BrowserEvent::TabActivated {
            tab_id: id,
            restored_scroll_y: activation.restored_scroll_y,
            hydrated: activation.needs_engine_load,
        });
        Ok(events)
    }

    fn handle_navigate(
        &mut self,
        tab_id: TabId,
        input: &str,
        now_secs: u64,
    ) -> Result<Vec<BrowserEvent>, RuntimeError> {
        let Some(tab_state) = self.tabs.tab(tab_id).map(|t| t.state) else {
            return Err(RuntimeError::UnknownTab(tab_id));
        };
        let resolved = self.resolve_omnibox_input(input);
        let title = derive_title_from_url(&resolved);

        self.tabs.navigate(tab_id, &resolved, &title);
        if tab_state.is_live() {
            self.engine.navigate(tab_id, &resolved)?;
        } else {
            self.engine
                .create_webview(tab_id, &resolved, self.viewport)?;
        }
        self.record_visit_if_navigable(&resolved, &title, now_secs)?;

        Ok(vec![BrowserEvent::Navigated {
            tab_id,
            url: resolved,
        }])
    }

    fn handle_history_step(
        &mut self,
        tab_id: TabId,
        back: bool,
        now_secs: u64,
    ) -> Result<Vec<BrowserEvent>, RuntimeError> {
        if self.tabs.tab(tab_id).is_none() {
            return Err(RuntimeError::UnknownTab(tab_id));
        }
        let target = if back {
            self.tabs.go_back(tab_id).map(str::to_owned)
        } else {
            self.tabs.go_forward(tab_id).map(str::to_owned)
        };

        let Some(url) = target else {
            return Ok(Vec::new());
        };
        let title = derive_title_from_url(&url);
        self.tabs.set_title(tab_id, title.clone());
        self.engine.navigate(tab_id, &url)?;
        self.record_visit_if_navigable(&url, &title, now_secs)?;

        Ok(vec![BrowserEvent::Navigated { tab_id, url }])
    }

    fn record_visit_if_navigable(
        &self,
        url: &str,
        title: &str,
        now_secs: u64,
    ) -> Result<(), RuntimeError> {
        if !url.starts_with("about:") {
            self.storage.record_visit(url, title, unix_i64(now_secs))?;
        }
        Ok(())
    }

    fn handle_reload(&mut self, tab_id: TabId) -> Result<Vec<BrowserEvent>, RuntimeError> {
        let Some(tab) = self.tabs.tab(tab_id) else {
            return Err(RuntimeError::UnknownTab(tab_id));
        };
        let url = tab.url.clone();
        if tab.state.is_live() {
            self.engine.reload(tab_id, &url)?;
        } else {
            self.engine.create_webview(tab_id, &url, self.viewport)?;
        }
        Ok(vec![BrowserEvent::Navigated { tab_id, url }])
    }

    fn handle_toggle_bookmark(
        &mut self,
        url: &str,
        title: &str,
        folder: &str,
        now_secs: u64,
    ) -> Result<Vec<BrowserEvent>, RuntimeError> {
        let removed = self.storage.remove_bookmark(url)?;
        let bookmarked = if removed {
            false
        } else {
            self.storage
                .upsert_bookmark(url, title, folder, unix_i64(now_secs))?;
            true
        };
        Ok(vec![BrowserEvent::BookmarkToggled {
            url: url.to_string(),
            bookmarked,
        }])
    }

    fn handle_hibernation_tick(&mut self, now_secs: u64) -> Vec<BrowserEvent> {
        let hibernated = self.tabs.hibernate_idle_tabs(now_secs);
        if hibernated.is_empty() {
            return Vec::new();
        }
        for tab_id in &hibernated {
            self.engine.destroy_webview(*tab_id);
        }
        self.reclaim_memory();
        vec![BrowserEvent::TabsHibernated(hibernated)]
    }

    /// Any command may put tabs to sleep, so find out first which ones must stay awake.
    fn update_typed_text(&mut self) {
        let engine = &self.engine;
        self.tabs.update_typed_text(|id| engine.has_typed_text(id));
    }

    /// Put the oldest background tab to sleep if Blitz uses more memory than the budget allows.
    /// Says whether it did. The memory comes back a few seconds later, so wait before asking again.
    pub fn sleep_tab_over_budget(&mut self, used_bytes: u64, now_secs: u64) -> bool {
        /// Going back to the tab one just left should not load it again.
        const JUST_LEFT_SECS: u64 = 5;

        let budget = self.config.performance.memory_budget_mb * 1024 * 1024;
        if budget == 0 || used_bytes <= budget {
            return false;
        }
        self.update_typed_text();
        let Some(tab_id) = self.tabs.hibernate_oldest_tab(now_secs, JUST_LEFT_SECS) else {
            return false;
        };
        self.engine.destroy_webview(tab_id);
        self.reclaim_memory();
        true
    }

    fn handle_save_session(&mut self) -> Result<Vec<BrowserEvent>, RuntimeError> {
        const MAX_PERSISTED_HISTORY: usize = 25;

        let saved: Vec<SavedSessionTab> = self
            .tabs
            .tabs()
            .iter()
            .enumerate()
            .map(|(idx, tab)| {
                let stack = tab.history();
                let start = stack.len().saturating_sub(MAX_PERSISTED_HISTORY);
                let history: Vec<String> = stack[start..].iter().map(ToString::to_string).collect();
                let history_index = tab
                    .history_index()
                    .saturating_sub(start)
                    .min(history.len().saturating_sub(1));
                SavedSessionTab {
                    url: tab.url.clone(),
                    title: tab.title.clone(),
                    pinned: tab.pinned,
                    scroll_y: tab.scroll_y,
                    position: i64::try_from(idx).unwrap_or(i64::MAX),
                    history,
                    history_index,
                }
            })
            .collect();
        let tab_count = saved.len();
        self.storage.save_session_tabs(&saved)?;
        Ok(vec![BrowserEvent::SessionSaved { tab_count }])
    }
}

fn is_local_host(host_and_path: &str) -> bool {
    let authority = host_and_path.split(['/', '?', '#']).next().unwrap_or("");
    let host = strip_port(authority);
    host.eq_ignore_ascii_case("localhost")
        || host == "127.0.0.1"
        || host == "::1"
        || host.ends_with(".localhost")
}

fn looks_like_schemeless_url(input: &str) -> bool {
    if input.contains(char::is_whitespace) {
        return false;
    }
    let authority = input.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.starts_with('.') || authority.ends_with('.') {
        return false;
    }

    let host = strip_port(authority);
    if host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }

    let Some((_, tld)) = host.rsplit_once('.') else {
        return false;
    };
    if tld.len() < 2 || !tld.chars().all(|c| c.is_ascii_alphabetic()) {
        return false;
    }

    host.split('.').all(|label| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

fn strip_port(authority: &str) -> &str {
    if let Some(rest) = authority.strip_prefix('[')
        && let Some((ipv6, _)) = rest.split_once(']')
    {
        return ipv6;
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => host,
        _ => authority,
    }
}

fn encode_query_component(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len() + 8);
    for &byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            b' ' => out.push('+'),
            other => {
                out.push('%');
                out.push(char::from(HEX[usize::from(other >> 4)]));
                out.push(char::from(HEX[usize::from(other & 0x0F)]));
            }
        }
    }
    out
}

fn unix_i64(secs: u64) -> i64 {
    i64::try_from(secs).unwrap_or(i64::MAX)
}

fn derive_title_from_url(url: &str) -> String {
    if url == "about:newtab" {
        return "New tab".to_string();
    }
    url.strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url)
        .split('/')
        .next()
        .filter(|host| !host.is_empty())
        .unwrap_or(url)
        .to_string()
}

/// The host and port of a web page's address, or `None` for Blitz's own pages.
fn site_of(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    authority.rsplit('@').next().filter(|site| !site.is_empty())
}

#[cfg(test)]
mod tests {
    use blitz_engine::{EngineConfig, MockEngine};

    use blitz_adblock::{ResourceKind, Verdict};

    use super::*;

    fn test_controller() -> BrowserController<MockEngine> {
        let mut config = BlitzConfig::default();
        config.performance.hibernate_after_secs = 60;
        config.performance.max_live_tabs = 2;
        let storage = Storage::open_in_memory().expect("in-memory sqlite");
        let engine = MockEngine::new(EngineConfig::from(&config.security));
        BrowserController::new(config, storage, engine)
    }

    #[test]
    fn end_to_end_navigation_history_bookmarks_and_hibernation() {
        let mut ctrl = test_controller();

        // Open active tab and lazy background tab.
        ctrl.dispatch(
            BrowserCommand::OpenTab {
                url: "servo.org".to_string(),
                title: Some("Servo".to_string()),
                activate: true,
            },
            10,
        )
        .expect("open active tab");

        ctrl.dispatch(
            BrowserCommand::OpenTab {
                url: "rust-lang.org".to_string(),
                title: Some("Rust".to_string()),
                activate: false,
            },
            11,
        )
        .expect("open lazy tab");

        let snap = ctrl.snapshot();
        assert_eq!(snap.tabs.len(), 2);
        assert_eq!(snap.live_tab_count, 1);
        assert_eq!(snap.live_webview_count, 1);
        assert_eq!(snap.active_url, "https://servo.org");

        // Omnibox search query resolves via configured Google search template.
        let active_id = snap.active_tab.expect("active tab");
        ctrl.dispatch(
            BrowserCommand::Navigate {
                tab_id: active_id,
                input: "servo rust browser".to_string(),
            },
            15,
        )
        .expect("search query");
        assert_eq!(
            ctrl.snapshot().active_url,
            "https://www.google.com/search?q=servo+rust+browser"
        );

        // Back / forward navigation works and updates engine.
        ctrl.dispatch(BrowserCommand::GoBack(active_id), 20)
            .expect("go back");
        assert_eq!(ctrl.snapshot().active_url, "https://servo.org");
        assert!(ctrl.snapshot().tabs[0].can_go_forward);

        // Toggle bookmark on and off in SQLite.
        let added = ctrl
            .dispatch(
                BrowserCommand::ToggleBookmark {
                    url: "https://servo.org".to_string(),
                    title: "Servo".to_string(),
                    folder: "engines".to_string(),
                },
                25,
            )
            .expect("add bookmark");
        assert_eq!(
            added,
            vec![BrowserEvent::BookmarkToggled {
                url: "https://servo.org".to_string(),
                bookmarked: true,
            }]
        );
        assert_eq!(ctrl.list_bookmarks().expect("list").len(), 1);

        // Activate lazy tab, record scroll on first tab, then trigger idle hibernation.
        let second_id = ctrl.snapshot().tabs[1].id;
        ctrl.dispatch(
            BrowserCommand::SetScrollY {
                tab_id: active_id,
                scroll_y: 320.0,
            },
            28,
        )
        .expect("save scroll");
        ctrl.dispatch(BrowserCommand::ActivateTab(second_id), 30)
            .expect("activate second tab");
        assert_eq!(ctrl.snapshot().live_webview_count, 2);

        let events = ctrl
            .dispatch(BrowserCommand::TickHibernation, 200)
            .expect("hibernate idle tabs");
        assert_eq!(events, vec![BrowserEvent::TabsHibernated(vec![active_id])]);
        assert_eq!(ctrl.snapshot().live_webview_count, 1);

        // Re-activating hibernated tab restores WebView + saved scroll offset.
        let restored = ctrl
            .dispatch(BrowserCommand::ActivateTab(active_id), 210)
            .expect("reactivate tab");
        assert_eq!(
            restored,
            vec![BrowserEvent::TabActivated {
                tab_id: active_id,
                restored_scroll_y: 320.0,
                hydrated: true,
            }]
        );
        assert_eq!(ctrl.snapshot().live_webview_count, 2);
    }

    #[test]
    fn saves_and_lazily_restores_session_across_restarts() {
        let mut ctrl = test_controller();
        ctrl.dispatch(
            BrowserCommand::OpenTab {
                url: "https://servo.org".to_string(),
                title: Some("Servo".to_string()),
                activate: true,
            },
            10,
        )
        .expect("open 1");
        ctrl.dispatch(
            BrowserCommand::OpenTab {
                url: "https://github.com/MiataPear/blitz".to_string(),
                title: Some("Blitz Repo".to_string()),
                activate: false,
            },
            11,
        )
        .expect("open 2");
        ctrl.dispatch(BrowserCommand::SaveSession, 12)
            .expect("save session");

        // Verify saved tabs from the same SQLite database restore lazily.
        let saved = ctrl.storage.load_session_tabs().expect("load saved");
        assert_eq!(saved.len(), 2);

        let mut storage2 = Storage::open_in_memory().expect("fresh db");
        storage2.save_session_tabs(&saved).expect("seed db");
        let cfg = BlitzConfig::default();
        let engine = MockEngine::new(EngineConfig::from(&cfg.security));
        let mut ctrl2 = BrowserController::new(cfg, storage2, engine);

        let count = ctrl2.restore_session(50).expect("restore session");
        assert_eq!(count, 2);
        let snap = ctrl2.snapshot();
        assert_eq!(snap.tabs.len(), 2);
        assert_eq!(snap.live_tab_count, 1);
        assert_eq!(snap.tabs[0].state, TabState::Active);
        assert_eq!(snap.tabs[1].state, TabState::Unloaded);
    }

    #[test]
    fn restored_session_preserves_back_and_forward_history_to_start_page() {
        let mut ctrl = test_controller();
        ctrl.dispatch(
            BrowserCommand::OpenTab {
                url: "about:newtab".to_string(),
                title: Some("New tab".to_string()),
                activate: true,
            },
            10,
        )
        .expect("open start page");
        let tab_id = ctrl.snapshot().active_tab.expect("active tab");
        ctrl.dispatch(
            BrowserCommand::Navigate {
                tab_id,
                input: "hello world".to_string(),
            },
            20,
        )
        .expect("search");
        assert_eq!(
            ctrl.snapshot().active_url,
            "https://www.google.com/search?q=hello+world"
        );
        ctrl.dispatch(BrowserCommand::SaveSession, 25)
            .expect("save session");

        let saved = ctrl.storage.load_session_tabs().expect("load saved");
        let mut storage2 = Storage::open_in_memory().expect("fresh db");
        storage2.save_session_tabs(&saved).expect("seed db");
        let cfg = BlitzConfig::default();
        let engine = MockEngine::new(EngineConfig::from(&cfg.security));
        let mut ctrl2 = BrowserController::new(cfg, storage2, engine);

        ctrl2.restore_session(50).expect("restore");
        let restored_tab = ctrl2.snapshot().tabs[0].clone();
        assert!(restored_tab.can_go_back);
        assert!(!restored_tab.can_go_forward);

        ctrl2
            .dispatch(BrowserCommand::GoBack(restored_tab.id), 60)
            .expect("go back to start page");
        let after_back = ctrl2.snapshot();
        assert_eq!(after_back.active_url, "about:newtab");
        assert_eq!(after_back.tabs[0].title, "New tab");
        assert!(after_back.tabs[0].can_go_forward);

        ctrl2
            .dispatch(BrowserCommand::GoForward(restored_tab.id), 70)
            .expect("go forward");
        assert_eq!(
            ctrl2.snapshot().active_url,
            "https://www.google.com/search?q=hello+world"
        );
    }

    #[test]
    fn internal_about_pages_are_excluded_from_sqlite_history() {
        let mut ctrl = test_controller();
        ctrl.dispatch(
            BrowserCommand::OpenTab {
                url: "about:newtab".to_string(),
                title: Some("New tab".to_string()),
                activate: true,
            },
            10,
        )
        .expect("open newtab");
        assert!(ctrl.recent_history(10).expect("history").is_empty());

        let tab_id = ctrl.snapshot().active_tab.expect("active tab");
        ctrl.dispatch(
            BrowserCommand::Navigate {
                tab_id,
                input: "https://servo.org".to_string(),
            },
            20,
        )
        .expect("navigate");
        let history = ctrl.recent_history(10).expect("history");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].url, "https://servo.org");
    }

    #[test]
    fn omnibox_classifies_urls_localhost_and_percent_encodes_google_queries() {
        let ctrl = test_controller();
        assert_eq!(
            ctrl.resolve_omnibox_input("C++ & Rust 100% #1"),
            "https://www.google.com/search?q=C%2B%2B+%26+Rust+100%25+%231"
        );
        assert_eq!(
            ctrl.resolve_omnibox_input("3.14"),
            "https://www.google.com/search?q=3.14"
        );
        assert_eq!(
            ctrl.resolve_omnibox_input("v1.2"),
            "https://www.google.com/search?q=v1.2"
        );
        assert_eq!(
            ctrl.resolve_omnibox_input("localhost:8080/api"),
            "http://localhost:8080/api"
        );
        assert_eq!(
            ctrl.resolve_omnibox_input("127.0.0.1:3000"),
            "http://127.0.0.1:3000"
        );
        assert_eq!(
            ctrl.resolve_omnibox_input("[::1]:8080"),
            "http://[::1]:8080"
        );
        assert_eq!(
            ctrl.resolve_omnibox_input("http://example.com/test"),
            "https://example.com/test"
        );
        assert_eq!(
            ctrl.resolve_omnibox_input("github.com/MiataPear/blitz"),
            "https://github.com/MiataPear/blitz"
        );
    }

    #[test]
    fn switching_search_engine_routes_queries_to_duckduckgo_and_back_to_google() {
        let mut ctrl = test_controller();
        assert_eq!(ctrl.snapshot().search_engine, SearchEngine::Google);
        assert_eq!(
            ctrl.resolve_omnibox_input("hello chat"),
            "https://www.google.com/search?q=hello+chat"
        );

        let events = ctrl
            .dispatch(
                BrowserCommand::SetSearchEngine(SearchEngine::DuckDuckGo),
                10,
            )
            .expect("switch to duckduckgo");
        assert_eq!(
            events,
            vec![BrowserEvent::SearchEngineChanged(SearchEngine::DuckDuckGo)]
        );
        assert_eq!(ctrl.snapshot().search_engine, SearchEngine::DuckDuckGo);
        assert_eq!(
            ctrl.resolve_omnibox_input("hello chat"),
            "https://duckduckgo.com/?q=hello+chat"
        );

        ctrl.dispatch(BrowserCommand::SetSearchEngine(SearchEngine::Google), 20)
            .expect("switch back to google");
        assert_eq!(ctrl.snapshot().search_engine, SearchEngine::Google);
        assert_eq!(
            ctrl.resolve_omnibox_input("hello chat"),
            "https://www.google.com/search?q=hello+chat"
        );
    }

    #[test]
    fn redirect_url_replacement_preserves_single_step_back_navigation() {
        let mut ctrl = test_controller();
        ctrl.dispatch(
            BrowserCommand::OpenTab {
                url: "about:newtab".to_string(),
                title: Some("New tab".to_string()),
                activate: true,
            },
            10,
        )
        .expect("open start page");
        let tab_id = ctrl.snapshot().active_tab.expect("active tab");
        ctrl.dispatch(
            BrowserCommand::Navigate {
                tab_id,
                input: "hello chat".to_string(),
            },
            20,
        )
        .expect("search");

        // Simulate Google appending `&sei=...` via history.replaceState.
        ctrl.tabs.replace_current_url(
            tab_id,
            "https://www.google.com/search?q=hello+chat&sei=abc123",
            "hello chat - Google Search",
        );
        assert_eq!(
            ctrl.snapshot().active_url,
            "https://www.google.com/search?q=hello+chat&sei=abc123"
        );

        // One Back press returns straight to Start Page instead of looping on the pre-redirect URL.
        ctrl.dispatch(BrowserCommand::GoBack(tab_id), 30)
            .expect("go back");
        assert_eq!(ctrl.snapshot().active_url, "about:newtab");
    }

    #[test]
    fn requests_are_blocked_counted_and_paused_through_the_controller() {
        let config = BlitzConfig::default();
        let engine = MockEngine::new(EngineConfig::from(&config.security)).with_request_blocking();
        let storage = Storage::open_in_memory().expect("in-memory db");
        let mut controller = BrowserController::new(config, storage, engine);
        controller
            .dispatch(
                BrowserCommand::OpenTab {
                    url: "https://news.example".to_string(),
                    title: None,
                    activate: true,
                },
                1,
            )
            .expect("open tab");
        let tab = controller.snapshot().active_tab.expect("active tab");
        let blocks = |controller: &BrowserController<MockEngine>, url| {
            controller
                .engine
                .simulate_request(tab, url, ResourceKind::Script)
                .expect("live tab")
                != Verdict::Allow
        };
        let (ad, tracker) = ("https://ads.example/a.js", "https://track.example/t.js");

        // Nothing is blocked, or claimed to be, before the lists arrive.
        assert!(!blocks(&controller, ad));
        let protection = controller.snapshot().protection;
        assert!(protection.connected && !protection.filters_ready);

        for (list, rule) in [
            (FilterList::Ads, "||ads.example^"),
            (FilterList::Trackers, "||track.example^"),
        ] {
            let filters = CompiledList::compile(list, rule.to_string());
            controller.load_filters(&filters).expect("load filters");
        }
        assert!(blocks(&controller, ad) && blocks(&controller, ad) && blocks(&controller, tracker));
        assert!(!blocks(&controller, "https://news.example/app.js"));

        controller
            .dispatch(BrowserCommand::SetBlockingPaused(true), 2)
            .expect("pause");
        assert!(!blocks(&controller, ad));
        assert_eq!(
            controller.snapshot().protection,
            ProtectionSnapshot {
                connected: true,
                filters_ready: true,
                ads_blocked: 2,
                trackers_blocked: 1,
            }
        );
        controller
            .dispatch(BrowserCommand::SetBlockingPaused(false), 3)
            .expect("resume");
        assert!(blocks(&controller, ad));
    }

    #[test]
    fn an_engine_that_loads_nothing_does_not_claim_protection() {
        let config = BlitzConfig::default();
        let engine = MockEngine::new(EngineConfig::from(&config.security));
        let storage = Storage::open_in_memory().expect("in-memory db");
        let controller = BrowserController::new(config, storage, engine);
        assert!(!controller.snapshot().protection.connected);
    }

    #[test]
    fn default_low_ram_policy_caps_five_heavy_tabs_to_three_live_webviews() {
        let config = BlitzConfig::default();
        assert_eq!(config.performance.max_live_tabs, 3);
        assert_eq!(config.performance.hibernate_after_secs, 90);

        let engine = MockEngine::new(EngineConfig::from(&config.security));
        let storage = Storage::open_in_memory().expect("in-memory db");
        let mut controller = BrowserController::new(config, storage, engine);

        let urls = [
            "https://www.google.com/search?q=hello+there",
            "https://discord.com",
            "https://www.google.com/search?q=what+do+you+mean",
            "https://www.google.com/search?q=oh+hell+nah",
            "https://www.youtube.com",
        ];
        for (idx, url) in urls.iter().enumerate() {
            controller
                .dispatch(
                    BrowserCommand::OpenTab {
                        url: (*url).to_string(),
                        title: None,
                        activate: true,
                    },
                    (idx as u64) * 10,
                )
                .expect("open tab");
        }

        let snap = controller.snapshot();
        assert_eq!(snap.tabs.len(), 5);
        assert_eq!(snap.live_tab_count, 3);
        assert_eq!(snap.live_webview_count, 3);
        assert_eq!(snap.tabs[0].state, TabState::Hibernated);
        assert_eq!(snap.tabs[1].state, TabState::Hibernated);
        assert_eq!(snap.tabs[4].state, TabState::Active);

        // After 90s idle on tab 5, remaining background tabs also hibernate down to 1 live WebView.
        controller
            .dispatch(BrowserCommand::TickHibernation, 40 + 95)
            .expect("hibernation sweep");
        let after = controller.snapshot();
        assert_eq!(after.live_tab_count, 1);
        assert_eq!(after.live_webview_count, 1);
        assert_eq!(after.tabs[2].state, TabState::Hibernated);
        assert_eq!(after.tabs[3].state, TabState::Hibernated);
        assert_eq!(after.tabs[4].state, TabState::Active);
    }

    #[test]
    fn zoom_belongs_to_a_site_and_survives_leaving_it() {
        let mut ctrl = test_controller();
        let open = |url: &str| BrowserCommand::OpenTab {
            url: url.to_string(),
            title: None,
            activate: true,
        };
        ctrl.dispatch(open("https://example.com/a"), 1)
            .expect("open");
        let first = ctrl.snapshot().active_tab.expect("tab");
        assert_eq!(ctrl.snapshot().zoom_percent, Some(100));
        for _ in 0..2 {
            ctrl.dispatch(BrowserCommand::Zoom(ZoomStep::In), 2)
                .expect("zoom in");
        }
        assert_eq!(ctrl.snapshot().zoom_percent, Some(120));
        assert_eq!(ctrl.engine().page_zoom(first), Some(120));

        ctrl.dispatch(open("https://other.org"), 3).expect("open");
        let other = ctrl.snapshot().active_tab.expect("tab");
        assert_eq!(ctrl.engine().page_zoom(other), Some(100));
        let visit = |url: &str| BrowserCommand::Navigate {
            tab_id: other,
            input: url.to_string(),
        };
        ctrl.dispatch(visit("https://example.com/b"), 4)
            .expect("same site as the first tab");
        assert_eq!(ctrl.engine().page_zoom(other), Some(120));

        ctrl.dispatch(BrowserCommand::Zoom(ZoomStep::Reset), 5)
            .expect("reset");
        assert_eq!(ctrl.engine().page_zoom(other), Some(100));
        assert!(ctrl.zooms.is_empty());
        ctrl.dispatch(BrowserCommand::ActivateTab(first), 6)
            .expect("activate");
        assert_eq!(ctrl.engine().page_zoom(first), Some(100));
    }

    #[test]
    fn a_search_result_belongs_to_its_page() {
        let mut ctrl = test_controller();
        let open = |url: &str| BrowserCommand::OpenTab {
            url: url.to_string(),
            title: None,
            activate: true,
        };
        let find = BrowserCommand::Find {
            text: "word".to_string(),
            step: FindStep::Stay,
        };
        ctrl.dispatch(open("https://example.com"), 1).expect("open");
        let page = ctrl.snapshot().active_tab.expect("tab");
        ctrl.dispatch(find.clone(), 2).expect("find");
        assert_eq!(ctrl.snapshot().found, None);
        assert!(ctrl.spin_and_sync(3).expect("sync").ui_changed);
        assert_eq!(ctrl.snapshot().found.map(|found| found.total), Some(1));

        ctrl.dispatch(open("about:newtab"), 4).expect("open");
        ctrl.dispatch(find, 5).expect("nothing to search");
        ctrl.spin_and_sync(6).expect("sync");
        assert_eq!(ctrl.snapshot().found, None);
        ctrl.dispatch(BrowserCommand::ActivateTab(page), 7)
            .expect("back");
        assert!(ctrl.snapshot().found.is_some());
    }

    #[test]
    fn zoom_stops_at_its_limits_and_ignores_the_start_page() {
        assert_eq!(ZoomStep::In.from(500), 500);
        assert_eq!(ZoomStep::Out.from(30), 30);
        assert_eq!(ZoomStep::Out.from(100), 90);
        assert_eq!(
            site_of("https://me@example.com:8080/a@b"),
            Some("example.com:8080")
        );

        let mut ctrl = test_controller();
        ctrl.dispatch(
            BrowserCommand::OpenTab {
                url: "about:newtab".to_string(),
                title: None,
                activate: true,
            },
            1,
        )
        .expect("open");
        ctrl.dispatch(BrowserCommand::Zoom(ZoomStep::In), 2)
            .expect("zoom");
        assert_eq!(ctrl.snapshot().zoom_percent, None);
        assert!(ctrl.zooms.is_empty());
    }

    #[test]
    fn a_background_tab_sleeps_when_memory_is_over_budget() {
        const MIB: u64 = 1024 * 1024;
        let mut ctrl = BrowserController::new(
            BlitzConfig::default(),
            Storage::open_in_memory().expect("in-memory storage"),
            MockEngine::new(EngineConfig::from(&BlitzConfig::default().security)),
        );
        for (url, now) in [("https://a.example", 0), ("https://b.example", 10)] {
            ctrl.dispatch(
                BrowserCommand::OpenTab {
                    url: url.to_string(),
                    title: None,
                    activate: true,
                },
                now,
            )
            .expect("open tab");
        }
        assert!(!ctrl.sleep_tab_over_budget(800 * MIB, 60));
        assert!(!ctrl.sleep_tab_over_budget(900 * MIB, 12));
        assert_eq!(ctrl.snapshot().live_webview_count, 2);
        // Typed text would be lost.
        let first = ctrl.snapshot().tabs[0].id;
        ctrl.engine.set_typed_text(Some(first));
        assert!(!ctrl.sleep_tab_over_budget(900 * MIB, 60));
        ctrl.engine.set_typed_text(None);
        assert!(ctrl.sleep_tab_over_budget(900 * MIB, 60));
        assert_eq!(ctrl.snapshot().live_webview_count, 1);
        assert_eq!(ctrl.snapshot().tabs[0].state, TabState::Hibernated);
        // The page in front is never put to sleep.
        assert!(!ctrl.sleep_tab_over_budget(900 * MIB, 90));
    }
}
