//! Browser rendering engine abstraction isolating Blitz from Servo + SpiderMonkey internals.

pub mod dns;
pub mod find;
pub mod servo_backend;

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use blitz_adblock::{ContentBlocker, ResourceKind, ResourceRequest, Verdict};
use blitz_config::SecurityConfig;
use blitz_core::TabId;
use thiserror::Error;

pub use dns::{DnsError, DnsLookup, DnsRecord, DnsResolver, DnsTransport, SystemDnsTransport};
pub use find::{FindStep, Found, MAX_MATCHES};
#[cfg(feature = "servo-backend")]
pub use {dpi, euclid, rustls, servo, servo_backend::ServoEngine, url};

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
#[derive(Debug, Clone, PartialEq, Eq)]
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
    LoadStatusChanged {
        tab_id: TabId,
        loading: bool,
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
    /// Answers [`WebEngine::find`].
    Found {
        tab_id: TabId,
        found: Found,
    },
}

/// How web pages are kept apart from the browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsolationMode {
    /// Pages in their own processes, held back by the operating system's sandbox. No engine
    /// offers this yet.
    MultiProcessSandboxed,
    /// Pages in Blitz's own process, with no sandbox around them.
    SingleProcess,
}

/// Engine startup settings derived from user security preferences.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineConfig {
    /// What the settings ask for. [`WebEngine::isolation_mode`] says what is in place.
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
}

/// Abstract interface implemented by Servo (production) and [`MockEngine`] (fast headless dev/tests).
pub trait WebEngine {
    /// Human-readable engine name (e.g., `"Servo + SpiderMonkey"` or `"Blitz MockEngine"`).
    fn backend_name(&self) -> &'static str;

    /// The isolation really in place, which may be less than the settings ask for.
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

    /// Reload an existing live WebView (defaults to re-navigating when unsupported).
    fn reload(&mut self, tab_id: TabId, url: &str) -> Result<(), EngineError> {
        self.navigate(tab_id, url)
    }

    /// Notify the engine which tab is currently visible in the viewport.
    fn set_active_tab(&mut self, _tab_id: Option<TabId>) {}

    /// Whether a page holds text someone typed, which would be gone if its WebView was destroyed.
    fn has_typed_text(&self, _tab_id: TabId) -> bool {
        false
    }

    /// Update the `HiDPI` scale factor for all live WebViews.
    fn set_scale_factor(&mut self, _scale: f32) {}

    /// Lay out the page in `tab_id` at `percent` of its normal size, if it is live.
    fn set_page_zoom(&mut self, _tab_id: TabId, _percent: u16) {}

    /// Look for `text` in the page in `tab_id` and show a match. The answer comes as
    /// [`EngineEvent::Found`].
    fn find(&mut self, _tab_id: TabId, _text: &str, _step: FindStep) {}

    /// Whether this engine paints live web content directly into the viewport.
    fn paints_page(&self) -> bool {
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

    /// Pump one tick of the engine event loop (maps to `Servo::spin_event_loop`).
    fn spin_event_loop(&mut self);

    /// Release cached engine/network memory (e.g. DNS cache, decoded images) under memory pressure.
    fn reclaim_memory(&mut self) {}

    /// Free everything the engine can build again, such as page textures and glyphs, and give
    /// unused heap back to the system. The next change to the page takes a little longer to draw,
    /// so call this once the page has gone quiet or can't be seen.
    fn release_idle_memory(&mut self) {}

    /// Number of currently live engine WebViews.
    fn live_view_count(&self) -> usize;
}

/// The memory this process uses, in bytes, as the system's own tools show it.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)] // The system has no safe way to ask for this.
#[must_use]
pub fn memory_in_use() -> Option<u64> {
    /// `RUSAGE_INFO_V4` from <sys/resource.h>, and where its `ri_phys_footprint` is.
    const VERSION: i32 = 4;
    const FOOTPRINT: usize = 9;
    unsafe extern "C" {
        fn proc_pid_rusage(pid: i32, version: i32, usage: *mut u64) -> i32;
    }
    let pid = i32::try_from(std::process::id()).ok()?;
    let mut usage = [0_u64; 64];
    // SAFETY: version 4 of the structure takes 296 bytes, and `usage` has room for 512.
    let failed = unsafe { proc_pid_rusage(pid, VERSION, usage.as_mut_ptr()) } != 0;
    (!failed).then_some(usage[FOOTPRINT])
}

/// The memory this process uses, in bytes, as the system's own tools show it.
#[cfg(target_os = "linux")]
#[must_use]
pub fn memory_in_use() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?;
    let kibibytes: u64 = line.split_whitespace().next()?.parse().ok()?;
    Some(kibibytes * 1024)
}

/// The memory this process uses, in bytes: what it has claimed for itself alone, whether or not it
/// is in RAM right now. Windows moves quiet memory out of RAM, which frees nothing.
#[cfg(windows)]
#[allow(unsafe_code)] // The system has no safe way to ask for this.
#[must_use]
pub fn memory_in_use() -> Option<u64> {
    /// `PROCESS_MEMORY_COUNTERS_EX` from <psapi.h>.
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        size: u32,
        page_faults: u32,
        /// Peak and current working set, four pool quotas, and page file use with its peak.
        others: [usize; 8],
        private_usage: usize,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut std::ffi::c_void,
            counters: *mut Counters,
            size: u32,
        ) -> i32;
    }
    let size = u32::try_from(size_of::<Counters>()).ok()?;
    let mut counters = Counters {
        size,
        ..Counters::default()
    };
    // SAFETY: the handle of the own process is always valid, and `size` is that of `counters`.
    let worked = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &raw mut counters, size) };
    (worked != 0).then_some(counters.private_usage as u64)
}

/// Not known on this system yet.
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
#[must_use]
pub const fn memory_in_use() -> Option<u64> {
    None
}

/// Give freed memory back to the system, which otherwise still counts it as in use by Blitz.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)] // The system has no safe way to ask for this.
pub fn return_unused_heap() {
    unsafe extern "C" {
        fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
    }
    // SAFETY: a null zone means every zone, and a goal of zero means as much as possible.
    // Only unused memory is touched.
    unsafe {
        malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
    }
}

/// Give freed memory back to the system, which otherwise still counts it as in use by Blitz.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[allow(unsafe_code)] // The system has no safe way to ask for this.
pub fn return_unused_heap() {
    unsafe extern "C" {
        fn malloc_trim(keep: usize) -> i32;
    }
    // SAFETY: only unused memory is touched.
    unsafe {
        malloc_trim(0);
    }
}

/// Give freed memory back to the system, which otherwise still counts it as in use by Blitz.
#[cfg(windows)]
#[allow(unsafe_code)] // The system has no safe way to ask for this.
pub fn return_unused_heap() {
    /// `HEAP_OPTIMIZE_RESOURCES_INFORMATION` from <winnt.h>.
    #[repr(C)]
    struct Optimize {
        version: u32,
        flags: u32,
    }
    const OPTIMIZE_RESOURCES: i32 = 3;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn HeapSetInformation(
            heap: *mut std::ffi::c_void,
            class: i32,
            information: *const Optimize,
            size: usize,
        ) -> i32;
    }
    let optimize = Optimize {
        version: 1,
        flags: 0,
    };
    // SAFETY: a null heap means every heap, and the size is that of `optimize`. Only unused memory
    // is touched.
    unsafe {
        HeapSetInformation(
            std::ptr::null_mut(),
            OPTIMIZE_RESOURCES,
            &raw const optimize,
            size_of::<Optimize>(),
        );
    }
}

/// There is no way to ask for this here.
#[cfg(not(any(
    target_os = "macos",
    all(target_os = "linux", target_env = "gnu"),
    windows
)))]
pub const fn return_unused_heap() {}

/// Lightweight deterministic backend used until Servo's native toolchain is enabled,
/// and for fast headless unit/integration tests in Docker and CI.
#[derive(Debug)]
pub struct MockEngine {
    config: EngineConfig,
    views: HashMap<TabId, MockView>,
    dns: DnsResolver,
    blocker: Rc<ContentBlocker>,
    blocks_requests: bool,
    typed_text: Option<TabId>,
    events: Vec<EngineEvent>,
}

#[derive(Debug, Clone)]
struct MockView {
    url: String,
    viewport: ViewportRect,
    zoom_percent: u16,
}

impl MockEngine {
    #[must_use]
    pub fn new(config: EngineConfig) -> Self {
        Self {
            config,
            views: HashMap::new(),
            dns: DnsResolver::system(256, 600),
            blocker: Rc::default(),
            blocks_requests: false,
            typed_text: None,
            events: Vec::new(),
        }
    }

    /// Pretend someone typed into the page in `tab_id`, for tests.
    pub const fn set_typed_text(&mut self, tab_id: Option<TabId>) {
        self.typed_text = tab_id;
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

    /// Inspect current URL loaded in a mock WebView.
    #[must_use]
    pub fn current_url(&self, tab_id: TabId) -> Option<&str> {
        self.views.get(&tab_id).map(|v| v.url.as_str())
    }

    /// The zoom of a mock WebView, in percent.
    #[must_use]
    pub fn page_zoom(&self, tab_id: TabId) -> Option<u16> {
        self.views.get(&tab_id).map(|v| v.zoom_percent)
    }
}

impl WebEngine for MockEngine {
    /// Every page has one match.
    fn find(&mut self, tab_id: TabId, _text: &str, _step: FindStep) {
        let found = Found {
            current: 1,
            total: 1,
        };
        self.events.push(EngineEvent::Found { tab_id, found });
    }

    fn drain_events(&mut self) -> Vec<EngineEvent> {
        std::mem::take(&mut self.events)
    }

    fn set_page_zoom(&mut self, tab_id: TabId, percent: u16) {
        if let Some(view) = self.views.get_mut(&tab_id) {
            view.zoom_percent = percent;
        }
    }

    fn has_typed_text(&self, tab_id: TabId) -> bool {
        self.typed_text == Some(tab_id)
    }

    fn backend_name(&self) -> &'static str {
        "Blitz MockEngine (Servo-compatible trait boundary)"
    }

    fn isolation_mode(&self) -> IsolationMode {
        IsolationMode::SingleProcess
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
                url: normalized,
                viewport,
                zoom_percent: 100,
            },
        );
        Ok(())
    }

    fn navigate(&mut self, tab_id: TabId, url: &str) -> Result<(), EngineError> {
        let normalized = self.normalize_url(url)?;
        let view = self
            .views
            .get_mut(&tab_id)
            .ok_or(EngineError::UnknownTab(tab_id))?;
        view.url = normalized;
        Ok(())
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

    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    #[test]
    fn unused_heap_goes_back_to_the_system_without_harm() {
        let kept: Vec<Vec<u8>> = (0..1000).map(|i| vec![i as u8; 4096]).collect();
        drop((0..20_000).map(|_| vec![1_u8; 4096]).collect::<Vec<_>>());
        return_unused_heap();
        assert!(
            kept.iter()
                .enumerate()
                .all(|(i, block)| block[4095] == i as u8)
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    #[test]
    fn memory_in_use_counts_what_we_allocate() {
        let before = memory_in_use().expect("this system can tell");
        let block = std::hint::black_box(vec![1_u8; 64 << 20]);
        let after = memory_in_use().expect("this system can tell");
        assert!(after >= before + (48 << 20), "{before} {after}");
        drop(block);
    }

    #[test]
    fn mock_engine_lifecycle_and_https_upgrade() {
        let cfg = EngineConfig {
            isolation: IsolationMode::MultiProcessSandboxed,
            enable_sandbox: true,
            https_first: true,
            http_disk_cache_path: None,
        };
        let mut engine = MockEngine::new(cfg);
        // Asking for a sandbox does not make one.
        assert_eq!(engine.isolation_mode(), IsolationMode::SingleProcess);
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
}
