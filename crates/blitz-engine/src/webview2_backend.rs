//! [`WebEngine`] on top of `WebView2`, the Chromium that comes with Windows.
//!
//! `WebView2` lives on the thread of the window and answers through that thread's message loop. Its
//! handlers only take notes here and wake the app. What follows from the notes happens in
//! [`WebEngine::spin_event_loop`].
//!
//! Agents' clicks and keys go through the `DevTools` protocol, which works in tabs that nobody sees
//! and says when the page is done with each.
#![expect(
    unsafe_code,
    reason = "WebView2 and DirectComposition are COM interfaces"
)]
#![expect(
    clippy::too_many_lines,
    reason = "a list of handlers is easiest to read in one piece"
)]

use std::cell::{Cell, RefCell};
use std::collections::hash_map::RandomState;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::hash::{BuildHasher, Hasher};
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use blitz_adblock::{ContentBlocker, ResourceKind, ResourceRequest, Verdict};
use blitz_core::TabId;
use blitz_core::page::{
    ControlId, DialogAnswer, DialogKind, HeldId, HeldWhat, MAX_DIALOG_CHARS, PageAction,
    PageAnswer, PageFailure, PageKey, PageNews, PageRequest, RequestId, Seen, plain_words,
};
use serde_json::{Value, json};
use url::Url;
#[allow(clippy::wildcard_imports)] // Dozens of long names, all with the same start.
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, AddScriptToExecuteOnDocumentCreatedCompletedHandler,
    CallDevToolsProtocolMethodCompletedHandler, ContainsFullScreenElementChangedEventHandler,
    ContentLoadingEventHandler, CreateCoreWebView2CompositionControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, CursorChangedEventHandler,
    DevToolsProtocolEventReceivedEventHandler, DocumentTitleChangedEventHandler,
    FrameCreatedEventHandler, FrameNavigationStartingEventHandler,
    FrameWebMessageReceivedEventHandler, NavigationCompletedEventHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler, ProcessFailedEventHandler,
    ScriptDialogOpeningEventHandler, SourceChangedEventHandler, WebMessageReceivedEventHandler,
    WebResourceRequestedEventHandler, take_pwstr, wait_with_pump,
};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::DirectComposition::{IDCompositionDevice, IDCompositionVisual};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetForegroundWindow, MSG, PM_REMOVE, PeekMessageW, TranslateMessage, WM_PAINT,
};
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR, Result as WinResult};

use crate::acting::{self, Act, Ask, Input, KEYBOARD_REST, Step};
use crate::{EngineError, EngineEvent, IsolationMode, PageCursor, ViewportRect, WebEngine, page};

/// How long a page can take over a request before it counts as not ready.
const PAGE_PATIENCE: Duration = Duration::from_secs(15);
/// How many loads are held for a tab. See the same in `holding.rs`.
const MAX_HELD: usize = 8;
/// The longest address that is held, in bytes.
const MAX_URL: usize = 8_000;
/// How many pages back Chromium remembers.
const MAX_HISTORY: usize = 50;
/// For how long after an agent's key a key counts as the agent's.
const AGENT_TYPING: Duration = Duration::from_millis(300);
/// How long a page goes on painting out of sight after an agent last asked something of it.
const WORKED_IN: Duration = Duration::from_secs(30);
/// How long a guarded tab refuses what its page still sends before it really closes.
const STRAGGLERS: Duration = Duration::from_secs(5);
/// The same when the browser closes.
const LAST_STRAGGLERS: Duration = Duration::from_millis(300);

/// Where pages show: a layer of the window that Windows puts together with the others.
#[derive(Debug, Clone)]
pub struct Stage {
    pub window: HWND,
    pub composition: IDCompositionDevice,
    /// Holds the layers of the pages.
    pub pages: IDCompositionVisual,
}

/// What a person's mouse does over a page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MouseInput {
    Move,
    Leave,
    Press(MouseButton),
    Release(MouseButton),
    /// In 120ths of a notch; positive goes up.
    Wheel(i32),
    /// In 120ths of a notch; positive goes right.
    WheelSideways(i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

/// A shortcut of Blitz that was pressed while the page had the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageShortcut {
    /// The Windows code of the key: the capital letter, or 9 for Tab.
    pub key: u32,
    pub control: bool,
    pub shift: bool,
    pub alt: bool,
}

/// Whether Blitz wants this key even while the page has the keyboard.
fn is_ours(key: PageShortcut) -> bool {
    let named = u8::try_from(key.key).unwrap_or_default();
    match (key.control, key.alt) {
        (true, false) => b"TWLNDHJK\t".contains(&named),
        // Alt with Home, Left or Right.
        (false, true) => [0x24, 0x25, 0x27].contains(&named),
        _ => false,
    }
}

/// Whether people work in another window than this one, which then must not take the keyboard.
fn is_elsewhere(window: HWND) -> bool {
    // SAFETY: a plain call.
    let front = unsafe { GetForegroundWindow() };
    !front.is_invalid() && front != window
}

/// Ask `WebView2` for a text.
fn text(ask: impl FnOnce(*mut PWSTR) -> WinResult<()>) -> String {
    let mut text = PWSTR::null();
    if ask(&raw mut text).is_ok() {
        take_pwstr(text)
    } else {
        String::new()
    }
}

/// The scheme, host and port of an address, if it has them.
fn origin(address: &str) -> Option<url::Origin> {
    let origin = Url::parse(address).ok()?.origin();
    origin.is_tuple().then_some(origin)
}

/// The host of an address, with its port if that is unusual, or nothing.
fn site(address: &str) -> String {
    let Some(url) = Url::parse(address)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
    else {
        return String::new();
    };
    let host = url.host_str().unwrap_or_default();
    url.port()
        .map_or_else(|| host.to_string(), |port| format!("{host}:{port}"))
}

type OnAnswer = Box<dyn FnOnce(Result<Value, PageFailure>)>;

/// A page request that has no answer yet.
struct Waiting {
    tab: TabId,
    request: RequestId,
    since: Instant,
    /// Input that carries this out is on its way. See the same in `servo_backend.rs`.
    delivered: bool,
}

/// What happened to an [`Act`].
enum Arrival {
    Script(RequestId, Step, Result<Value, PageFailure>),
    /// The page has handled the input of a step. `false` if it never got it.
    Input(RequestId, Step, bool),
    /// The page is ready for the first step.
    Painted(RequestId, Result<Value, PageFailure>),
}

/// What keeps a request from leaving.
enum Stop {
    WebView {
        args: ICoreWebView2WebResourceRequestedEventArgs,
        deferral: ICoreWebView2Deferral,
        environment: ICoreWebView2Environment,
    },
    /// See [`catch_first`]. The number is the `DevTools`' own.
    DevTools { core: ICoreWebView2, number: Value },
}

/// A request that waits for an answer. Dropped without one, it is refused.
struct Held {
    tab: TabId,
    url: String,
    /// Whether the whole tab would leave its page.
    leaves: bool,
    stop: Stop,
    allowed: bool,
}

impl Drop for Held {
    fn drop(&mut self) {
        match &self.stop {
            Stop::WebView {
                args,
                deferral,
                environment,
            } => {
                if !self.allowed {
                    refuse(environment, args);
                }
                // SAFETY: a plain call.
                let _ = unsafe { deferral.Complete() };
            }
            Stop::DevTools { core, number } if self.allowed => go_on_with(core, number),
            Stop::DevTools { core, number } => {
                let stop = json!({ "requestId": number, "errorReason": "Aborted" });
                devtools(core, "Fetch.failRequest", &stop, |_| {});
            }
        }
    }
}

/// Let go a request that the `DevTools` stopped.
fn go_on_with(core: &ICoreWebView2, number: &Value) {
    let number = json!({ "requestId": number });
    devtools(core, "Fetch.continueRequest", &number, |_| {});
}

/// The page before stays in place when its successor is a "204 No Content".
fn refuse(
    environment: &ICoreWebView2Environment,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
) {
    let _ = respond(environment, args, 204, "No Content");
}

fn respond(
    environment: &ICoreWebView2Environment,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
    status: i32,
    reason: &str,
) -> WinResult<()> {
    // SAFETY: plain calls.
    unsafe {
        let nothing = HSTRING::new();
        let response = environment.CreateWebResourceResponse(
            None,
            status,
            &HSTRING::from(reason),
            &nothing,
        )?;
        args.SetResponse(&response)
    }
}

/// A window that a page opened and that waits for its tab. Dropped before that, it never opens.
struct Popup {
    args: ICoreWebView2NewWindowRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
    guarded: bool,
    opened: bool,
}

impl Popup {
    /// Give the new window to this WebView.
    fn enter(mut self, core: &ICoreWebView2) -> WinResult<()> {
        // SAFETY: plain calls.
        unsafe {
            self.args.SetNewWindow(core)?;
            self.args.SetHandled(true)?;
        }
        self.opened = true;
        Ok(())
    }
}

impl Drop for Popup {
    fn drop(&mut self) {
        // SAFETY: plain calls.
        unsafe {
            if !self.opened {
                let _ = self.args.SetHandled(true);
            }
            let _ = self.deferral.Complete();
        }
    }
}

/// A pop-up that waits for an answer. Dropping it cancels it.
struct Dialog {
    id: ControlId,
    tab: TabId,
    args: ICoreWebView2ScriptDialogOpeningEventArgs,
    deferral: ICoreWebView2Deferral,
}

impl Drop for Dialog {
    fn drop(&mut self) {
        // SAFETY: a plain call.
        let _ = unsafe { self.deferral.Complete() };
    }
}

/// One tab's WebView. The handlers of its events share it.
struct View {
    tab: TabId,
    visual: IDCompositionVisual,
    controller: RefCell<Option<ICoreWebView2CompositionController>>,
    viewport: Cell<ViewportRect>,
    /// What to load once the controller is there.
    wanted: RefCell<Option<String>>,
    /// The page in place.
    page: RefCell<String>,
    /// The page that is on its way.
    coming: RefCell<String>,
    /// Pages on their way in frames, and whether someone's click or key asked for them.
    frames: RefCell<HashMap<String, bool>>,
    /// Those of them that are the first page of a new frame.
    new_frames: RefCell<HashSet<String>>,
    /// The number of the load that is on its way, if any.
    load: Cell<Option<u64>>,
    /// Whether Blitz has asked for a page that is not even on its way yet.
    asked: Cell<bool>,
    /// Whether Blitz asked for the page that is on its way.
    ours: Cell<bool>,
    /// The place in the history, and the number of the entry there.
    place: Cell<Option<(u64, u64)>>,
    /// The page that `WebResourceRequested` was last told of.
    seen: RefCell<String>,
    /// A page that was allowed when the `DevTools` stopped it, and that `WebResourceRequested` can
    /// still come to hear of.
    passed: RefCell<Option<String>>,
    /// The `DevTools` stop pages.
    catching: Cell<bool>,
    /// Pop-ups are cancelled until the page has come to rest.
    hushed: Cell<bool>,
    /// The first page can load.
    ready: Cell<bool>,
    /// Calls to the page script that have no answer yet.
    calls: RefCell<HashMap<u64, OnAnswer>>,
    /// When an agent last asked something of the page.
    worked_in: Cell<Option<Instant>>,
    /// What the page wants the mouse cursor to look like.
    cursor: Cell<PageCursor>,
    /// The tab is gone.
    closed: Cell<bool>,
}

impl View {
    fn base(&self) -> Option<ICoreWebView2Controller> {
        self.controller.borrow().as_ref()?.cast().ok()
    }

    fn core(&self) -> Option<ICoreWebView2> {
        // SAFETY: a plain call.
        unsafe { self.base()?.CoreWebView2().ok() }
    }

    /// The address of the page in place. `WebView2` has none for pages that are an address themselves.
    fn address(&self, core: &ICoreWebView2) -> String {
        // SAFETY: a plain call.
        let url = text(|to| unsafe { core.Source(to) });
        if url.is_empty() {
            self.coming.borrow().clone()
        } else {
            url
        }
    }

    /// Call the page script, and check the shape of what comes back.
    fn call(
        &self,
        call: &str,
        argument: &Value,
        answer: impl FnOnce(Result<Value, PageFailure>) + 'static,
    ) {
        // Hard to guess, so that the page can't answer for the script by chance.
        let id = page::fresh_document();
        let asked = json!({ "id": id, "call": call, "argument": argument }).to_string();
        // SAFETY: a plain call.
        let posted = self.core().is_some_and(|core| {
            unsafe { core.PostWebMessageAsJson(&HSTRING::from(asked)) }.is_ok()
        });
        if posted {
            self.calls.borrow_mut().insert(id, Box::new(answer));
        } else {
            answer(Err(PageFailure::NotReady));
        }
    }

    /// Take in a message from the page.
    fn heard(&self, message: &str) {
        let Some((id, raw)) = message.split_once(' ') else {
            return;
        };
        let answer = id
            .parse()
            .ok()
            .and_then(|id: u64| self.calls.borrow_mut().remove(&id));
        if let Some(answer) = answer {
            answer(page::answer(raw));
        }
    }

    /// The page is gone, and its script with it.
    fn forget_calls(&self) {
        for (_, answer) in self.calls.take() {
            answer(Err(PageFailure::NotReady));
        }
    }

    /// Ends or changes the guard that an action has on the page.
    fn release_guard(&self, request: RequestId, after_up: bool) {
        let argument = json!({ "act": request.0, "afterUp": after_up });
        self.call("release", &argument, |_| {});
    }
}

/// Call a method of the `DevTools`. `then` gets its answer, or `None` if it failed.
fn devtools(
    core: &ICoreWebView2,
    method: &str,
    parameters: &Value,
    then: impl FnOnce(Option<Value>) + 'static,
) {
    let then = Rc::new(Cell::new(Some(then)));
    let on_time = Rc::clone(&then);
    // SAFETY: plain calls.
    let asked = unsafe {
        core.CallDevToolsProtocolMethod(
            &HSTRING::from(method),
            &HSTRING::from(parameters.to_string()),
            &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, json| {
                if let Some(then) = on_time.take() {
                    then(result.ok().and_then(|()| serde_json::from_str(&json).ok()));
                }
                Ok(())
            })),
        )
    };
    if asked.is_err()
        && let Some(then) = then.take()
    {
        then(None);
    }
}

struct Shared {
    environment: ICoreWebView2Environment,
    stage: Stage,
    wake: Box<dyn Fn()>,
    events: RefCell<Vec<EngineEvent>>,
    blocker: RefCell<Rc<ContentBlocker>>,
    guarded: RefCell<HashSet<TabId>>,
    held: RefCell<HashMap<HeldId, Held>>,
    popups: RefCell<VecDeque<Popup>>,
    dialogs: RefCell<Vec<Dialog>>,
    waiting: RefCell<Vec<Waiting>>,
    arrivals: RefCell<VecDeque<Arrival>>,
    shortcuts: RefCell<Vec<PageShortcut>>,
    /// Tabs whose page a person typed in.
    typed_in: RefCell<Vec<TabId>>,
    /// When an agent last pressed a key or typed.
    agent_typed: Cell<Option<Instant>>,
    /// What [`page::listener`] says when a key is pressed. Pages can't know it.
    typing_sign: String,
    /// The page that shows should have the keyboard.
    focused: Cell<bool>,
    active: Cell<Option<TabId>>,
    scale: Cell<f32>,
    /// Numbers for what is held and for pop-ups.
    last_number: Cell<u64>,
}

impl Shared {
    fn tell(&self, event: EngineEvent) {
        self.events.borrow_mut().push(event);
        (self.wake)();
    }

    /// [`Self::tell`], unless the tab is gone.
    fn tell_of(&self, view: &View, event: EngineEvent) {
        if !view.closed.get() {
            self.tell(event);
        }
    }

    /// Take in what the page of a view, or a frame in it, posted.
    fn hear(&self, view: &View, message: &str) {
        if message != self.typing_sign {
            view.heard(message);
            return;
        }
        // Agents' keys arrive in the same way.
        let agent = self.agent_typed.get();
        if agent.is_none_or(|at| at.elapsed() >= AGENT_TYPING) {
            self.typed_in.borrow_mut().push(view.tab);
            (self.wake)();
        }
    }

    /// Give the keyboard to the page of a view if it should have it.
    fn settle_focus(&self, view: &View) {
        if self.focused.get()
            && self.active.get() == Some(view.tab)
            && let Some(base) = view.base()
            && !is_elsewhere(self.stage.window)
        {
            // SAFETY: a plain call.
            let _ = unsafe { base.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) };
        }
    }

    fn next_number(&self) -> u64 {
        self.last_number.set(self.last_number.get() + 1);
        self.last_number.get()
    }

    /// Answer a page request, unless it has been answered already.
    fn answer(&self, request: RequestId, answer: PageAnswer) {
        let mut waiting = self.waiting.borrow_mut();
        if let Some(at) = waiting.iter().position(|one| one.request == request) {
            let Waiting { tab, .. } = waiting.remove(at);
            self.tell(EngineEvent::Page(PageNews::Answer {
                tab,
                request,
                answer,
            }));
        }
    }

    /// Fail the page requests that `lost` picks, except those that were carried out.
    fn give_up(&self, why: &PageFailure, lost: impl Fn(&Waiting) -> bool) {
        let requests: Vec<(RequestId, bool)> = {
            let waiting = self.waiting.borrow();
            let lost = waiting.iter().filter(|one| lost(one));
            lost.map(|one| (one.request, one.delivered)).collect()
        };
        for (request, delivered) in requests {
            let answer = if delivered {
                PageAnswer::Acted
            } else {
                PageAnswer::Failed(why.clone())
            };
            self.answer(request, answer);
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

    fn arrive(&self, arrival: Arrival) {
        self.arrivals.borrow_mut().push_back(arrival);
        (self.wake)();
    }

    /// A page that Blitz asked for won't come. A tab that has shown none has nothing to stay on.
    fn report_stayed(&self, view: &View) {
        if view.ours.take() && !view.page.borrow().is_empty() {
            self.tell(EngineEvent::PageStayed { tab_id: view.tab });
        }
    }

    /// Another page is asked for, so what became of the one before doesn't matter.
    fn forget_stayed(&self, tab_id: TabId) {
        let stayed = EngineEvent::PageStayed { tab_id };
        self.events.borrow_mut().retain(|event| *event != stayed);
    }

    /// Say at once that a tab stays where it is, as `WebView2` takes a moment to notice.
    fn report_refused(&self, view: &View) {
        self.report_stayed(view);
        self.tell(EngineEvent::LoadStatusChanged {
            tab_id: view.tab,
            loading: false,
        });
    }

    /// Refuse all that is held for a tab. Returns whether there was anything.
    fn refuse_held(&self, tab: TabId) -> bool {
        // Dropped only once nothing is borrowed, as WebView2 may answer at once.
        let refused: Vec<Held> = {
            let mut held = self.held.borrow_mut();
            held.extract_if(|_, load| load.tab == tab)
                .map(|(_, load)| load)
                .collect()
        };
        !refused.is_empty()
    }

    /// Cancel the pop-ups of a tab.
    fn leave_dialogs(&self, tab: TabId) {
        let gone: Vec<Dialog> = {
            let mut dialogs = self.dialogs.borrow_mut();
            dialogs.extract_if(.., |one| one.tab == tab).collect()
        };
        for dialog in gone {
            let id = dialog.id;
            drop(dialog);
            self.tell(EngineEvent::Page(PageNews::ControlGone { tab, id }));
        }
    }
}

/// Pages by `WebView2`. Lives on the thread of its window.
pub struct WebView2Engine {
    shared: Rc<Shared>,
    views: HashMap<TabId, Rc<View>>,
    /// Guarded tabs that are closed, until nothing more can come of their pages.
    closing: Vec<(Rc<View>, Instant)>,
    /// What an agent is doing with the mouse or the keyboard. There is one of each.
    act: Option<Box<Act>>,
    /// Where pages were last shown, for tabs that are opened by navigating.
    last_viewport: ViewportRect,
    /// The mouse buttons that a person holds down.
    buttons: i32,
}

impl fmt::Debug for WebView2Engine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebView2Engine")
            .field("tabs", &self.views.keys())
            .finish_non_exhaustive()
    }
}

/// The version of `WebView2` on this computer, or `None` if there is none.
#[must_use]
pub fn installed_version() -> Option<String> {
    let version = text(|to| {
        // SAFETY: a plain call.
        unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), to) }
    });
    (!version.is_empty()).then_some(version)
}

impl WebView2Engine {
    /// Start `WebView2` on the thread of `stage`'s window. Its files, such as cookies, go into
    /// `profile`. `wake` is called whenever [`WebEngine::spin_event_loop`] has something to do.
    pub fn start(stage: Stage, profile: &Path, wake: Box<dyn Fn()>) -> Result<Self, EngineError> {
        let failed = |why: String| EngineError::WebView2(why);
        check_profile(profile)
            .map_err(|error| failed(format!("{}: {error}", profile.display())))?;
        let (send, receive) = mpsc::channel();
        // SAFETY: plain calls. The caller's thread has a window, so COM is ready there.
        unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                &HSTRING::from(profile),
                None,
                &CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
                    move |result, environment| {
                        let _ = send.send(result.map(|()| environment));
                        Ok(())
                    },
                )),
            )
        }
        .map_err(|error| failed(error.to_string()))?;
        let environment = wait_with_pump(receive)
            .map_err(|error| failed(format!("{error:?}")))?
            .map_err(|error| failed(error.to_string()))?
            .ok_or_else(|| failed("it gave no environment".to_string()))?;
        Ok(Self {
            shared: Rc::new(Shared {
                environment,
                stage,
                wake,
                events: RefCell::default(),
                blocker: RefCell::default(),
                guarded: RefCell::default(),
                held: RefCell::default(),
                popups: RefCell::default(),
                dialogs: RefCell::default(),
                waiting: RefCell::default(),
                arrivals: RefCell::default(),
                shortcuts: RefCell::default(),
                typed_in: RefCell::default(),
                agent_typed: Cell::default(),
                typing_sign: format!("typed {:x}", RandomState::new().build_hasher().finish()),
                focused: Cell::default(),
                active: Cell::default(),
                scale: Cell::new(1.0),
                last_number: Cell::default(),
            }),
            views: HashMap::new(),
            closing: Vec::new(),
            act: None,
            last_viewport: ViewportRect {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            },
            buttons: 0,
        })
    }

    /// Blitz's own shortcuts that were pressed while the page had the keyboard.
    #[must_use]
    pub fn take_shortcuts(&self) -> Vec<PageShortcut> {
        self.shared.shortcuts.take()
    }

    fn active(&self) -> Option<&Rc<View>> {
        self.views.get(&self.shared.active.get()?)
    }

    /// Whether the active tab has a page here.
    #[must_use]
    pub fn has_active_webview(&self) -> bool {
        self.active().is_some()
    }

    /// The cursor that the page that shows asks for.
    #[must_use]
    pub fn active_cursor(&self) -> PageCursor {
        self.active()
            .map_or(PageCursor::Default, |view| view.cursor.get())
    }

    /// Tabs in whose page a person typed since the last call. Agents let go of them. The page has
    /// the keyboard itself, so this comes after the page got the key.
    pub fn take_typed_in(&mut self) -> Vec<TabId> {
        let tabs = self.shared.typed_in.take();
        if self
            .shared
            .active
            .get()
            .is_some_and(|tab| tabs.contains(&tab))
        {
            self.cancel_act_for_person();
        }
        tabs
    }

    /// Whether Blitz's window is the one that people work in, also while a page in it has the
    /// keyboard. Windows then tells the window that it lost the keyboard.
    #[must_use]
    pub fn is_window_in_front(&self) -> bool {
        // SAFETY: a plain call.
        unsafe { GetForegroundWindow() == self.shared.stage.window }
    }

    /// The window moved. Lists that pages open are windows of their own, and follow.
    pub fn window_moved(&self) {
        if let Some(base) = self.active().and_then(|view| view.base()) {
            // SAFETY: a plain call.
            let _ = unsafe { base.NotifyParentWindowPositionChanged() };
        }
    }

    /// What [`Self::set_active_focused`] was told last.
    #[must_use]
    pub fn is_active_focused(&self) -> bool {
        self.shared.focused.get()
    }

    /// Give the keyboard to the page that shows, or back to the window.
    pub fn set_active_focused(&self, focused: bool) {
        let window = self.shared.stage.window;
        self.shared.focused.set(focused);
        if focused {
            if let Some(view) = self.active() {
                self.shared.settle_focus(view);
            }
        } else if !is_elsewhere(window) {
            // SAFETY: a plain call.
            let _ = unsafe { SetFocus(Some(window)) };
        }
    }

    /// Pass on what a person's mouse does over the page that shows. `at` is in physical pixels from
    /// the page's top left.
    pub fn mouse_input(&mut self, input: MouseInput, at: (f32, f32)) {
        let (kind, data) = match input {
            MouseInput::Move => (COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE, 0),
            MouseInput::Leave => (COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE, 0),
            MouseInput::Wheel(by) => (COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL, by.cast_unsigned()),
            MouseInput::WheelSideways(by) => (
                COREWEBVIEW2_MOUSE_EVENT_KIND_HORIZONTAL_WHEEL,
                by.cast_unsigned(),
            ),
            MouseInput::Press(button) => {
                self.cancel_act_for_person();
                let (flag, down, _, data) = button_codes(button);
                self.buttons |= flag;
                (down, data)
            }
            MouseInput::Release(button) => {
                let (flag, _, up, data) = button_codes(button);
                self.buttons &= !flag;
                (up, data)
            }
        };
        let mut keys = self.buttons;
        if input == MouseInput::Leave {
            keys = 0;
        } else {
            // SAFETY: plain calls.
            let held = |key: u16| unsafe { GetKeyState(key.into()) } < 0;
            if held(VK_SHIFT.0) {
                keys |= COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_SHIFT.0;
            }
            if held(VK_CONTROL.0) {
                keys |= COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_CONTROL.0;
            }
        }
        let Some(view) = self.active() else {
            return;
        };
        if let Some(controller) = &*view.controller.borrow() {
            let point = POINT {
                x: at.0 as i32,
                y: at.1 as i32,
            };
            let keys = COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS(keys);
            // SAFETY: a plain call.
            let _ = unsafe { controller.SendMouseInput(kind, keys, data, point) };
        }
    }

    fn close(&self, view: &View) {
        let stage = &self.shared.stage;
        // SAFETY: plain calls.
        unsafe {
            let _ = stage.pages.RemoveVisual(&view.visual);
            let _ = stage.composition.Commit();
            if let Some(base) = view.base() {
                let _ = base.Close();
            }
        }
        // The handlers hold the view, and the controller holds the handlers.
        view.controller.borrow_mut().take();
        view.calls.borrow_mut().clear();
    }

    fn open(
        &mut self,
        tab: TabId,
        url: Option<&str>,
        viewport: ViewportRect,
        popup: Option<Popup>,
    ) -> Result<(), EngineError> {
        let failed = |error: windows::core::Error| EngineError::WebView2(error.to_string());
        // SAFETY: plain calls.
        let visual = unsafe { self.shared.stage.composition.CreateVisual() }.map_err(failed)?;
        let view = Rc::new(View {
            tab,
            visual,
            controller: RefCell::default(),
            viewport: Cell::new(viewport),
            wanted: RefCell::new(url.map(str::to_string)),
            page: RefCell::default(),
            coming: RefCell::default(),
            frames: RefCell::default(),
            new_frames: RefCell::default(),
            load: Cell::default(),
            asked: Cell::new(url.is_some()),
            ours: Cell::default(),
            place: Cell::default(),
            seen: RefCell::default(),
            passed: RefCell::default(),
            catching: Cell::default(),
            hushed: Cell::default(),
            ready: Cell::default(),
            calls: RefCell::default(),
            worked_in: Cell::default(),
            cursor: Cell::default(),
            closed: Cell::default(),
        });
        self.last_viewport = viewport;
        self.views.insert(tab, Rc::clone(&view));
        let shared = Rc::clone(&self.shared);
        let ready = CreateCoreWebView2CompositionControllerCompletedHandler::create(Box::new(
            move |result, controller| {
                let attached = result.and_then(|()| {
                    controller.map_or(Ok(()), |one| attach(&shared, &view, &one, popup))
                });
                if let Err(error) = attached {
                    eprintln!("blitz: WebView2 could not open a tab: {error}");
                    shared.report_refused(&view);
                }
                Ok(())
            },
        ));
        // SAFETY: plain calls.
        unsafe {
            self.shared
                .environment
                .cast::<ICoreWebView2Environment3>()
                .and_then(|one| {
                    one.CreateCoreWebView2CompositionController(self.shared.stage.window, &ready)
                })
        }
        .map_err(failed)
    }
}

/// Whether `WebView2` can keep its files there. It only finds out itself when a tab opens, which is
/// too late to start with another engine.
fn check_profile(profile: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(profile)?;
    let probe = profile.join("blitz-probe");
    std::fs::write(&probe, [])?;
    std::fs::remove_file(probe)
}

/// Stop a page that nobody sees any more.
fn hush(view: &View) {
    if let Some(core) = view.core() {
        // SAFETY: plain calls.
        unsafe {
            let _ = core.Stop();
            if let Ok(sounds) = core.cast::<ICoreWebView2_8>() {
                let _ = sounds.SetIsMuted(true);
            }
        }
    }
}

fn button_codes(
    button: MouseButton,
) -> (
    i32,
    COREWEBVIEW2_MOUSE_EVENT_KIND,
    COREWEBVIEW2_MOUSE_EVENT_KIND,
    u32,
) {
    match button {
        MouseButton::Left => (
            COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_LEFT_BUTTON.0,
            COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN,
            COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP,
            0,
        ),
        MouseButton::Right => (
            COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_RIGHT_BUTTON.0,
            COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_DOWN,
            COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_UP,
            0,
        ),
        MouseButton::Middle => (
            COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_MIDDLE_BUTTON.0,
            COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_DOWN,
            COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_UP,
            0,
        ),
        MouseButton::Back => (
            COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_X_BUTTON1.0,
            COREWEBVIEW2_MOUSE_EVENT_KIND_X_BUTTON_DOWN,
            COREWEBVIEW2_MOUSE_EVENT_KIND_X_BUTTON_UP,
            1,
        ),
        MouseButton::Forward => (
            COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_X_BUTTON2.0,
            COREWEBVIEW2_MOUSE_EVENT_KIND_X_BUTTON_DOWN,
            COREWEBVIEW2_MOUSE_EVENT_KIND_X_BUTTON_UP,
            2,
        ),
    }
}

const fn kind_of(context: COREWEBVIEW2_WEB_RESOURCE_CONTEXT) -> ResourceKind {
    match context {
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET => ResourceKind::Stylesheet,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE => ResourceKind::Image,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_TEXT_TRACK => {
            ResourceKind::Media
        }
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT => ResourceKind::Font,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT => ResourceKind::Script,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST
        | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH
        | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_EVENT_SOURCE => ResourceKind::Fetch,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET => ResourceKind::WebSocket,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING
        | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_CSP_VIOLATION_REPORT => ResourceKind::Ping,
        _ => ResourceKind::Other,
    }
}

/// Look at a request before it leaves.
fn requested(
    shared: &Shared,
    view: &View,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
) -> WinResult<()> {
    let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
    // SAFETY: plain calls.
    let request = unsafe {
        args.ResourceContext(&raw mut context)?;
        args.Request()?
    };
    // SAFETY: a plain call.
    let url = text(|to| unsafe { request.Uri(to) });
    let is_page = context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT;
    let framed = view.frames.borrow_mut().remove(&url).filter(|_| is_page);
    let is_new = view.new_frames.borrow_mut().remove(&url);
    let in_frame = framed.is_some() && *view.coming.borrow() != url;
    let kind = match (is_page, in_frame) {
        (true, true) => ResourceKind::Subdocument,
        (true, false) => ResourceKind::Document,
        _ => kind_of(context),
    };
    let verdict = shared.blocker.borrow().check(&ResourceRequest {
        url: &url,
        page_url: &view.page.borrow(),
        kind,
    });
    if matches!(verdict, Verdict::Block(_)) {
        respond(&shared.environment, args, 403, "Blocked")?;
        shared.tell(EngineEvent::ContentBlocked);
        return Ok(());
    }
    if !is_page {
        return Ok(());
    }
    if view.closed.get() {
        // It was guarded, and nobody is left to ask.
        refuse(&shared.environment, args);
        return Ok(());
    }
    if !in_frame {
        view.seen.borrow_mut().clone_from(&url);
        if view.passed.take().is_some_and(|passed| passed == url) {
            return Ok(());
        }
    }
    // SAFETY: a plain call.
    let submits = text(|to| unsafe { request.Method(to) }) != "GET";
    // Pages of the tab wait, and from frames what a form sends or a click asks for. New
    // frames don't.
    let needs_answer = !in_frame || submits || (framed == Some(true) && !is_new);
    if !shared.guarded.borrow().contains(&view.tab) || !needs_answer {
        return Ok(());
    }
    // SAFETY: a plain call.
    let deferral = unsafe { args.GetDeferral()? };
    let stop = Stop::WebView {
        args: args.clone(),
        deferral,
        environment: shared.environment.clone(),
    };
    hold(shared, view, url, submits, !in_frame, stop);
    Ok(())
}

/// Keep a request until it is answered, or refuse it at once.
fn hold(shared: &Shared, view: &View, url: String, submits: bool, leaves: bool, stop: Stop) {
    let mut load = Held {
        tab: view.tab,
        url: url.clone(),
        leaves,
        stop,
        allowed: false,
    };
    // The DevTools may have stopped the same one before.
    let same = shared.held.borrow_mut().values_mut().find_map(|one| {
        let is_same = leaves
            && one.tab == view.tab
            && one.url == url
            && matches!(one.stop, Stop::DevTools { .. });
        is_same.then(|| std::mem::swap(one, &mut load))
    });
    if same.is_some() {
        load.allowed = true;
        return;
    }
    let already = {
        let held = shared.held.borrow();
        held.values().filter(|one| one.tab == view.tab).count()
    };
    let ours = leaves && view.ours.get();
    // An address is never cut short, as it could then pass for another.
    if already >= MAX_HELD + usize::from(ours) || url.len() > MAX_URL {
        drop(load);
        if leaves {
            shared.report_refused(view);
        }
        return;
    }
    let id = HeldId(shared.next_number());
    shared.held.borrow_mut().insert(id, load);
    let what = if submits {
        HeldWhat::Submission { url }
    } else {
        HeldWhat::Page { url }
    };
    shared.tell(EngineEvent::Page(PageNews::Held {
        tab: view.tab,
        id,
        what,
    }));
}

/// `WebResourceRequested` is not always told about the first page of a new window. The `DevTools` stop
/// it too, so until that page is in place they do.
fn catch_first(
    shared: &Rc<Shared>,
    view: &Rc<View>,
    core: &ICoreWebView2,
    popup: Popup,
) -> WinResult<()> {
    let (shared, caught, page) = (Rc::clone(shared), Rc::clone(view), core.clone());
    let stopped = move |json: &str| {
        let event: Value = serde_json::from_str(json).unwrap_or_default();
        let number = event["requestId"].clone();
        let request = &event["request"];
        let url = request["url"].as_str().unwrap_or_default().to_string();
        let guarded = caught.closed.get() || shared.guarded.borrow().contains(&caught.tab);
        if !guarded || *caught.seen.borrow() == url {
            go_on_with(&page, &number);
            return;
        }
        let submits = request["method"] != "GET";
        let core = page.clone();
        let stop = Stop::DevTools { core, number };
        if caught.closed.get() {
            drop(Held {
                tab: caught.tab,
                url,
                leaves: true,
                stop,
                allowed: false,
            });
        } else {
            hold(&shared, &caught, url, submits, true, stop);
        }
    };
    let mut token = 0;
    // SAFETY: plain calls.
    unsafe {
        let events =
            core.GetDevToolsProtocolEventReceiver(&HSTRING::from("Fetch.requestPaused"))?;
        events.add_DevToolsProtocolEventReceived(
            &DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    stopped(&text(|to| args.ParameterObjectAsJson(to)));
                }
                Ok(())
            })),
            &raw mut token,
        )?;
    }
    view.catching.set(true);
    let page = core.clone();
    let documents = json!({ "patterns": [{ "resourceType": "Document" }] });
    devtools(core, "Fetch.enable", &documents, move |enabled| {
        // Without the net there is no window.
        if enabled.is_some() {
            let _ = popup.enter(&page);
        }
    });
    Ok(())
}

/// Report a new address, once it is known whether it has a place of its own in the history.
fn report_address(shared: &Rc<Shared>, view: &Rc<View>, core: &ICoreWebView2, url: String) {
    let (ours, before) = (view.ours.take(), view.place.get());
    let (shared, view, page) = (Rc::clone(shared), Rc::clone(view), core.clone());
    let asked = json!({});
    devtools(core, "Page.getNavigationHistory", &asked, move |history| {
        let now = history.as_ref().and_then(|history| {
            let index = history.get("currentIndex")?.as_u64()?;
            let entries = history.get("entries")?.as_array()?;
            let entry = entries.get(usize::try_from(index).ok()?)?;
            Some(((index, entry.get("id")?.as_u64()?), entries.len()))
        });
        let before = view.place.get().or(before);
        let is_new = match (before, now) {
            // A full history drops its first entry for a new one.
            (Some(before), Some((now, count))) => {
                now.0 > before.0 || (now.0 == before.0 && count >= MAX_HISTORY && now.1 != before.1)
            }
            _ => false,
        };
        if let Some((now, _)) = now {
            view.place.set(Some(now));
        }
        if view.closed.get() {
            return;
        }
        shared.tell_of(
            &view,
            EngineEvent::UrlChanged {
                tab_id: view.tab,
                url,
                replace_current: ours || !is_new,
            },
        );
        // One that came first was taken for the title of the page before.
        report_title(&shared, &view, &page);
    });
}

fn report_title(shared: &Shared, view: &View, core: &ICoreWebView2) {
    // SAFETY: a plain call.
    let title = text(|to| unsafe { core.DocumentTitle(to) });
    let title = title.trim();
    if !title.is_empty() {
        shared.tell_of(
            view,
            EngineEvent::TitleChanged {
                tab_id: view.tab,
                title: title.to_string(),
            },
        );
    }
}

/// A page raises a pop-up, and stands still until it is answered.
fn dialog_opened(
    shared: &Shared,
    view: &View,
    args: &ICoreWebView2ScriptDialogOpeningEventArgs,
) -> WinResult<()> {
    let mut kind = COREWEBVIEW2_SCRIPT_DIALOG_KIND::default();
    // SAFETY: plain calls.
    unsafe {
        args.Kind(&raw mut kind)?;
        if kind == COREWEBVIEW2_SCRIPT_DIALOG_KIND_BEFOREUNLOAD {
            // No page keeps anyone from leaving.
            return args.Accept();
        }
    }
    if view.hushed.get() || view.asked.get() || view.ours.get() || view.closed.get() {
        return Ok(());
    }
    // SAFETY: plain calls.
    let (address, message, suggested) = unsafe {
        (
            text(|to| args.Uri(to)),
            text(|to| args.Message(to)),
            text(|to| args.DefaultText(to)),
        )
    };
    let id = ControlId(shared.next_number());
    shared.dialogs.borrow_mut().push(Dialog {
        id,
        tab: view.tab,
        args: args.clone(),
        // SAFETY: a plain call.
        deferral: unsafe { args.GetDeferral()? },
    });
    shared.tell_of(
        view,
        EngineEvent::Page(PageNews::Dialog {
            tab: view.tab,
            id,
            site: site(&address),
            kind: match kind {
                COREWEBVIEW2_SCRIPT_DIALOG_KIND_CONFIRM => DialogKind::Confirm,
                COREWEBVIEW2_SCRIPT_DIALOG_KIND_PROMPT => DialogKind::Prompt {
                    value: plain_words(&suggested, MAX_DIALOG_CHARS),
                },
                _ => DialogKind::Alert,
            },
            message: plain_words(&message, MAX_DIALOG_CHARS),
        }),
    );
    Ok(())
}

const fn cursor_of(id: u32) -> PageCursor {
    match id {
        32_649 => PageCursor::Pointer,
        32_513 => PageCursor::Text,
        32_514 | 32_650 => PageCursor::Wait,
        32_515 => PageCursor::Crosshair,
        32_646 => PageCursor::Move,
        32_648 => PageCursor::NotAllowed,
        32_644 => PageCursor::ResizeEW,
        32_645 => PageCursor::ResizeNS,
        32_643 => PageCursor::ResizeNESW,
        32_642 => PageCursor::ResizeNWSE,
        _ => PageCursor::Default,
    }
}

/// Listen to a new WebView, and load what is wanted.
fn attach(
    shared: &Rc<Shared>,
    view: &Rc<View>,
    controller: &ICoreWebView2CompositionController,
    popup: Option<Popup>,
) -> WinResult<()> {
    let base: ICoreWebView2Controller = controller.cast()?;
    // SAFETY: plain calls.
    let core = unsafe {
        if view.closed.get() {
            return base.Close();
        }
        controller.SetRootVisualTarget(&view.visual)?;
        let core = base.CoreWebView2()?;
        let settings = core.Settings()?;
        settings.SetAreDefaultScriptDialogsEnabled(false)?;
        settings.SetIsStatusBarEnabled(false)?;
        // Blitz says how large and how sharp pages are.
        let sizes: ICoreWebView2Controller3 = base.cast()?;
        sizes.SetShouldDetectMonitorScaleChanges(false)?;
        sizes.SetBoundsMode(COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS)?;
        core
    };
    *view.controller.borrow_mut() = Some(controller.clone());
    listen_to_requests(shared, view, &core)?;
    listen_to_pages(shared, view, &core)?;
    listen_to_windows(shared, view, &core)?;
    listen_to_hands(shared, view, controller, &base)?;
    place(shared, view);
    let script = HSTRING::from(page::listener(&shared.typing_sign));
    let (shared, view, page) = (Rc::clone(shared), Rc::clone(view), core.clone());
    let begin = move |result: WinResult<()>, _: String| {
        let begun = result.and_then(|()| begin(&shared, &view, &page, popup));
        if let Err(error) = begun {
            eprintln!("blitz: WebView2 could not open a page: {error}");
            shared.report_refused(&view);
        }
        Ok(())
    };
    // SAFETY: a plain call.
    unsafe {
        core.AddScriptToExecuteOnDocumentCreated(
            &script,
            &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(begin)),
        )
    }
}

/// Load the first page of a new WebView.
fn begin(
    shared: &Rc<Shared>,
    view: &Rc<View>,
    core: &ICoreWebView2,
    popup: Option<Popup>,
) -> WinResult<()> {
    if let Some(popup) = popup {
        if popup.guarded {
            catch_first(shared, view, core, popup)?;
        } else {
            popup.enter(core)?;
        }
    }
    view.ready.set(true);
    if let Some(url) = view.wanted.take() {
        // SAFETY: a plain call.
        unsafe { core.Navigate(&HSTRING::from(url))? };
    }
    (shared.wake)();
    Ok(())
}

fn listen_to_requests(shared: &Rc<Shared>, view: &Rc<View>, core: &ICoreWebView2) -> WinResult<()> {
    let mut token = 0;
    let (s, v) = (Rc::clone(shared), Rc::clone(view));
    let framed = Rc::clone(view);
    // SAFETY: plain calls.
    unsafe {
        // All requests, also those of workers.
        core.cast::<ICoreWebView2_22>()?
            .AddWebResourceRequestedFilterWithRequestSourceKinds(
                &HSTRING::from("*"),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?;
        core.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                args.map_or(Ok(()), |args| requested(&s, &v, &args))
            })),
            &raw mut token,
        )?;
        let (heard, fresh) = (Rc::clone(shared), Rc::clone(view));
        core.cast::<ICoreWebView2_4>()?.add_FrameCreated(
            &FrameCreatedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let (view, first) = (Rc::clone(&fresh), Cell::new(true));
                let mut token = 0;
                let frame = args.Frame()?.cast::<ICoreWebView2Frame2>()?;
                let (s, v) = (Rc::clone(&heard), Rc::clone(&fresh));
                frame.add_WebMessageReceived(
                    &FrameWebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                        if let Some(args) = args
                            && text(|to| args.TryGetWebMessageAsString(to)) == s.typing_sign
                        {
                            s.hear(&v, &s.typing_sign);
                        }
                        Ok(())
                    })),
                    &raw mut token,
                )?;
                frame.add_NavigationStarting(
                    &FrameNavigationStartingEventHandler::create(Box::new(move |_, args| {
                        if let Some(args) = args.filter(|_| first.take()) {
                            let url = text(|to| args.Uri(to));
                            view.new_frames.borrow_mut().insert(url);
                        }
                        Ok(())
                    })),
                    &raw mut token,
                )
            })),
            &raw mut token,
        )?;
        core.add_FrameNavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut by_hand = BOOL::default();
                    args.IsUserInitiated(&raw mut by_hand)?;
                    let url = text(|to| args.Uri(to));
                    framed.frames.borrow_mut().insert(url, by_hand.as_bool());
                }
                Ok(())
            })),
            &raw mut token,
        )
    }
}

fn listen_to_pages(shared: &Rc<Shared>, view: &Rc<View>, core: &ICoreWebView2) -> WinResult<()> {
    let mut token = 0;
    let both = || (Rc::clone(shared), Rc::clone(view));
    // SAFETY: plain calls.
    unsafe {
        let (s, v) = both();
        core.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    *v.coming.borrow_mut() = text(|to| args.Uri(to));
                    let mut load = 0;
                    args.NavigationId(&raw mut load)?;
                    v.load.set(Some(load));
                    v.ours.set(v.asked.take());
                }
                s.tell_of(
                    &v,
                    EngineEvent::LoadStatusChanged {
                        tab_id: v.tab,
                        loading: true,
                    },
                );
                Ok(())
            })),
            &raw mut token,
        )?;
        let (s, v) = both();
        core.add_SourceChanged(
            &SourceChangedEventHandler::create(Box::new(move |core, args| {
                let (Some(core), Some(args)) = (core, args) else {
                    return Ok(());
                };
                let url = v.address(&core);
                v.page.borrow_mut().clone_from(&url);
                let mut is_new = BOOL::default();
                args.IsNewDocument(&raw mut is_new)?;
                // `ContentLoading` tells of new pages, also of those at the same address.
                if !is_new.as_bool() {
                    report_address(&s, &v, &core, url);
                }
                Ok(())
            })),
            &raw mut token,
        )?;
        let (s, v) = both();
        core.add_ContentLoading(
            &ContentLoadingEventHandler::create(Box::new(move |core, args| {
                if let Some(args) = args {
                    let mut load = 0;
                    args.NavigationId(&raw mut load)?;
                    v.load.set(Some(load));
                }
                v.passed.take();
                if let Some(core) = core.as_ref().filter(|_| v.catching.take()) {
                    devtools(core, "Fetch.disable", &json!({}), |_| {});
                }
                // A new page is in place, and the old one won't answer any more.
                v.hushed.set(false);
                v.frames.borrow_mut().clear();
                v.new_frames.borrow_mut().clear();
                s.leave_dialogs(v.tab);
                s.give_up(&PageFailure::NotReady, |one| one.tab == v.tab);
                v.forget_calls();
                s.tell_of(
                    &v,
                    EngineEvent::LoadStatusChanged {
                        tab_id: v.tab,
                        loading: true,
                    },
                );
                if let Some(core) = core {
                    let url = v.address(&core);
                    v.page.borrow_mut().clone_from(&url);
                    report_address(&s, &v, &core, url);
                }
                Ok(())
            })),
            &raw mut token,
        )?;
        let (s, v) = both();
        core.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                let (mut done, mut load) = (BOOL::default(), 0);
                if let Some(args) = args {
                    args.IsSuccess(&raw mut done)?;
                    args.NavigationId(&raw mut load)?;
                }
                // One that gave way to another says nothing about that one.
                if v.load.get() != Some(load) {
                    return Ok(());
                }
                v.load.set(None);
                if !done.as_bool() {
                    s.report_stayed(&v);
                }
                s.tell_of(
                    &v,
                    EngineEvent::LoadStatusChanged {
                        tab_id: v.tab,
                        loading: false,
                    },
                );
                Ok(())
            })),
            &raw mut token,
        )?;
        let (s, v) = both();
        core.add_DocumentTitleChanged(
            &DocumentTitleChangedEventHandler::create(Box::new(move |core, _| {
                if let Some(core) = core {
                    report_title(&s, &v, &core);
                }
                Ok(())
            })),
            &raw mut token,
        )?;
        let (s, v) = both();
        core.add_ContainsFullScreenElementChanged(
            &ContainsFullScreenElementChangedEventHandler::create(Box::new(move |core, _| {
                let Some(core) = core else { return Ok(()) };
                let mut full_screen = BOOL::default();
                core.ContainsFullScreenElement(&raw mut full_screen)?;
                let news = EngineEvent::FullScreenChanged {
                    tab_id: v.tab,
                    full_screen: full_screen.as_bool(),
                };
                s.tell_of(&v, news);
                Ok(())
            })),
            &raw mut token,
        )?;
        let (s, v) = both();
        core.add_WebMessageReceived(
            &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    s.hear(&v, &text(|to| args.TryGetWebMessageAsString(to)));
                }
                Ok(())
            })),
            &raw mut token,
        )?;
        let (s, v) = both();
        core.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                if let Some(args) = args {
                    args.ProcessFailedKind(&raw mut kind)?;
                }
                eprintln!("blitz: a process of WebView2 failed, kind {}", kind.0);
                if matches!(
                    kind,
                    COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED
                        | COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
                ) {
                    s.give_up(&PageFailure::NotReady, |one| one.tab == v.tab);
                    v.forget_calls();
                    s.report_refused(&v);
                    let news = EngineEvent::FullScreenChanged {
                        tab_id: v.tab,
                        full_screen: false,
                    };
                    s.tell_of(&v, news);
                }
                Ok(())
            })),
            &raw mut token,
        )
    }
}

fn listen_to_windows(shared: &Rc<Shared>, view: &Rc<View>, core: &ICoreWebView2) -> WinResult<()> {
    let mut token = 0;
    let both = || (Rc::clone(shared), Rc::clone(view));
    // SAFETY: plain calls.
    unsafe {
        let (s, v) = both();
        core.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                if v.closed.get() {
                    return args.SetHandled(true);
                }
                let url = text(|to| args.Uri(to));
                // The page stands still until the window has its tab, so it won't say that this was
                // what an agent's click came to.
                s.give_up(&PageFailure::NotReady, |one| {
                    one.tab == v.tab && one.delivered
                });
                s.popups.borrow_mut().push_back(Popup {
                    deferral: args.GetDeferral()?,
                    args,
                    guarded: s.guarded.borrow().contains(&v.tab),
                    opened: false,
                });
                s.tell_of(
                    &v,
                    EngineEvent::WebViewOpened {
                        url,
                        opener: Some(v.tab),
                    },
                );
                Ok(())
            })),
            &raw mut token,
        )?;
        let (s, v) = both();
        core.add_ScriptDialogOpening(
            &ScriptDialogOpeningEventHandler::create(Box::new(move |_, args| {
                args.map_or(Ok(()), |args| dialog_opened(&s, &v, &args))
            })),
            &raw mut token,
        )
    }
}

fn listen_to_hands(
    shared: &Rc<Shared>,
    view: &Rc<View>,
    controller: &ICoreWebView2CompositionController,
    base: &ICoreWebView2Controller,
) -> WinResult<()> {
    let mut token = 0;
    let (s, v) = (Rc::clone(shared), Rc::clone(view));
    // SAFETY: plain calls.
    unsafe {
        controller.add_CursorChanged(
            &CursorChangedEventHandler::create(Box::new(move |controller, _| {
                let mut id = 0;
                if let Some(controller) = controller {
                    controller.SystemCursorId(&raw mut id)?;
                }
                let cursor = cursor_of(id);
                v.cursor.set(cursor);
                let tab_id = v.tab;
                s.tell_of(&v, EngineEvent::CursorChanged { tab_id, cursor });
                Ok(())
            })),
            &raw mut token,
        )?;
        let s = Rc::clone(shared);
        base.add_AcceleratorKeyPressed(
            &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let (mut key, mut kind) = (0, COREWEBVIEW2_KEY_EVENT_KIND::default());
                args.VirtualKey(&raw mut key)?;
                args.KeyEventKind(&raw mut kind)?;
                let down = |key: u16| GetKeyState(key.into()) < 0;
                let pressed = PageShortcut {
                    key,
                    control: down(VK_CONTROL.0),
                    shift: down(VK_SHIFT.0),
                    alt: down(VK_MENU.0),
                };
                let goes_down = kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                    || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN;
                if goes_down && is_ours(pressed) {
                    args.SetHandled(true)?;
                    s.shortcuts.borrow_mut().push(pressed);
                    (s.wake)();
                }
                Ok(())
            })),
            &raw mut token,
        )
    }
}

/// Put the page of a view where it belongs, or out of sight.
fn place(shared: &Shared, view: &View) {
    let Some(base) = view.base() else {
        return;
    };
    let shows = shared.active.get() == Some(view.tab) && !view.closed.get();
    let paints = shows || (view.worked_in.get().is_some() && !view.closed.get());
    let at = view.viewport.get();
    let stage = &shared.stage;
    // SAFETY: plain calls.
    let placed = unsafe {
        base.SetBounds(RECT {
            left: 0,
            top: 0,
            right: at.width.max(1).cast_signed(),
            bottom: at.height.max(1).cast_signed(),
        })
        .and_then(|()| {
            base.cast::<ICoreWebView2Controller3>()?
                .SetRasterizationScale(shared.scale.get().into())
        })
        .and_then(|()| view.visual.SetOffsetX2(at.x as f32))
        .and_then(|()| view.visual.SetOffsetY2(at.y as f32))
        .and_then(|()| base.SetIsVisible(paints))
        .and_then(|()| {
            // Fails if it isn't there, which is fine.
            let _ = stage.pages.RemoveVisual(&view.visual);
            if shows {
                stage.pages.AddVisual(&view.visual, true, None)?;
            }
            stage.composition.Commit()
        })
    };
    if let Err(error) = placed {
        eprintln!("blitz: WebView2 could not place a page: {error}");
    }
}

fn is_internal(url: &str) -> bool {
    url == "about:newtab" || url == "about:blank"
}

impl WebEngine for WebView2Engine {
    fn backend_name(&self) -> &'static str {
        "WebView2 (Chromium)"
    }

    fn isolation_mode(&self) -> IsolationMode {
        IsolationMode::MultiProcessSandboxed
    }

    fn create_webview(
        &mut self,
        tab_id: TabId,
        url: &str,
        viewport: ViewportRect,
    ) -> Result<(), EngineError> {
        // Also for the start page, whose tab gets its first page by `navigate`.
        self.last_viewport = viewport;
        // A guard can be set before the tab has a page.
        let guarded = self.shared.guarded.borrow().contains(&tab_id);
        self.destroy_webview(tab_id);
        self.set_guarded(tab_id, guarded);
        if is_internal(url) {
            return Ok(());
        }
        Url::parse(url).map_err(|_| EngineError::InvalidUrl(url.to_string()))?;
        self.open(tab_id, Some(url), viewport, None)?;
        self.set_active_tab(Some(tab_id));
        Ok(())
    }

    fn navigate(&mut self, tab_id: TabId, url: &str) -> Result<(), EngineError> {
        if is_internal(url) {
            self.destroy_webview(tab_id);
            return Ok(());
        }
        Url::parse(url).map_err(|_| EngineError::InvalidUrl(url.to_string()))?;
        let Some(view) = self.views.get(&tab_id) else {
            return self.open(tab_id, Some(url), self.last_viewport, None);
        };
        self.shared.refuse_held(tab_id);
        self.shared.forget_stayed(tab_id);
        view.asked.set(true);
        self.shared.leave_dialogs(tab_id);
        let Some(core) = view.core().filter(|_| view.ready.get()) else {
            *view.wanted.borrow_mut() = Some(url.to_string());
            return Ok(());
        };
        // SAFETY: plain calls.
        unsafe {
            if view.load.get().is_some() {
                // One that is just being refused would take the new one along.
                let _ = core.Stop();
            }
            core.Navigate(&HSTRING::from(url))
        }
        .map_err(|_| EngineError::InvalidUrl(url.to_string()))
    }

    fn resize(&mut self, tab_id: TabId, viewport: ViewportRect) -> Result<(), EngineError> {
        self.last_viewport = viewport;
        let view = self
            .views
            .get(&tab_id)
            .ok_or(EngineError::UnknownTab(tab_id))?;
        view.viewport.set(viewport);
        place(&self.shared, view);
        Ok(())
    }

    fn destroy_webview(&mut self, tab_id: TabId) {
        let was_held = self.shared.refuse_held(tab_id);
        let guarded = self.shared.guarded.borrow_mut().remove(&tab_id);
        if let Some(view) = self.views.remove(&tab_id) {
            view.closed.set(true);
            self.shared.leave_dialogs(tab_id);
            if guarded || was_held {
                // Closing at once would let go what was just refused.
                place(&self.shared, &view);
                hush(&view);
                self.closing.push((view, Instant::now()));
            } else {
                self.close(&view);
            }
        }
        self.shared.forget_stayed(tab_id);
        self.shared
            .give_up(&PageFailure::Asleep, |one| one.tab == tab_id);
    }

    fn reload(&mut self, tab_id: TabId, url: &str) -> Result<(), EngineError> {
        let Some(view) = self.views.get(&tab_id).map(Rc::clone) else {
            return self.navigate(tab_id, url);
        };
        let Some(core) = view.core().filter(|_| !view.page.borrow().is_empty()) else {
            return self.navigate(tab_id, url);
        };
        self.shared.refuse_held(tab_id);
        self.shared.forget_stayed(tab_id);
        view.asked.set(true);
        self.shared.leave_dialogs(tab_id);
        self.shared
            .give_up(&PageFailure::NotReady, |one| one.tab == tab_id);
        // SAFETY: a plain call.
        unsafe { core.Reload() }.map_err(|error| EngineError::WebView2(error.to_string()))
    }

    fn stop(&mut self, tab_id: TabId) {
        let Some(view) = self.views.get(&tab_id) else {
            return;
        };
        self.shared.refuse_held(tab_id);
        view.wanted.take();
        if view.asked.take() {
            view.ours.set(true);
        }
        // A page that asks without end is cut short too.
        view.hushed.set(true);
        self.shared.leave_dialogs(tab_id);
        if let Some(core) = view.core() {
            // SAFETY: a plain call.
            let _ = unsafe { core.Stop() };
        }
        self.shared.report_refused(view);
        let rested = Rc::clone(view);
        // It answers once its script is through with all it asks.
        view.call("painted", &Value::Null, move |_| rested.hushed.set(false));
    }

    fn adopt_webview(&mut self, tab_id: TabId, viewport: ViewportRect) {
        let popup = self.shared.popups.borrow_mut().pop_front();
        let Some(popup) = popup else {
            return;
        };
        self.destroy_webview(tab_id);
        if popup.guarded {
            self.set_guarded(tab_id, true);
        }
        if let Err(error) = self.open(tab_id, None, viewport, Some(popup)) {
            eprintln!("blitz: {error}");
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
        let Some(view) = self.views.get(&tab) else {
            return fail(PageFailure::Asleep);
        };
        if view.page.borrow().is_empty() {
            return fail(PageFailure::NotReady);
        }
        if view.worked_in.replace(Some(Instant::now())).is_none() {
            place(&self.shared, view);
        }
        if let PageRequest::Act { seen, action } = &what {
            if let Err(why) = acting::check_action(seen, action) {
                return fail(why);
            }
            if self.act.is_some() {
                return fail(PageFailure::NotReady);
            }
        }
        let (call, argument) = match acting::ask(&what) {
            Ask::Script(call, argument) => (call, argument),
            Ask::Input(seen, action) => return self.begin(tab, request, &seen, action),
        };
        let (shared, asked) = (Rc::clone(&self.shared), Rc::clone(view));
        view.call(call, &argument, move |result| {
            let mut answer = result
                .and_then(|value| acting::page_answer(&what, &value))
                .unwrap_or_else(PageAnswer::Failed);
            // The page says where it is, but only the browser knows.
            if let PageAnswer::Read(reading) = &mut answer
                && (origin(&reading.url).is_none()
                    || origin(&reading.url) != origin(&asked.page.borrow()))
            {
                reading.url.clear();
            }
            shared.answer(request, answer);
        });
    }

    fn set_guarded(&mut self, tab: TabId, guarded: bool) {
        let mut tabs = self.shared.guarded.borrow_mut();
        if guarded {
            tabs.insert(tab);
        } else {
            tabs.remove(&tab);
        }
    }

    fn answer_held(&mut self, id: HeldId, allow: bool) {
        let held = self.shared.held.borrow_mut().remove(&id);
        let Some(mut held) = held else {
            return;
        };
        held.allowed = allow;
        if let (true, Stop::DevTools { .. }, Some(view)) =
            (allow, &held.stop, self.views.get(&held.tab))
        {
            view.passed.replace(Some(held.url.clone()));
        }
        let (tab, leaves) = (held.tab, held.leaves);
        drop(held);
        let Some(view) = self.views.get(&tab).filter(|_| !allow) else {
            return;
        };
        if leaves {
            self.shared.report_refused(view);
        } else if view.load.get().is_none() {
            self.shared.tell(EngineEvent::LoadStatusChanged {
                tab_id: tab,
                loading: false,
            });
        }
    }

    fn answer_dialog(&mut self, id: ControlId, answer: DialogAnswer) {
        let dialog = {
            let mut dialogs = self.shared.dialogs.borrow_mut();
            let Some(at) = dialogs.iter().position(|one| one.id == id) else {
                return;
            };
            dialogs.remove(at)
        };
        if let DialogAnswer::Ok(text) = answer {
            // SAFETY: plain calls.
            unsafe {
                if let Some(text) = text {
                    let _ = dialog.args.SetResultText(&HSTRING::from(text));
                }
                let _ = dialog.args.Accept();
            }
        }
    }

    fn set_active_tab(&mut self, tab_id: Option<TabId>) {
        self.shared.active.set(tab_id);
        for view in self.views.values() {
            place(&self.shared, view);
        }
        if let Some(view) = self.active() {
            self.shared.settle_focus(view);
        }
    }

    fn set_scale_factor(&mut self, scale: f32) {
        let scale = scale.max(1.0);
        if (self.shared.scale.replace(scale) - scale).abs() >= f32::EPSILON {
            for view in self.views.values() {
                place(&self.shared, view);
            }
        }
    }

    fn paints_page(&self) -> bool {
        true
    }

    fn drain_events(&mut self) -> Vec<EngineEvent> {
        self.shared.events.take()
    }

    fn attach_blocker(&mut self, blocker: Rc<ContentBlocker>) {
        *self.shared.blocker.borrow_mut() = blocker;
    }

    fn blocks_requests(&self) -> bool {
        true
    }

    fn wakes_at(&self) -> Option<Instant> {
        let act = self.act.as_deref();
        let rest = act.and_then(|act| act.rests_until.filter(|_| act.step == Step::Rest));
        let hidden = |view: &&Rc<View>| self.shared.active.get() != Some(view.tab);
        let worked_in = self.views.values().filter(hidden);
        let worked_in = worked_in.filter_map(|view| Some(view.worked_in.get()? + WORKED_IN));
        let closing = self.closing.iter().map(|(_, since)| *since + STRAGGLERS);
        rest.into_iter().chain(worked_in).chain(closing).min()
    }

    /// `WebView2` itself runs in the message loop of the window's thread.
    fn spin_event_loop(&mut self) {
        self.shared.give_up(&PageFailure::NotReady, |one| {
            one.since.elapsed() >= PAGE_PATIENCE
        });
        self.go_on();
        let over = |since: Instant, time| since.elapsed() >= time;
        for (view, _) in self
            .closing
            .extract_if(.., |(_, since)| over(*since, STRAGGLERS))
            .collect::<Vec<_>>()
        {
            self.close(&view);
        }
        for view in self.views.values() {
            if view
                .worked_in
                .get()
                .is_some_and(|since| over(since, WORKED_IN))
            {
                view.worked_in.set(None);
                place(&self.shared, view);
            }
        }
    }

    fn live_view_count(&self) -> usize {
        self.views.len()
    }
}

impl Drop for WebView2Engine {
    fn drop(&mut self) {
        // Windows without a tab never open, and what is held is refused.
        drop(self.shared.popups.take());
        let tabs: Vec<TabId> = self.views.keys().copied().collect();
        for tab in tabs {
            self.destroy_webview(tab);
        }
        let started = Instant::now();
        while !self.closing.is_empty() && started.elapsed() < LAST_STRAGGLERS {
            let mut message = MSG::default();
            // SAFETY: plain calls.
            unsafe {
                while PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&raw const message);
                    DispatchMessageW(&raw const message);
                    // A window that is busy can ask for another one at once.
                    if message.message == WM_PAINT {
                        break;
                    }
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        for (view, _) in self.closing.drain(..).collect::<Vec<_>>() {
            self.close(&view);
        }
    }
}

/// Clicking, typing and pressing keys: real input, with checks by the page script in between.
impl WebView2Engine {
    fn begin(&mut self, tab: TabId, request: RequestId, seen: &Seen, action: PageAction) {
        let Some(view) = self.views.get(&tab) else {
            return;
        };
        let at = view.viewport.get();
        let length = |pixels: u32| pixels as f32 / self.shared.scale.get();
        let size = (length(at.width), length(at.height));
        if let Some(core) = view.core() {
            // Keys only reach a page that thinks it has the keyboard, which one in the back has not.
            let enabled = json!({ "enabled": true });
            devtools(
                &core,
                "Emulation.setFocusEmulationEnabled",
                &enabled,
                |_| {},
            );
        }
        let act = Act::new(tab, request, seen, action, size);
        self.act = Some(Box::new(act));
        let shared = Rc::clone(&self.shared);
        view.call("painted", &Value::Null, move |result| {
            shared.arrive(Arrival::Painted(request, result));
        });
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
            let current = (act.request, act.step);
            let next = match arrival {
                Arrival::Painted(request, _) if request != act.request => continue,
                Arrival::Painted(_, result) => result.map(|_| Some(act.step)),
                Arrival::Script(request, step, _) | Arrival::Input(request, step, _)
                    if (request, step) != current =>
                {
                    continue;
                }
                Arrival::Script(_, step, result) => {
                    let next = act.after_script(result);
                    if step == Step::Target && next.is_ok() {
                        // The cursor goes along if the item has moved since it was shown.
                        self.shared.tell(EngineEvent::Page(PageNews::Pressing {
                            tab: act.tab,
                            item: act.item,
                            rect: act.rect.clone(),
                        }));
                    }
                    next
                }
                // A page that left because of a key hears no more of it.
                Arrival::Input(_, Step::KeyUp, false) => Ok(None),
                Arrival::Input(_, _, true) => act.after_input(),
                Arrival::Input(_, _, false) => Err(PageFailure::NotReady),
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
        self.shared.arrivals.borrow_mut().clear();
    }

    /// Ask the page script or send the input of a step.
    fn take_step(&mut self, step: Step) {
        let Some(act) = &mut self.act else {
            return;
        };
        let Some(view) = self.views.get(&act.tab) else {
            return;
        };
        act.step = step;
        if step == Step::Rest {
            act.rests_until = Some(Instant::now() + KEYBOARD_REST);
            (self.shared.wake)();
            return;
        }
        if step.is_last_input(&act.action) {
            self.shared.mark_delivered(act.request);
        }
        let (shared, request) = (Rc::clone(&self.shared), act.request);
        let Some(input) = act.input() else {
            let (call, argument) = act.script();
            view.call(call, &argument, move |result| {
                shared.arrive(Arrival::Script(request, step, result));
            });
            return;
        };
        match step {
            Step::Down => act.holding = true,
            Step::Up => act.holding = false,
            _ => {}
        }
        let keys = matches!(input, Input::Text(_) | Input::KeyDown(_) | Input::KeyUp(_));
        if keys {
            self.shared.agent_typed.set(Some(Instant::now()));
        }
        send(view, &input, move |arrived| {
            if keys {
                shared.agent_typed.set(Some(Instant::now()));
            }
            shared.arrive(Arrival::Input(request, step, arrived));
        });
    }

    /// End the current [`Act`], leaving neither the mouse button down nor a guard behind.
    fn let_go(&mut self) {
        self.shared.arrivals.borrow_mut().clear();
        let Some(act) = self.act.take() else {
            return;
        };
        let Some(view) = self.views.get(&act.tab) else {
            return;
        };
        let request = act.request;
        if !act.holding {
            view.release_guard(request, false);
            return;
        }
        // As far away as possible, so that it is no click. The guard keeps it from the page.
        view.release_guard(request, true);
        let far = |at: f32, length: f32| {
            if at < length / 2.0 { length - 1.0 } else { 0.0 }
        };
        let corner = (far(act.point.0, act.view.0), far(act.point.1, act.view.1));
        let released = Rc::clone(view);
        send(view, &Input::Up(corner), move |_| {
            released.release_guard(request, false);
        });
    }

    /// A person takes over the page that shows, so an agent's action there ends. What agents do in
    /// other tabs goes on.
    fn cancel_act_for_person(&mut self) {
        let here = self.shared.active.get();
        let Some(request) = self
            .act
            .as_deref()
            .filter(|act| Some(act.tab) == here)
            .map(|act| act.request)
        else {
            return;
        };
        self.let_go();
        // Says that it is done if its last input is on its way already.
        self.shared
            .give_up(&PageFailure::Changed, |one| one.request == request);
    }
}

/// Send real input to a page. `done` hears whether the page has handled it.
fn send(view: &View, input: &Input, done: impl FnOnce(bool) + 'static) {
    let Some(core) = view.core() else {
        return done(false);
    };
    let mouse = |kind: &str, (x, y): (f32, f32), held: u32| {
        let button = if kind == "mouseMoved" { "none" } else { "left" };
        json!({
            "type": kind, "x": x, "y": y, "button": button, "buttons": held,
            "clickCount": u32::from(button == "left"), "pointerType": "mouse",
        })
    };
    let (method, parameters) = match input {
        Input::Move(at) => ("Input.dispatchMouseEvent", mouse("mouseMoved", *at, 0)),
        Input::Down(at) => ("Input.dispatchMouseEvent", mouse("mousePressed", *at, 1)),
        Input::Up(at) => ("Input.dispatchMouseEvent", mouse("mouseReleased", *at, 0)),
        Input::Text(text) => ("Input.insertText", json!({ "text": text })),
        Input::KeyDown(key) => ("Input.dispatchKeyEvent", key_event("keyDown", key)),
        Input::KeyUp(key) => ("Input.dispatchKeyEvent", key_event("keyUp", key)),
    };
    devtools(&core, method, &parameters, move |answer| {
        done(answer.is_some());
    });
}

fn key_event(kind: &str, key: &PageKey) -> Value {
    // The name of the key and of its place, its Windows code, and what it types.
    let (name, code, number, types) = match key {
        PageKey::Enter => ("Enter", "Enter", 13, "\r"),
        PageKey::Tab => ("Tab", "Tab", 9, ""),
        PageKey::Escape => ("Escape", "Escape", 27, ""),
        PageKey::Space => (" ", "Space", 32, " "),
        PageKey::Backspace => ("Backspace", "Backspace", 8, ""),
        PageKey::Up => ("ArrowUp", "ArrowUp", 38, ""),
        PageKey::Down => ("ArrowDown", "ArrowDown", 40, ""),
        PageKey::Left => ("ArrowLeft", "ArrowLeft", 37, ""),
        PageKey::Right => ("ArrowRight", "ArrowRight", 39, ""),
        PageKey::PageUp => ("PageUp", "PageUp", 33, ""),
        PageKey::PageDown => ("PageDown", "PageDown", 34, ""),
        PageKey::Home => ("Home", "Home", 36, ""),
        PageKey::End => ("End", "End", 35, ""),
    };
    let mut event = json!({
        "type": kind, "key": name, "code": code,
        "windowsVirtualKeyCode": number, "nativeVirtualKeyCode": number,
    });
    if kind == "keyDown" {
        if types.is_empty() {
            event["type"] = json!("rawKeyDown");
        } else {
            event["text"] = json!(types);
        }
    }
    event
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_site_is_named_by_its_host() {
        assert_eq!(site("https://example.org/a?b"), "example.org");
        assert_eq!(site("http://127.0.0.1:20000/a"), "127.0.0.1:20000");
        for none in ["about:blank", "data:text/html,a", "file:///C:/a.html", ""] {
            assert_eq!(site(none), "", "{none}");
        }
    }

    #[test]
    fn only_shortcuts_of_blitz_are_taken_from_a_page() {
        let key = |key: u8, control, alt| {
            is_ours(PageShortcut {
                key: key.into(),
                control,
                shift: false,
                alt,
            })
        };
        assert!(key(b'T', true, false) && key(9, true, false) && key(0x24, false, true));
        // Typing, copying, and AltGr, which is Ctrl with Alt.
        assert!(!key(b'T', false, false) && !key(b'C', true, false) && !key(b'L', true, true));
    }

    #[test]
    fn a_profile_that_cannot_be_used_is_noticed_at_once() {
        let folder = std::env::temp_dir().join(format!("blitz-profile-{}", std::process::id()));
        assert!(super::check_profile(&folder.join("new")).is_ok());
        let file = folder.join("file");
        std::fs::write(&file, []).expect("a file");
        assert!(super::check_profile(&file).is_err());
        std::fs::remove_dir_all(folder).expect("gone");
    }
}
