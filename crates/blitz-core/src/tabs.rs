//! Tab lifecycle manager supporting lazy loading, automatic memory hibernation,
//! and per-tab back/forward navigation stacks.

use blitz_config::PerformanceConfig;

/// Strongly typed identifier for a browser tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TabId(pub u64);

/// Lifecycle state of a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabState {
    /// Tab metadata exists (e.g. restored or opened in background), but no engine `WebView` is allocated.
    Unloaded,
    /// Currently visible and interactive in the viewport.
    Active,
    /// Loaded in memory in the background and eligible for idle hibernation.
    Background,
    /// Engine `WebView` was destroyed to reclaim RAM; metadata & scroll offset are preserved.
    Hibernated,
}

impl TabState {
    /// Returns `true` if the tab currently holds a live rendering/script context.
    #[must_use]
    pub const fn is_live(self) -> bool {
        matches!(self, Self::Active | Self::Background)
    }
}

/// How far the address of a tab can be trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AddressState {
    /// The tab was asked to go there, but another page may still be in place.
    #[default]
    Requested,
    /// The page in place is from there.
    Confirmed,
    /// The page in place may be of another site than the engine says. The address is empty.
    Doubtful,
}

/// Where a tab was before it was asked to go elsewhere.
#[derive(Debug, Clone, PartialEq)]
struct Origin {
    url: String,
    title: String,
    history: Vec<Box<str>>,
    history_index: usize,
}

/// Lightweight tab metadata retained even while hibernated or unloaded.
#[derive(Debug, Clone, PartialEq)]
pub struct Tab {
    pub id: TabId,
    /// The address to show. Anything that decides by site needs [`Tab::confirmed_url`] instead.
    pub url: String,
    pub address: AddressState,
    pub title: String,
    pub pinned: bool,
    pub scroll_y: f32,
    pub state: TabState,
    pub last_active_secs: u64,
    history: Vec<Box<str>>,
    history_index: usize,
    /// Kept while the address is only requested.
    origin: Option<Box<Origin>>,
}

impl Tab {
    /// The address of the page in place, if that is certain. Never one that the tab may have left, or
    /// has yet to reach.
    #[must_use]
    pub fn confirmed_url(&self) -> Option<&str> {
        (self.address == AddressState::Confirmed).then_some(self.url.as_str())
    }

    /// The address to load to have this tab's page anew, even if the address is in doubt.
    #[must_use]
    pub fn reload_url(&self) -> &str {
        self.history
            .get(self.history_index)
            .map_or(self.url.as_str(), |entry| entry)
    }

    /// No page is in place any more, so what counts is what will be loaded.
    fn sleep(&mut self) {
        self.state = TabState::Hibernated;
        self.request_anew();
        self.shrink_memory();
    }

    fn request_anew(&mut self) {
        self.url = self.reload_url().to_string();
        self.address = AddressState::Requested;
        self.origin = None;
    }

    /// Returns `true` when there is a previous entry in this tab's navigation stack.
    #[must_use]
    pub const fn can_go_back(&self) -> bool {
        self.history_index > 0
    }

    /// Returns `true` when there is a forward entry in this tab's navigation stack.
    #[must_use]
    pub fn can_go_forward(&self) -> bool {
        self.history_index + 1 < self.history.len()
    }

    /// Borrow this tab's navigation history stack (oldest to newest).
    #[must_use]
    pub fn history(&self) -> &[Box<str>] {
        &self.history
    }

    /// Index of the current entry inside [`Tab::history`].
    #[must_use]
    pub const fn history_index(&self) -> usize {
        self.history_index
    }

    /// Release spare heap capacity on metadata buffers (called on hibernation).
    pub fn shrink_memory(&mut self) {
        self.url.shrink_to_fit();
        self.title.shrink_to_fit();
        self.history.shrink_to_fit();
    }
}

/// Policy parameters controlling lazy loading and hibernation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabPolicy {
    pub auto_hibernate: bool,
    pub hibernate_after_secs: u64,
    pub max_live_tabs: usize,
    pub lazy_load: bool,
}

impl From<&PerformanceConfig> for TabPolicy {
    fn from(cfg: &PerformanceConfig) -> Self {
        Self {
            auto_hibernate: cfg.auto_hibernate_tabs,
            hibernate_after_secs: cfg.hibernate_after_secs,
            max_live_tabs: cfg.max_live_tabs.max(1),
            lazy_load: cfg.lazy_load_tabs,
        }
    }
}

/// Result returned when activating a tab so the host knows whether to spin up a `WebView`.
#[derive(Debug, Clone, PartialEq)]
pub struct TabActivation {
    pub tab_id: TabId,
    /// `true` when the tab transitioned from `Unloaded` or `Hibernated` and needs engine hydration.
    pub needs_engine_load: bool,
    /// Previously recorded vertical scroll offset to restore after hydration.
    pub restored_scroll_y: f32,
    /// Tabs evicted to `Hibernated` to stay within `max_live_tabs`.
    pub hibernated_tabs: Vec<TabId>,
}

/// Manages open tabs, lazy loading, navigation stacks, and automatic hibernation.
#[derive(Debug)]
pub struct TabManager {
    policy: TabPolicy,
    next_id: u64,
    tabs: Vec<Tab>,
    active_tab: Option<TabId>,
    /// See [`Self::keep_awake`].
    in_use: Vec<TabId>,
}

impl TabManager {
    /// Create a new [`TabManager`] governed by `policy`.
    #[must_use]
    pub const fn new(policy: TabPolicy) -> Self {
        Self {
            policy,
            next_id: 1,
            tabs: Vec::new(),
            active_tab: None,
            in_use: Vec::new(),
        }
    }

    /// These tabs never go to sleep by themselves, even if there are more than `max_live_tabs`. Each
    /// call replaces the list of the one before.
    pub fn keep_awake(&mut self, tabs: Vec<TabId>) {
        self.in_use = tabs;
    }

    /// Slice of all open tabs in tab-strip order.
    #[must_use]
    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    /// Look up a tab by its [`TabId`].
    #[must_use]
    pub fn tab(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    /// Currently active tab ID, if any.
    #[must_use]
    pub const fn active_tab_id(&self) -> Option<TabId> {
        self.active_tab
    }

    /// Currently active tab metadata, if any.
    #[must_use]
    pub fn active_tab(&self) -> Option<&Tab> {
        let active_id = self.active_tab?;
        self.tab(active_id)
    }

    /// Count of tabs currently holding live engine contexts.
    #[must_use]
    pub fn live_tab_count(&self) -> usize {
        self.tabs.iter().filter(|t| t.state.is_live()).count()
    }

    /// Open a new tab. Background tabs stay [`TabState::Unloaded`] when lazy loading is enabled.
    pub fn open_tab(
        &mut self,
        url: impl Into<String>,
        title: impl Into<String>,
        activate: bool,
        now_secs: u64,
    ) -> (TabId, Vec<TabId>) {
        let id = TabId(self.next_id);
        self.next_id += 1;

        let initial_state = if activate {
            TabState::Active
        } else if self.policy.lazy_load {
            TabState::Unloaded
        } else {
            TabState::Background
        };

        if activate {
            self.demote_active_tab(now_secs);
            self.active_tab = Some(id);
        }

        let url_str = url.into();
        let boxed_url: Box<str> = url_str.clone().into_boxed_str();
        self.tabs.push(Tab {
            id,
            url: url_str,
            address: AddressState::Requested,
            title: title.into(),
            pinned: false,
            scroll_y: 0.0,
            state: initial_state,
            last_active_secs: now_secs,
            history: vec![boxed_url],
            history_index: 0,
            origin: None,
        });

        let hibernated = self.enforce_live_tab_cap();
        (id, hibernated)
    }

    /// Restore a tab from disk in [`TabState::Unloaded`] state for zero-cost startup.
    pub fn restore_lazy_tab(
        &mut self,
        url: impl Into<String>,
        title: impl Into<String>,
        pinned: bool,
        scroll_y: f32,
        now_secs: u64,
    ) -> TabId {
        let url_str = url.into();
        let history = vec![url_str.clone()];
        self.restore_lazy_tab_with_history(url_str, title, pinned, scroll_y, history, 0, now_secs)
    }

    /// Restore a lazy tab together with its saved back/forward navigation stack.
    #[allow(clippy::too_many_arguments)]
    pub fn restore_lazy_tab_with_history(
        &mut self,
        url: impl Into<String>,
        title: impl Into<String>,
        pinned: bool,
        scroll_y: f32,
        history: Vec<String>,
        history_index: usize,
        now_secs: u64,
    ) -> TabId {
        let id = TabId(self.next_id);
        self.next_id += 1;
        let url_str = url.into();
        let mut stack: Vec<Box<str>> = history
            .into_iter()
            .filter(|entry| !entry.is_empty())
            .map(String::into_boxed_str)
            .collect();
        if stack.is_empty() {
            stack.push(url_str.clone().into_boxed_str());
        }
        let clamped_index = history_index.min(stack.len() - 1);
        self.tabs.push(Tab {
            id,
            url: url_str,
            address: AddressState::Requested,
            title: title.into(),
            pinned,
            scroll_y,
            state: TabState::Unloaded,
            last_active_secs: now_secs,
            history: stack,
            history_index: clamped_index,
            origin: None,
        });
        id
    }

    /// Activate an existing tab, hydrating it if it was unloaded or hibernated.
    pub fn activate_tab(&mut self, id: TabId, now_secs: u64) -> Option<TabActivation> {
        let idx = self.tabs.iter().position(|t| t.id == id)?;

        if self.active_tab == Some(id) {
            self.tabs[idx].last_active_secs = now_secs;
            return Some(TabActivation {
                tab_id: id,
                needs_engine_load: false,
                restored_scroll_y: self.tabs[idx].scroll_y,
                hibernated_tabs: Vec::new(),
            });
        }

        self.demote_active_tab(now_secs);

        let tab = &mut self.tabs[idx];
        let needs_engine_load = matches!(tab.state, TabState::Unloaded | TabState::Hibernated);
        let restored_scroll_y = tab.scroll_y;
        tab.state = TabState::Active;
        tab.last_active_secs = now_secs;
        self.active_tab = Some(id);

        let hibernated_tabs = self.enforce_live_tab_cap();
        Some(TabActivation {
            tab_id: id,
            needs_engine_load,
            restored_scroll_y,
            hibernated_tabs,
        })
    }

    /// Bring a sleeping tab to life behind the one that shows. Gives the tabs that go to sleep for
    /// it, or `None` if it isn't asleep.
    pub fn wake(&mut self, id: TabId, now_secs: u64) -> Option<Vec<TabId>> {
        let tab = self.tabs.iter_mut().find(|tab| tab.id == id)?;
        if tab.state.is_live() {
            return None;
        }
        tab.state = TabState::Background;
        tab.last_active_secs = now_secs;
        Some(self.enforce_live_tab_cap())
    }

    /// Remember where a tab is, as it is about to be asked to go elsewhere. See [`Self::stayed`].
    pub fn leaving(&mut self, id: TabId) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id)
            && tab.address == AddressState::Confirmed
        {
            tab.origin = Some(Box::new(Origin {
                url: tab.url.clone(),
                title: tab.title.clone(),
                history: tab.history.clone(),
                history_index: tab.history_index,
            }));
        }
    }

    /// The page that a tab was asked for won't come, so its address is that of the page before.
    /// Returns whether that changed anything.
    pub fn stayed(&mut self, id: TabId) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        if tab.address != AddressState::Requested {
            return false;
        }
        let Some(origin) = tab.origin.take() else {
            return false;
        };
        tab.url = origin.url;
        tab.title = origin.title;
        tab.history = origin.history;
        tab.history_index = origin.history_index;
        tab.address = AddressState::Confirmed;
        true
    }

    /// The page in place is certainly at the tab's address. Returns whether that is new.
    pub fn confirm(&mut self, id: TabId) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        tab.origin = None;
        std::mem::replace(&mut tab.address, AddressState::Confirmed) != AddressState::Confirmed
    }

    /// The engine says that the page in place is at `claimed`, but it may be of another site. The
    /// tab then has no address until it is certain again.
    pub fn doubt(&mut self, id: TabId, claimed: &str, replace_current: bool) -> bool {
        // The title can come from an address too.
        let changed = if replace_current {
            self.replace_current_url(id, claimed, "")
        } else {
            self.navigate(id, claimed, "")
        };
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            tab.url.clear();
            tab.title.clear();
            tab.address = AddressState::Doubtful;
            tab.origin = None;
        }
        changed
    }

    /// A tab's page is loaded anew. If its address was in doubt, it is the one asked for now.
    pub fn reloading(&mut self, id: TabId) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id)
            && tab.address == AddressState::Doubtful
        {
            tab.request_anew();
        }
    }

    /// Navigate a tab to a new URL, pushing onto its per-tab history stack (capped at 100 entries).
    pub fn navigate(
        &mut self,
        id: TabId,
        url: impl Into<String>,
        title: impl Into<String>,
    ) -> bool {
        const MAX_TAB_HISTORY: usize = 100;

        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        let url_str = url.into();
        if tab.reload_url() != url_str {
            tab.history.truncate(tab.history_index + 1);
            tab.history.push(url_str.clone().into_boxed_str());
            if tab.history.len() > MAX_TAB_HISTORY {
                tab.history.remove(0);
            }
            tab.history_index = tab.history.len() - 1;
        }
        tab.url = url_str;
        tab.address = AddressState::Requested;
        tab.title = title.into();
        tab.scroll_y = 0.0;
        true
    }

    /// Replace the active history entry URL in-place (for redirects and `history.replaceState`)
    /// without pushing a duplicate Back entry.
    pub fn replace_current_url(
        &mut self,
        id: TabId,
        url: impl Into<String>,
        title: impl Into<String>,
    ) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        let url_str = url.into();
        if let Some(entry) = tab.history.get_mut(tab.history_index) {
            *entry = url_str.clone().into_boxed_str();
        } else {
            tab.history.push(url_str.clone().into_boxed_str());
            tab.history_index = tab.history.len() - 1;
        }
        tab.url = url_str;
        tab.address = AddressState::Requested;
        let next_title = title.into();
        if tab.title.trim().is_empty() {
            tab.title = next_title;
        }
        true
    }

    /// Move backward one entry in a tab's navigation stack, returning the target URL if available.
    pub fn go_back(&mut self, id: TabId) -> Option<&str> {
        let tab = self.tabs.iter_mut().find(|t| t.id == id)?;
        if !tab.can_go_back() {
            return None;
        }
        tab.history_index -= 1;
        tab.url.clear();
        tab.url.push_str(&tab.history[tab.history_index]);
        tab.address = AddressState::Requested;
        tab.scroll_y = 0.0;
        Some(tab.url.as_str())
    }

    /// Move forward one entry in a tab's navigation stack, returning the target URL if available.
    pub fn go_forward(&mut self, id: TabId) -> Option<&str> {
        let tab = self.tabs.iter_mut().find(|t| t.id == id)?;
        if !tab.can_go_forward() {
            return None;
        }
        tab.history_index += 1;
        tab.url.clear();
        tab.url.push_str(&tab.history[tab.history_index]);
        tab.address = AddressState::Requested;
        tab.scroll_y = 0.0;
        Some(tab.url.as_str())
    }

    /// Update a tab's title (e.g. after navigating back/forward or receiving a page title).
    pub fn set_title(&mut self, id: TabId, title: impl Into<String>) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        tab.title = title.into();
        true
    }

    /// Toggle whether a tab is pinned (pinned tabs are exempt from idle hibernation).
    pub fn set_pinned(&mut self, id: TabId, pinned: bool) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        tab.pinned = pinned;
        true
    }

    /// Persist latest scroll offset on a tab so hibernation restoration feels seamless.
    pub fn set_scroll_y(&mut self, id: TabId, scroll_y: f32) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        tab.scroll_y = scroll_y.max(0.0);
        true
    }

    /// Close a tab and return the newly active tab activation, if another tab was promoted.
    pub fn close_tab(&mut self, id: TabId, now_secs: u64) -> Option<TabActivation> {
        let idx = self.tabs.iter().position(|t| t.id == id)?;
        self.tabs.remove(idx);

        if self.active_tab != Some(id) {
            return None;
        }

        self.active_tab = None;
        if self.tabs.is_empty() {
            return None;
        }

        let next_idx = idx.min(self.tabs.len() - 1);
        let next_id = self.tabs[next_idx].id;
        self.activate_tab(next_id, now_secs)
    }

    /// Scan background tabs and hibernate those idle beyond `hibernate_after_secs`.
    pub fn hibernate_idle_tabs(&mut self, now_secs: u64) -> Vec<TabId> {
        if !self.policy.auto_hibernate {
            return Vec::new();
        }

        let mut hibernated = Vec::new();
        for tab in &mut self.tabs {
            if tab.state == TabState::Background
                && !tab.pinned
                && !self.in_use.contains(&tab.id)
                && now_secs.saturating_sub(tab.last_active_secs) >= self.policy.hibernate_after_secs
            {
                tab.sleep();
                hibernated.push(tab.id);
            }
        }
        hibernated
    }

    /// Shrink excess buffer capacity across all hibernated and unloaded tabs.
    pub fn shrink_hibernated_memory(&mut self) {
        for tab in &mut self.tabs {
            if !tab.state.is_live() {
                tab.shrink_memory();
            }
        }
    }

    fn demote_active_tab(&mut self, now_secs: u64) {
        if let Some(active_id) = self.active_tab
            && let Some(tab) = self.tabs.iter_mut().find(|t| t.id == active_id)
            && tab.state == TabState::Active
        {
            tab.state = TabState::Background;
            tab.last_active_secs = now_secs;
        }
    }

    fn enforce_live_tab_cap(&mut self) -> Vec<TabId> {
        let mut hibernated = Vec::new();
        while self.live_tab_count() > self.policy.max_live_tabs {
            let candidate = self
                .tabs
                .iter()
                .enumerate()
                .filter(|(_, t)| {
                    t.state == TabState::Background && !t.pinned && !self.in_use.contains(&t.id)
                })
                .min_by_key(|(_, t)| t.last_active_secs)
                .map(|(idx, _)| idx);

            let Some(idx) = candidate else {
                break;
            };
            self.tabs[idx].sleep();
            hibernated.push(self.tabs[idx].id);
        }
        hibernated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waking_a_tab_leaves_the_one_that_shows() {
        let mut mgr = TabManager::new(test_policy());
        let (front, _) = mgr.open_tab("https://a.test", "A", true, 0);
        let (behind, _) = mgr.open_tab("https://b.test", "B", false, 0);
        let (third, _) = mgr.open_tab("https://c.test", "C", false, 0);
        assert_eq!(mgr.wake(behind, 1), Some(Vec::new()));
        assert_eq!(mgr.wake(behind, 1), None, "it is awake");
        assert_eq!(mgr.active_tab_id(), Some(front));
        // Two may be live, and the one that shows is never put to sleep.
        assert_eq!(mgr.wake(third, 2), Some(vec![behind]));
        assert_eq!(mgr.active_tab_id(), Some(front));
        assert!(mgr.tab(front).is_some_and(|tab| tab.state.is_live()));
        assert_eq!(mgr.wake(TabId(99), 3), None);
    }

    fn test_policy() -> TabPolicy {
        TabPolicy {
            auto_hibernate: true,
            hibernate_after_secs: 60,
            max_live_tabs: 2,
            lazy_load: true,
        }
    }

    #[test]
    fn lazy_loads_background_tabs_until_activated() {
        let mut mgr = TabManager::new(test_policy());
        let (t1, _) = mgr.open_tab("https://servo.org", "Servo", true, 10);
        let (t2, _) = mgr.open_tab("https://rust-lang.org", "Rust", false, 11);

        assert_eq!(mgr.active_tab_id(), Some(t1));
        assert_eq!(mgr.live_tab_count(), 1);
        assert_eq!(mgr.tabs()[1].state, TabState::Unloaded);

        let activation = mgr.activate_tab(t2, 15).expect("activate lazy tab");
        assert!(activation.needs_engine_load);
        assert_eq!(mgr.live_tab_count(), 2);
        assert_eq!(mgr.tabs()[1].state, TabState::Active);
    }

    #[test]
    fn auto_hibernates_idle_unpinned_tabs_and_restores_scroll() {
        let mut mgr = TabManager::new(test_policy());
        let (t1, _) = mgr.open_tab("https://servo.org", "Servo", true, 0);
        mgr.set_scroll_y(t1, 420.0);
        let (t2, _) = mgr.open_tab("https://rust-lang.org", "Rust", true, 10);
        mgr.set_pinned(t2, true);
        let (_t3, evicted) = mgr.open_tab("https://example.com", "Example", true, 20);

        assert_eq!(evicted, vec![t1]);
        assert_eq!(mgr.tabs()[0].state, TabState::Hibernated);

        let restored = mgr.activate_tab(t1, 100).expect("restore hibernated tab");
        assert!(restored.needs_engine_load);
        assert!((restored.restored_scroll_y - 420.0).abs() < f32::EPSILON);

        let swept = mgr.hibernate_idle_tabs(500);
        assert!(!swept.contains(&t2));
    }

    #[test]
    fn tabs_in_use_stay_awake_until_they_are_let_go() {
        let mut mgr = TabManager::new(test_policy());
        let (t1, _) = mgr.open_tab("https://a.example/", "A", true, 0);
        let (t2, _) = mgr.open_tab("https://b.example/", "B", true, 10);
        mgr.keep_awake(vec![t1]);
        // Another goes, though it was used later.
        let (t3, evicted) = mgr.open_tab("https://c.example/", "C", true, 20);
        assert_eq!(evicted, vec![t2]);
        assert_eq!(mgr.hibernate_idle_tabs(500), vec![]);
        mgr.keep_awake(vec![t1, t3]);
        // More than the limit, if all of them are in use.
        let (_, evicted) = mgr.open_tab("https://d.example/", "D", true, 510);
        assert_eq!(evicted, vec![]);
        assert_eq!(mgr.live_tab_count(), 3);

        mgr.keep_awake(Vec::new());
        assert_eq!(mgr.hibernate_idle_tabs(1_000), vec![t1, t3]);
    }

    #[test]
    fn supports_per_tab_back_and_forward_navigation() {
        let mut mgr = TabManager::new(test_policy());
        let (t1, _) = mgr.open_tab("https://servo.org", "Servo", true, 0);
        assert!(!mgr.tab(t1).expect("tab exists").can_go_back());

        assert!(mgr.navigate(t1, "https://rust-lang.org", "Rust"));
        assert!(mgr.navigate(t1, "https://docs.rs", "Docs.rs"));
        assert!(mgr.tab(t1).expect("tab").can_go_back());
        assert!(!mgr.tab(t1).expect("tab").can_go_forward());

        assert_eq!(mgr.go_back(t1), Some("https://rust-lang.org"));
        assert!(mgr.tab(t1).expect("tab").can_go_forward());
        assert_eq!(mgr.go_forward(t1), Some("https://docs.rs"));
    }

    #[test]
    fn only_the_page_in_place_confirms_an_address() {
        let mut mgr = TabManager::new(test_policy());
        let (tab, _) = mgr.open_tab("https://a.example/", "A", true, 0);
        let confirmed = |mgr: &TabManager| {
            let url = mgr.tab(tab).expect("a tab").confirmed_url();
            url.map(str::to_string)
        };
        assert_eq!(confirmed(&mgr), None);
        assert!(mgr.confirm(tab));
        assert!(!mgr.confirm(tab));
        assert_eq!(confirmed(&mgr).as_deref(), Some("https://a.example/"));

        // Asked to go elsewhere twice, but no page comes.
        mgr.leaving(tab);
        mgr.navigate(tab, "https://b.example/", "B");
        assert_eq!(confirmed(&mgr), None);
        mgr.leaving(tab);
        mgr.navigate(tab, "https://c.example/", "C");
        assert!(mgr.stayed(tab));
        assert!(!mgr.stayed(tab));
        assert_eq!(confirmed(&mgr).as_deref(), Some("https://a.example/"));
        let now = mgr.tab(tab).expect("a tab");
        assert_eq!((now.title.as_str(), now.can_go_back()), ("A", false));
    }

    #[test]
    fn a_tab_in_doubt_has_no_address() {
        let mut mgr = TabManager::new(test_policy());
        let (tab, _) = mgr.open_tab("https://bank.example/", "Bank", true, 0);
        mgr.confirm(tab);
        for replace_current in [false, true] {
            mgr.doubt(tab, "https://bank.example/#a", replace_current);
            let now = mgr.tab(tab).expect("a tab");
            assert_eq!(now.address, AddressState::Doubtful);
            assert_eq!((now.url.as_str(), now.title.as_str()), ("", ""));
            assert_eq!(now.confirmed_url(), None);
            assert_eq!(now.reload_url(), "https://bank.example/#a");
            assert_eq!(now.history().len(), 2);
        }
        // What it is asked for next has no page to stay on.
        mgr.leaving(tab);
        mgr.reloading(tab);
        let now = mgr.tab(tab).expect("a tab");
        assert_eq!(now.address, AddressState::Requested);
        assert_eq!(now.url, "https://bank.example/#a");
        assert!(!mgr.stayed(tab));
    }
}
