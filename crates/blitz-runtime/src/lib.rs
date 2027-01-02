//! Unified Core Backend controller facade for Blitz.
//!
//! UI layers (e.g. a future `blitz-ui` / `blitz-app` built from Figma designs) interact
//! exclusively with [`BrowserController`] by dispatching [`BrowserCommand`]s and reading
//! immutable [`BrowserSnapshot`] state without coupling to SQLite, hibernation rules,
//! or Servo engine internals.

use std::collections::VecDeque;
use std::rc::Rc;

use blitz_adblock::{CompiledList, ContentBlocker, FilterError, FilterList};
use blitz_config::{BlitzConfig, SearchEngine};
use blitz_core::page::PageNews;
use blitz_core::{AddressState, BoundedCache, TabId, TabManager, TabPolicy, TabState};
use blitz_engine::{EngineError, EngineEvent, IsolationMode, PageCursor, ViewportRect, WebEngine};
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
    /// Load a sleeping tab behind the one that shows.
    WakeTab(TabId),
    /// Navigate a tab using a raw omnibox input (URL or search query).
    Navigate { tab_id: TabId, input: String },
    /// Navigate one step backward in a tab's navigation stack.
    GoBack(TabId),
    /// Navigate one step forward in a tab's navigation stack.
    GoForward(TabId),
    /// Reload the active URL in a tab (hydrating it if needed).
    Reload(TabId),
    /// Stop loading the page in a tab.
    Stop(TabId),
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
    /// Pause or resume the ad blocker for every site. Lasts until Blitz restarts.
    SetBlockingPaused(bool),
    /// Run an idle sweep to hibernate inactive background tabs and reclaim engine RAM.
    TickHibernation,
    /// Persist open tabs to SQLite for lazy startup restore.
    SaveSession,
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
    /// Empty while the address is in doubt.
    pub url: String,
    /// Anything that decides by site may only go by a confirmed address.
    pub address: AddressState,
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
    /// Tabs whose page is still loading.
    pub loading_tabs: Vec<TabId>,
    /// The page of the active tab wants the whole screen.
    pub full_screen: bool,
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
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EngineSync {
    /// Tab metadata (URL, title, history) changed and UI layout should refresh.
    pub ui_changed: bool,
    /// The active web page produced a new GPU frame to repaint.
    pub frame_ready: bool,
    /// Updated cursor requested by web page content under the pointer.
    pub cursor: Option<PageCursor>,
    /// News from pages, oldest first.
    pub page: Vec<PageNews>,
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
    loading: Vec<TabId>,
    full_screen: Vec<TabId>,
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
            loading: Vec::new(),
            full_screen: Vec::new(),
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
            BrowserCommand::Stop(id) => {
                self.engine.stop(id);
                self.loading.retain(|tab| *tab != id);
                self.full_screen.retain(|tab| *tab != id);
                Ok(Vec::new())
            }
            BrowserCommand::WakeTab(id) => self.handle_wake_tab(id, now_secs),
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
        let mut sync = EngineSync::default();
        let mut session_dirty = false;

        // Taking an event in can bring about others, such as what a new window holds.
        let mut events = VecDeque::new();
        loop {
            events.extend(self.engine.drain_events());
            let Some(event) = events.pop_front() else {
                break;
            };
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
                    let changed = self.tabs.tab(tab_id).is_some_and(|tab| tab.url != url);
                    if changed {
                        let title = derive_title_from_url(&url);
                        if replace_current {
                            self.tabs.replace_current_url(tab_id, &url, &title);
                        } else {
                            self.tabs.navigate(tab_id, &url, &title);
                        }
                        self.record_visit_if_navigable(&url, &title, now_secs)?;
                        session_dirty = true;
                    }
                    sync.ui_changed |= self.tabs.confirm(tab_id) || changed;
                }
                EngineEvent::AddressInDoubt {
                    tab_id,
                    claimed,
                    replace_current,
                } => {
                    self.tabs.doubt(tab_id, &claimed, replace_current);
                    sync.ui_changed = true;
                    session_dirty = true;
                }
                EngineEvent::PageStayed { tab_id } => {
                    if self.tabs.stayed(tab_id) {
                        sync.ui_changed = true;
                        session_dirty = true;
                    }
                }
                EngineEvent::LoadStatusChanged { tab_id, loading } => {
                    if self.loading.contains(&tab_id) != loading {
                        if loading {
                            self.loading.push(tab_id);
                        } else {
                            self.loading.retain(|tab| *tab != tab_id);
                        }
                        sync.ui_changed = true;
                    }
                }
                EngineEvent::FullScreenChanged {
                    tab_id,
                    full_screen,
                } => {
                    self.full_screen.retain(|tab| *tab != tab_id);
                    if full_screen && self.tabs.tab(tab_id).is_some() {
                        self.full_screen.push(tab_id);
                    }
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
                EngineEvent::WebViewOpened { url, opener } => {
                    let tab = self.adopt_webview(&url, now_secs);
                    if let Some(opener) = opener {
                        sync.page.push(PageNews::Opened { tab, opener });
                    }
                    sync.ui_changed = true;
                    session_dirty = true;
                }
                EngineEvent::Page(news) => sync.page.push(news),
                EngineEvent::ContentBlocked => sync.ui_changed = true,
            }
        }

        if session_dirty {
            let _ = self.handle_save_session()?;
        }
        Ok(sync)
    }

    /// The tab that is showing.
    #[must_use]
    pub const fn active_tab(&self) -> Option<TabId> {
        self.tabs.active_tab_id()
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
                address: t.address,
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
            full_screen: self
                .tabs
                .active_tab_id()
                .is_some_and(|tab| self.full_screen.contains(&tab)),
            loading_tabs: self
                .loading
                .iter()
                .copied()
                .filter(|id| self.tabs.tab(*id).is_some_and(|tab| tab.state.is_live()))
                .collect(),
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

    /// These tabs don't go to sleep while they are in the list. Each call replaces the one before.
    pub fn keep_awake(&mut self, tabs: Vec<TabId>) {
        self.tabs.keep_awake(tabs);
    }

    /// Reclaim idle memory across SQLite, hibernated tab metadata, and engine DNS/caches.
    pub fn reclaim_memory(&mut self) {
        self.tabs.shrink_hibernated_memory();
        self.engine.reclaim_memory();
        let _ = self.storage.reclaim_memory();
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

    /// Give a WebView that a page opened (`target="_blank"`, `window.open`) a tab of its own.
    fn adopt_webview(&mut self, url: &str, now_secs: u64) -> TabId {
        let (tab_id, evicted) = self
            .tabs
            .open_tab(url, derive_title_from_url(url), true, now_secs);
        for evicted_id in evicted {
            self.engine.destroy_webview(evicted_id);
        }
        self.engine.adopt_webview(tab_id, self.viewport);
        self.engine.set_active_tab(Some(tab_id));
        tab_id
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

    fn handle_wake_tab(
        &mut self,
        id: TabId,
        now_secs: u64,
    ) -> Result<Vec<BrowserEvent>, RuntimeError> {
        let Some(url) = self.tabs.tab(id).map(|tab| tab.url.clone()) else {
            return Err(RuntimeError::UnknownTab(id));
        };
        let Some(evicted) = self.tabs.wake(id, now_secs) else {
            return Ok(Vec::new());
        };
        for evicted_id in &evicted {
            self.engine.destroy_webview(*evicted_id);
        }
        self.load(id, &url)?;
        let slept = (!evicted.is_empty()).then_some(BrowserEvent::TabsHibernated(evicted));
        Ok(slept.into_iter().collect())
    }

    /// Give a tab a new WebView, wherever the tab is. Engines show the one they make.
    fn load(&mut self, tab: TabId, url: &str) -> Result<(), RuntimeError> {
        self.engine.create_webview(tab, url, self.viewport)?;
        self.engine.set_active_tab(self.tabs.active_tab_id());
        Ok(())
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

        self.tabs.leaving(tab_id);
        self.tabs.navigate(tab_id, &resolved, &title);
        if tab_state.is_live() {
            self.engine.navigate(tab_id, &resolved)?;
        } else {
            self.load(tab_id, &resolved)?;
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
        self.tabs.leaving(tab_id);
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
        self.tabs.reloading(tab_id);
        let Some(tab) = self.tabs.tab(tab_id) else {
            return Err(RuntimeError::UnknownTab(tab_id));
        };
        let url = tab.url.clone();
        if tab.state.is_live() {
            self.engine.reload(tab_id, &url)?;
        } else {
            self.load(tab_id, &url)?;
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
        if url.is_empty() {
            // The address of the page is in doubt.
            return Ok(Vec::new());
        }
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
                    url: tab.reload_url().to_string(),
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

#[cfg(test)]
mod tests {
    use blitz_core::page::{ControlId, HeldId, HeldWhat, PageNews};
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
    fn a_tab_wakes_behind_the_one_that_shows() {
        let mut ctrl = test_controller();
        for (url, activate) in [
            ("https://servo.org", true),
            ("https://rust-lang.org", false),
        ] {
            let open = BrowserCommand::OpenTab {
                url: url.to_string(),
                title: None,
                activate,
            };
            ctrl.dispatch(open, 10).expect("open");
        }
        let before = ctrl.snapshot();
        let asleep = before.tabs[1].id;
        assert_eq!((before.live_tab_count, before.live_webview_count), (1, 1));
        for _ in 0..2 {
            ctrl.dispatch(BrowserCommand::WakeTab(asleep), 11)
                .expect("wake");
            let after = ctrl.snapshot();
            assert_eq!((after.live_tab_count, after.live_webview_count), (2, 2));
            assert_eq!(after.active_tab, before.active_tab, "nobody is taken along");
        }
        let unknown = ctrl.dispatch(BrowserCommand::WakeTab(TabId(99)), 12);
        assert!(matches!(unknown, Err(RuntimeError::UnknownTab(TabId(99)))));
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

    /// Reports whatever events it is given.
    #[derive(Default)]
    struct ScriptedEngine {
        events: Vec<EngineEvent>,
        adopted: Vec<TabId>,
        /// What a new window says as soon as it has a tab.
        at_adoption: Vec<PageNews>,
        stopped: Vec<TabId>,
    }

    impl WebEngine for ScriptedEngine {
        fn backend_name(&self) -> &'static str {
            "scripted"
        }
        fn isolation_mode(&self) -> IsolationMode {
            IsolationMode::SingleProcess
        }
        fn attach_blocker(&mut self, _: Rc<ContentBlocker>) {}
        fn blocks_requests(&self) -> bool {
            false
        }
        fn create_webview(
            &mut self,
            _: TabId,
            _: &str,
            _: ViewportRect,
        ) -> Result<(), EngineError> {
            Ok(())
        }
        fn navigate(&mut self, _: TabId, _: &str) -> Result<(), EngineError> {
            Ok(())
        }
        fn resize(&mut self, _: TabId, _: ViewportRect) -> Result<(), EngineError> {
            Ok(())
        }
        fn destroy_webview(&mut self, _: TabId) {}
        fn stop(&mut self, tab_id: TabId) {
            self.stopped.push(tab_id);
        }
        fn adopt_webview(&mut self, tab_id: TabId, _: ViewportRect) {
            self.adopted.push(tab_id);
            self.events
                .extend(self.at_adoption.drain(..).map(EngineEvent::Page));
        }
        fn drain_events(&mut self) -> Vec<EngineEvent> {
            std::mem::take(&mut self.events)
        }
        fn spin_event_loop(&mut self) {}
        fn live_view_count(&self) -> usize {
            0
        }
    }

    fn scripted() -> (BrowserController<ScriptedEngine>, TabId) {
        let storage = Storage::open_in_memory().expect("storage");
        let engine = ScriptedEngine::default();
        let mut ctrl = BrowserController::new(BlitzConfig::default(), storage, engine);
        let open = BrowserCommand::OpenTab {
            url: "https://servo.org".to_string(),
            title: None,
            activate: true,
        };
        ctrl.dispatch(open, 1).expect("open");
        let tab = ctrl.snapshot().active_tab.expect("active tab");
        (ctrl, tab)
    }

    #[test]
    fn only_the_page_that_shows_gets_the_whole_screen() {
        let (mut ctrl, tab_id) = scripted();
        let report = |ctrl: &mut BrowserController<ScriptedEngine>, full_screen| {
            let event = EngineEvent::FullScreenChanged {
                tab_id,
                full_screen,
            };
            ctrl.engine_mut().events.push(event);
            assert!(ctrl.spin_and_sync(2).expect("sync").ui_changed);
        };
        report(&mut ctrl, true);
        assert!(ctrl.snapshot().full_screen);
        report(&mut ctrl, false);
        assert!(!ctrl.snapshot().full_screen);
        report(&mut ctrl, true);
        let other = BrowserCommand::OpenTab {
            url: "https://example.com/other".to_string(),
            title: None,
            activate: true,
        };
        ctrl.dispatch(other, 3).expect("a tab");
        assert!(!ctrl.snapshot().full_screen);
    }

    #[test]
    fn a_tab_is_loading_until_the_page_completes_stops_or_closes() {
        let (mut ctrl, tab_id) = scripted();
        let report = |ctrl: &mut BrowserController<ScriptedEngine>, loading| {
            let event = EngineEvent::LoadStatusChanged { tab_id, loading };
            ctrl.engine_mut().events.push(event);
            ctrl.spin_and_sync(2).expect("sync").ui_changed
        };
        assert!(report(&mut ctrl, true));
        assert!(!report(&mut ctrl, true), "nothing new to show");
        assert_eq!(ctrl.snapshot().loading_tabs, [tab_id]);
        assert!(report(&mut ctrl, false));
        assert!(ctrl.snapshot().loading_tabs.is_empty());

        report(&mut ctrl, true);
        ctrl.dispatch(BrowserCommand::Stop(tab_id), 3)
            .expect("stop");
        assert_eq!(ctrl.engine().stopped, [tab_id]);
        assert!(ctrl.snapshot().loading_tabs.is_empty());

        report(&mut ctrl, true);
        ctrl.dispatch(BrowserCommand::CloseTab(tab_id), 4)
            .expect("close");
        assert!(ctrl.snapshot().loading_tabs.is_empty());
    }

    #[test]
    fn an_address_in_doubt_is_neither_shown_nor_kept() {
        let (mut ctrl, tab_id) = scripted();
        let report = |ctrl: &mut BrowserController<ScriptedEngine>, event| {
            ctrl.engine_mut().events.push(event);
            let changed = ctrl.spin_and_sync(5).expect("sync").ui_changed;
            let tab = ctrl.snapshot().tabs.swap_remove(0);
            (changed, tab.address, tab.url)
        };
        let at = |url: &str| EngineEvent::UrlChanged {
            tab_id,
            url: url.to_string(),
            replace_current: true,
        };
        let servo = "https://servo.org".to_string();
        let confirmed = AddressState::Confirmed;
        assert_eq!(ctrl.snapshot().tabs[0].address, AddressState::Requested);
        assert_eq!(
            report(&mut ctrl, at(&servo)),
            (true, confirmed, servo.clone())
        );
        assert!(!report(&mut ctrl, at(&servo)).0, "nothing new to show");

        let claimed = "https://bank.example/".to_string();
        let doubt = EngineEvent::AddressInDoubt {
            tab_id,
            claimed: claimed.clone(),
            replace_current: false,
        };
        let in_doubt = (true, AddressState::Doubtful, String::new());
        assert_eq!(report(&mut ctrl, doubt.clone()), in_doubt);
        assert_eq!(ctrl.snapshot().active_url, "");
        assert_eq!(ctrl.search_history("bank", 9).expect("history"), []);
        let star = BrowserCommand::ToggleBookmark {
            url: String::new(),
            title: String::new(),
            folder: String::new(),
        };
        assert_eq!(ctrl.dispatch(star, 5).expect("nothing"), []);
        assert_eq!(ctrl.list_bookmarks().expect("bookmarks"), []);

        // It turns out to be right.
        assert_eq!(
            report(&mut ctrl, at(&claimed)),
            (true, confirmed, claimed.clone())
        );
        assert_eq!(ctrl.search_history("bank", 9).expect("history").len(), 1);

        // A reload asks for it again.
        report(&mut ctrl, doubt);
        ctrl.dispatch(BrowserCommand::Reload(tab_id), 6)
            .expect("a reload");
        let tab = ctrl.snapshot().tabs.swap_remove(0);
        assert_eq!((tab.address, tab.url), (AddressState::Requested, claimed));
    }

    #[test]
    fn a_page_that_never_comes_leaves_the_address_of_the_one_in_place() {
        let (mut ctrl, tab_id) = scripted();
        let confirm = EngineEvent::UrlChanged {
            tab_id,
            url: "https://servo.org".to_string(),
            replace_current: true,
        };
        ctrl.engine_mut().events.push(confirm);
        ctrl.spin_and_sync(2).expect("sync");
        let to = BrowserCommand::Navigate {
            tab_id,
            input: "https://bank.example/".to_string(),
        };
        ctrl.dispatch(to, 3).expect("a navigation");
        assert_eq!(ctrl.snapshot().tabs[0].address, AddressState::Requested);
        ctrl.engine_mut()
            .events
            .push(EngineEvent::PageStayed { tab_id });
        assert!(ctrl.spin_and_sync(4).expect("sync").ui_changed);
        let tab = ctrl.snapshot().tabs.swap_remove(0);
        assert_eq!(tab.address, AddressState::Confirmed);
        assert_eq!(
            (tab.url.as_str(), tab.can_go_back),
            ("https://servo.org", false)
        );
    }

    #[test]
    fn a_page_that_opens_a_window_gets_an_active_tab_for_it() {
        let (mut ctrl, first) = scripted();
        let url = "https://book.servo.org/".to_string();
        ctrl.engine_mut().events.push(EngineEvent::WebViewOpened {
            url: url.clone(),
            opener: None,
        });
        assert!(ctrl.spin_and_sync(2).expect("sync").ui_changed);
        let snapshot = ctrl.snapshot();
        assert_eq!(snapshot.tabs.len(), 2);
        assert_eq!(snapshot.active_url, url);
        let opened = snapshot.active_tab.expect("active tab");
        assert_ne!(opened, first);
        assert_eq!(ctrl.engine().adopted, [opened]);
    }

    #[test]
    fn page_news_reaches_the_app_in_order() {
        let (mut ctrl, tab) = scripted();
        let news = [
            PageNews::ControlGone {
                tab,
                id: ControlId(7),
            },
            PageNews::Held {
                tab,
                id: HeldId(1),
                what: HeldWhat::Page {
                    url: "https://example.com/".to_string(),
                },
            },
        ];
        ctrl.engine_mut()
            .events
            .extend(news.clone().map(EngineEvent::Page));
        assert_eq!(ctrl.spin_and_sync(2).expect("sync").page, news);
    }

    #[test]
    fn a_window_opened_by_a_page_says_who_opened_it() {
        let (mut ctrl, first) = scripted();
        ctrl.engine_mut().events.push(EngineEvent::WebViewOpened {
            url: "https://book.servo.org/".to_string(),
            opener: Some(first),
        });
        let sync = ctrl.spin_and_sync(2).expect("sync");
        let tab = ctrl.snapshot().active_tab.expect("active tab");
        assert_ne!(tab, first);
        assert_eq!(sync.page, [PageNews::Opened { tab, opener: first }]);
    }

    #[test]
    fn what_a_new_window_holds_comes_along_with_it() {
        let (mut ctrl, opener) = scripted();
        let held = PageNews::Held {
            tab: TabId(2),
            id: HeldId(1),
            what: HeldWhat::Page {
                url: "https://example.com/".to_string(),
            },
        };
        ctrl.engine_mut().at_adoption.push(held.clone());
        ctrl.engine_mut().events.push(EngineEvent::WebViewOpened {
            url: String::new(),
            opener: Some(opener),
        });
        let sync = ctrl.spin_and_sync(2).expect("sync");
        let tab = ctrl.snapshot().active_tab.expect("active tab");
        assert_eq!(sync.page, [PageNews::Opened { tab, opener }, held]);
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
    fn tabs_that_agents_use_stay_awake_with_the_default_limits() {
        let config = BlitzConfig::default();
        let engine = MockEngine::new(EngineConfig::from(&config.security));
        let storage = Storage::open_in_memory().expect("in-memory db");
        let mut controller = BrowserController::new(config, storage, engine);
        let open = |controller: &mut BrowserController<MockEngine>, at| {
            let command = BrowserCommand::OpenTab {
                url: format!("https://{at}.example"),
                title: None,
                activate: true,
            };
            controller.dispatch(command, at).expect("open tab");
            controller.snapshot().active_tab.expect("active tab")
        };
        let used = [0, 1, 2].map(|at| open(&mut controller, at));
        controller.keep_awake(used.to_vec());
        let last = [3, 4, 5].map(|at| open(&mut controller, at))[2];
        controller
            .dispatch(BrowserCommand::TickHibernation, 1_000)
            .expect("hibernation sweep");
        let awake: Vec<_> = controller
            .snapshot()
            .tabs
            .iter()
            .filter(|tab| tab.state != TabState::Hibernated)
            .map(|tab| tab.id)
            .collect();
        assert_eq!(awake, [used[0], used[1], used[2], last]);
    }
}
