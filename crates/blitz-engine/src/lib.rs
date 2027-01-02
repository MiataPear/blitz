//! Browser rendering engine abstraction isolating Blitz from Servo + SpiderMonkey internals.

#[cfg(any(feature = "servo-backend", all(windows, feature = "webview2-backend")))]
mod acting;
pub mod dns;
#[cfg(feature = "servo-backend")]
mod holding;
#[cfg(feature = "servo-backend")]
mod naming;
pub mod page;
#[cfg(feature = "servo-backend")]
mod popups;
pub mod servo_backend;
#[cfg(all(windows, feature = "webview2-backend"))]
mod webview2_backend;

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use blitz_adblock::{ContentBlocker, ResourceKind, ResourceRequest, Verdict};
use blitz_config::SecurityConfig;
use blitz_core::TabId;
use blitz_core::page::{
    ControlId, DialogAnswer, HeldId, PageAnswer, PageFailure, PageNews, PageRequest, RequestId,
};
use thiserror::Error;

pub use dns::{DnsError, DnsLookup, DnsRecord, DnsResolver, DnsTransport, SystemDnsTransport};
#[cfg(feature = "servo-backend")]
pub use {dpi, euclid, rustls, servo, servo_backend::ServoEngine, url};

#[cfg(all(windows, feature = "webview2-backend"))]
pub use {
    webview2_backend::{
        MouseButton, MouseInput, PageShortcut, Stage, WebView2Engine, installed_version,
    },
    windows,
};

/// Cursor style requested by web page content under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PageCursor {
    #[default]
    Default,
    Pointer,
    Text,
    Wait,
    Crosshair,
    Move,
    NotAllowed,
    Grab,
    Grabbing,
    ResizeEW,
    ResizeNS,
    ResizeNESW,
    ResizeNWSE,
}

/// Asynchronous notifications emitted by a live rendering engine (such as Servo).
#[derive(Debug, Clone, PartialEq)]
pub enum EngineEvent {
    TitleChanged {
        tab_id: TabId,
        title: String,
    },
    UrlChanged {
        tab_id: TabId,
        url: String,
        /// `true` for in-place redirects / `history.replaceState`; `false` for new history entries.
        replace_current: bool,
    },
    /// The page in place may be of another site than the engine says, so its address is not certain.
    /// Lasts until the next [`EngineEvent::UrlChanged`].
    AddressInDoubt {
        tab_id: TabId,
        /// What the engine says. Loading it anew ends the doubt, but nobody may take it for the
        /// address of the page in place.
        claimed: String,
        replace_current: bool,
    },
    /// A page that Blitz asked for won't come, and the one before stays in place.
    PageStayed {
        tab_id: TabId,
    },
    LoadStatusChanged {
        tab_id: TabId,
        loading: bool,
    },
    /// The page, or a video in it, wants the whole screen, or no longer does.
    FullScreenChanged {
        tab_id: TabId,
        full_screen: bool,
    },
    CursorChanged {
        tab_id: TabId,
        cursor: PageCursor,
    },
    NewFrameReady {
        tab_id: TabId,
    },
    ContentBlocked,
    OpenNewTab {
        url: String,
    },
    /// A page opened a WebView that is waiting for a tab. See [`WebEngine::adopt_webview`].
    WebViewOpened {
        url: String,
        /// The tab whose page asked for it, if known.
        opener: Option<TabId>,
    },
    /// An answer, held load, pop-up or dropdown from a page.
    Page(PageNews),
}

/// Process-isolation strategy enforced by the engine backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsolationMode {
    /// Separate OS-sandboxed content processes per pipeline/site (Servo `--multiprocess`).
    MultiProcessSandboxed,
    /// Single-process embedding mode (lower IPC overhead for local testing).
    SingleProcess,
}

/// Engine startup settings derived from user security preferences.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineConfig {
    pub isolation: IsolationMode,
    pub enable_sandbox: bool,
    pub https_first: bool,
    /// Optional SQLite file path for Servo's on-disk HTTP cache (reduces in-RAM cache pressure).
    pub http_disk_cache_path: Option<PathBuf>,
}

impl EngineConfig {
    /// Configure an on-disk HTTP cache file path for the rendering engine.
    #[must_use]
    pub fn with_http_disk_cache(mut self, path: PathBuf) -> Self {
        self.http_disk_cache_path = Some(path);
        self
    }
}

impl From<&SecurityConfig> for EngineConfig {
    fn from(cfg: &SecurityConfig) -> Self {
        Self {
            isolation: if cfg.enable_multiprocess {
                IsolationMode::MultiProcessSandboxed
            } else {
                IsolationMode::SingleProcess
            },
            enable_sandbox: cfg.enable_sandbox,
            https_first: cfg.https_first,
            http_disk_cache_path: None,
        }
    }
}

/// Rectangular viewport region (in physical pixels) where a WebView should render.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewportRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Errors returned by engine operations.
#[derive(Debug, Error)]
pub enum EngineError {
    #[error("webview not found for tab {0:?}")]
    UnknownTab(TabId),
    #[error("invalid URL '{0}'")]
    InvalidUrl(String),
    #[error("servo backend is not enabled in this build")]
    ServoUnavailable,
    #[error("WebView2 failed: {0}")]
    WebView2(String),
}

/// Abstract interface implemented by Servo (production) and [`MockEngine`] (fast headless dev/tests).
pub trait WebEngine {
    /// Human-readable engine name (e.g., `"Servo + SpiderMonkey"` or `"Blitz MockEngine"`).
    fn backend_name(&self) -> &'static str;

    /// Active process isolation policy.
    fn isolation_mode(&self) -> IsolationMode;

    /// Allocate a new rendering/JS WebView for `tab_id` and start loading `url`.
    fn create_webview(
        &mut self,
        tab_id: TabId,
        url: &str,
        viewport: ViewportRect,
    ) -> Result<(), EngineError>;

    /// Navigate an existing live WebView to `url`.
    fn navigate(&mut self, tab_id: TabId, url: &str) -> Result<(), EngineError>;

    /// Resize an existing live WebView to match updated Taffy layout bounds.
    fn resize(&mut self, tab_id: TabId, viewport: ViewportRect) -> Result<(), EngineError>;

    /// Destroy a tab's WebView (used on tab close and automatic hibernation to reclaim RAM).
    fn destroy_webview(&mut self, tab_id: TabId);

    /// Reload an existing live WebView (defaults to re-navigating when unsupported). `url` is what to
    /// load if the WebView can't be trusted any more.
    fn reload(&mut self, tab_id: TabId, url: &str) -> Result<(), EngineError> {
        self.navigate(tab_id, url)
    }

    /// Stop loading the page in `tab_id`.
    fn stop(&mut self, _tab_id: TabId) {}

    /// Attach the oldest WebView announced by [`EngineEvent::WebViewOpened`] to `tab_id`.
    fn adopt_webview(&mut self, _tab_id: TabId, _viewport: ViewportRect) {}

    /// Ask the page in `tab` something. The answer arrives as [`PageNews::Answer`].
    fn page_request(&mut self, _tab: TabId, _request: RequestId, _what: PageRequest) {}

    /// Hold the page loads of `tab` until they are answered with [`WebEngine::answer_held`].
    fn set_guarded(&mut self, _tab: TabId, _guarded: bool) {}

    /// Let a held load go on, or cancel it.
    fn answer_held(&mut self, _id: HeldId, _allow: bool) {}

    /// Answer a page's pop-up.
    fn answer_dialog(&mut self, _id: ControlId, _answer: DialogAnswer) {}

    /// Answer a page's dropdown; `None` keeps its value.
    fn answer_dropdown(&mut self, _id: ControlId, _chosen: Option<Vec<usize>>) {}

    /// Notify the engine which tab is currently visible in the viewport.
    fn set_active_tab(&mut self, _tab_id: Option<TabId>) {}

    /// Update the `HiDPI` scale factor for all live WebViews.
    fn set_scale_factor(&mut self, _scale: f32) {}

    /// Whether this engine paints live web content directly into the viewport.
    fn paints_page(&self) -> bool {
        false
    }

    /// Whether any active WebView currently has CSS/RAF animations running.
    fn is_animating(&self) -> bool {
        false
    }

    /// Drain asynchronous events emitted by the engine since the last call.
    fn drain_events(&mut self) -> Vec<EngineEvent> {
        Vec::new()
    }

    /// Share the blocker to consult before every network request.
    fn attach_blocker(&mut self, blocker: Rc<ContentBlocker>);

    /// `true` only if this engine cancels the requests its blocker rejects.
    ///
    /// Filter lists are downloaded, and the UI claims protection, based on this answer.
    fn blocks_requests(&self) -> bool;

    /// When the event loop has to be pumped at the latest, if nothing wakes it before.
    fn wakes_at(&self) -> Option<Instant> {
        None
    }

    /// Pump one tick of the engine event loop (maps to `Servo::spin_event_loop`).
    fn spin_event_loop(&mut self);

    /// Release cached engine/network memory (e.g. DNS cache, decoded images) under memory pressure.
    fn reclaim_memory(&mut self) {}

    /// Number of currently live engine WebViews.
    fn live_view_count(&self) -> usize;
}

/// Lightweight deterministic backend used until Servo's native toolchain is enabled,
/// and for fast headless unit/integration tests in Docker and CI.
#[derive(Debug)]
pub struct MockEngine {
    config: EngineConfig,
    views: HashMap<TabId, MockView>,
    events: Vec<EngineEvent>,
    dns: DnsResolver,
    journal: Option<Vec<MockCall>>,
    blocker: Rc<ContentBlocker>,
    blocks_requests: bool,
}

/// Something that a [`MockEngine`] was told to do.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum MockCall {
    Navigate(TabId, String),
    Close(TabId),
    Page(TabId, RequestId, PageRequest),
    Guard(TabId, bool),
    AnswerHeld(HeldId, bool),
    AnswerDialog(ControlId, DialogAnswer),
    AnswerDropdown(ControlId, Option<Vec<usize>>),
}

#[derive(Debug, Clone)]
struct MockView {
    url: String,
    viewport: ViewportRect,
}

impl MockEngine {
    #[must_use]
    pub fn new(config: EngineConfig) -> Self {
        Self {
            config,
            views: HashMap::new(),
            events: Vec::new(),
            dns: DnsResolver::system(256, 600),
            journal: None,
            blocker: Rc::default(),
            blocks_requests: false,
        }
    }

    /// Write down from now on what the engine is told to do, for tests of what tells it. Whoever does
    /// this plays the pages too: requests to them wait for an answer from [`Self::report`].
    pub fn keep_journal(&mut self) {
        self.journal = Some(Vec::new());
    }

    /// What was written down since the last time.
    pub fn take_journal(&mut self) -> Vec<MockCall> {
        self.journal
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    fn note(&mut self, call: MockCall) {
        if let Some(journal) = &mut self.journal {
            journal.push(call);
        }
    }

    /// Act like an engine that loads resources and honours the blocker, for tests.
    #[must_use]
    pub const fn with_request_blocking(mut self) -> Self {
        self.blocks_requests = true;
        self
    }

    /// Pretend the page in `tab_id` wants to load `url`, and return what happens to the request.
    pub fn simulate_request(
        &self,
        tab_id: TabId,
        url: &str,
        kind: ResourceKind,
    ) -> Result<Verdict, EngineError> {
        let page_url = self
            .current_url(tab_id)
            .ok_or(EngineError::UnknownTab(tab_id))?;
        if !self.blocks_requests {
            return Ok(Verdict::Allow);
        }
        Ok(self.blocker.check(&ResourceRequest {
            url,
            page_url,
            kind,
        }))
    }

    /// Borrow the engine's bounded DNS resolver.
    #[must_use]
    pub const fn dns(&self) -> &DnsResolver {
        &self.dns
    }

    /// Mutably borrow the engine's bounded DNS resolver.
    pub const fn dns_mut(&mut self) -> &mut DnsResolver {
        &mut self.dns
    }

    /// Normalize URLs according to `https_first` policy.
    pub fn normalize_url(&self, raw: &str) -> Result<String, EngineError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(EngineError::InvalidUrl(raw.to_string()));
        }
        if trimmed.starts_with("https://")
            || trimmed.starts_with("http://")
            || trimmed.starts_with("about:")
        {
            if self.config.https_first
                && let Some(rest) = trimmed.strip_prefix("http://")
                && !rest.starts_with("localhost")
                && !rest.starts_with("127.0.0.1")
            {
                return Ok(format!("https://{rest}"));
            }
            return Ok(trimmed.to_string());
        }
        Ok(format!("https://{trimmed}"))
    }

    /// Report something that no page here can bring about.
    pub fn report(&mut self, events: impl IntoIterator<Item = EngineEvent>) {
        self.events.extend(events);
    }

    /// Every page is there at once.
    fn arrived(&mut self, tab_id: TabId, url: String) {
        self.events.push(EngineEvent::UrlChanged {
            tab_id,
            url,
            replace_current: true,
        });
    }

    /// Inspect current URL loaded in a mock WebView.
    #[must_use]
    pub fn current_url(&self, tab_id: TabId) -> Option<&str> {
        self.views.get(&tab_id).map(|v| v.url.as_str())
    }
}

impl WebEngine for MockEngine {
    fn backend_name(&self) -> &'static str {
        "Blitz MockEngine (Servo-compatible trait boundary)"
    }

    fn isolation_mode(&self) -> IsolationMode {
        self.config.isolation
    }

    fn create_webview(
        &mut self,
        tab_id: TabId,
        url: &str,
        viewport: ViewportRect,
    ) -> Result<(), EngineError> {
        let normalized = self.normalize_url(url)?;
        self.views.insert(
            tab_id,
            MockView {
                url: normalized.clone(),
                viewport,
            },
        );
        self.arrived(tab_id, normalized);
        Ok(())
    }

    fn navigate(&mut self, tab_id: TabId, url: &str) -> Result<(), EngineError> {
        let normalized = self.normalize_url(url)?;
        let view = self
            .views
            .get_mut(&tab_id)
            .ok_or(EngineError::UnknownTab(tab_id))?;
        view.url.clone_from(&normalized);
        self.note(MockCall::Navigate(tab_id, normalized.clone()));
        self.arrived(tab_id, normalized);
        Ok(())
    }

    fn drain_events(&mut self) -> Vec<EngineEvent> {
        std::mem::take(&mut self.events)
    }

    fn resize(&mut self, tab_id: TabId, viewport: ViewportRect) -> Result<(), EngineError> {
        let view = self
            .views
            .get_mut(&tab_id)
            .ok_or(EngineError::UnknownTab(tab_id))?;
        view.viewport = viewport;
        Ok(())
    }

    fn destroy_webview(&mut self, tab_id: TabId) {
        self.views.remove(&tab_id);
        self.note(MockCall::Close(tab_id));
    }

    fn page_request(&mut self, tab: TabId, request: RequestId, what: PageRequest) {
        if self.journal.is_some() {
            self.note(MockCall::Page(tab, request, what));
            return;
        }
        // There is no page, and nobody may wait for one.
        let answer = PageAnswer::Failed(PageFailure::Asleep);
        self.events.push(EngineEvent::Page(PageNews::Answer {
            tab,
            request,
            answer,
        }));
    }

    fn set_guarded(&mut self, tab: TabId, guarded: bool) {
        self.note(MockCall::Guard(tab, guarded));
    }

    fn answer_held(&mut self, id: HeldId, allow: bool) {
        self.note(MockCall::AnswerHeld(id, allow));
    }

    fn answer_dialog(&mut self, id: ControlId, answer: DialogAnswer) {
        self.note(MockCall::AnswerDialog(id, answer));
    }

    fn answer_dropdown(&mut self, id: ControlId, chosen: Option<Vec<usize>>) {
        self.note(MockCall::AnswerDropdown(id, chosen));
    }

    fn attach_blocker(&mut self, blocker: Rc<ContentBlocker>) {
        self.blocker = blocker;
    }

    fn blocks_requests(&self) -> bool {
        self.blocks_requests
    }

    fn spin_event_loop(&mut self) {}

    fn reclaim_memory(&mut self) {
        self.dns.clear();
        self.views.shrink_to_fit();
    }

    fn live_view_count(&self) -> usize {
        self.views.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_engine_lifecycle_and_https_upgrade() {
        let cfg = EngineConfig {
            isolation: IsolationMode::MultiProcessSandboxed,
            enable_sandbox: true,
            https_first: true,
            http_disk_cache_path: None,
        };
        let mut engine = MockEngine::new(cfg);
        let vp = ViewportRect {
            x: 0,
            y: 80,
            width: 1280,
            height: 720,
        };

        engine
            .create_webview(TabId(1), "http://example.com", vp)
            .expect("create webview");
        assert_eq!(engine.live_view_count(), 1);
        assert_eq!(engine.current_url(TabId(1)), Some("https://example.com"));

        engine
            .navigate(TabId(1), "http://localhost:8080")
            .expect("navigate localhost");
        assert_eq!(engine.current_url(TabId(1)), Some("http://localhost:8080"));

        engine.destroy_webview(TabId(1));
        assert_eq!(engine.live_view_count(), 0);
    }

    #[test]
    fn without_real_pages_every_request_is_answered_at_once() {
        let mut engine = MockEngine::new(EngineConfig {
            isolation: IsolationMode::SingleProcess,
            enable_sandbox: false,
            https_first: false,
            http_disk_cache_path: None,
        });
        let (tab, request) = (TabId(1), RequestId(7));
        engine.page_request(tab, request, PageRequest::Read { from: 0 });
        let answer = PageAnswer::Failed(PageFailure::Asleep);
        let news = PageNews::Answer {
            tab,
            request,
            answer,
        };
        assert_eq!(engine.drain_events(), [EngineEvent::Page(news)]);
    }
}
