//! Servo + SpiderMonkey embedding integration (`servo` 0.9.0).
//!
//! Built behind the `servo-backend` Cargo feature so fast headless unit tests and CI
//! continue using [`crate::MockEngine`], while desktop Blitz renders real HTML5, CSS3,
//! and `SpiderMonkey` `JavaScript` directly into `Scene::page` with zero-copy GPU blitting
//! and live [`blitz_adblock::ContentBlocker`] request interception.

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
        pub fn try_new(config: &EngineConfig) -> Result<Self, EngineError> {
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
    use std::collections::{HashMap, HashSet};
    use std::fmt;
    use std::rc::Rc;
    use std::sync::Once;

    use blitz_adblock::{ContentBlocker, ResourceKind, ResourceRequest, Verdict};
    use blitz_core::TabId;
    use euclid::Scale;
    use euclid::default::{Point2D, Rect as EuclidRect, Size2D};
    use servo::{
        ClipboardAction, ClipboardDelegate, Cursor, DeviceIntPoint, DeviceIntRect, DeviceIntSize,
        EventLoopWaker, ImeEvent, InputEvent, JSValue, Key, KeyState, LoadStatus, Modifiers,
        OffscreenRenderingContext, Opts, Preferences, RenderingContext, ScreenGeometry, Servo,
        ServoBuilder, WebResourceLoad, WebResourceResponse, WebView, WebViewBuilder,
        WebViewDelegate, WebViewId,
    };
    use url::Url;

    use crate::{
        DnsResolver, EngineConfig, EngineError, EngineEvent, FindStep, Found, IsolationMode,
        PageCursor, ViewportRect, WebEngine, find,
    };

    /// What is behind a page that sets no background. Such pages count on white: their text is black.
    const PAGE_BACKGROUND_RGBA: [f64; 4] = [1.0; 4];

    /// Whether any text field of a page has something in it. Frames and components can hide their
    /// fields from this, so if one of those has the focus, the answer is yes.
    const HAS_TYPED_TEXT: &str = r#"(() => {
        const focus = document.activeElement;
        if (focus && (focus.tagName === "IFRAME" || focus.shadowRoot)) return true;
        const other = ["hidden", "checkbox", "radio", "button", "submit", "reset", "image", "range",
            "color", "file"];
        for (const field of document.querySelectorAll("input, textarea"))
            if (field.value && !other.includes(field.type)) return true;
        for (const field of document.querySelectorAll('[contenteditable]:not([contenteditable="false"])'))
            if (field.textContent.trim()) return true;
        return false;
    })()"#;

    static RUSTLS_INIT: Once = Once::new();

    /// Install the `aws-lc-rs` crypto provider required by Servo's TLS stack (idempotent).
    pub fn ensure_crypto_provider() {
        RUSTLS_INIT.call_once(|| {
            let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        });
    }

    struct SharedState {
        webview_to_tab: RefCell<HashMap<WebViewId, TabId>>,
        webview_urls: RefCell<HashMap<WebViewId, String>>,
        last_history_index: RefCell<HashMap<WebViewId, usize>>,
        expecting_host_nav: RefCell<HashSet<WebViewId>>,
        blocker: RefCell<Rc<ContentBlocker>>,
        events: RefCell<Vec<EngineEvent>>,
        active_cursor: Cell<PageCursor>,
        /// Pages someone typed into. A page is taken off once it says that no text is left.
        typed_into: RefCell<HashSet<WebViewId>>,
        screen: Cell<Option<ScreenGeometry>>,
    }

    impl SharedState {
        fn new() -> Self {
            Self {
                webview_to_tab: RefCell::new(HashMap::new()),
                webview_urls: RefCell::new(HashMap::new()),
                last_history_index: RefCell::new(HashMap::new()),
                expecting_host_nav: RefCell::new(HashSet::new()),
                blocker: RefCell::new(Rc::default()),
                events: RefCell::new(Vec::new()),
                active_cursor: Cell::new(PageCursor::Default),
                typed_into: RefCell::new(HashSet::new()),
                screen: Cell::new(None),
            }
        }

        fn tab_for(&self, webview: &WebView) -> Option<TabId> {
            self.webview_to_tab.borrow().get(&webview.id()).copied()
        }

        fn page_url_for(&self, webview: &WebView) -> Option<String> {
            self.webview_urls.borrow().get(&webview.id()).cloned()
        }

        fn push(&self, event: EngineEvent) {
            self.events.borrow_mut().push(event);
        }
    }

    struct BlitzWebViewDelegate {
        shared: Rc<SharedState>,
        on_frame_ready: Rc<dyn Fn()>,
    }

    impl WebViewDelegate for BlitzWebViewDelegate {
        /// Without this, `screen.width` is 0 and sites take Blitz for a phone.
        fn screen_geometry(&self, _webview: WebView) -> Option<ScreenGeometry> {
            self.shared.screen.get()
        }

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
            self.shared
                .webview_urls
                .borrow_mut()
                .insert(webview.id(), raw.to_string());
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
            if status == LoadStatus::Started {
                self.shared.typed_into.borrow_mut().remove(&webview.id());
            }
            if let Some(tab_id) = self.shared.tab_for(&webview) {
                let loading = matches!(status, LoadStatus::Started | LoadStatus::HeadParsed);
                self.shared
                    .push(EngineEvent::LoadStatusChanged { tab_id, loading });
            }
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

        fn load_web_resource(&self, webview: WebView, load: WebResourceLoad) {
            let req = load.request();
            let url = req.url.as_str();
            let page_url = self.shared.page_url_for(&webview).unwrap_or_else(|| {
                req.referrer_url
                    .as_ref()
                    .map_or(url, |r| r.as_str())
                    .to_string()
            });
            let kind = map_resource_kind(req.is_for_main_frame, url, &req.destination);
            let verdict = self.shared.blocker.borrow().check(&ResourceRequest {
                url,
                page_url: &page_url,
                kind,
            });
            if matches!(verdict, Verdict::Block(_)) {
                let blocked_url = req.url.clone().into_url();
                let blocked = load.intercept(WebResourceResponse::new(blocked_url));
                if kind == ResourceKind::Subdocument {
                    // Servo never finishes a cancelled frame, so the page around it would load
                    // forever. Answer with an empty page instead.
                    blocked.finish();
                } else {
                    blocked.cancel();
                }
                self.shared.push(EngineEvent::ContentBlocked);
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
        servo: Servo,
        rendering_context: Rc<OffscreenRenderingContext>,
        delegate: Rc<BlitzWebViewDelegate>,
        clipboard_delegate: Option<Rc<dyn ClipboardDelegate>>,
        shared: Rc<SharedState>,
        views: HashMap<TabId, WebView>,
        active_tab: Option<TabId>,
        last_viewport: Option<ViewportRect>,
        scale_factor: f32,
        dns: DnsResolver,
    }

    impl fmt::Debug for ServoEngine {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("ServoEngine")
                .field("isolation", &self.isolation_mode())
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
            config: &EngineConfig,
            rendering_context: Rc<OffscreenRenderingContext>,
            waker: Box<dyn EventLoopWaker>,
            scale_factor: f32,
            on_frame_ready: Rc<dyn Fn()>,
        ) -> Self {
            ensure_crypto_provider();
            let _ = rendering_context.make_current();

            let opts = build_low_ram_opts();
            let preferences = build_low_ram_preferences(config);
            // Lets pages color their icons. Servo has no setting for it, and cannot draw it without
            // vendor/servo-layout.
            stylo_static_prefs::set_pref!("layout.css.masking.enabled", true);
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
                servo,
                rendering_context,
                delegate,
                clipboard_delegate: None,
                shared,
                views: HashMap::new(),
                active_tab: None,
                last_viewport: None,
                scale_factor: scale_factor.max(1.0),
                dns: DnsResolver::system(256, 600),
            }
        }

        /// Attach a clipboard bridge so Copy/Cut/Paste work inside web pages.
        pub fn set_clipboard_delegate(&mut self, delegate: Rc<dyn ClipboardDelegate>) {
            self.clipboard_delegate = Some(delegate);
        }

        /// Tell pages the size of the screen, and where on it the window is, in physical pixels.
        ///
        /// The space a menu bar or dock takes is not known, so all of the screen counts as free.
        pub fn set_screen(
            &self,
            screen: dpi::PhysicalSize<u32>,
            position: dpi::PhysicalPosition<i32>,
            window: dpi::PhysicalSize<u32>,
        ) {
            let size = |size: dpi::PhysicalSize<u32>| {
                let size = size.cast::<i32>();
                DeviceIntSize::new(size.width, size.height)
            };
            self.shared.screen.set(Some(ScreenGeometry {
                size: size(screen),
                available_size: size(screen),
                window_rect: DeviceIntRect::from_origin_and_size(
                    DeviceIntPoint::new(position.x, position.y),
                    size(window),
                ),
            }));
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
            if let Some(render_cb) = self.rendering_context.render_to_parent_callback() {
                let gl = self.rendering_context.glow_gl_api();
                let rect = EuclidRect::new(Point2D::new(x, y), Size2D::new(width, height));
                render_cb(&gl, rect);
            }
        }

        /// Forward a DOM input event (mouse, wheel, keyboard, IME, clipboard) to the active page.
        pub fn send_input_event(&self, event: InputEvent) {
            if let Some(webview) = self.active_webview() {
                if enters_text(&event) {
                    self.shared.typed_into.borrow_mut().insert(webview.id());
                }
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

        fn switch_to(&mut self, tab_id: Option<TabId>) {
            if tab_id != self.active_tab {
                self.look_for_typed_text();
                self.active_tab = tab_id;
            }
        }

        /// If someone typed into the active page, ask it whether any of that is still there. Until
        /// it answers, it counts as if there was.
        fn look_for_typed_text(&self) {
            let Some(webview) = self.active_webview() else {
                return;
            };
            let id = webview.id();
            if !self.shared.typed_into.borrow().contains(&id) {
                return;
            }
            let shared = Rc::clone(&self.shared);
            webview.evaluate_javascript(HAS_TYPED_TEXT, move |answer| {
                if matches!(answer, Ok(JSValue::Boolean(false))) {
                    shared.typed_into.borrow_mut().remove(&id);
                }
            });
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
            if let Some(vp) = viewport.or(self.last_viewport) {
                self.last_viewport = Some(vp);
                self.resize_surface(vp);
            }
            if !self.views.contains_key(&tab_id) {
                let initial_url = url.as_str().to_string();
                let mut builder = WebViewBuilder::new(
                    &self.servo,
                    Rc::clone(&self.rendering_context) as Rc<dyn RenderingContext>,
                )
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
                self.shared
                    .webview_urls
                    .borrow_mut()
                    .insert(webview.id(), initial_url);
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

        /// Shrink the shared offscreen GPU surface to 1x1 when no live WebViews exist
        /// (e.g. on `about:newtab` or after closing/hibernating all web tabs) to release
        /// full-resolution IOSurface/VRAM memory.
        fn shrink_offscreen_surface(&self) {
            let minimal = dpi::PhysicalSize::new(1, 1);
            if self.rendering_context.size() != minimal {
                let _ = self.rendering_context.make_current();
                self.rendering_context.resize(minimal);
            }
        }
    }

    impl WebEngine for ServoEngine {
        fn backend_name(&self) -> &'static str {
            "Servo 0.9 + SpiderMonkey (WebRender GPU)"
        }

        fn isolation_mode(&self) -> IsolationMode {
            // Whatever the settings ask for, `build_low_ram_opts` turns both off.
            IsolationMode::SingleProcess
        }

        fn create_webview(
            &mut self,
            tab_id: TabId,
            url: &str,
            viewport: ViewportRect,
        ) -> Result<(), EngineError> {
            self.last_viewport = Some(viewport);
            if is_internal_chrome_url(url) {
                self.destroy_webview(tab_id);
                return Ok(());
            }
            self.resize_surface(viewport);
            let parsed = Url::parse(url).map_err(|_| EngineError::InvalidUrl(url.to_string()))?;
            self.switch_to(Some(tab_id));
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
                    .webview_urls
                    .borrow_mut()
                    .insert(webview.id(), parsed.as_str().to_string());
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
            self.last_viewport = Some(viewport);
            if self.views.is_empty() {
                return Ok(());
            }
            self.resize_surface(viewport);
            if let Some(webview) = self.views.get(&tab_id) {
                let size = dpi::PhysicalSize::new(viewport.width.max(1), viewport.height.max(1));
                webview.resize(size);
            }
            Ok(())
        }

        fn destroy_webview(&mut self, tab_id: TabId) {
            if let Some(webview) = self.views.remove(&tab_id) {
                webview.clear_session_history();
                self.shared
                    .webview_to_tab
                    .borrow_mut()
                    .remove(&webview.id());
                self.shared.webview_urls.borrow_mut().remove(&webview.id());
                self.shared.typed_into.borrow_mut().remove(&webview.id());
                self.shared
                    .last_history_index
                    .borrow_mut()
                    .remove(&webview.id());
                self.shared
                    .expecting_host_nav
                    .borrow_mut()
                    .remove(&webview.id());
                drop(webview);
                if self.views.is_empty() {
                    self.shrink_offscreen_surface();
                }
            }
        }

        fn set_active_tab(&mut self, tab_id: Option<TabId>) {
            self.switch_to(tab_id);
            self.sync_visibility();
        }

        fn has_typed_text(&self, tab_id: TabId) -> bool {
            self.views
                .get(&tab_id)
                .is_some_and(|webview| self.shared.typed_into.borrow().contains(&webview.id()))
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

        fn set_page_zoom(&mut self, tab_id: TabId, percent: u16) {
            if let Some(webview) = self.views.get(&tab_id) {
                // Does nothing if the page has this zoom already.
                webview.set_page_zoom(f32::from(percent) / 100.0);
            }
        }

        fn find(&mut self, tab_id: TabId, text: &str, step: FindStep) {
            let Some(webview) = self.views.get(&tab_id) else {
                return;
            };
            let shared = Rc::clone(&self.shared);
            webview.evaluate_javascript(find::script(text, step), move |answer| {
                let numbers = match &answer {
                    Ok(JSValue::Array(numbers)) => numbers.as_slice(),
                    _ => &[],
                };
                let found = match numbers {
                    [JSValue::Number(current), JSValue::Number(total)] => {
                        Found::from_page(*current, *total)
                    }
                    _ => Found::from_page(0.0, 0.0),
                };
                shared.push(EngineEvent::Found { tab_id, found });
            });
        }

        fn paints_page(&self) -> bool {
            true
        }

        fn drain_events(&mut self) -> Vec<EngineEvent> {
            std::mem::take(&mut *self.shared.events.borrow_mut())
        }

        fn attach_blocker(&mut self, blocker: Rc<ContentBlocker>) {
            *self.shared.blocker.borrow_mut() = blocker;
        }

        fn blocks_requests(&self) -> bool {
            true
        }

        fn spin_event_loop(&mut self) {
            self.servo.spin_event_loop();
        }

        fn reclaim_memory(&mut self) {
            self.servo.network_manager().clear_cache();
            self.dns.clear();
            if self.views.is_empty() {
                self.shrink_offscreen_surface();
            }
            self.views.shrink_to_fit();
            self.shared.webview_to_tab.borrow_mut().shrink_to_fit();
            self.shared.webview_urls.borrow_mut().shrink_to_fit();
            self.shared.last_history_index.borrow_mut().shrink_to_fit();
            self.shared.expecting_host_nav.borrow_mut().shrink_to_fit();
        }

        fn release_idle_memory(&mut self) {
            if !self.views.is_empty() {
                paint::request_memory_release();
                // The painter answers on its next turn.
                self.servo.spin_event_loop();
            }
            return_unused_heap();
        }

        fn live_view_count(&self) -> usize {
            self.views.len()
        }
    }

    /// Give freed memory back to the system. macOS keeps it for the process, where it still counts
    /// as memory in use.
    #[cfg(target_os = "macos")]
    #[allow(unsafe_code)] // The system has no safe way to ask for this.
    fn return_unused_heap() {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        // SAFETY: a null zone means every zone, and a goal of zero means as much as possible.
        // Only unused memory is touched.
        unsafe {
            malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
    }

    #[cfg(not(target_os = "macos"))]
    const fn return_unused_heap() {}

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

    fn enters_text(event: &InputEvent) -> bool {
        match event {
            InputEvent::Keyboard(keyboard) => {
                let event = &keyboard.event;
                event.state == KeyState::Down
                    && matches!(event.key, Key::Character(_))
                    && !event
                        .modifiers
                        .intersects(Modifiers::CONTROL | Modifiers::META)
            }
            InputEvent::Ime(ImeEvent::Commit(_))
            | InputEvent::EditingAction(ClipboardAction::Paste) => true,
            _ => false,
        }
    }

    fn is_internal_chrome_url(url: &str) -> bool {
        url == "about:newtab" || url == "about:blank"
    }

    fn build_low_ram_opts() -> Opts {
        // Web pages run in Blitz's own process, without a sandbox. Servo 0.9 starts page processes
        // unsandboxed on Apple Silicon and Windows, and panics there if asked for a sandbox, so
        // `enable_multiprocess` and `enable_sandbox` can't be honored yet.
        Opts {
            multiprocess: false,
            sandbox: false,
            ..Opts::default()
        }
    }

    fn build_low_ram_preferences(config: &EngineConfig) -> Preferences {
        // Low-RAM Servo + SpiderMonkey tuning:
        // - Keep compacting GC off per servo#47577, but cap per-ScriptThread JS heap (`192 MiB`),
        //   enable per-zone GC, and tighten GC growth triggers so heavy SPAs (YouTube/Discord)
        //   collect dead objects eagerly instead of ballooning.
        // - Disable Servo's 20-page BFCache (`session_history_max_length: 0`) so navigated-away
        //   pages close their pipelines immediately (Blitz keeps lightweight URL Back/Forward
        //   stacks in `TabManager`).
        // - Shrink Servo's in-RAM HTTP cache from 2,000 responses (`UnitWeighter`) to 128 hot
        //   responses and spill the rest to a 64 MiB SQLite disk cache.
        // - Trim worker thread pools (Stylo, Tokio, WebRender, GlobalPool, Canvas) and disable
        //   unused WebXR/Gamepad APIs to cut thread-stack and arena overhead.
        // - Use a Servo 0.9 feature-accurate desktop User-Agent (`Firefox/109.0`, the last
        //   release prior to CSS `@container` queries, whose support in Servo 0.9 is experimental).
        let disk_cache = config
            .http_disk_cache_path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut prefs = Preferences {
            js_mem_max: 192,
            js_mem_gc_per_zone_enabled: true,
            js_mem_gc_empty_chunk_count_min: 0,
            js_mem_gc_high_frequency_heap_growth_max: 150,
            js_mem_gc_high_frequency_heap_growth_min: 120,
            js_mem_gc_low_frequency_heap_growth: 115,
            js_mem_gc_high_frequency_high_limit_mb: 128,
            js_mem_gc_high_frequency_low_limit_mb: 32,
            js_mem_gc_malloc_threshold_base_mb: 12,
            js_mem_gc_urgent_threshold_mb: 8,
            session_history_max_length: 0,
            network_http_cache_size: 128,
            network_http_disk_cache: disk_cache,
            network_http_disk_cache_size: 64 * 1024 * 1024,
            network_max_content_length: 2 * 1024 * 1024,
            network_enforce_tls_enabled: config.https_first,
            layout_threads: 2,
            thread_pool_workers_max: 2,
            thread_pool_async_runtime_workers_max: 2,
            thread_pool_webrender_workers_max: 2,
            thread_pool_canvas_workers: 0,
            dom_gamepad_enabled: false,
            dom_webxr_enabled: false,
            dom_webxr_glwindow_enabled: false,
            dom_webxr_openxr_enabled: false,
            dom_webxr_hands_enabled: false,
            // Servo keeps these off as experimental, but sites count on them. Without them GitHub
            // never fills in its file list, for example.
            dom_adoptedstylesheet_enabled: true,
            dom_fontface_enabled: true,
            dom_intersection_observer_enabled: true,
            dom_visual_viewport_enabled: true,
            layout_css_aspect_ratio_enabled: true,
            layout_css_columns_enabled: true,
            layout_css_container_queries_enabled: true,
            layout_css_font_variations_enabled: true,
            embedder_name: "Blitz".to_string(),
            user_agent: compatibility_user_agent().to_string(),
            shell_background_color_rgba: PAGE_BACKGROUND_RGBA,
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

    fn map_resource_kind(
        is_for_main_frame: bool,
        url: &str,
        destination: &impl fmt::Debug,
    ) -> ResourceKind {
        if is_for_main_frame {
            return ResourceKind::Document;
        }
        if url.starts_with("ws://") || url.starts_with("wss://") {
            return ResourceKind::WebSocket;
        }
        match format!("{destination:?}").as_str() {
            "Document" | "Frame" | "IFrame" => ResourceKind::Subdocument,
            "Script" | "Worker" | "SharedWorker" | "ServiceWorker" | "AudioWorklet"
            | "PaintWorklet" => ResourceKind::Script,
            "Style" => ResourceKind::Stylesheet,
            "Image" => ResourceKind::Image,
            "Font" => ResourceKind::Font,
            "Audio" | "Video" | "Track" => ResourceKind::Media,
            "Object" | "Embed" => ResourceKind::Object,
            "None" => ResourceKind::Fetch,
            "Report" => ResourceKind::Ping,
            _ => ResourceKind::Other,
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

    #[cfg(test)]
    mod tests {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::sync::mpsc;
        use std::thread;
        use std::time::{Duration, Instant};

        use blitz_adblock::{CompiledList, FilterList};
        use blitz_config::BlitzConfig;

        use super::*;

        #[derive(Clone)]
        struct TestWaker;

        impl EventLoopWaker for TestWaker {
            fn clone_box(&self) -> Box<dyn EventLoopWaker> {
                Box::new(self.clone())
            }
            fn wake(&self) {}
        }

        /// Both pages come from vendor/servo-default-resources. Servo's own certificate page can accept
        /// the certificate, so it must not come back with a new Servo version.
        #[test]
        fn there_is_no_way_past_a_bad_certificate() {
            let page = servo::resources::read_string(servo::resources::Resource::BadCertHTML);
            assert!(page.contains("isn’t safe"));
            for unwanted in ["${secret}", "${bytes}", "${reason}", "allowcert"] {
                assert!(!page.contains(unwanted), "found {unwanted}");
            }
            let page = servo::resources::read_string(servo::resources::Resource::NetErrorHTML);
            assert!(page.contains("Try again"));
            assert_eq!(page.matches("${reason}").count(), 1);
        }

        /// Serve a page with an ad frame. Returns its address and the paths that were asked for.
        fn serve_page_with_ad_frame() -> (Url, mpsc::Receiver<String>) {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
            let url = format!("http://{}/", listener.local_addr().expect("address"));
            let (seen, paths) = mpsc::channel();
            // Ends with the test process.
            thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { continue };
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut lines = BufReader::new(&stream).lines();
                    let Some(Ok(request)) = lines.next() else {
                        continue;
                    };
                    // Read the headers too, or closing the connection could reset it.
                    while lines
                        .next()
                        .is_some_and(|line| line.is_ok_and(|line| !line.is_empty()))
                    {
                    }
                    let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let body = if path == "/" {
                        "<!doctype html><title>waiting</title>\
                         <script>onload = () => { document.title = 'loaded'; };</script>\
                         <p>Story</p><iframe src='/ad-frame'></iframe>"
                    } else {
                        "<!doctype html><p>Ad</p>"
                    };
                    let _ = seen.send(path);
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                         Connection: close\r\n\r\n{body}",
                        body.len()
                    );
                }
            });
            (Url::parse(&url).expect("url"), paths)
        }

        // Servo can start only once per process, so keep live checks in this one test.
        #[test]
        #[cfg_attr(
            not(target_os = "macos"),
            ignore = "needs a display/GL connection; run explicitly with --ignored"
        )]
        fn a_page_with_a_blocked_frame_finishes_loading() {
            ensure_crypto_provider();
            let mut config = BlitzConfig::default();
            config.security.https_first = false;
            let servo = ServoBuilder::default()
                .opts(build_low_ram_opts())
                .preferences(build_low_ram_preferences(&EngineConfig::from(
                    &config.security,
                )))
                .event_loop_waker(Box::new(TestWaker))
                .build();

            let shared = Rc::new(SharedState::new());
            let blocker = Rc::new(ContentBlocker::default());
            let rules = "/ad-frame$subdocument".to_string();
            blocker
                .load(&CompiledList::compile(FilterList::Ads, rules))
                .expect("load rules");
            *shared.blocker.borrow_mut() = Rc::clone(&blocker);

            let (url, paths) = serve_page_with_ad_frame();
            let surface = servo::SoftwareRenderingContext::new(dpi::PhysicalSize::new(320, 240))
                .expect("software surface");
            let webview = WebViewBuilder::new(&servo, Rc::new(surface))
                .url(url)
                .delegate(Rc::new(BlitzWebViewDelegate {
                    shared,
                    on_frame_ready: Rc::new(|| {}),
                }))
                .build();
            webview.show();

            let deadline = Instant::now() + Duration::from_secs(20);
            while webview.load_status() != LoadStatus::Complete
                || webview.page_title().as_deref() != Some("loaded")
            {
                assert!(
                    Instant::now() < deadline,
                    "still loading: {:?}, title {:?}, {} blocked",
                    webview.load_status(),
                    webview.page_title(),
                    blocker.blocked(FilterList::Ads)
                );
                servo.spin_event_loop();
                thread::sleep(Duration::from_millis(5));
            }

            assert_eq!(blocker.blocked(FilterList::Ads), 1);
            let asked: Vec<String> = paths.try_iter().collect();
            assert!(asked.contains(&"/".to_string()));
            assert!(
                !asked.contains(&"/ad-frame".to_string()),
                "the ad was downloaded"
            );
        }
    }
}

#[cfg(feature = "servo-backend")]
pub use live::{ServoEngine, ensure_crypto_provider};
