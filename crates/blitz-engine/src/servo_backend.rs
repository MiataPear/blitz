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
    use std::collections::{HashMap, VecDeque};
    use std::fmt;
    use std::rc::Rc;
    use std::sync::Once;
    use std::time::{Duration, Instant};

    use blitz_adblock::{ContentBlocker, ResourceKind, ResourceRequest, Verdict};
    use blitz_core::TabId;
    use blitz_core::page::{
        Choice, ControlId, DialogAnswer, HeldId, HeldWhat, ItemKind, ItemRef, PageAction,
        PageAnswer, PageFailure, PageKey, PageNews, PageRect, PageRequest, RequestId, Seen,
    };
    use euclid::Scale;
    use euclid::default::{Point2D, Rect as EuclidRect, Size2D};
    use serde_json::{Value, json};
    use servo::{
        ClipboardDelegate, Code, CompositionState, CreateNewWebViewRequest, Cursor, DevicePoint,
        EmbedderControl, EmbedderControlId, EventLoopWaker, ImeEvent, InputEvent, InputEventId,
        InputEventResult, JSValue, JavaScriptEvaluationError, Key, KeyState, KeyboardEvent,
        LoadStatus, Location, Modifiers, MouseButton, MouseButtonAction, MouseButtonEvent,
        MouseMoveEvent, NamedKey, OffscreenRenderingContext, Opts, Preferences, RenderingContext,
        SelectElement, SelectElementOption, SelectElementOptionOrOptgroup, Servo, ServoBuilder,
        ServoUrl, TraversalId, WebResourceLoad, WebResourceRequest, WebResourceResponse, WebView,
        WebViewBuilder, WebViewDelegate, WebViewId, WebViewPoint,
    };
    use url::Url;

    use crate::holding::{Holding, Leftovers, Overdue, needs_answer};
    use crate::popups::PopUps;
    use crate::{
        DnsResolver, EngineConfig, EngineError, EngineEvent, IsolationMode, PageCursor,
        ViewportRect, WebEngine, page,
    };

    /// The web's default canvas. Pages that set no background count on white behind their black text.
    const PAGE_CANVAS_RGBA: [f64; 4] = [1.0, 1.0, 1.0, 1.0];

    /// How long an item has to keep the keyboard before a key or text goes there. A page often moves
    /// it a moment after getting it.
    const KEYBOARD_REST: Duration = Duration::from_millis(50);
    /// How long a page can take over a request before it counts as not ready.
    const PAGE_PATIENCE: Duration = Duration::from_secs(15);
    /// A page decides how many choices a dropdown has, and how long they are. More is left out.
    const MAX_CHOICES: usize = 2000;
    const MAX_LABEL_CHARS: usize = 200;
    /// How long a page can take to report a dropdown's choices after a key. A healthy one takes
    /// milliseconds, and a list that turns up later could take a key meant for something else.
    const LIST_PATIENCE: Duration = Duration::from_secs(1);

    /// How often Servo is asked where a WebView is, while it can leave out that a page took over.
    const CHECK_EVERY: Duration = Duration::from_millis(250);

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
        /// Input that carries this out is on its way, and can't be taken back. If the page then goes
        /// away without a word, that counts as done, or an agent would do it twice.
        delivered: bool,
    }

    /// Input on its way to an item. It takes several steps, and the page has its say after each.
    struct Act {
        tab: TabId,
        request: RequestId,
        /// What the item has to look like, for the page script.
        seen: Value,
        action: PageAction,
        step: Step,
        /// Where the mouse goes, in logical pixels from the top left.
        point: (f32, f32),
        /// The box of the item that is pressed there.
        item: ItemRef,
        rect: PageRect,
        /// The size of the web view, in the same.
        view: (f32, f32),
        /// What to type, once the script has said.
        text: String,
        /// Whether the mouse button is down.
        holding: bool,
        /// When [`Step::Rest`] is over.
        rests_until: Option<Instant>,
    }

    /// What an [`Act`] waits for: an answer from the page script, or a page to have handled input.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Step {
        /// The script finds where to click.
        Target,
        Move,
        /// The script checks the item under the mouse, and sets a guard.
        Aim,
        Down,
        /// The script checks that the mouse went down on the item.
        Pressed,
        Up,
        /// The script tells whether the click was for the item.
        Clicked,
        /// The script puts the cursor in the field.
        Select,
        Commit,
        /// The script reads the field back.
        Typed,
        /// The script gives the item keyboard focus.
        Focus,
        /// The script checks that the item has kept the keyboard.
        Ready,
        /// Nothing is done for [`KEYBOARD_REST`].
        Rest,
        /// The script checks that once more, right before a key or text goes there.
        StillReady,
        Key,
        /// The script tells whether the key was for the item.
        Keyed,
        KeyUp,
    }

    /// What happened to an [`Act`]. Kept until Servo is done, as nothing can be asked of it before.
    enum Arrival {
        Script(RequestId, Step, Result<Value, PageFailure>),
        /// A page has handled the input that was waited for. `false` if it never got it.
        Input(bool),
    }

    /// A dropdown that waits to be answered. Dropping it keeps its value.
    struct Dropdown {
        id: ControlId,
        tab: TabId,
        source: Source,
    }

    /// Who the answer to a [`Dropdown`] goes to.
    enum Source {
        /// Servo's own control, for a press on it.
        Control {
            element: SelectElement,
            /// How many of its choices were reported.
            shown: usize,
        },
        /// The page script, for a key.
        Script {
            /// What the script remembers the dropdown as.
            token: u64,
            /// The choices that can be picked.
            allowed: Vec<usize>,
            several: bool,
        },
    }

    /// A dropdown's choices as the page script reports them, which is in the page's hands.
    struct Listed {
        at: PageRect,
        choices: Vec<Choice>,
        chosen: Vec<usize>,
        several: bool,
    }

    /// Servo is asked again and again where a WebView is, for as long as a page can be on its way there
    /// without more news of it.
    struct Check {
        /// The last question, until it is answered.
        open: Option<TraversalId>,
        since: Instant,
        /// When there was a sign of such a page.
        sign: Instant,
    }

    /// An input sent by a failing action whose guard must stay on until Servo handles it.
    struct LettingGo {
        input: InputEventId,
        tab: TabId,
        request: RequestId,
        /// `true` if `input` is an off-target mouse release that must still be dropped.
        holding: bool,
    }

    struct SharedState {
        webview_to_tab: RefCell<HashMap<WebViewId, TabId>>,
        /// The page of each WebView, or the one on its way, for the ad blocker's rules only. What a
        /// person or an agent is told comes from `report_address`.
        webview_urls: RefCell<HashMap<WebViewId, String>>,
        last_history_index: RefCell<HashMap<WebViewId, usize>>,
        blocker: RefCell<Rc<ContentBlocker>>,
        events: RefCell<Vec<EngineEvent>>,
        active_cursor: Cell<PageCursor>,
        /// The tab that shows.
        showing: Cell<Option<TabId>>,
        animating_views: RefCell<HashMap<WebViewId, bool>>,
        /// Opened by pages, and not in a tab yet. Dropping one closes it.
        unadopted: RefCell<VecDeque<WebView>>,
        /// Servo drops a script's answer when its page goes away, so requests are kept here too.
        waiting: RefCell<Vec<Waiting>>,
        arrivals: RefCell<VecDeque<Arrival>>,
        /// The input that the current [`Act`] waits for.
        awaited_input: Cell<Option<InputEventId>>,
        /// The last input of actions that failed. Their guards have to last until it is handled.
        letting_go: RefCell<Vec<LettingGo>>,
        /// Actions whose guard can end now.
        unguarded: RefCell<Vec<(TabId, RequestId)>>,
        holding: Rc<Holding>,
        /// WebViews to ask again for the page that Blitz wants there.
        ask_again: RefCell<Vec<WebViewId>>,
        dropdowns: RefCell<Vec<Dropdown>>,
        popups: PopUps,
        /// WebViews whose address was reported to be in doubt, and what Servo said it was at first.
        /// The page in place can change it from then on.
        doubted: RefCell<HashMap<WebViewId, Url>>,
        checks: RefCell<HashMap<WebViewId, Check>>,
        last_control: Cell<u64>,
        /// Presses and keys on their way that may be for a dropdown, the tabs they are for, and
        /// whether each is a key.
        for_dropdown: RefCell<Vec<(InputEventId, TabId, bool)>>,
        /// Tabs where such input has arrived, whether none is left on its way, and whether it was
        /// a key.
        arrived_for_dropdown: RefCell<Vec<(TabId, bool, bool)>>,
        /// Page scripts asked for a dropdown's choices, and when.
        asked_to_list: RefCell<Vec<(u64, TabId, Instant)>>,
        /// What they answered.
        listed: RefCell<Vec<(u64, Value)>>,
    }

    impl SharedState {
        fn new() -> Self {
            Self {
                webview_to_tab: RefCell::new(HashMap::new()),
                webview_urls: RefCell::new(HashMap::new()),
                last_history_index: RefCell::new(HashMap::new()),
                blocker: RefCell::new(Rc::default()),
                events: RefCell::new(Vec::new()),
                active_cursor: Cell::new(PageCursor::Default),
                showing: Cell::new(None),
                animating_views: RefCell::new(HashMap::new()),
                unadopted: RefCell::new(VecDeque::new()),
                waiting: RefCell::new(Vec::new()),
                arrivals: RefCell::new(VecDeque::new()),
                awaited_input: Cell::new(None),
                letting_go: RefCell::new(Vec::new()),
                unguarded: RefCell::new(Vec::new()),
                holding: Rc::default(),
                ask_again: RefCell::new(Vec::new()),
                dropdowns: RefCell::new(Vec::new()),
                popups: PopUps::default(),
                doubted: RefCell::new(HashMap::new()),
                checks: RefCell::new(HashMap::new()),
                last_control: Cell::new(0),
                for_dropdown: RefCell::new(Vec::new()),
                arrived_for_dropdown: RefCell::new(Vec::new()),
                asked_to_list: RefCell::new(Vec::new()),
                listed: RefCell::new(Vec::new()),
            }
        }

        fn tab_for(&self, webview: &WebView) -> Option<TabId> {
            self.webview_to_tab.borrow().get(&webview.id()).copied()
        }

        /// What this request is for, if the ad blocker rejects it. It never rejects a page of a tab.
        fn blocks(&self, view: WebViewId, request: &WebResourceRequest) -> Option<ResourceKind> {
            let url = request.url.as_str();
            let pages = self.webview_urls.borrow();
            let page_url = pages
                .get(&view)
                .map(String::as_str)
                .or_else(|| request.referrer_url.as_ref().map(ServoUrl::as_str))
                .unwrap_or(url);
            let kind = map_resource_kind(request.is_for_main_frame, url, &request.destination);
            let verdict = self.blocker.borrow().check(&ResourceRequest {
                url,
                page_url,
                kind,
            });
            matches!(verdict, Verdict::Block(_)).then_some(kind)
        }

        fn expect_page(&self, view: WebViewId, url: &Url) {
            self.webview_urls.borrow_mut().insert(view, url.to_string());
        }

        fn push(&self, event: EngineEvent) {
            self.events.borrow_mut().push(event);
        }

        fn push_news(&self, news: Vec<PageNews>) {
            let mut events = self.events.borrow_mut();
            events.extend(news.into_iter().map(EngineEvent::Page));
        }

        fn next_control(&self) -> ControlId {
            let id = ControlId(self.last_control.get() + 1);
            self.last_control.set(id.0);
            id
        }

        /// Report the address that Servo gives, or that it is in doubt.
        fn report_address(&self, tab_id: TabId, view: WebViewId, url: &Url, replace_current: bool) {
            let url_text = url.to_string();
            let mut doubted = self.doubted.borrow_mut();
            self.push(if self.popups.is_doubtful(view) {
                doubted.entry(view).or_insert_with(|| url.clone());
                EngineEvent::AddressInDoubt {
                    tab_id,
                    claimed: url_text,
                    replace_current,
                }
            } else {
                doubted.remove(&view);
                EngineEvent::UrlChanged {
                    tab_id,
                    url: url_text,
                    replace_current,
                }
            });
        }

        /// Ask Servo where a WebView is, if a page is on its way there and Servo can leave out that it
        /// takes over. Going back by no pages makes it say so, and show the page in place: when it
        /// leaves one out, the page before stays on screen and gets the clicks.
        fn check(&self, webview: &WebView) {
            let view = webview.id();
            if self.popups.can_miss(view) {
                let now = Instant::now();
                let check = Check {
                    open: Some(webview.go_back(0)),
                    since: now,
                    sign: now,
                };
                self.checks.borrow_mut().insert(view, check);
            }
        }

        /// A WebView came to where Servo can leave pages out. One may have been on its way before that.
        fn watch(&self, view: WebViewId) {
            if self.popups.can_miss(view) {
                let now = Instant::now();
                self.checks.borrow_mut().entry(view).or_insert(Check {
                    open: None,
                    since: now,
                    sign: now,
                });
            }
        }

        /// Ask again if it is time. The start of a page is a sign too, but Servo doesn't tell of it if the
        /// page before has only started as well.
        fn check_again(&self, webview: &WebView) {
            let view = webview.id();
            let mut checks = self.checks.borrow_mut();
            let Some(check) = checks.get_mut(&view) else {
                return;
            };
            let silent = webview.load_status() == LoadStatus::Started;
            if !self.popups.can_miss(view) || (!silent && check.sign.elapsed() >= PAGE_PATIENCE) {
                checks.remove(&view);
            } else if check.open.is_none() && check.since.elapsed() >= CHECK_EVERY {
                check.open = Some(webview.go_back(0));
                check.since = Instant::now();
            }
        }

        /// A page that Blitz asked for won't come. A WebView that has shown none has nothing to stay on.
        fn report_stayed(&self, tab_id: TabId, view: WebViewId) {
            if self.last_history_index.borrow().contains_key(&view) {
                self.push(EngineEvent::PageStayed { tab_id });
            }
        }

        /// Another page is asked for, so what became of the one before doesn't matter.
        fn forget_stayed(&self, tab_id: TabId) {
            let stayed = EngineEvent::PageStayed { tab_id };
            self.events.borrow_mut().retain(|event| *event != stayed);
        }

        fn report_popups(&self) {
            let tabs = self.webview_to_tab.borrow();
            let tab_of = |view| tabs.get(&view).copied();
            self.push_news(self.popups.report(tab_of, || self.next_control()));
        }

        fn report_held(&self, tab: TabId, id: HeldId, what: HeldWhat) {
            self.push(EngineEvent::Page(PageNews::Held { tab, id, what }));
        }

        /// Report a page's dropdown, in place of any that its tab had before.
        fn report_dropdown(&self, tab: TabId, source: Source, listed: Listed) {
            self.drop_dropdowns(|one| one.tab == tab);
            let id = self.next_control();
            let Listed {
                at,
                choices,
                chosen,
                several,
            } = listed;
            self.dropdowns
                .borrow_mut()
                .push(Dropdown { id, tab, source });
            self.push(EngineEvent::Page(PageNews::Dropdown {
                tab,
                id,
                at,
                choices,
                chosen,
                several,
            }));
        }

        /// Servo's own dropdown, which a press raises.
        fn show_dropdown(&self, tab: TabId, element: SelectElement, scale: f32) {
            let choices = choices(element.options());
            let shown = choices.len();
            let mut chosen = element.selected_options();
            chosen.retain(|one| *one < shown);
            // Servo gives device pixels from the top left of the web view.
            let rect = element.position();
            let logical = |pixels: i32| pixels as f32 / scale;
            let listed = Listed {
                at: PageRect {
                    x: logical(rect.min.x),
                    y: logical(rect.min.y),
                    w: logical(rect.width()),
                    h: logical(rect.height()),
                },
                choices,
                chosen,
                several: element.allow_select_multiple(),
            };
            self.report_dropdown(tab, Source::Control { element, shown }, listed);
        }

        /// Forget what is on its way to opening a dropdown in `tab`.
        fn forget_asking(&self, tab: TabId) {
            self.asked_to_list
                .borrow_mut()
                .retain(|(_, one, _)| *one != tab);
        }

        /// Let go of the dropdowns that `lost` picks, which keep their values.
        fn drop_dropdowns(&self, lost: impl Fn(&Dropdown) -> bool) {
            self.dropdowns.borrow_mut().retain(|one| {
                let gone = lost(one);
                if gone {
                    self.push(EngineEvent::Page(PageNews::ControlGone {
                        tab: one.tab,
                        id: one.id,
                    }));
                }
                !gone
            });
        }

        fn hide_dropdown(&self, control: EmbedderControlId) {
            self.drop_dropdowns(|one| {
                matches!(&one.source, Source::Control { element, .. } if element.id() == control)
            });
        }

        /// Servo says nothing of a load that ends by being refused.
        fn report_refused(&self, view: WebViewId) {
            self.popups.stay(view);
            let tab = self.webview_to_tab.borrow().get(&view).copied();
            if let Some(tab_id) = tab {
                self.report_stayed(tab_id, view);
                self.push(EngineEvent::LoadStatusChanged {
                    tab_id,
                    loading: false,
                });
            }
        }

        fn refuse_held(&self, view: WebViewId) {
            if self.holding.refuse_all(view) {
                self.report_refused(view);
            }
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

        /// Fail the page requests that `lost` picks, except those that were carried out.
        fn give_up(&self, why: &PageFailure, lost: impl Fn(&Waiting) -> bool) {
            let requests: Vec<(RequestId, bool)> = self
                .waiting
                .borrow()
                .iter()
                .filter(|one| lost(one))
                .map(|one| (one.request, one.delivered))
                .collect();
            for (request, delivered) in requests {
                let answer = if delivered {
                    PageAnswer::Acted
                } else {
                    PageAnswer::Failed(why.clone())
                };
                self.answer(request, answer);
            }
        }

        /// A page is done with input, or never got it.
        fn input_handled(&self, event: InputEventId, arrived: bool) {
            if self.awaited_input.get() == Some(event) {
                self.awaited_input.set(None);
                self.arrivals
                    .borrow_mut()
                    .push_back(Arrival::Input(arrived));
            }
            let mut for_dropdown = self.for_dropdown.borrow_mut();
            if let Some(at) = for_dropdown.iter().position(|(one, ..)| *one == event) {
                let (_, tab, key) = for_dropdown.remove(at);
                let done = for_dropdown.iter().all(|(_, other, _)| *other != tab);
                self.arrived_for_dropdown
                    .borrow_mut()
                    .push((tab, done, key));
            }
            self.letting_go.borrow_mut().retain(|entry| {
                if entry.input == event {
                    self.unguarded.borrow_mut().push((entry.tab, entry.request));
                }
                entry.input != event
            });
        }

        /// End the guard of an action that is over: at once, or after input still on its way.
        fn release_guard(&self, tab: TabId, request: RequestId, holding: bool) {
            match self.awaited_input.take() {
                Some(input) => self.letting_go.borrow_mut().push(LettingGo {
                    input,
                    tab,
                    request,
                    holding,
                }),
                None => self.unguarded.borrow_mut().push((tab, request)),
            }
        }

        fn is_waiting(&self, request: RequestId) -> bool {
            let waiting = self.waiting.borrow();
            waiting.iter().any(|one| one.request == request)
        }

        fn mark_delivered(&self, request: RequestId) {
            let mut waiting = self.waiting.borrow_mut();
            if let Some(one) = waiting.iter_mut().find(|one| one.request == request) {
                one.delivered = true;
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
            let view = webview.id();
            let before = self.shared.last_history_index.borrow().get(&view).copied();
            let gone = self.shared.popups.arrived(
                view,
                &entries,
                current,
                webview.load_status() == LoadStatus::Started,
                before.is_some_and(|last| current < last),
                self.shared.holding.is_opening(view),
            );
            self.shared.push_news(gone);
            self.shared.watch(view);
            let Some(url) = entries.get(current) else {
                return;
            };
            if url.as_str() == "about:blank" && before.is_none() {
                // What a new tab shows before its first page.
                return;
            }
            self.shared.expect_page(view, url);
            let prev = self
                .shared
                .last_history_index
                .borrow_mut()
                .insert(webview.id(), current);
            let Some(tab_id) = self.shared.tab_for(&webview) else {
                return;
            };
            let host_initiated = self.shared.holding.arrived(webview.id(), url);
            // Initial load, host-initiated loads, HTTP redirects, and `history.replaceState`
            // update the active entry in-place so Back doesn't get stuck on redirect params.
            let replace_current = host_initiated || prev.is_none_or(|last| last == current);
            self.shared
                .report_address(tab_id, view, url, replace_current);
        }

        fn notify_traversal_complete(&self, webview: WebView, traversal: TraversalId) {
            let view = webview.id();
            let mut checks = self.shared.checks.borrow_mut();
            if let Some(check) = checks.get_mut(&view)
                && check.open.as_ref() == Some(&traversal)
            {
                check.open = None;
                self.shared.popups.checked(view);
            }
        }

        fn notify_load_status_changed(&self, webview: WebView, status: LoadStatus) {
            if status == LoadStatus::Started {
                self.shared.holding.settle(webview.id());
                let gone = self.shared.popups.page_started(webview.id());
                self.shared.push_news(gone);
                self.shared.check(&webview);
            }
            if let Some(tab_id) = self.shared.tab_for(&webview) {
                if status == LoadStatus::Started {
                    self.shared.drop_dropdowns(|one| one.tab == tab_id);
                    self.shared.forget_asking(tab_id);
                    // A new page is in place, and the old one may never answer.
                    self.shared
                        .give_up(&PageFailure::NotReady, |one| one.tab == tab_id);
                }
                let loading = matches!(status, LoadStatus::Started | LoadStatus::HeadParsed);
                self.shared
                    .push(EngineEvent::LoadStatusChanged { tab_id, loading });
            }
        }

        fn notify_input_event_handled(
            &self,
            _: WebView,
            event: InputEventId,
            result: InputEventResult,
        ) {
            let arrived = !result.contains(InputEventResult::DispatchFailed);
            self.shared.input_handled(event, arrived);
        }

        fn show_embedder_control(&self, webview: WebView, control: EmbedderControl) {
            let id = control.id();
            match control {
                EmbedderControl::SelectElement(element) => {
                    if let Some(tab) = self.shared.tab_for(&webview) {
                        let scale = webview.hidpi_scale_factor().get();
                        self.shared.show_dropdown(tab, element, scale);
                    }
                }
                EmbedderControl::SimpleDialog(dialog) => {
                    // Servo doesn't report the start of a page if the one before had only started.
                    let sure = webview.load_status() != LoadStatus::Started;
                    self.shared.popups.raise(id, dialog, sure);
                }
                // Dropping any other control answers it.
                _ => {}
            }
        }

        fn hide_embedder_control(&self, _: WebView, control: EmbedderControlId) {
            self.shared.hide_dropdown(control);
        }

        /// Every request comes by here before it leaves the PC. Dropping `load` lets it go.
        ///
        /// The ad blocker looks first, so nobody is asked about a request that never leaves anyway.
        fn load_web_resource(&self, webview: WebView, load: WebResourceLoad) {
            let (view, holding) = (webview.id(), &self.shared.holding);
            if let Some(kind) = self.shared.blocks(view, load.request()) {
                let url = load.request().url.clone().into_url();
                let blocked = load.intercept(WebResourceResponse::new(url));
                if kind == ResourceKind::Subdocument {
                    // Servo forgets a cancelled frame, and the page around it would load forever.
                    // This one is empty.
                    blocked.finish();
                } else {
                    blocked.cancel();
                }
                self.shared.push(EngineEvent::ContentBlocked);
                return;
            }
            if load.request().is_for_main_frame {
                holding.page_requested(view, load.request().url.as_url());
                self.shared.check(&webview);
            }
            let tab = self.shared.tab_for(&webview);
            if !needs_answer(load.request()) || !holding.is_guarded(view, tab) {
                return;
            }
            let ours = holding.is_ours(view, load.request().url.as_url());
            match (holding.hold(view, load, ours), tab) {
                (Some((id, what)), Some(tab)) => self.shared.report_held(tab, id, what),
                // Blitz waits for this one.
                (None, _) if ours => self.shared.report_refused(view),
                _ => {}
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
            let opener = self.shared.tab_for(&parent);
            if self.shared.holding.is_guarded(parent.id(), opener) {
                self.shared.holding.guard_window(webview.id());
            }
            self.shared.popups.opened(webview.id());
            self.shared.unadopted.borrow_mut().push_back(webview);
            self.shared.push(EngineEvent::WebViewOpened {
                url: url.map_or_else(|| "about:blank".to_string(), String::from),
                opener,
            });
        }

        fn notify_cursor_changed(&self, webview: WebView, cursor: Cursor) {
            let mapped = map_cursor(cursor);
            if let Some(tab_id) = self.shared.tab_for(&webview) {
                // An agent's mouse in a hidden tab doesn't change the person's.
                if self.shared.showing.get() == Some(tab_id) {
                    self.shared.active_cursor.set(mapped);
                }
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
        last_viewport: Option<ViewportRect>,
        scale_factor: f32,
        dns: DnsResolver,
        /// One at a time, as there is one mouse and one keyboard.
        act: Option<Box<Act>>,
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
            let mut engine = Self::start(config, context, waker, scale_factor, on_frame_ready);
            engine.offscreen = Some(rendering_context);
            engine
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
            let preferences = build_low_ram_preferences(&config);
            // Pages with `mask-image` only get icons with `vendor/servo-layout`, which draws them.
            stylo_static_prefs::set_pref!("layout.css.masking.enabled", true);
            let servo = ServoBuilder::default()
                .opts(opts)
                .preferences(preferences)
                .event_loop_waker(waker)
                .build();

            let shared = Rc::new(SharedState::new());
            servo.set_delegate(Rc::new(Leftovers(Rc::clone(&shared.holding))));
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
                last_viewport: None,
                scale_factor: scale_factor.max(1.0),
                dns: DnsResolver::system(256, 600),
                act: None,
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
        ///
        /// Takeover input (mouse press, non-modifier key press, IME text, clipboard edit) cancels
        /// any running agent action and removes its page guard first, so the person's input is
        /// never swallowed and the agent's pending click, key, or text cannot still fire.
        pub fn send_input_event(&mut self, event: InputEvent) {
            if is_person_takeover(&event) {
                self.cancel_act_for_person();
            }
            if let Some(webview) = self.active_webview() {
                let listened = may_open_a_dropdown(&event);
                if listened.is_some() {
                    // Servo runs a script at once and input later, so this is listening in time.
                    let watch = page::dropdown_script("watchDropdowns", &json!({}));
                    webview.evaluate_javascript(watch, |_| {});
                }
                let sent = webview.notify_input_event(event);
                if let Some(key) = listened
                    && let Some(tab) = self.active_tab
                {
                    self.shared.for_dropdown.borrow_mut().push((sent, tab, key));
                }
            }
        }

        /// Stop listening for input that has arrived, and ask what a key wants listed. Only a key
        /// leads to asking: a press raises Servo's own control.
        fn take_dropdown_input(&self) {
            for (tab, done, key) in self.shared.arrived_for_dropdown.take() {
                let Some(webview) = self.views.get(&tab) else {
                    continue;
                };
                if !key {
                    if done {
                        let unwatch = page::dropdown_script("unwatchDropdowns", &json!({}));
                        webview.evaluate_javascript(unwatch, |_| {});
                    }
                    continue;
                }
                let token = page::fresh_document();
                self.shared
                    .asked_to_list
                    .borrow_mut()
                    .push((token, tab, Instant::now()));
                let take =
                    page::dropdown_script("takeDropdown", &json!({ "done": done, "token": token }));
                let shared = Rc::clone(&self.shared);
                webview.evaluate_javascript(take, move |result| {
                    let value = script_answer(result).unwrap_or_default();
                    shared.listed.borrow_mut().push((token, value));
                });
            }
        }

        /// Show what page scripts listed, if it is still wanted.
        fn show_listed(&self) {
            for (token, value) in self.shared.listed.take() {
                let asked = {
                    let mut asked = self.shared.asked_to_list.borrow_mut();
                    asked
                        .iter()
                        .position(|(one, ..)| *one == token)
                        .map(|at| asked.remove(at))
                };
                // Not there if its page has gone since.
                let Some((_, tab, since)) = asked else {
                    continue;
                };
                if since.elapsed() > LIST_PATIENCE || self.active_tab != Some(tab) {
                    continue;
                }
                let size = self.rendering_context.size();
                let view = (
                    size.width as f32 / self.scale_factor,
                    size.height as f32 / self.scale_factor,
                );
                if let Some(listed) = listed(&value, view) {
                    let allowed = listed
                        .choices
                        .iter()
                        .filter(|one| one.enabled || listed.chosen.contains(&one.id))
                        .map(|one| one.id)
                        .collect();
                    let source = Source::Script {
                        token,
                        allowed,
                        several: listed.several,
                    };
                    self.shared.report_dropdown(tab, source, listed);
                }
            }
        }

        /// Tell the active Servo `WebView` whether page content currently owns keyboard focus.
        pub fn set_active_focused(&self, focused: bool) {
            // Losing the keyboard would close a dropdown's list, and Blitz draws that list while it
            // has the keyboard itself. So the page is left as it is.
            let listing = |tab| {
                self.shared
                    .dropdowns
                    .borrow()
                    .iter()
                    .any(|one| one.tab == tab)
            };
            if !focused && self.active_tab.is_some_and(listing) {
                return;
            }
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
            if let Some(vp) = viewport.or(self.last_viewport) {
                self.last_viewport = Some(vp);
                self.resize_surface(vp);
            }
            if !self.views.contains_key(&tab_id) {
                let first_page = url.clone();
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
                self.shared.expect_page(webview.id(), &first_page);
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
                    self.resize_unused_surface(size);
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
                self.resize_unused_surface(minimal);
            }
        }

        /// Resize the surface while no WebView paints on it.
        fn resize_unused_surface(&self, size: dpi::PhysicalSize<u32>) {
            self.rendering_context.resize(size);
            // Resizing can leave a GL error behind. Debug builds of Servo stop at the next WebView then.
            let _ = self.rendering_context.gleam_gl_api().get_error();
        }
    }

    impl Drop for ServoEngine {
        fn drop(&mut self) {
            self.shared.holding.close_all();
            // While Servo is still there to hear of it.
            self.shared.dropdowns.borrow_mut().clear();
            self.shared.popups.close_all();
            // They hold on to the delegate, which holds on to them.
            drop(self.shared.unadopted.take());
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
            self.last_viewport = Some(viewport);
            if is_internal_chrome_url(url) {
                self.destroy_webview(tab_id);
                return Ok(());
            }
            self.resize_surface(viewport);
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
                self.shared.refuse_held(webview.id());
                self.shared.forget_stayed(tab_id);
                self.leave_popups(webview);
                // Servo opens nothing in a WebView whose first page was refused. And where the address
                // is in doubt, only a new WebView has a history that is surely its own.
                let unusable =
                    self.shared.holding.is_settling(webview.id()) && webview.url().is_none();
                if unusable || self.shared.popups.is_doubtful(webview.id()) {
                    self.destroy_webview(tab_id);
                }
            }
            if let Some(webview) = self.views.get(&tab_id) {
                self.shared.expect_page(webview.id(), &parsed);
                self.shared.holding.open(webview.id(), parsed.clone());
                if self.shared.holding.is_settling(webview.id()) {
                    self.shared.holding.want(webview.id(), parsed);
                    self.ask_for_wanted(webview);
                } else {
                    webview.load(parsed);
                }
                self.shared.check(webview);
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
                self.shared.refuse_held(webview.id());
                self.leave_popups(webview);
                if self.shared.holding.is_settling(webview.id())
                    || self.shared.popups.is_doubtful(webview.id())
                {
                    self.navigate(tab_id, url)?;
                } else {
                    webview.reload();
                }
                self.shared
                    .give_up(&PageFailure::NotReady, |one| one.tab == tab_id);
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
                self.shared.holding.close(webview.id(), Some(tab_id));
                let gone = self.shared.popups.close(webview.id());
                self.shared.push_news(gone);
                self.shared
                    .webview_to_tab
                    .borrow_mut()
                    .remove(&webview.id());
                self.shared.webview_urls.borrow_mut().remove(&webview.id());
                self.shared
                    .last_history_index
                    .borrow_mut()
                    .remove(&webview.id());
                self.shared
                    .animating_views
                    .borrow_mut()
                    .remove(&webview.id());
                self.shared.doubted.borrow_mut().remove(&webview.id());
                self.shared.checks.borrow_mut().remove(&webview.id());
                self.shared
                    .letting_go
                    .borrow_mut()
                    .retain(|entry| entry.tab != tab_id);
                drop(webview);
                if self.views.is_empty() {
                    self.shrink_offscreen_surface();
                }
            }
            self.shared.drop_dropdowns(|one| one.tab == tab_id);
            self.shared
                .for_dropdown
                .borrow_mut()
                .retain(|(_, tab, _)| *tab != tab_id);
            self.shared.forget_asking(tab_id);
            self.shared.forget_stayed(tab_id);
            self.shared
                .give_up(&PageFailure::Asleep, |one| one.tab == tab_id);
        }

        fn stop(&mut self, tab_id: TabId) {
            if let Some(webview) = self.views.get(&tab_id) {
                self.shared.refuse_held(webview.id());
                self.leave_popups(webview);
                let (shared, view) = (Rc::clone(&self.shared), webview.id());
                webview.evaluate_javascript("window.stop()", move |_| shared.popups.stay(view));
                self.shared.holding.stop(view);
                self.shared.report_stayed(tab_id, view);
            }
        }

        fn adopt_webview(&mut self, tab_id: TabId, viewport: ViewportRect) {
            let Some(webview) = self.shared.unadopted.borrow_mut().pop_front() else {
                return;
            };
            // Nothing of a page that was in the tab before may be left waiting.
            self.destroy_webview(tab_id);
            self.shared
                .webview_to_tab
                .borrow_mut()
                .insert(webview.id(), tab_id);
            for (id, what) in self.shared.holding.adopt(webview.id(), tab_id) {
                self.shared.report_held(tab_id, id, what);
            }
            // What it has shown so far was reported to no tab.
            if let Some(url) = webview.url().filter(|url| url.as_str() != "about:blank") {
                self.shared.report_address(tab_id, webview.id(), &url, true);
            }
            self.views.insert(tab_id, webview);
            let _ = self.resize(tab_id, viewport);
        }

        fn attach_blocker(&mut self, blocker: Rc<ContentBlocker>) {
            *self.shared.blocker.borrow_mut() = blocker;
        }

        fn blocks_requests(&self) -> bool {
            true
        }

        fn set_guarded(&mut self, tab: TabId, guarded: bool) {
            self.shared.holding.set_guarded(tab, guarded);
        }

        fn answer_held(&mut self, id: HeldId, allow: bool) {
            if let Some(view) = self.shared.holding.answer(id, allow) {
                self.shared.report_refused(view);
            }
        }

        fn answer_dialog(&mut self, id: ControlId, answer: DialogAnswer) {
            self.shared.popups.answer(id, answer);
        }

        fn answer_dropdown(&mut self, id: ControlId, chosen: Option<Vec<usize>>) {
            let dropdown = {
                let mut dropdowns = self.shared.dropdowns.borrow_mut();
                let Some(at) = dropdowns.iter().position(|one| one.id == id) else {
                    return;
                };
                dropdowns.remove(at)
            };
            let Some(chosen) = chosen else {
                return;
            };
            match dropdown.source {
                Source::Control { mut element, shown } => {
                    if let Some(chosen) = accepted_by(&element, shown, chosen) {
                        element.select(chosen);
                        element.submit();
                    }
                }
                Source::Script {
                    token,
                    allowed,
                    several,
                } => {
                    if let Some(chosen) = accepted(&allowed, several, chosen)
                        && let Some(webview) = self.views.get(&dropdown.tab)
                    {
                        let argument = json!({ "token": token, "chosen": chosen });
                        let apply = page::dropdown_script("applyDropdown", &argument);
                        webview.evaluate_javascript(apply, |_| {});
                    }
                }
            }
        }

        fn page_request(&mut self, tab: TabId, request: RequestId, what: PageRequest) {
            self.shared.waiting.borrow_mut().push(Waiting {
                tab,
                request,
                since: Instant::now(),
                delivered: false,
            });
            let fail = |why| self.shared.answer(request, PageAnswer::Failed(why));
            let Some(webview) = self.views.get(&tab) else {
                return fail(PageFailure::Asleep);
            };
            if let PageRequest::Act { seen, action } = &what {
                if let Err(why) = check_action(seen, action) {
                    return fail(why);
                }
                if self.act.is_some() {
                    return fail(PageFailure::NotReady);
                }
            }
            let fresh = page::fresh_document();
            let (call, argument) = match &what {
                PageRequest::Read { from } => ("read", json!({ "fresh": fresh, "from": from })),
                PageRequest::Find(text) => ("find", json!({ "fresh": fresh, "text": text })),
                PageRequest::Locate(at) => (
                    "locate",
                    json!({ "document": at.document, "number": at.number }),
                ),
                PageRequest::Act { seen, action } => match action {
                    PageAction::Choose(option) => (
                        "choose",
                        json!({ "seen": page::seen(seen), "option": option }),
                    ),
                    PageAction::Scroll { down } => {
                        ("scroll", json!({ "seen": page::seen(seen), "down": down }))
                    }
                    PageAction::Click | PageAction::Type { .. } | PageAction::Press(_) => {
                        let action = typable(action.clone(), &seen.item.kind);
                        return self.begin(tab, request, seen, action);
                    }
                },
                PageRequest::ScrollPage { down } => ("scrollPage", json!({ "down": down })),
            };
            // Servo's evaluator is borrowed while this runs, so it must not evaluate anything.
            let (shared, view) = (Rc::clone(&self.shared), webview.id());
            webview.evaluate_javascript(page::script(call, &argument), move |result| {
                let mut answer = page_answer(&what, result).unwrap_or_else(PageAnswer::Failed);
                if let PageAnswer::Read(reading) = &mut answer
                    && !shared.popups.is_at(view, &reading.url)
                {
                    reading.url.clear();
                }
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
            // It takes a few more spins to tell whose pop-up it is.
            self.shared.popups.has_unreported()
                || !self.shared.checks.borrow().is_empty()
                || self.active_webview().is_some_and(|view| {
                    self.shared
                        .animating_views
                        .borrow()
                        .contains_key(&view.id())
                })
        }

        fn drain_events(&mut self) -> Vec<EngineEvent> {
            std::mem::take(&mut *self.shared.events.borrow_mut())
        }

        fn wakes_at(&self) -> Option<Instant> {
            let act = self.act.as_ref()?;
            act.rests_until.filter(|_| act.step == Step::Rest)
        }

        fn spin_event_loop(&mut self) {
            let now = Instant::now();
            self.servo.spin_event_loop();
            self.shared.holding.caught_up(now);
            self.check_addresses();
            self.give_up_pages(now);
            self.ask_for_names();
            self.shared.report_popups();
            self.shared.give_up(&PageFailure::NotReady, |one| {
                one.since.elapsed() >= PAGE_PATIENCE
            });
            self.go_on();
            self.end_guards();
            self.take_dropdown_input();
            self.show_listed();
            for view in self.shared.ask_again.take() {
                if let Some(webview) = self.views.values().find(|one| one.id() == view) {
                    self.ask_for_wanted(webview);
                }
            }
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
            self.shared.animating_views.borrow_mut().shrink_to_fit();
        }

        fn live_view_count(&self) -> usize {
            self.views.len()
        }
    }

    impl ServoEngine {
        /// Ask Servo for the page that Blitz wants in a WebView, and again once its present page has
        /// answered to something, until the request for it comes by.
        fn ask_for_wanted(&self, webview: &WebView) {
            let view = webview.id();
            let Some(url) = self.shared.holding.wanted(view, PAGE_PATIENCE) else {
                return;
            };
            webview.load(url);
            let shared = Rc::clone(&self.shared);
            webview.evaluate_javascript("0", move |_| shared.ask_again.borrow_mut().push(view));
        }

        /// Report addresses that came into doubt or are certain again, and put right what can be.
        fn check_addresses(&mut self) {
            let mut wrong = Vec::new();
            for (&tab, webview) in &self.views {
                let view = webview.id();
                let told = self.shared.doubted.borrow().get(&view).cloned();
                if told.is_some() != self.shared.popups.is_doubtful(view)
                    && let Some(url) = webview.url()
                {
                    self.shared.report_address(tab, view, &url, true);
                    if let Some(title) = webview.page_title().filter(|_| told.is_some()) {
                        self.shared
                            .push(EngineEvent::TitleChanged { tab_id: tab, title });
                    }
                }
                if self.shared.popups.is_wrong(view) {
                    wrong.extend(
                        self.shared
                            .doubted
                            .borrow()
                            .get(&view)
                            .map(|url| (tab, url.clone())),
                    );
                }
                self.shared.check_again(webview);
            }
            // Another page than the one whose address it has. That one is what going there should have
            // shown, so nothing is lost.
            for (tab, url) in wrong {
                self.renew(tab, url);
            }
        }

        /// Open a page in a new WebView, as the present one can't be used for it.
        fn renew(&mut self, tab: TabId, url: Url) {
            self.destroy_webview(tab);
            let _ = self.ensure_webview(tab, url, None);
            self.sync_visibility();
        }

        /// See to the pages that Blitz opened and that are long in coming.
        fn give_up_pages(&mut self, now: Instant) {
            let views: Vec<_> = self
                .views
                .iter()
                .map(|(tab, one)| (*tab, one.id()))
                .collect();
            for (tab, view) in views {
                match self.shared.holding.overdue(view, now, PAGE_PATIENCE) {
                    Some(Overdue::Unheard(url)) => self.renew(tab, url),
                    Some(Overdue::Lost) => self.shared.report_stayed(tab, view),
                    None => {}
                }
            }
        }

        /// Find out which document each new page is, so that its pop-ups can be named.
        fn ask_for_names(&self) {
            for webview in self.views.values() {
                let view = webview.id();
                if self.shared.popups.is_unasked(view) {
                    let (text, script) = self.shared.popups.question(view);
                    let shared = Rc::clone(&self.shared);
                    webview.evaluate_javascript(script, move |result| {
                        // Only a string is what the page did not make up.
                        let address = match &result {
                            Ok(JSValue::String(address)) => Some(address.as_str()),
                            _ => None,
                        };
                        shared.popups.question_answered(&text, address);
                    });
                }
            }
        }

        fn leave_popups(&self, webview: &WebView) {
            let gone = self.shared.popups.leave(webview.id());
            self.shared.push_news(gone);
        }

        fn sync_visibility(&self) {
            self.shared.showing.set(self.active_tab);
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

    /// Clicking, typing and pressing keys: real input, with checks by the page script in between.
    impl ServoEngine {
        fn begin(&mut self, tab: TabId, request: RequestId, seen: &Seen, action: PageAction) {
            let first = match action {
                PageAction::Press(_) => Step::Focus,
                _ => Step::Target,
            };
            let size = self.rendering_context.size();
            let length = |pixels: u32| pixels as f32 / self.scale_factor;
            self.act = Some(Box::new(Act {
                tab,
                request,
                seen: page::seen(seen),
                action,
                step: first,
                item: seen.item.at,
                point: (0.0, 0.0),
                rect: PageRect {
                    x: 0.0,
                    y: 0.0,
                    w: 0.0,
                    h: 0.0,
                },
                view: (length(size.width), length(size.height)),
                text: String::new(),
                holding: false,
                rests_until: None,
            }));
            self.take_step(first);
        }

        /// Take in what has happened to the current [`Act`] since the last spin.
        fn go_on(&mut self) {
            while let Some(act) = &mut self.act {
                if !self.shared.is_waiting(act.request) {
                    self.let_go();
                    return;
                }
                let Some(arrival) = self.shared.arrivals.borrow_mut().pop_front() else {
                    if act.has_rested(Instant::now()) {
                        self.take_step(Step::StillReady);
                    }
                    return;
                };
                let next = match arrival {
                    Arrival::Script(request, step, result) => {
                        if (request, step) != (act.request, act.step) {
                            continue;
                        }
                        let is_target = step == Step::Target;
                        let next = act.after_script(result);
                        if is_target && next.is_ok() {
                            // The cursor goes along if the item has moved since it was shown.
                            self.shared.push(EngineEvent::Page(PageNews::Pressing {
                                tab: act.tab,
                                item: act.item,
                                rect: act.rect.clone(),
                            }));
                        }
                        next
                    }
                    // A page that left because of a key hears no more of it.
                    Arrival::Input(false) if act.step == Step::KeyUp => Ok(None),
                    Arrival::Input(true) => act.after_input(),
                    Arrival::Input(false) => Err(PageFailure::NotReady),
                };
                let answer = match next {
                    Ok(Some(next)) => {
                        self.take_step(next);
                        continue;
                    }
                    Ok(None) => PageAnswer::Acted,
                    Err(why) => PageAnswer::Failed(why),
                };
                self.shared.answer(act.request, answer);
            }
        }

        /// Ask the page script or send the input of a step.
        fn take_step(&mut self, step: Step) {
            let Some(act) = &mut self.act else {
                return;
            };
            let Some(webview) = self.views.get(&act.tab) else {
                return;
            };
            act.step = step;
            if step == Step::Rest {
                act.rests_until = Some(Instant::now() + KEYBOARD_REST);
                return;
            }
            if step.is_last_input(&act.action) {
                self.shared.mark_delivered(act.request);
            }
            let Some(input) = act.input() else {
                let (call, argument) = act.script();
                let shared = Rc::clone(&self.shared);
                let request = act.request;
                webview.evaluate_javascript(page::script(call, &argument), move |result| {
                    let result = script_answer(result);
                    shared
                        .arrivals
                        .borrow_mut()
                        .push_back(Arrival::Script(request, step, result));
                });
                return;
            };
            match step {
                Step::Down => act.holding = true,
                Step::Up => act.holding = false,
                _ => {}
            }
            let sent = webview.notify_input_event(input);
            self.shared.awaited_input.set(Some(sent));
        }

        /// Build a mouse release at the viewport corner farthest from `point`, so it cannot click.
        fn off_target_up(&self, point: (f32, f32)) -> InputEvent {
            let size = self.rendering_context.size();
            let far = |at: f32, length: u32| {
                let end = length as f32 - 1.0;
                if at * self.scale_factor < end / 2.0 {
                    end
                } else {
                    0.0
                }
            };
            let corner = DevicePoint::new(far(point.0, size.width), far(point.1, size.height));
            mouse_button(MouseButtonAction::Up, corner.into())
        }

        /// End the current [`Act`], leaving neither the mouse button down nor a guard behind.
        fn let_go(&mut self) {
            self.shared.arrivals.borrow_mut().clear();
            let Some(act) = self.act.take() else {
                return;
            };
            let Some(webview) = self.views.get(&act.tab) else {
                self.shared.awaited_input.set(None);
                return;
            };
            if act.holding {
                // As far away as possible, so that it is no click. The guard keeps it from the page.
                let sent = webview.notify_input_event(self.off_target_up(act.point));
                self.shared.awaited_input.set(Some(sent));
            }
            self.shared.release_guard(act.tab, act.request, act.holding);
        }

        /// Cancel any agent action in the tab that shows, and swap or remove its page guard before a
        /// person's input event reaches Servo. What agents do in other tabs goes on.
        fn cancel_act_for_person(&mut self) {
            let is_elsewhere = |act: &Act| Some(act.tab) != self.active_tab;
            let goes_on = self.act.as_deref().is_some_and(is_elsewhere);
            if !goes_on {
                self.shared.arrivals.borrow_mut().clear();
            }
            if let Some(tab) = self.active_tab {
                let mut swap_for_up = Vec::new();
                let mut letting_go = self.shared.letting_go.borrow_mut();
                let mut unguarded = self.shared.unguarded.borrow_mut();
                letting_go.retain(|entry| {
                    if entry.tab != tab {
                        return true;
                    }
                    if entry.holding {
                        // Keep the entry until Servo reports the off-target release handled, while
                        // swapping out the click/key/text blocker immediately so the person's
                        // input passes straight through.
                        swap_for_up.push(entry.request);
                        true
                    } else {
                        unguarded.push((entry.tab, entry.request));
                        false
                    }
                });
                drop(letting_go);
                drop(unguarded);
                if let Some(webview) = self.views.get(&tab) {
                    for request in swap_for_up {
                        let release =
                            page::script("release", &json!({ "act": request.0, "afterUp": true }));
                        webview.evaluate_javascript(release, |_| {});
                    }
                }
            }
            let Some(act) = self.act.take_if(|_| !goes_on) else {
                self.end_guards();
                return;
            };
            let (tab, request) = (act.tab, act.request);
            self.shared.awaited_input.set(None);
            self.shared
                .letting_go
                .borrow_mut()
                .retain(|entry| !(entry.tab == tab && entry.request == request));
            if let Some(webview) = self.views.get(&tab) {
                let after_up = act.holding;
                if act.holding {
                    // Send the off-target release first (FIFO ahead of the person's mouse press in
                    // Servo's paint queue) and keep a one-shot up-dropper until it arrives.
                    let sent = webview.notify_input_event(self.off_target_up(act.point));
                    self.shared.letting_go.borrow_mut().push(LettingGo {
                        input: sent,
                        tab,
                        request,
                        holding: true,
                    });
                }
                let release =
                    page::script("release", &json!({ "act": request.0, "afterUp": after_up }));
                webview.evaluate_javascript(release, |_| {});
            }
            self.end_guards();
            // Report truthfully if the final input (Up/Key/Commit) was already sent to Servo.
            self.shared
                .give_up(&PageFailure::Changed, |one| one.request == request);
        }

        fn end_guards(&self) {
            for (tab, request) in self.shared.unguarded.take() {
                if let Some(webview) = self.views.get(&tab) {
                    let release =
                        page::script("release", &json!({ "act": request.0, "afterUp": false }));
                    webview.evaluate_javascript(release, |_| {});
                }
            }
        }
    }

    impl Step {
        /// Whether this step's input is what carries `action` out.
        fn is_last_input(self, action: &PageAction) -> bool {
            match self {
                Self::Up => *action == PageAction::Click,
                Self::Commit | Self::Key => true,
                _ => false,
            }
        }
    }

    impl Act {
        /// The input that the current step sends, or `None` if it asks the script something.
        fn input(&self) -> Option<InputEvent> {
            let point = WebViewPoint::Page(self.point.into());
            Some(match self.step {
                Step::Move => InputEvent::MouseMove(MouseMoveEvent::new(point)),
                Step::Down => mouse_button(MouseButtonAction::Down, point),
                Step::Up => mouse_button(MouseButtonAction::Up, point),
                Step::Commit => InputEvent::Ime(ImeEvent::Commit(self.text.clone())),
                Step::Key | Step::KeyUp => {
                    let PageAction::Press(key) = &self.action else {
                        return None;
                    };
                    let state = if self.step == Step::Key {
                        KeyState::Down
                    } else {
                        KeyState::Up
                    };
                    key_event(state, key)
                }
                _ => return None,
            })
        }

        /// The call that the current step makes to the page script.
        fn script(&self) -> (&'static str, Value) {
            let seen = &self.seen;
            let (text, replace) = match &self.action {
                PageAction::Type { text, replace } => (text.as_str(), *replace),
                _ => ("", false),
            };
            let action = match self.action {
                PageAction::Type { .. } => "type",
                _ => "click",
            };
            let point = json!({ "x": self.point.0, "y": self.point.1 });
            let act = self.request.0;
            match self.step {
                Step::Target => ("target", json!({ "seen": seen, "action": action })),
                Step::Aim => (
                    "aim",
                    json!({ "act": act, "seen": seen, "action": action, "point": point }),
                ),
                Step::Pressed => (
                    "pressed",
                    json!({ "seen": seen, "action": action, "point": point }),
                ),
                Step::Select => (
                    "select",
                    json!({ "act": act, "seen": seen, "text": text, "replace": replace }),
                ),
                Step::Typed => (
                    "typed",
                    json!({
                        "document": seen["document"], "number": seen["number"],
                        "text": text, "replace": replace,
                    }),
                ),
                Step::Focus => ("focus", json!({ "act": act, "seen": seen })),
                Step::Ready | Step::StillReady => {
                    ("ready", json!({ "seen": seen, "action": action }))
                }
                _ => ("landed", json!({ "document": seen["document"] })),
            }
        }

        /// The step after a script has answered, or `None` when all is done.
        fn after_script(
            &mut self,
            result: Result<Value, PageFailure>,
        ) -> Result<Option<Step>, PageFailure> {
            let value = match result {
                Ok(value) => value,
                Err(why) => return self.after_failure(why),
            };
            Ok(match self.step {
                Step::Target => {
                    (self.point, self.rect) = page::target(&value, self.view)?;
                    Some(Step::Move)
                }
                Step::Aim => Some(Step::Down),
                Step::Pressed => Some(Step::Up),
                Step::Clicked if self.action != PageAction::Click => Some(Step::Select),
                Step::Select => {
                    self.text = page::typed(&value)?;
                    Some(Step::Ready)
                }
                Step::Focus => Some(Step::Ready),
                Step::Ready => Some(Step::Rest),
                Step::StillReady if matches!(self.action, PageAction::Press(_)) => Some(Step::Key),
                Step::StillReady => Some(Step::Commit),
                Step::Keyed => Some(Step::KeyUp),
                _ => None,
            })
        }

        fn has_rested(&self, now: Instant) -> bool {
            self.step == Step::Rest && self.rests_until.is_some_and(|until| now >= until)
        }

        /// What it means that a script has failed. After the last input, only the page saying that it
        /// went wrong counts: often it can't say more because of that input.
        fn after_failure(&self, why: PageFailure) -> Result<Option<Step>, PageFailure> {
            let is_wrong = match self.step {
                Step::Clicked if self.action != PageAction::Click => true,
                Step::Clicked | Step::Keyed => why == PageFailure::Changed,
                Step::Typed => matches!(why, PageFailure::Changed | PageFailure::Broken),
                _ => true,
            };
            match why {
                _ if !is_wrong => Ok(None),
                // The item was there a moment ago.
                PageFailure::Gone if !matches!(self.step, Step::Target | Step::Focus) => {
                    Err(PageFailure::Changed)
                }
                why => Err(why),
            }
        }

        /// The step after a page has handled input, or `None` when all is done.
        fn after_input(&self) -> Result<Option<Step>, PageFailure> {
            Ok(Some(match self.step {
                Step::Move => Step::Aim,
                Step::Down => Step::Pressed,
                Step::Up => Step::Clicked,
                Step::Commit => Step::Typed,
                Step::Key => Step::Keyed,
                Step::KeyUp => return Ok(None),
                _ => return Err(PageFailure::Broken),
            }))
        }
    }

    fn options(
        entries: &[SelectElementOptionOrOptgroup],
    ) -> impl Iterator<Item = (Option<&str>, &SelectElementOption)> {
        entries.iter().flat_map(|entry| {
            let (group, options) = match entry {
                SelectElementOptionOrOptgroup::Option(option) => {
                    (None, std::slice::from_ref(option))
                }
                SelectElementOptionOrOptgroup::Optgroup { label, options } => {
                    (Some(label.as_str()), options.as_slice())
                }
            };
            options.iter().map(move |option| (group, option))
        })
    }

    /// The page's choices, cut to what Blitz shows.
    fn choices(entries: &[SelectElementOptionOrOptgroup]) -> Vec<Choice> {
        options(entries)
            .take(MAX_CHOICES)
            .map(|(group, option)| Choice {
                id: option.id,
                label: shortened(&option.label),
                group: group.map(shortened),
                enabled: !option.is_disabled,
            })
            .collect()
    }

    /// One line, not too long.
    fn shortened(text: &str) -> String {
        // Cut first, as the page may have made it huge.
        let start: String = text.chars().take(4 * MAX_LABEL_CHARS).collect();
        let words: Vec<&str> = start.split_whitespace().collect();
        words.join(" ").chars().take(MAX_LABEL_CHARS).collect()
    }

    /// What to select when `chosen` is asked for, or `None` to leave things as they are.
    fn accepted(allowed: &[usize], several: bool, mut chosen: Vec<usize>) -> Option<Vec<usize>> {
        chosen.retain(|one| allowed.contains(one));
        if !several {
            chosen.truncate(1);
            // An empty answer would leave a single dropdown with nothing selected.
            if chosen.is_empty() {
                return None;
            }
        }
        Some(chosen)
    }

    /// [`accepted`], for Servo's own control.
    fn accepted_by(
        element: &SelectElement,
        shown: usize,
        chosen: Vec<usize>,
    ) -> Option<Vec<usize>> {
        let before = element.selected_options();
        let allowed: Vec<usize> = options(element.options())
            .take(shown)
            .filter(|(_, option)| !option.is_disabled || before.contains(&option.id))
            .map(|(_, option)| option.id)
            .collect();
        let several = element.allow_select_multiple();
        let mut chosen = accepted(&allowed, several, chosen)?;
        if several {
            // What was too far down to be shown stays as it was.
            chosen.extend(before.into_iter().filter(|one| *one >= shown));
        }
        Some(chosen)
    }

    /// Read what the page script listed, trusting none of it: it is cut to what Blitz shows and
    /// kept inside the web view, whose size is `view`.
    fn listed(value: &Value, view: (f32, f32)) -> Option<Listed> {
        let at = value.get("at")?;
        let number = |name: &str| at.get(name)?.as_f64().map(|one| one as f32);
        let x = number("x")?.clamp(0.0, view.0);
        let y = number("y")?.clamp(0.0, view.1);
        let at = PageRect {
            x,
            y,
            w: number("w")?.clamp(0.0, view.0 - x),
            h: number("h")?.clamp(0.0, view.1 - y),
        };
        let choices: Vec<Choice> = value
            .get("choices")?
            .as_array()?
            .iter()
            .take(MAX_CHOICES)
            .enumerate()
            .map(|(id, choice)| {
                Some(Choice {
                    id,
                    label: shortened(choice.get("label")?.as_str()?),
                    group: choice.get("group").and_then(Value::as_str).map(shortened),
                    enabled: choice.get("enabled")?.as_bool()?,
                })
            })
            .collect::<Option<_>>()?;
        let several = value.get("several")?.as_bool()?;
        let mut chosen: Vec<usize> = value
            .get("chosen")?
            .as_array()?
            .iter()
            .filter_map(|one| usize::try_from(one.as_u64()?).ok())
            .filter(|one| *one < choices.len())
            .collect();
        chosen.sort_unstable();
        chosen.dedup();
        if !several {
            chosen.truncate(1);
        }
        Some(Listed {
            at,
            choices,
            chosen,
            several,
        })
    }

    /// Whether an input event represents the person taking over the page (clicking, typing,
    /// IME text, or clipboard editing) as opposed to harmless movement, scrolling, releases,
    /// lone modifier keys, or empty preedit cancellation.
    fn is_person_takeover(event: &InputEvent) -> bool {
        match event {
            InputEvent::MouseButton(press) => press.action == MouseButtonAction::Down,
            InputEvent::Keyboard(keyboard) => {
                keyboard.event.state == KeyState::Down
                    && !matches!(
                        keyboard.event.key,
                        Key::Named(
                            NamedKey::Shift
                                | NamedKey::Control
                                | NamedKey::Alt
                                | NamedKey::AltGraph
                                | NamedKey::Meta
                                | NamedKey::CapsLock
                                | NamedKey::NumLock
                                | NamedKey::Fn
                        )
                    )
            }
            InputEvent::Ime(ImeEvent::Commit(_)) | InputEvent::EditingAction(_) => true,
            InputEvent::Ime(ImeEvent::Composition(comp)) => comp.state != CompositionState::End,
            _ => false,
        }
    }

    /// Whether input from a person can be what opens a dropdown's list, and if so whether it is a
    /// key: a primary press, Space, Enter or Alt+Down.
    fn may_open_a_dropdown(event: &InputEvent) -> Option<bool> {
        match event {
            InputEvent::MouseButton(press) => (press.action == MouseButtonAction::Down
                && press.button == MouseButton::Primary)
                .then_some(false),
            InputEvent::Keyboard(keyboard) => {
                let event = &keyboard.event;
                let asks = match &event.key {
                    Key::Named(NamedKey::Enter) => event.modifiers.is_empty(),
                    Key::Named(NamedKey::ArrowDown) => event.modifiers == Modifiers::ALT,
                    Key::Character(typed) => typed == " " && event.modifiers.is_empty(),
                    Key::Named(_) => false,
                };
                (event.state == KeyState::Down && asks).then_some(true)
            }
            _ => None,
        }
    }

    /// Whether an action makes sense for what was seen.
    fn check_action(seen: &Seen, action: &PageAction) -> Result<(), PageFailure> {
        let kind = &seen.item.kind;
        match action {
            PageAction::Scroll { .. } => Ok(()),
            _ if seen.item.secret => Err(PageFailure::Secret),
            PageAction::Type { .. } if !matches!(kind, ItemKind::Field | ItemKind::Area) => {
                Err(PageFailure::Broken)
            }
            PageAction::Choose(_) if *kind != ItemKind::Dropdown => Err(PageFailure::Broken),
            // Only people open a dropdown's list; `Choose` picks without one.
            PageAction::Click | PageAction::Press(_) if *kind == ItemKind::Dropdown => {
                Err(PageFailure::Broken)
            }
            _ => Ok(()),
        }
    }

    /// What to type, with line breaks as the item takes them: a field holds one line.
    fn typable(action: PageAction, kind: &ItemKind) -> PageAction {
        match action {
            PageAction::Type { text, replace } => {
                let text = if *kind == ItemKind::Field {
                    text.replace(['\r', '\n'], "")
                } else {
                    text.replace("\r\n", "\n").replace('\r', "\n")
                };
                PageAction::Type { text, replace }
            }
            other => other,
        }
    }

    fn mouse_button(action: MouseButtonAction, point: WebViewPoint) -> InputEvent {
        InputEvent::MouseButton(MouseButtonEvent::new(action, MouseButton::Primary, point))
    }

    fn key_event(state: KeyState, key: &PageKey) -> InputEvent {
        let (key, code) = match key {
            PageKey::Enter => (Key::Named(NamedKey::Enter), Code::Enter),
            PageKey::Tab => (Key::Named(NamedKey::Tab), Code::Tab),
            PageKey::Escape => (Key::Named(NamedKey::Escape), Code::Escape),
            PageKey::Space => (Key::Character(" ".to_string()), Code::Space),
            PageKey::Backspace => (Key::Named(NamedKey::Backspace), Code::Backspace),
            PageKey::Up => (Key::Named(NamedKey::ArrowUp), Code::ArrowUp),
            PageKey::Down => (Key::Named(NamedKey::ArrowDown), Code::ArrowDown),
            PageKey::Left => (Key::Named(NamedKey::ArrowLeft), Code::ArrowLeft),
            PageKey::Right => (Key::Named(NamedKey::ArrowRight), Code::ArrowRight),
            PageKey::PageUp => (Key::Named(NamedKey::PageUp), Code::PageUp),
            PageKey::PageDown => (Key::Named(NamedKey::PageDown), Code::PageDown),
            PageKey::Home => (Key::Named(NamedKey::Home), Code::Home),
            PageKey::End => (Key::Named(NamedKey::End), Code::End),
        };
        InputEvent::Keyboard(KeyboardEvent::new_without_event(
            state,
            key,
            code,
            Location::Standard,
            Modifiers::empty(),
            false,
            false,
        ))
    }

    /// The page script's own answer, or why there is none.
    fn script_answer(
        result: Result<JSValue, JavaScriptEvaluationError>,
    ) -> Result<Value, PageFailure> {
        match result {
            Ok(JSValue::String(raw)) => page::answer(&raw),
            Err(
                JavaScriptEvaluationError::WebViewNotReady
                | JavaScriptEvaluationError::DocumentNotFound
                | JavaScriptEvaluationError::InternalError,
            ) => Err(PageFailure::NotReady),
            _ => Err(PageFailure::Broken),
        }
    }

    /// Check what the page script returned for `what`.
    fn page_answer(
        what: &PageRequest,
        result: Result<JSValue, JavaScriptEvaluationError>,
    ) -> Result<PageAnswer, PageFailure> {
        let value = script_answer(result)?;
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
            PageRequest::Act { .. } | PageRequest::ScrollPage { .. } => Ok(PageAnswer::Acted),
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

    fn build_low_ram_preferences(config: &EngineConfig) -> Preferences {
        // Low-RAM Servo + SpiderMonkey tuning:
        // - Keep compacting GC off per servo#47577, but cap per-ScriptThread JS heap (`192 MiB`),
        //   enable per-zone GC, and tighten GC growth triggers so heavy SPAs (YouTube/Discord)
        //   collect dead objects eagerly instead of ballooning.
        // - Keep one page behind and one ahead alive instead of Servo's 20, so older ones close
        //   their pipelines (Blitz keeps lightweight URL Back/Forward stacks in `TabManager`).
        //   With none, a page's own `history.back()` loads again, and leaves the address in doubt
        //   where nothing is wrong.
        // - Shrink Servo's in-RAM HTTP cache from 2,000 responses (`UnitWeighter`) to 128 hot
        //   responses and spill the rest to a 64 MiB SQLite disk cache.
        // - Trim worker thread pools (Stylo, Tokio, WebRender, GlobalPool, Canvas) and disable
        //   unused WebXR/Gamepad APIs to cut thread-stack and arena overhead.
        // - Use a Servo 0.9 feature-accurate desktop User-Agent (`Firefox/109.0`, the last
        //   release prior to CSS `@container` queries, which Servo 0.9 does not yet evaluate).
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
            // Scripts leave little on the heap itself, but much beside it, such as their source.
            // Agents run many. With 16 or more, memory still grew after 30 tasks; less than 12 saved little.
            js_mem_gc_malloc_threshold_base_mb: 12,
            js_mem_gc_urgent_threshold_mb: 8,
            session_history_max_length: 1,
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
            embedder_name: "Blitz".to_string(),
            user_agent: compatibility_user_agent().to_string(),
            // Works only with the copies of Servo in `vendor`.
            layout_css_container_queries_enabled: true,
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
        use super::*;
        use servo::InputEventAndId;

        #[test]
        fn the_keyboard_is_checked_before_and_after_a_rest() {
            let act = |action, step| Act {
                tab: TabId(1),
                request: RequestId(1),
                seen: json!({}),
                action,
                step,
                point: (0.0, 0.0),
                item: ItemRef {
                    document: 1,
                    number: 1,
                },
                rect: PageRect {
                    x: 0.0,
                    y: 0.0,
                    w: 0.0,
                    h: 0.0,
                },
                view: (0.0, 0.0),
                text: String::new(),
                holding: false,
                rests_until: None,
            };
            let typing = PageAction::Type {
                text: "a".to_string(),
                replace: true,
            };
            for (action, first, last) in [
                (PageAction::Press(PageKey::Enter), Step::Focus, Step::Key),
                (typing, Step::Select, Step::Commit),
            ] {
                let mut act = act(action, first);
                assert_eq!(
                    act.after_script(Ok(json!({ "text": "a" }))),
                    Ok(Some(Step::Ready))
                );
                act.step = Step::Ready;
                assert_eq!(act.after_script(Ok(json!({}))), Ok(Some(Step::Rest)));
                let now = Instant::now();
                act.step = Step::Rest;
                act.rests_until = Some(now + KEYBOARD_REST);
                assert!(!act.has_rested(now) && act.has_rested(now + KEYBOARD_REST));
                // Input never follows on anything but this answer.
                act.step = Step::StillReady;
                assert_eq!(act.script().0, "ready");
                assert_eq!(act.after_script(Ok(json!({}))), Ok(Some(last)));
                let why = PageFailure::Changed;
                assert_eq!(act.after_script(Err(why.clone())), Err(why));
            }
        }

        #[test]
        fn a_guard_ends_once_the_mouse_is_let_go() {
            let shared = SharedState::new();
            let let_go = |number| {
                let up = mouse_button(MouseButtonAction::Up, DevicePoint::new(0.0, 0.0).into());
                let event = InputEventAndId::from(up).id;
                let act = (TabId(1), RequestId(number));
                shared.letting_go.borrow_mut().push(LettingGo {
                    input: event,
                    tab: act.0,
                    request: act.1,
                    holding: true,
                });
                (event, act)
            };
            let (first, second) = (let_go(1), let_go(2));
            // Servo may not have been able to deliver it. The page can still be there.
            shared.input_handled(second.0, false);
            assert_eq!(shared.unguarded.take(), [second.1]);
            shared.input_handled(first.0, true);
            assert_eq!(shared.unguarded.take(), [first.1]);
            assert!(shared.letting_go.borrow().is_empty());
        }

        #[test]
        fn a_guard_ends_after_a_key_that_never_arrived() {
            let shared = SharedState::new();
            let key = key_event(KeyState::Down, &PageKey::Enter);
            let event = InputEventAndId::from(key).id;
            let act = (TabId(1), RequestId(1));
            // Given up while the key is on its way: the guard has to stop it if it still comes.
            shared.awaited_input.set(Some(event));
            shared.release_guard(act.0, act.1, false);
            assert!(shared.unguarded.take().is_empty());
            shared.input_handled(event, false);
            assert_eq!(shared.unguarded.take(), [act]);
            // Given up because Servo said that it could not deliver it.
            shared.awaited_input.set(Some(event));
            shared.input_handled(event, false);
            shared.release_guard(act.0, act.1, false);
            assert_eq!(shared.unguarded.take(), [act]);
        }

        #[test]
        fn input_that_is_on_its_way_counts_as_done_when_the_page_goes() {
            let shared = SharedState::new();
            for number in [1, 2] {
                shared.waiting.borrow_mut().push(Waiting {
                    tab: TabId(1),
                    request: RequestId(number),
                    since: Instant::now(),
                    delivered: false,
                });
            }
            shared.mark_delivered(RequestId(2));
            for _ in 0..2 {
                shared.give_up(&PageFailure::NotReady, |one| one.tab == TabId(1));
            }
            let answer = |number, answer| {
                EngineEvent::Page(PageNews::Answer {
                    tab: TabId(1),
                    request: RequestId(number),
                    answer,
                })
            };
            assert_eq!(
                *shared.events.borrow(),
                [
                    answer(1, PageAnswer::Failed(PageFailure::NotReady)),
                    answer(2, PageAnswer::Acted),
                ]
            );
        }

        #[test]
        fn person_takeover_classifies_input_events() {
            use servo::{
                ClipboardAction, CompositionEvent, MouseLeftViewportEvent, WheelDelta, WheelEvent,
                WheelMode,
            };
            let pt = WebViewPoint::Page(DevicePoint::new(10.0, 10.0).to_untyped().cast_unit());
            let down = mouse_button(MouseButtonAction::Down, pt);
            let up = mouse_button(MouseButtonAction::Up, pt);
            assert!(is_person_takeover(&down));
            assert!(!is_person_takeover(&up));
            assert!(!is_person_takeover(&InputEvent::MouseMove(
                MouseMoveEvent::new(pt)
            )));
            assert!(!is_person_takeover(&InputEvent::MouseLeftViewport(
                MouseLeftViewportEvent::default()
            )));
            assert!(!is_person_takeover(&InputEvent::Wheel(WheelEvent::new(
                WheelDelta {
                    x: 0.0,
                    y: -10.0,
                    z: 0.0,
                    mode: WheelMode::DeltaPixel,
                },
                pt,
                Modifiers::empty(),
            ))));

            assert!(is_person_takeover(&key_event(
                KeyState::Down,
                &PageKey::Enter
            )));
            assert!(!is_person_takeover(&key_event(
                KeyState::Up,
                &PageKey::Enter
            )));
            let shift_down = InputEvent::Keyboard(KeyboardEvent::new_without_event(
                KeyState::Down,
                Key::Named(NamedKey::Shift),
                Code::ShiftLeft,
                Location::Left,
                Modifiers::SHIFT,
                false,
                false,
            ));
            assert!(!is_person_takeover(&shift_down));

            assert!(is_person_takeover(&InputEvent::Ime(ImeEvent::Commit(
                "hi".into()
            ))));
            assert!(is_person_takeover(&InputEvent::Ime(ImeEvent::Composition(
                CompositionEvent {
                    state: CompositionState::Update,
                    data: "a".into(),
                }
            ))));
            assert!(!is_person_takeover(&InputEvent::Ime(
                ImeEvent::Composition(CompositionEvent {
                    state: CompositionState::End,
                    data: String::new(),
                })
            )));
            assert!(is_person_takeover(&InputEvent::EditingAction(
                ClipboardAction::Paste
            )));
        }
    }
}

#[cfg(feature = "servo-backend")]
pub use live::{ServoEngine, ensure_crypto_provider};
