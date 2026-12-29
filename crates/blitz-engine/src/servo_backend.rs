//! Servo + SpiderMonkey embedding integration (`servo` 0.9.0).
//!
//! Built behind the `servo-backend` Cargo feature so fast headless unit tests and CI
//! continue using [`crate::MockEngine`], while desktop Blitz renders real HTML5, CSS3,
//! and `SpiderMonkey` `JavaScript` directly into `Scene::page` with zero-copy GPU blitting.

#[cfg(not(feature = "servo-backend"))]
mod placeholder {
    use crate::{EngineConfig, EngineError};

    /// Placeholder handle used when `servo-backend` is disabled at compile time.
    #[derive(Debug)]
    pub struct ServoEmbedderPlaceholder {
        config: EngineConfig,
    }

    impl ServoEmbedderPlaceholder {
        /// Attempt to initialize the Servo engine backend.
        pub fn try_new(config: EngineConfig) -> Result<Self, EngineError> {
            let _ = config;
            Err(EngineError::ServoUnavailable)
        }

        #[must_use]
        pub const fn config(&self) -> &EngineConfig {
            &self.config
        }
    }
}

#[cfg(not(feature = "servo-backend"))]
pub use placeholder::ServoEmbedderPlaceholder;

#[cfg(feature = "servo-backend")]
mod live {
    use std::cell::{Cell, RefCell};
    use std::collections::{HashMap, HashSet, VecDeque};
    use std::fmt;
    use std::rc::Rc;
    use std::sync::Once;
    use std::time::{Duration, Instant};

    use blitz_core::TabId;
    use blitz_core::page::{PageAnswer, PageFailure, PageNews, PageRequest, RequestId};
    use euclid::Scale;
    use euclid::default::{Point2D, Rect as EuclidRect, Size2D};
    use serde_json::json;
    use servo::{
        ClipboardDelegate, CreateNewWebViewRequest, Cursor, EventLoopWaker, InputEvent, JSValue,
        JavaScriptEvaluationError, LoadStatus, OffscreenRenderingContext, Opts, Preferences,
        RenderingContext, Servo, ServoBuilder, WebView, WebViewBuilder, WebViewDelegate, WebViewId,
    };
    use url::Url;

    use crate::{
        DnsResolver, EngineConfig, EngineError, EngineEvent, IsolationMode, PageCursor,
        ViewportRect, WebEngine, page,
    };

    /// The web's default canvas. Pages that set no background count on white behind their black text.
    const PAGE_CANVAS_RGBA: [f64; 4] = [1.0, 1.0, 1.0, 1.0];

    /// How long a page can take over a request before it counts as not ready.
    const PAGE_PATIENCE: Duration = Duration::from_secs(15);

    static RUSTLS_INIT: Once = Once::new();

    /// Install the `aws-lc-rs` crypto provider required by Servo's TLS stack (idempotent).
    pub fn ensure_crypto_provider() {
        RUSTLS_INIT.call_once(|| {
            let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        });
    }

    /// A page request that has no answer yet.
    struct Waiting {
        tab: TabId,
        request: RequestId,
        since: Instant,
    }

    struct SharedState {
        webview_to_tab: RefCell<HashMap<WebViewId, TabId>>,
        last_history_index: RefCell<HashMap<WebViewId, usize>>,
        expecting_host_nav: RefCell<HashSet<WebViewId>>,
        events: RefCell<Vec<EngineEvent>>,
        active_cursor: Cell<PageCursor>,
        animating_views: RefCell<HashMap<WebViewId, bool>>,
        /// Opened by pages, and not in a tab yet. Dropping one closes it.
        unadopted: RefCell<VecDeque<WebView>>,
        /// Servo drops a script's answer when its page goes away, so requests are kept here too.
        waiting: RefCell<Vec<Waiting>>,
    }

    impl SharedState {
        fn new() -> Self {
            Self {
                webview_to_tab: RefCell::new(HashMap::new()),
                last_history_index: RefCell::new(HashMap::new()),
                expecting_host_nav: RefCell::new(HashSet::new()),
                events: RefCell::new(Vec::new()),
                active_cursor: Cell::new(PageCursor::Default),
                animating_views: RefCell::new(HashMap::new()),
                unadopted: RefCell::new(VecDeque::new()),
                waiting: RefCell::new(Vec::new()),
            }
        }

        fn tab_for(&self, webview: &WebView) -> Option<TabId> {
            self.webview_to_tab.borrow().get(&webview.id()).copied()
        }

        fn push(&self, event: EngineEvent) {
            self.events.borrow_mut().push(event);
        }

        /// Answer a page request, unless it has been answered already.
        fn answer(&self, request: RequestId, answer: PageAnswer) {
            let mut waiting = self.waiting.borrow_mut();
            let Some(at) = waiting.iter().position(|one| one.request == request) else {
                return;
            };
            let Waiting { tab, .. } = waiting.remove(at);
            self.push(EngineEvent::Page(PageNews::Answer {
                tab,
                request,
                answer,
            }));
        }

        /// Fail the page requests that `lost` picks.
        fn give_up(&self, why: &PageFailure, lost: impl Fn(&Waiting) -> bool) {
            let requests: Vec<RequestId> = self
                .waiting
                .borrow()
                .iter()
                .filter(|one| lost(one))
                .map(|one| one.request)
                .collect();
            for request in requests {
                self.answer(request, PageAnswer::Failed(why.clone()));
            }
        }
    }

    struct BlitzWebViewDelegate {
        shared: Rc<SharedState>,
        on_frame_ready: Rc<dyn Fn()>,
    }

    impl WebViewDelegate for BlitzWebViewDelegate {
        fn notify_new_frame_ready(&self, webview: WebView) {
            if let Some(tab_id) = self.shared.tab_for(&webview) {
                self.shared.push(EngineEvent::NewFrameReady { tab_id });
            }
            (self.on_frame_ready)();
        }

        fn notify_page_title_changed(&self, webview: WebView, title: Option<String>) {
            if let (Some(tab_id), Some(title)) = (self.shared.tab_for(&webview), title) {
                let trimmed = title.trim();
                if !trimmed.is_empty() {
                    self.shared.push(EngineEvent::TitleChanged {
                        tab_id,
                        title: trimmed.to_string(),
                    });
                }
            }
        }

        fn notify_history_changed(&self, webview: WebView, entries: Vec<Url>, current: usize) {
            let Some(tab_id) = self.shared.tab_for(&webview) else {
                return;
            };
            let Some(url) = entries.get(current) else {
                return;
            };
            let raw = url.as_str();
            if raw == "about:blank" {
                return;
            }
            let prev = self
                .shared
                .last_history_index
                .borrow_mut()
                .insert(webview.id(), current);
            let host_initiated = self
                .shared
                .expecting_host_nav
                .borrow_mut()
                .remove(&webview.id());
            // Initial load, host-initiated loads, HTTP redirects, and `history.replaceState`
            // update the active entry in-place so Back doesn't get stuck on redirect params.
            let replace_current = host_initiated || prev.is_none_or(|last| last == current);
            self.shared.push(EngineEvent::UrlChanged {
                tab_id,
                url: raw.to_string(),
                replace_current,
            });
        }

        fn notify_load_status_changed(&self, webview: WebView, status: LoadStatus) {
            if let Some(tab_id) = self.shared.tab_for(&webview) {
                if status == LoadStatus::Started {
                    // A new page is in place, and the old one may never answer.
                    self.shared
                        .give_up(&PageFailure::NotReady, |one| one.tab == tab_id);
                }
                let loading = matches!(status, LoadStatus::Started | LoadStatus::HeadParsed);
                self.shared
                    .push(EngineEvent::LoadStatusChanged { tab_id, loading });
            }
        }

        /// `target="_blank"` links and `window.open`.
        fn request_create_new(&self, parent: WebView, request: CreateNewWebViewRequest) {
            let webview = request
                .builder(parent.rendering_context())
                .delegate(parent.delegate())
                .clipboard_delegate(parent.clipboard_delegate())
                .hidpi_scale_factor(parent.hidpi_scale_factor())
                .build();
            let url = webview.url();
            self.shared.unadopted.borrow_mut().push_back(webview);
            self.shared.push(EngineEvent::WebViewOpened {
                url: url.map_or_else(|| "about:blank".to_string(), String::from),
                opener: self.shared.tab_for(&parent),
            });
        }

        fn notify_cursor_changed(&self, webview: WebView, cursor: Cursor) {
            let mapped = map_cursor(cursor);
            self.shared.active_cursor.set(mapped);
            if let Some(tab_id) = self.shared.tab_for(&webview) {
                self.shared.push(EngineEvent::CursorChanged {
                    tab_id,
                    cursor: mapped,
                });
            }
        }

        fn notify_animating_changed(&self, webview: WebView, animating: bool) {
            if animating {
                self.shared
                    .animating_views
                    .borrow_mut()
                    .insert(webview.id(), true);
            } else {
                self.shared
                    .animating_views
                    .borrow_mut()
                    .remove(&webview.id());
            }
        }
    }

    /// Production [`WebEngine`] backed by Servo (`0.9.0`) + `SpiderMonkey` + `WebRender`.
    ///
    /// Memory design:
    /// - Shares a **single** [`OffscreenRenderingContext`] FBO across all tabs (~17 MiB max
    ///   VRAM instead of multiplying by every open tab).
    /// - Internal `about:` pages (like `about:newtab`) allocate **zero** Servo `WebView`s.
    /// - Background tabs are hidden and unfocused (`hide()` / `set_focused(false)`), and
    ///   hibernated or closed tabs drop their `WebView` completely to free SpiderMonkey RAM.
    pub struct ServoEngine {
        config: EngineConfig,
        servo: Servo,
        rendering_context: Rc<dyn RenderingContext>,
        /// The same context when it can be blitted into a window; `None` without a window.
        offscreen: Option<Rc<OffscreenRenderingContext>>,
        delegate: Rc<BlitzWebViewDelegate>,
        clipboard_delegate: Option<Rc<dyn ClipboardDelegate>>,
        shared: Rc<SharedState>,
        views: HashMap<TabId, WebView>,
        active_tab: Option<TabId>,
        scale_factor: f32,
        dns: DnsResolver,
    }

    impl fmt::Debug for ServoEngine {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("ServoEngine")
                .field("isolation", &self.config.isolation)
                .field("live_views", &self.views.len())
                .field("active_tab", &self.active_tab)
                .field("scale_factor", &self.scale_factor)
                .finish_non_exhaustive()
        }
    }

    impl ServoEngine {
        /// Construct a live [`ServoEngine`] wired to an offscreen GPU context and host waker.
        #[must_use]
        pub fn new(
            config: EngineConfig,
            rendering_context: Rc<OffscreenRenderingContext>,
            waker: Box<dyn EventLoopWaker>,
            scale_factor: f32,
            on_frame_ready: Rc<dyn Fn()>,
        ) -> Self {
            let context = Rc::clone(&rendering_context) as Rc<dyn RenderingContext>;
            Self {
                offscreen: Some(rendering_context),
                ..Self::start(config, context, waker, scale_factor, on_frame_ready)
            }
        }

        /// A [`ServoEngine`] without a window, for tests that need real pages.
        #[must_use]
        pub fn headless(
            config: EngineConfig,
            context: Rc<dyn RenderingContext>,
            waker: Box<dyn EventLoopWaker>,
        ) -> Self {
            Self::start(config, context, waker, 1.0, Rc::new(|| {}))
        }

        fn start(
            config: EngineConfig,
            rendering_context: Rc<dyn RenderingContext>,
            waker: Box<dyn EventLoopWaker>,
            scale_factor: f32,
            on_frame_ready: Rc<dyn Fn()>,
        ) -> Self {
            ensure_crypto_provider();
            let _ = rendering_context.make_current();

            let opts = build_low_ram_opts();
            let preferences = build_low_ram_preferences(config);
            let servo = ServoBuilder::default()
                .opts(opts)
                .preferences(preferences)
                .event_loop_waker(waker)
                .build();

            let shared = Rc::new(SharedState::new());
            let delegate = Rc::new(BlitzWebViewDelegate {
                shared: Rc::clone(&shared),
                on_frame_ready,
            });

            Self {
                config,
                servo,
                rendering_context,
                offscreen: None,
                delegate,
                clipboard_delegate: None,
                shared,
                views: HashMap::new(),
                active_tab: None,
                scale_factor: scale_factor.max(1.0),
                dns: DnsResolver::system(256, 600),
            }
        }

        /// Attach a clipboard bridge so Copy/Cut/Paste work inside web pages.
        pub fn set_clipboard_delegate(&mut self, delegate: Rc<dyn ClipboardDelegate>) {
            self.clipboard_delegate = Some(delegate);
        }

        /// Whether the currently active tab holds a live Servo `WebView` to composite.
        #[must_use]
        pub fn has_active_webview(&self) -> bool {
            self.active_tab
                .is_some_and(|tab_id| self.views.contains_key(&tab_id))
        }

        /// Paint the active Servo `WebView` into the shared offscreen GPU framebuffer.
        ///
        /// Returns `true` if a live `WebView` was painted.
        #[must_use]
        pub fn paint_active(&self) -> bool {
            let Some(webview) = self.active_webview() else {
                return false;
            };
            let _ = self.rendering_context.make_current();
            webview.paint();
            true
        }

        /// Blit the offscreen GPU framebuffer straight onto the parent window framebuffer
        /// at `target_rect = (x, y, width, height)` in OpenGL bottom-left physical pixels.
        pub fn blit_to_parent(&self, target_rect: (i32, i32, i32, i32)) {
            let (x, y, width, height) = target_rect;
            if width <= 0 || height <= 0 {
                return;
            }
            let Some(offscreen) = &self.offscreen else {
                return;
            };
            if let Some(render_cb) = offscreen.render_to_parent_callback() {
                let gl = offscreen.glow_gl_api();
                let rect = EuclidRect::new(Point2D::new(x, y), Size2D::new(width, height));
                render_cb(&gl, rect);
            }
        }

        /// Forward a DOM input event (mouse, wheel, keyboard, IME, clipboard) to the active page.
        pub fn send_input_event(&self, event: InputEvent) {
            if let Some(webview) = self.active_webview() {
                webview.notify_input_event(event);
            }
        }

        /// Tell the active Servo `WebView` whether page content currently owns keyboard focus.
        pub fn set_active_focused(&self, focused: bool) {
            if let Some(webview) = self.active_webview() {
                webview.set_focused(focused);
            }
        }

        /// Most recent cursor requested by the active page under the pointer.
        #[must_use]
        pub fn active_cursor(&self) -> PageCursor {
            self.shared.active_cursor.get()
        }

        fn active_webview(&self) -> Option<&WebView> {
            self.active_tab.and_then(|id| self.views.get(&id))
        }

        fn ensure_webview(
            &mut self,
            tab_id: TabId,
            url: Url,
            viewport: Option<ViewportRect>,
        ) -> &WebView {
            if let Some(vp) = viewport {
                self.resize_surface(vp);
            }
            if !self.views.contains_key(&tab_id) {
                let mut builder =
                    WebViewBuilder::new(&self.servo, Rc::clone(&self.rendering_context))
                        .url(url)
                        .hidpi_scale_factor(Scale::new(self.scale_factor))
                        .delegate(Rc::clone(&self.delegate) as Rc<dyn WebViewDelegate>);
                if let Some(clipboard) = &self.clipboard_delegate {
                    builder = builder.clipboard_delegate(Rc::clone(clipboard));
                }
                let webview = builder.build();
                self.shared
                    .webview_to_tab
                    .borrow_mut()
                    .insert(webview.id(), tab_id);
                if self.active_tab == Some(tab_id) {
                    webview.show();
                    webview.set_focused(true);
                } else {
                    webview.hide();
                    webview.set_focused(false);
                }
                self.views.insert(tab_id, webview);
            }
            self.views.get(&tab_id).expect("webview just inserted")
        }

        fn resize_surface(&self, viewport: ViewportRect) {
            let width = viewport.width.max(1);
            let height = viewport.height.max(1);
            let size = dpi::PhysicalSize::new(width, height);
            if self.rendering_context.size() != size {
                let _ = self.rendering_context.make_current();
                if let Some(webview) = self.active_webview() {
                    webview.resize(size);
                } else {
                    self.rendering_context.resize(size);
                }
            }
        }
    }

    impl WebEngine for ServoEngine {
        fn backend_name(&self) -> &'static str {
            "Servo 0.9 + SpiderMonkey (WebRender GPU)"
        }

        fn isolation_mode(&self) -> IsolationMode {
            // Single-process Constellation mode on platforms where Servo's gaol sandbox panics
            // (macOS arm64 / Windows) to avoid crashes and cut baseline per-tab RAM.
            if self.config.isolation == IsolationMode::MultiProcessSandboxed
                && cfg!(all(
                    not(target_os = "windows"),
                    not(target_arch = "aarch64"),
                    not(target_arch = "arm")
                ))
            {
                IsolationMode::MultiProcessSandboxed
            } else {
                IsolationMode::SingleProcess
            }
        }

        fn create_webview(
            &mut self,
            tab_id: TabId,
            url: &str,
            viewport: ViewportRect,
        ) -> Result<(), EngineError> {
            self.resize_surface(viewport);
            if is_internal_chrome_url(url) {
                self.destroy_webview(tab_id);
                return Ok(());
            }
            let parsed = Url::parse(url).map_err(|_| EngineError::InvalidUrl(url.to_string()))?;
            self.active_tab = Some(tab_id);
            let _ = self.ensure_webview(tab_id, parsed, Some(viewport));
            self.sync_visibility();
            Ok(())
        }

        fn navigate(&mut self, tab_id: TabId, url: &str) -> Result<(), EngineError> {
            if is_internal_chrome_url(url) {
                self.destroy_webview(tab_id);
                return Ok(());
            }
            let parsed = Url::parse(url).map_err(|_| EngineError::InvalidUrl(url.to_string()))?;
            if let Some(webview) = self.views.get(&tab_id) {
                self.shared
                    .expecting_host_nav
                    .borrow_mut()
                    .insert(webview.id());
                webview.load(parsed);
            } else {
                let _ = self.ensure_webview(tab_id, parsed, None);
            }
            self.sync_visibility();
            Ok(())
        }

        fn reload(&mut self, tab_id: TabId, url: &str) -> Result<(), EngineError> {
            if is_internal_chrome_url(url) {
                return Ok(());
            }
            if let Some(webview) = self.views.get(&tab_id) {
                webview.reload();
                Ok(())
            } else {
                self.navigate(tab_id, url)
            }
        }

        fn resize(&mut self, tab_id: TabId, viewport: ViewportRect) -> Result<(), EngineError> {
            self.resize_surface(viewport);
            if let Some(webview) = self.views.get(&tab_id) {
                let size = dpi::PhysicalSize::new(viewport.width.max(1), viewport.height.max(1));
                webview.resize(size);
            }
            Ok(())
        }

        fn destroy_webview(&mut self, tab_id: TabId) {
            if let Some(webview) = self.views.remove(&tab_id) {
                self.shared
                    .webview_to_tab
                    .borrow_mut()
                    .remove(&webview.id());
                self.shared
                    .last_history_index
                    .borrow_mut()
                    .remove(&webview.id());
                self.shared
                    .expecting_host_nav
                    .borrow_mut()
                    .remove(&webview.id());
                self.shared
                    .animating_views
                    .borrow_mut()
                    .remove(&webview.id());
                drop(webview);
            }
            self.shared
                .give_up(&PageFailure::Asleep, |one| one.tab == tab_id);
        }

        fn stop(&mut self, tab_id: TabId) {
            if let Some(webview) = self.views.get(&tab_id) {
                webview.evaluate_javascript("window.stop()", |_| {});
            }
        }

        fn adopt_webview(&mut self, tab_id: TabId, viewport: ViewportRect) {
            let Some(webview) = self.shared.unadopted.borrow_mut().pop_front() else {
                return;
            };
            self.shared
                .webview_to_tab
                .borrow_mut()
                .insert(webview.id(), tab_id);
            self.views.insert(tab_id, webview);
            let _ = self.resize(tab_id, viewport);
        }

        fn page_request(&mut self, tab: TabId, request: RequestId, what: PageRequest) {
            self.shared.waiting.borrow_mut().push(Waiting {
                tab,
                request,
                since: Instant::now(),
            });
            let Some(webview) = self.views.get(&tab) else {
                self.shared
                    .answer(request, PageAnswer::Failed(PageFailure::Asleep));
                return;
            };
            let fresh = page::fresh_document();
            let (call, argument) = match &what {
                PageRequest::Read { from } => ("read", json!({ "fresh": fresh, "from": from })),
                PageRequest::Find(text) => ("find", json!({ "fresh": fresh, "text": text })),
                PageRequest::Locate(at) => (
                    "locate",
                    json!({ "document": at.document, "number": at.number }),
                ),
                PageRequest::Act { .. } | PageRequest::ScrollPage { .. } => {
                    self.shared
                        .answer(request, PageAnswer::Failed(PageFailure::Broken));
                    return;
                }
            };
            // Servo's evaluator is borrowed while this runs, so it must not evaluate anything.
            let shared = Rc::clone(&self.shared);
            webview.evaluate_javascript(page::script(call, &argument), move |result| {
                let answer = page_answer(&what, result).unwrap_or_else(PageAnswer::Failed);
                shared.answer(request, answer);
            });
        }

        fn set_active_tab(&mut self, tab_id: Option<TabId>) {
            self.active_tab = tab_id;
            self.sync_visibility();
        }

        fn set_scale_factor(&mut self, scale: f32) {
            let clamped = scale.max(1.0);
            if (self.scale_factor - clamped).abs() < f32::EPSILON {
                return;
            }
            self.scale_factor = clamped;
            for webview in self.views.values() {
                webview.set_hidpi_scale_factor(Scale::new(clamped));
            }
        }

        fn paints_page(&self) -> bool {
            true
        }

        fn is_animating(&self) -> bool {
            self.active_webview().is_some_and(|view| {
                self.shared
                    .animating_views
                    .borrow()
                    .contains_key(&view.id())
            })
        }

        fn drain_events(&mut self) -> Vec<EngineEvent> {
            std::mem::take(&mut *self.shared.events.borrow_mut())
        }

        fn spin_event_loop(&mut self) {
            self.servo.spin_event_loop();
            self.shared.give_up(&PageFailure::NotReady, |one| {
                one.since.elapsed() >= PAGE_PATIENCE
            });
        }

        fn reclaim_memory(&mut self) {
            self.dns.clear();
            self.views.shrink_to_fit();
            self.shared.webview_to_tab.borrow_mut().shrink_to_fit();
            self.shared.last_history_index.borrow_mut().shrink_to_fit();
            self.shared.expecting_host_nav.borrow_mut().shrink_to_fit();
            self.shared.animating_views.borrow_mut().shrink_to_fit();
        }

        fn live_view_count(&self) -> usize {
            self.views.len()
        }
    }

    impl ServoEngine {
        fn sync_visibility(&self) {
            for (&id, webview) in &self.views {
                if Some(id) == self.active_tab {
                    webview.show();
                    webview.set_focused(true);
                } else {
                    webview.hide();
                    webview.set_focused(false);
                }
            }
        }
    }

    /// Check what the page script returned for `what`.
    fn page_answer(
        what: &PageRequest,
        result: Result<JSValue, JavaScriptEvaluationError>,
    ) -> Result<PageAnswer, PageFailure> {
        let raw = match result {
            Ok(JSValue::String(raw)) => raw,
            Err(
                JavaScriptEvaluationError::WebViewNotReady
                | JavaScriptEvaluationError::DocumentNotFound
                | JavaScriptEvaluationError::InternalError,
            ) => return Err(PageFailure::NotReady),
            _ => return Err(PageFailure::Broken),
        };
        let value = page::answer(&raw)?;
        match what {
            PageRequest::Read { .. } => page::reading(&value).map(PageAnswer::Read),
            PageRequest::Find(_) => page::found(&value).map(PageAnswer::Found),
            PageRequest::Locate(at) => {
                let (seen, rect) = page::located(&value)?;
                // A page could answer with another item than the one asked for.
                if seen.item.at == *at {
                    Ok(PageAnswer::Located { seen, rect })
                } else {
                    Err(PageFailure::Broken)
                }
            }
            PageRequest::Act { .. } | PageRequest::ScrollPage { .. } => Err(PageFailure::Broken),
        }
    }

    fn is_internal_chrome_url(url: &str) -> bool {
        url == "about:newtab" || url == "about:blank"
    }

    fn build_low_ram_opts() -> Opts {
        // Keep single-process mode by default: avoids gaol panic on macOS arm64 / Windows
        // and saves ~40-60 MiB of per-process SpiderMonkey runtime duplication while keeping
        // full Constellation isolation and immediate WebView drop on tab hibernation.
        Opts {
            multiprocess: false,
            sandbox: false,
            ..Opts::default()
        }
    }

    fn build_low_ram_preferences(config: EngineConfig) -> Preferences {
        // Aggressive, layout-safe SpiderMonkey GC limits (keep compacting GC off per servo#47577),
        // lean HTTP memory cache, bounded worker pools, and a Servo 0.9 feature-accurate desktop
        // User-Agent (`Firefox/109.0`, the last release prior to CSS `@container` queries, which
        // Servo 0.9 does not yet evaluate in layout — preventing broken `@container`-gated layouts
        // such as Google Search's overlapping left AI-mode rail).
        let mut prefs = Preferences {
            js_mem_gc_empty_chunk_count_min: 0,
            js_mem_gc_high_frequency_heap_growth_max: 200,
            js_mem_gc_high_frequency_high_limit_mb: 256,
            js_mem_gc_high_frequency_low_limit_mb: 64,
            js_mem_gc_malloc_threshold_base_mb: 24,
            network_http_cache_size: 2000,
            network_enforce_tls_enabled: config.https_first,
            thread_pool_async_runtime_workers_max: 4,
            thread_pool_canvas_workers: 2,
            embedder_name: "Blitz".to_string(),
            user_agent: compatibility_user_agent().to_string(),
            shell_background_color_rgba: PAGE_CANVAS_RGBA,
            ..Preferences::default()
        };
        if let Ok(ua) = std::env::var("BLITZ_USER_AGENT")
            && !ua.trim().is_empty()
        {
            prefs.user_agent = ua;
        }
        prefs
    }

    const fn compatibility_user_agent() -> &'static str {
        if cfg!(target_os = "macos") {
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:109.0) Gecko/20100101 Firefox/109.0"
        } else if cfg!(target_os = "windows") {
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:109.0) Gecko/20100101 Firefox/109.0"
        } else {
            "Mozilla/5.0 (X11; Linux x86_64; rv:109.0) Gecko/20100101 Firefox/109.0"
        }
    }

    const fn map_cursor(cursor: Cursor) -> PageCursor {
        match cursor {
            Cursor::Pointer => PageCursor::Pointer,
            Cursor::Text | Cursor::VerticalText => PageCursor::Text,
            Cursor::Wait | Cursor::Progress => PageCursor::Wait,
            Cursor::Crosshair => PageCursor::Crosshair,
            Cursor::Move | Cursor::AllScroll => PageCursor::Move,
            Cursor::NotAllowed | Cursor::NoDrop => PageCursor::NotAllowed,
            Cursor::Grab => PageCursor::Grab,
            Cursor::Grabbing => PageCursor::Grabbing,
            Cursor::EResize | Cursor::WResize | Cursor::EwResize | Cursor::ColResize => {
                PageCursor::ResizeEW
            }
            Cursor::NResize | Cursor::SResize | Cursor::NsResize | Cursor::RowResize => {
                PageCursor::ResizeNS
            }
            Cursor::NeResize | Cursor::SwResize | Cursor::NeswResize => PageCursor::ResizeNESW,
            Cursor::NwResize | Cursor::SeResize | Cursor::NwseResize => PageCursor::ResizeNWSE,
            _ => PageCursor::Default,
        }
    }
}

#[cfg(feature = "servo-backend")]
pub use live::{ServoEngine, ensure_crypto_provider};
