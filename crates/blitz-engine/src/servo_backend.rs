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
    use std::collections::{HashMap, HashSet};
    use std::fmt;
    use std::rc::Rc;
    use std::sync::Once;
    use std::time::{Duration, Instant};

    use blitz_adblock::{ContentBlocker, ResourceKind, ResourceRequest, Verdict};
    use blitz_core::TabId;
    use euclid::Box2D;
    use euclid::Scale;
    use euclid::default::{Point2D, Rect as EuclidRect, Size2D};
    use servo::{
        ClipboardDelegate, Cursor, EventLoopWaker, InputEvent, LoadStatus,
        OffscreenRenderingContext, Opts, RenderingContext, Servo, ServoBuilder, ServoDelegate,
        ServoUrl, WebResourceLoad, WebResourceResponse, WebView, WebViewBuilder, WebViewDelegate,
        WebViewId,
    };
    use url::Url;

    use crate::{
        DnsResolver, EngineConfig, EngineError, EngineEvent, IsolationMode, PageCursor,
        ViewportRect, WebEngine,
    };

    use crate::servo_preferences::build_low_ram_preferences;

    /// How long a finished page may stay blank before it is shown anyway.
    const BLANK_PAGE_GRACE: Duration = Duration::from_millis(100);

    static RUSTLS_INIT: Once = Once::new();

    /// Install the `aws-lc-rs` crypto provider required by Servo's TLS stack (idempotent).
    pub fn ensure_crypto_provider() {
        RUSTLS_INIT.call_once(|| {
            let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        });
    }

    /// A new tab whose page has not drawn anything yet. Its surface is plain white, so Blitz keeps
    /// its own dark window visible instead of flashing.
    #[derive(Default)]
    struct BlankTab {
        has_new_frame: bool,
        loaded: Option<Instant>,
    }

    struct SharedState {
        blocker: RefCell<Rc<ContentBlocker>>,
        page_urls: RefCell<HashMap<WebViewId, Url>>,
        /// Prefetchable resources already counted as blocked on each tab's current page.
        counted: RefCell<HashMap<WebViewId, HashSet<ServoUrl>>>,
        blank_tabs: RefCell<HashMap<WebViewId, BlankTab>>,
        webview_to_tab: RefCell<HashMap<WebViewId, TabId>>,
        last_history_index: RefCell<HashMap<WebViewId, usize>>,
        expecting_host_nav: RefCell<HashSet<WebViewId>>,
        events: RefCell<Vec<EngineEvent>>,
        active_cursor: Cell<PageCursor>,
        animating_views: RefCell<HashMap<WebViewId, bool>>,
    }

    impl SharedState {
        fn new() -> Self {
            Self {
                blocker: RefCell::new(Rc::default()),
                page_urls: RefCell::new(HashMap::new()),
                counted: RefCell::new(HashMap::new()),
                blank_tabs: RefCell::new(HashMap::new()),
                webview_to_tab: RefCell::new(HashMap::new()),
                last_history_index: RefCell::new(HashMap::new()),
                expecting_host_nav: RefCell::new(HashSet::new()),
                events: RefCell::new(Vec::new()),
                active_cursor: Cell::new(PageCursor::Default),
                animating_views: RefCell::new(HashMap::new()),
            }
        }

        fn tab_for(&self, webview: &WebView) -> Option<TabId> {
            self.webview_to_tab.borrow().get(&webview.id()).copied()
        }

        /// Whether the picture just painted on `surface` should be shown for this tab.
        fn shows_page(&self, webview: &WebView, surface: &dyn RenderingContext) -> bool {
            let mut blank_tabs = self.blank_tabs.borrow_mut();
            let Some(tab) = blank_tabs.get_mut(&webview.id()) else {
                return true;
            };
            // Reading pixels is slow, so look only at frames not seen before.
            let shows = (std::mem::take(&mut tab.has_new_frame) && has_drawing(surface))
                || tab
                    .loaded
                    .is_some_and(|loaded| loaded.elapsed() >= BLANK_PAGE_GRACE);
            if shows {
                blank_tabs.remove(&webview.id());
            }
            shows
        }

        fn push(&self, event: EngineEvent) {
            self.events.borrow_mut().push(event);
        }
    }

    /// Whether anything but the white behind every page is on `surface`.
    fn has_drawing(surface: &dyn RenderingContext) -> bool {
        let size = surface.size2d().to_i32();
        surface
            .read_to_image(Box2D::from_size(size))
            .is_none_or(|image| image.pixels().any(|pixel| pixel.0 != [u8::MAX; 4]))
    }

    struct BlitzWebViewDelegate {
        shared: Rc<SharedState>,
        on_frame_ready: Rc<dyn Fn()>,
    }

    impl BlitzWebViewDelegate {
        fn filter_resource(
            &self,
            webview: Option<WebViewId>,
            page_url: Option<&str>,
            load: WebResourceLoad,
        ) {
            let request = load.request();
            let source = page_url
                .or_else(|| request.referrer_url.as_ref().map(ServoUrl::as_str))
                .unwrap_or("");
            let kind = ResourceKind::from_fetch_destination(
                request.destination.as_str(),
                request.is_for_main_frame,
            );
            let blocker = self.shared.blocker.borrow();
            let verdict = blocker.decide(&ResourceRequest {
                url: request.url.as_str(),
                page_url: source,
                kind,
            });
            if let Verdict::Block(list) = verdict {
                if self.is_first_attempt(webview, kind, &request.url) {
                    blocker.count(list);
                }
                let response = WebResourceResponse::new(request.url.clone().into_url());
                load.intercept(response).cancel();
            }
        }

        /// Servo's parser prefetches scripts, images, and stylesheets, then asks for them again
        /// when it reaches the element. Both are cancelled, but the user should see one block.
        fn is_first_attempt(
            &self,
            webview: Option<WebViewId>,
            kind: ResourceKind,
            url: &ServoUrl,
        ) -> bool {
            let prefetchable = matches!(
                kind,
                ResourceKind::Script | ResourceKind::Image | ResourceKind::Stylesheet
            );
            match webview {
                Some(id) if prefetchable => self
                    .shared
                    .counted
                    .borrow_mut()
                    .entry(id)
                    .or_default()
                    .insert(url.clone()),
                _ => true,
            }
        }
    }

    impl ServoDelegate for BlitzWebViewDelegate {
        fn load_web_resource(&self, load: WebResourceLoad) {
            self.filter_resource(None, None, load);
        }
    }

    impl WebViewDelegate for BlitzWebViewDelegate {
        fn load_web_resource(&self, webview: WebView, load: WebResourceLoad) {
            // Update before any subresources of a navigation/redirect are dispatched. A
            // referrer may be missing under Referrer-Policy: no-referrer.
            if load.request().is_for_main_frame {
                self.shared
                    .page_urls
                    .borrow_mut()
                    .insert(webview.id(), load.request().url.clone().into_url());
                self.shared.counted.borrow_mut().remove(&webview.id());
            }
            let pages = self.shared.page_urls.borrow();
            let page_url = pages.get(&webview.id()).map(Url::as_str);
            self.filter_resource(Some(webview.id()), page_url, load);
        }

        fn notify_new_frame_ready(&self, webview: WebView) {
            if let Some(tab) = self.shared.blank_tabs.borrow_mut().get_mut(&webview.id()) {
                tab.has_new_frame = true;
            }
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
                .page_urls
                .borrow_mut()
                .insert(webview.id(), url.clone());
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
            if matches!(status, LoadStatus::Complete | LoadStatus::Stopped)
                && let Some(tab) = self.shared.blank_tabs.borrow_mut().get_mut(&webview.id())
            {
                tab.loaded = Some(Instant::now());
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
        rendering_context: Rc<OffscreenRenderingContext>,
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
            servo.set_delegate(Rc::clone(&delegate) as Rc<dyn ServoDelegate>);

            Self {
                config,
                servo,
                rendering_context,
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
        /// Returns `true` if a live `WebView` was painted and has a page to show.
        #[must_use]
        pub fn paint_active(&self) -> bool {
            let Some(webview) = self.active_webview() else {
                return false;
            };
            let _ = self.rendering_context.make_current();
            webview.paint();
            self.shared
                .shows_page(webview, self.rendering_context.as_ref())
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
                let mut builder = WebViewBuilder::new(
                    &self.servo,
                    Rc::clone(&self.rendering_context) as Rc<dyn RenderingContext>,
                )
                .url(url.clone())
                .hidpi_scale_factor(Scale::new(self.scale_factor))
                .delegate(Rc::clone(&self.delegate) as Rc<dyn WebViewDelegate>);
                if let Some(clipboard) = &self.clipboard_delegate {
                    builder = builder.clipboard_delegate(Rc::clone(clipboard));
                }
                let webview = builder.build();
                self.shared.page_urls.borrow_mut().insert(webview.id(), url);
                self.shared
                    .blank_tabs
                    .borrow_mut()
                    .insert(webview.id(), BlankTab::default());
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
                self.shared.page_urls.borrow_mut().remove(&webview.id());
                self.shared.counted.borrow_mut().remove(&webview.id());
                self.shared.blank_tabs.borrow_mut().remove(&webview.id());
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
        }

        fn attach_blocker(&mut self, blocker: Rc<ContentBlocker>) {
            *self.shared.blocker.borrow_mut() = blocker;
        }

        fn blocks_requests(&self) -> bool {
            true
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
        }

        fn reclaim_memory(&mut self) {
            self.dns.clear();
            self.views.shrink_to_fit();
            self.shared.webview_to_tab.borrow_mut().shrink_to_fit();
            self.shared.page_urls.borrow_mut().shrink_to_fit();
            self.shared.counted.borrow_mut().shrink_to_fit();
            self.shared.blank_tabs.borrow_mut().shrink_to_fit();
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
        use super::*;
        include!("servo_blocking_tests.rs");
        include!("servo_background_tests.rs");
    }
}

#[cfg(feature = "servo-backend")]
pub use live::{ServoEngine, ensure_crypto_provider};
